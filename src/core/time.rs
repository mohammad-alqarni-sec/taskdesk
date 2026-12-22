//! UTC milliseconds everywhere; local time only at the edges (display and user input).

use crate::core::{Error, Result};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Time::{SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime};

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

/// Completed tasks stay in Finish for exactly this long (168 hours).
pub const ARCHIVE_AFTER: i64 = 7 * DAY;

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// A Gregorian calendar date and time without a zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Civil {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub milli: u32,
}

pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = i64::from((month + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((yoe + era * 400) as i32 + i32::from(month <= 2), month, day)
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    (days_from_civil(next.0, next.1, 1) - days_from_civil(year, month, 1)) as u32
}

/// 0 = Sunday.
pub fn weekday(year: i32, month: u32, day: u32) -> u32 {
    (days_from_civil(year, month, day) + 4).rem_euclid(7) as u32
}

impl Civil {
    pub fn date(year: i32, month: u32, day: u32) -> Self {
        Civil { year, month, day, hour: 0, minute: 0, second: 0, milli: 0 }
    }

    /// Reads the fields as UTC.
    pub fn from_utc_ms(ms: i64) -> Self {
        let (year, month, day) = civil_from_days(ms.div_euclid(DAY));
        let t = ms.rem_euclid(DAY) as u32;
        Civil { year, month, day, hour: t / 3_600_000, minute: t / 60_000 % 60, second: t / 1000 % 60, milli: t % 1000 }
    }

    pub fn to_utc_ms(self) -> i64 {
        days_from_civil(self.year, self.month, self.day) * DAY
            + i64::from(self.hour) * HOUR
            + i64::from(self.minute) * MINUTE
            + i64::from(self.second) * 1000
            + i64::from(self.milli)
    }

    fn to_system(self) -> SYSTEMTIME {
        SYSTEMTIME {
            wYear: self.year as u16,
            wMonth: self.month as u16,
            wDayOfWeek: 0,
            wDay: self.day as u16,
            wHour: self.hour as u16,
            wMinute: self.minute as u16,
            wSecond: self.second as u16,
            wMilliseconds: self.milli as u16,
        }
    }

    fn from_system(s: &SYSTEMTIME) -> Self {
        Civil {
            year: i32::from(s.wYear),
            month: u32::from(s.wMonth),
            day: u32::from(s.wDay),
            hour: u32::from(s.wHour),
            minute: u32::from(s.wMinute),
            second: u32::from(s.wSecond),
            milli: u32::from(s.wMilliseconds),
        }
    }

    fn is_valid(&self) -> bool {
        (1970..=9999).contains(&self.year)
            && (1..=12).contains(&self.month)
            && self.day >= 1
            && self.day <= days_in_month(self.year, self.month)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60
    }
}

/// UTC to the user's current time zone.
pub fn to_local(ms: i64) -> Civil {
    let utc = Civil::from_utc_ms(ms).to_system();
    let mut local = SYSTEMTIME::default();
    // SAFETY: both pointers reference live SYSTEMTIME values for the duration of the call.
    match unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) } {
        Ok(()) => Civil::from_system(&local),
        Err(_) => Civil::from_utc_ms(ms),
    }
}

pub fn from_local(local: Civil) -> i64 {
    let mut utc = SYSTEMTIME::default();
    // SAFETY: both pointers reference live SYSTEMTIME values for the duration of the call.
    match unsafe { TzSpecificLocalTimeToSystemTime(None, &local.to_system(), &mut utc) } {
        Ok(()) => Civil::from_system(&utc).to_utc_ms(),
        Err(_) => local.to_utc_ms(),
    }
}

/// `2026-12-22T15:04:05.123Z`
pub fn iso(ms: i64) -> String {
    let c = Civil::from_utc_ms(ms);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z", c.year, c.month, c.day, c.hour, c.minute, c.second, c.milli)
}

