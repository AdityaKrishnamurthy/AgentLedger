//! Dates without a date library: ISO-8601 parsing, local calendar days and
//! short human formats.

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn num(s: &[u8]) -> Option<i64> {
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some(s.iter().fold(0i64, |a, c| a * 10 + (c - b'0') as i64))
}

/// `2026-12-06T11:47:18.445Z`, `2026-08-20 08:55:08.35+00:00` and plain
/// dates. Returns Unix seconds; years before 2000 count as "unknown".
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, mo, d) = (num(&b[0..4])?, num(&b[5..7])?, num(&b[8..10])?);
    if y < 2000 || !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, mo as u32, d as u32) * 86_400;
    if b.len() >= 19 && (b[10] == b'T' || b[10] == b' ') {
        secs += num(&b[11..13])? * 3600 + num(&b[14..16])? * 60 + num(&b[17..19])?;
        let mut i = 19;
        if i < b.len() && b[i] == b'.' {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') && b.len() >= i + 6 {
            let off = num(&b[i + 1..i + 3])? * 3600 + num(&b[i + 4..i + 6])? * 60;
            secs += if b[i] == b'+' { -off } else { off };
        }
    }
    Some(secs)
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn system_time(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Seconds east of UTC right now.
#[cfg(target_os = "windows")]
pub fn local_offset() -> i64 {
    static OFF: OnceLock<i64> = OnceLock::new();
    *OFF.get_or_init(|| {
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        // SAFETY: The Windows timezone structure permits all-zero initialization.
        let mut tz: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: tz is writable storage for a complete timezone structure.
        let id = unsafe { GetTimeZoneInformation(&mut tz) };
        let mut bias = tz.Bias as i64;
        if id == 2 {
            bias += tz.DaylightBias as i64;
        }
        -bias * 60
    })
}

#[cfg(target_os = "linux")]
pub fn local_offset() -> i64 {
    static OFF: OnceLock<i64> = OnceLock::new();
    *OFF.get_or_init(|| {
        let Ok(timestamp) = libc::time_t::try_from(i128::from(now())) else {
            return 0;
        };
        let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
        // SAFETY: Both pointers are valid for localtime_r, and a non-null
        // result means it initialized the output.
        unsafe {
            if libc::localtime_r(&timestamp, local.as_mut_ptr()).is_null() {
                0
            } else {
                #[allow(clippy::useless_conversion, reason = "tm_gmtoff is narrower on some Linux targets")]
                let offset: i64 = local.assume_init().tm_gmtoff.into();
                offset
            }
        }
    })
}

pub fn local_day(unix: i64) -> i32 {
    (unix + local_offset()).div_euclid(86_400) as i32
}

pub fn today() -> i32 {
    local_day(now())
}

pub fn fmt_day(day: i32) -> String {
    let (y, m, d) = civil_from_days(day as i64);
    format!("{} {}, {}", MONTHS[(m - 1) as usize], d, y)
}

pub fn fmt_day_short(day: i32) -> String {
    let (_, m, d) = civil_from_days(day as i64);
    format!("{} {}", MONTHS[(m - 1) as usize], d)
}

pub fn fmt_ymd(day: i32) -> String {
    let (y, m, d) = civil_from_days(day as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn parse_ymd(s: &str) -> Option<i32> {
    let s = s.trim();
    if s.len() != 10 {
        return None;
    }
    parse_iso(s).map(|t| (t / 86_400) as i32)
}

pub fn fmt_datetime(unix: i64) -> String {
    let local = unix + local_offset();
    let day = local.div_euclid(86_400) as i32;
    let sec = local.rem_euclid(86_400);
    format!("{}, {:02}:{:02}", fmt_day(day), sec / 3600, sec % 3600 / 60)
}

pub fn fmt_relative(unix: i64, now: i64) -> String {
    let d = now - unix;
    match d {
        i64::MIN..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", d / 60),
        3600..=86_399 => format!("{}h ago", d / 3600),
        86_400..=604_799 => format!("{}d ago", d / 86_400),
        _ => {
            let day = local_day(unix);
            if civil_from_days(day as i64).0 == civil_from_days(today() as i64).0 {
                fmt_day_short(day)
            } else {
                fmt_day(day)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for z in [-1000i64, 0, 19_000, 20_798, 25_000] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
    }

    #[test]
    fn parses_the_formats_agents_write() {
        assert_eq!(parse_iso("2026-12-06T11:47:18.445Z"), Some(1_796_557_638));
        assert_eq!(
            parse_iso("2026-08-20 08:55:08.3534613+00:00"),
            parse_iso("2026-08-20T08:55:08Z")
        );
        assert_eq!(
            parse_iso("2026-01-01T05:30:00+05:30"),
            parse_iso("2026-01-01T00:00:00Z")
        );
        assert_eq!(parse_iso("0001-01-01 00:00:00+00:00"), None);
        assert_eq!(
            parse_ymd("2026-12-11").map(fmt_ymd).as_deref(),
            Some("2026-12-11")
        );
    }
}
