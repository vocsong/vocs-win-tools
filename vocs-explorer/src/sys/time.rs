//! Moments as Windows counts them, 100 ns steps since 1601, and as people see them.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};

pub const DAY: i64 = 24 * 3600 * 10_000_000;

pub fn ticks(ft: FILETIME) -> i64 {
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

pub fn now() -> i64 {
    ticks(unsafe { GetSystemTimeAsFileTime() })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

impl LocalTime {
    pub fn from_filetime(ticks: i64) -> Option<Self> {
        if ticks <= 0 {
            return None;
        }
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        unsafe {
            FileTimeToSystemTime(&ft, &mut utc).ok()?;
            SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
        }
        Some(Self {
            year: local.wYear,
            month: local.wMonth,
            day: local.wDay,
            hour: local.wHour,
            minute: local.wMinute,
            second: local.wSecond,
        })
    }

    /// When this day began here.
    pub fn day(year: u16, month: u16, day: u16) -> Option<i64> {
        let local = SYSTEMTIME { wYear: year, wMonth: month, wDay: day, ..Default::default() };
        let (mut utc, mut ft) = (SYSTEMTIME::default(), FILETIME::default());
        unsafe {
            TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
            SystemTimeToFileTime(&utc, &mut ft).ok()?;
        }
        Some(ticks(ft))
    }

    /// Counts days, to tell how far apart two are.
    pub fn days(&self) -> i64 {
        let (y, m) = (i64::from(self.year), i64::from(self.month));
        let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
        y * 365 + y / 4 - y / 100 + y / 400 + (m * 306 + 5) / 10 + i64::from(self.day)
    }
}

pub fn start_of_day(ticks: i64) -> i64 {
    LocalTime::from_filetime(ticks)
        .and_then(|t| LocalTime::day(t.year, t.month, t.day))
        .unwrap_or(ticks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_counted_across_months_and_years() {
        let day = |y, m, d| LocalTime { year: y, month: m, day: d, hour: 0, minute: 0, second: 0 };
        assert_eq!(day(2026, 1, 1).days() - day(2025, 12, 31).days(), 1);
        assert_eq!(day(2024, 3, 1).days() - day(2024, 2, 28).days(), 2);
        assert_eq!(day(2026, 3, 1).days() - day(2026, 2, 28).days(), 1);
        let midnight = LocalTime::day(2026, 5, 17).unwrap();
        assert_eq!(LocalTime::from_filetime(midnight), Some(day(2026, 5, 17)));
        assert_eq!(start_of_day(midnight + DAY / 3), midnight);
    }
}