fn number(s: &str, len: std::ops::RangeInclusive<usize>) -> Option<u32> {
    (len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// Accepts `YYYY-MM-DD`, `YYYY-MM-DD HH:MM[:SS[.mmm]]` (local) and the same with `Z` or `+HH:MM`.
/// A bare date means the end of that day (23:59), so a task is not overdue during it.
pub fn parse(text: &str) -> Result<i64> {
    parse_inner(text.trim())
        .ok_or_else(|| Error::invalid(format!("“{text}” is not a date. Use YYYY-MM-DD or YYYY-MM-DD HH:MM.")))
}

fn parse_inner(text: &str) -> Option<i64> {
    let (date, rest) = match text.find(['T', 't', ' ']) {
        Some(i) => (&text[..i], text[i + 1..].trim()),
        None => (text, ""),
    };
    let mut d = date.split('-');
    let (y, m, day) = (number(d.next()?, 4..=4)?, number(d.next()?, 1..=2)?, number(d.next()?, 1..=2)?);
    if d.next().is_some() {
        return None;
    }
    let mut c = Civil::date(y as i32, m, day);
    if rest.is_empty() {
        c.hour = 23;
        c.minute = 59;
        return c.is_valid().then(|| from_local(c));
    }
    let (clock, offset) = if let Some(t) = rest.strip_suffix(['Z', 'z']) {
        (t, Some(0))
    } else if let Some(i) = rest.rfind(['+', '-']) {
        let mut o = rest[i + 1..].split(':');
        let (h, m) = (number(o.next()?, 2..=2)?, number(o.next().unwrap_or("00"), 2..=2)?);
        let minutes = i64::from(h * 60 + m);
        (&rest[..i], Some(if rest.as_bytes()[i] == b'-' { -minutes } else { minutes }))
    } else {
        (rest, None)
    };
    let mut t = clock.split(':');
    c.hour = number(t.next()?, 1..=2)?;
    c.minute = number(t.next()?, 2..=2)?;
    if let Some(s) = t.next() {
        let (sec, frac) = s.split_once('.').unwrap_or((s, "0"));
        c.second = number(sec, 2..=2)?;
        let digits: String = frac.chars().chain("000".chars()).take(3).collect();
        c.milli = number(&digits, 3..=3)?;
    }
    if t.next().is_some() || !c.is_valid() {
        return None;
    }
    Some(match offset {
        Some(minutes) => c.to_utc_ms() - minutes * MINUTE,
        None => from_local(c),
    })
}

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn has_clock(c: &Civil) -> bool {
    !(c.hour == 23 && c.minute == 59)
}

/// Compact row label: `Today`, `Tomorrow`, `24 Dec`, `3 Jan 2028`.
pub fn short_day(ms: i64, now: i64) -> String {
    let (c, n) = (to_local(ms), to_local(now));
    let delta = days_from_civil(c.year, c.month, c.day) - days_from_civil(n.year, n.month, n.day);
    let month = &MONTHS[c.month as usize - 1][..3];
    match delta {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        _ if c.year == n.year => format!("{} {month}", c.day),
        _ => format!("{} {month} {}", c.day, c.year),
    }
}

/// `Today, 14:00`; the clock is omitted for whole-day dates.
pub fn friendly(ms: i64, now: i64) -> String {
    let c = to_local(ms);
    let day = short_day(ms, now);
    if has_clock(&c) { format!("{day}, {:02}:{:02}", c.hour, c.minute) } else { day }
}

/// Editable local form that `parse` reads back.
pub fn editable(ms: i64) -> String {
    let c = to_local(ms);
    let date = format!("{:04}-{:02}-{:02}", c.year, c.month, c.day);
    if has_clock(&c) { format!("{date} {:02}:{:02}", c.hour, c.minute) } else { date }
}

/// Serde adapters that keep timestamps readable and lossless in JSON.
pub mod serde_iso {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(ms: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::iso(*ms))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        super::parse(&String::deserialize(d)?).map_err(D::Error::custom)
    }

    pub mod option {
        use super::{Deserialize, Deserializer, Error, Serializer};

        pub fn serialize<S: Serializer>(ms: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
            match ms {
                Some(ms) => s.serialize_str(&crate::core::time::iso(*ms)),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
            Option::<String>::deserialize(d)?
                .map(|t| crate::core::time::parse(&t).map_err(D::Error::custom))
                .transpose()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for ms in [0, 951_782_400_000, 1_798_000_000_123, 4_102_444_799_999] {
            assert_eq!(Civil::from_utc_ms(ms).to_utc_ms(), ms);
            assert_eq!(parse(&iso(ms)).unwrap(), ms);
        }
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn parses_offsets_and_local_times() {
        assert_eq!(parse("2026-12-22T15:00:00+03:00").unwrap(), parse("2026-12-22T12:00:00Z").unwrap());
        let local = parse("2026-12-22 14:30").unwrap();
        let c = to_local(local);
        assert_eq!((c.hour, c.minute), (14, 30));
        assert_eq!(editable(local), "2026-12-22 14:30");
        assert_eq!(editable(parse("2026-12-22").unwrap()), "2026-12-22");
    }

    #[test]
    fn rejects_nonsense() {
        for t in [
            "",
            "tomorrow",
            "2026-02-30",
            "2026-13-01",
            "2026-1-1-1",
            "2026-01-01 25:00",
            "+026-01-01",
            "2026-01-01 1:2:3:4",
        ] {
            assert!(parse(t).is_err(), "{t}");
        }
    }

    #[test]
    fn calendar_helpers() {
        assert_eq!(weekday(2026, 12, 22), 2);
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2026, 12), 31);
    }
}
