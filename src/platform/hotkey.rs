//! Text form of the global shortcut, such as `Ctrl+Alt+T`.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub modifiers: HOT_KEY_MODIFIERS,
    pub key: u16,
}

fn key_name(key: u16) -> Option<String> {
    match key {
        0x30..=0x39 | 0x41..=0x5A => Some(char::from(key as u8).to_string()),
        0x70..=0x87 => Some(format!("F{}", key - 0x6F)),
        k if k == VK_SPACE.0 => Some("Space".into()),
        k if k == VK_INSERT.0 => Some("Insert".into()),
        k if k == VK_HOME.0 => Some("Home".into()),
        k if k == VK_END.0 => Some("End".into()),
        _ => None,
    }
}

impl Hotkey {
    pub fn parse(text: &str) -> Option<Hotkey> {
        let mut modifiers = HOT_KEY_MODIFIERS(0);
        let mut key = None;
        for part in text.split('+').map(str::trim) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" => modifiers |= MOD_CONTROL,
                "alt" => modifiers |= MOD_ALT,
                "shift" => modifiers |= MOD_SHIFT,
                "win" => modifiers |= MOD_WIN,
                _ if key.is_some() => return None,
                name => key = Some((0x20..=0x87).find(|k| key_name(*k).is_some_and(|n| n.eq_ignore_ascii_case(name)))?),
            }
        }
        Hotkey::new(modifiers, key?)
    }

    /// A shortcut needs Ctrl, Alt or Win so that it never swallows ordinary typing.
    pub fn new(modifiers: HOT_KEY_MODIFIERS, key: u16) -> Option<Hotkey> {
        let strong = modifiers.0 & (MOD_CONTROL.0 | MOD_ALT.0 | MOD_WIN.0) != 0;
        (strong && key_name(key).is_some()).then_some(Hotkey { modifiers, key })
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (flag, name) in [(MOD_WIN, "Win+"), (MOD_CONTROL, "Ctrl+"), (MOD_ALT, "Alt+"), (MOD_SHIFT, "Shift+")] {
            if self.modifiers.0 & flag.0 != 0 {
                f.write_str(name)?;
            }
        }
        f.write_str(&key_name(self.key).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for t in ["Ctrl+Alt+T", "Win+Shift+F12", "Ctrl+Space", "Alt+1"] {
            assert_eq!(Hotkey::parse(t).unwrap().to_string(), t);
        }
        assert_eq!(Hotkey::parse(" ctrl + ALT + t").unwrap().to_string(), "Ctrl+Alt+T");
    }

    #[test]
    fn refuses_plain_keys() {
        for t in ["T", "Shift+T", "Ctrl+", "Ctrl+A+B", "", "Ctrl+Nope"] {
            assert!(Hotkey::parse(t).is_none(), "{t}");
        }
    }
}
