//! User preferences, one row per key so that an unreadable value costs only itself.

use super::Store;
use crate::core::{Error, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Visible only while the desktop is active; returns by itself.
    #[default]
    Desktop,
    /// Stays above other windows.
    OnTop,
    /// Exits completely when the user leaves the desktop. Nothing stays resident.
    Manual,
}

/// Where the widget's top left corner sits, relative to a monitor's work area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub monitor: String,
    /// Device-independent units, so a scale change keeps the visual offset.
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    /// Delay before a hidden UI process exits.
    pub hidden_timeout_ms: u32,
    /// Exit the UI process as soon as it is hidden.
    pub low_memory: bool,
    pub position: Option<Position>,
    pub locked: bool,
    pub snap: bool,
    /// Width of the whole group in device-independent units.
    pub width: f32,
    /// Panel background opacity in percent.
    pub opacity: u32,
    pub font_size: f32,
    pub max_rows: u32,
    pub hotkey: String,
    pub reminders: bool,
    pub collapsed: bool,
    /// Show only In Progress.
    pub focus: bool,
    /// Let clicks pass through while on top.
    pub click_through: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Desktop,
            hidden_timeout_ms: 5000,
            low_memory: false,
            position: None,
            locked: false,
            snap: true,
            width: 650.0,
            opacity: 100,
            font_size: 14.5,
            max_rows: 10,
            hotkey: "Ctrl+Alt+T".into(),
            reminders: true,
            collapsed: false,
            focus: false,
            click_through: false,
        }
    }
}

impl Settings {
    pub const WIDTH: (f32, f32) = (520.0, 1100.0);
    pub const OPACITY: (u32, u32) = (40, 100);
    pub const FONT: (f32, f32) = (12.0, 20.0);
    pub const ROWS: (u32, u32) = (3, 30);

    fn clamp(mut self) -> Self {
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.width = finite(self.width, 650.0).clamp(Self::WIDTH.0, Self::WIDTH.1);
        self.font_size = finite(self.font_size, 14.5).clamp(Self::FONT.0, Self::FONT.1);
        self.opacity = self.opacity.clamp(Self::OPACITY.0, Self::OPACITY.1);
        self.max_rows = self.max_rows.clamp(Self::ROWS.0, Self::ROWS.1);
        self.hidden_timeout_ms = self.hidden_timeout_ms.min(600_000);
        self
    }

    fn to_map(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }

    pub fn exit_delay(&self) -> u32 {
        if self.low_memory { 0 } else { self.hidden_timeout_ms }
    }
}

impl Store {
    pub fn settings(&self) -> Result<Settings> {
        let mut map = Settings::default().to_map();
        let mut stmt = self.conn.prepare_cached("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (key, text) = row?;
            let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
            if !map.contains_key(&key) {
                continue;
            }
            let old = map.insert(key.clone(), value);
            // Keep the default when this one value does not fit.
            if serde_json::from_value::<Settings>(Value::Object(map.clone())).is_err()
                && let Some(old) = old
            {
                map.insert(key, old);
            }
        }
        serde_json::from_value::<Settings>(Value::Object(map))
            .map(Settings::clamp)
            .map_err(|e| Error::invalid(format!("Settings are unreadable: {e}")))
    }

    /// Writes only the keys that differ from `old`, so two windows do not undo each other.
    pub fn save_settings(&mut self, old: &Settings, new: &Settings) -> Result<()> {
        let (old, new) = (old.to_map(), new.clone().clamp().to_map());
        let tx = self.conn.transaction()?;
        for (key, value) in new.iter().filter(|(k, v)| old.get(*k) != Some(v)) {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value.to_string()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::Fixture;

    #[test]
    fn round_trip_and_partial_writes() {
        let mut f = Fixture::new();
        let base = f.store.settings().unwrap();
        assert_eq!(base, Settings::default());
        let a = Settings { opacity: 70, ..base.clone() };
        let b = Settings { locked: true, ..base.clone() };
        f.store.save_settings(&base, &a).unwrap();
        f.store.save_settings(&base, &b).unwrap();
        let s = f.store.settings().unwrap();
        assert_eq!((s.opacity, s.locked), (70, true));
    }

    #[test]
    fn a_bad_value_falls_back_alone() {
        let mut f = Fixture::new();
        let base = Settings::default();
        f.store.save_settings(&base, &Settings { max_rows: 5, ..base.clone() }).unwrap();
        f.store
            .conn
            .execute_batch("INSERT INTO settings VALUES('mode', '\"sideways\"'), ('opacity', '9000'), ('junk', '1'), ('width', 'oops')")
            .unwrap();
        let s = f.store.settings().unwrap();
        assert_eq!((s.mode, s.opacity, s.max_rows, s.width), (Mode::Desktop, 100, 5, 650.0));
    }
}
