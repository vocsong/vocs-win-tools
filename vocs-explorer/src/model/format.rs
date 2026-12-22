//! Numbers and times as people write them.

use crate::sys::time::LocalTime;

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64;
    let mut unit = 0;
    // 1023.99 would be written as 1024, so go to the next unit a little early.
    while value >= 999.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    match value {
        v if v < 9.995 => format!("{v:.2} {}", UNITS[unit]),
        v if v < 99.95 => format!("{v:.1} {}", UNITS[unit]),
        v => format!("{v:.0} {}", UNITS[unit]),
    }
}

/// 1234567 as 1,234,567.
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1 file", "2 files".
pub fn many(n: u64, one: &str, more: &str) -> String {
    format!("{} {}", count(n), if n == 1 { one } else { more })
}

const MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The shortest form that says when: the time today, else the day, else the year too.
pub fn when(then: i64, now: i64) -> String {
    let (Some(t), Some(n)) = (LocalTime::from_filetime(then), LocalTime::from_filetime(now)) else {
        return String::new();
    };
    let month = MONTHS[usize::from(t.month.clamp(1, 12)) - 1];
    let clock = format!("{:02}:{:02}", t.hour, t.minute);
    match n.days() - t.days() {
        0 => clock,
        1 => format!("Yesterday {clock}"),
        _ if t.year == n.year => format!("{} {month} {clock}", t.day),
        _ => format!("{} {month} {}", t.day, t.year),
    }
}

/// Everything about the moment, for where there is room.
pub fn moment(then: i64) -> String {
    let Some(t) = LocalTime::from_filetime(then) else { return String::new() };
    let month = MONTHS[usize::from(t.month.clamp(1, 12)) - 1];
    format!("{} {month} {}, {:02}:{:02}:{:02}", t.day, t.year, t.hour, t.minute, t.second)
}

/// 75.2 seconds as 1:15.
pub fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::time::{DAY, now};

    #[test]
    fn sizes_keep_three_digits() {
        let is = [0, 1023, 1024, 1536, 10_240, 1_048_064, 5_368_709_120].map(bytes);
        assert_eq!(is, ["0 B", "1023 B", "1.00 KB", "1.50 KB", "10.0 KB", "1.00 MB", "5.00 GB"]);
        assert_eq!([count(7), count(1000), count(1_234_567)], ["7", "1,000", "1,234,567"]);
        assert_eq!([many(1, "file", "files"), many(0, "file", "files")], ["1 file", "0 files"]);
    }

    #[test]
    fn times_get_longer_the_further_back() {
        let n = now();
        assert_eq!(when(n, n).len(), 5);
        assert!(when(n - DAY, n).starts_with("Yesterday "));
        assert!(when(n - 800 * DAY, n).contains(" 20"));
        assert_eq!(when(0, n), "");
        assert_eq!([clock(75.2), clock(3725.0), clock(f64::NAN)], ["1:15", "1:02:05", "0:00"]);
    }
}
