//! Everything that talks to Windows. No UI types live here, so the CLI and tests use it directly.

pub mod act;
pub mod appx;
pub mod autostart;
pub mod clean;
pub mod conns;
pub mod cpu;
pub mod devices;
pub mod displays;
pub mod drives;
pub mod dump;
pub mod eventlog;
pub mod hooks;
pub mod load;
pub(crate) mod local;
pub mod machine;
pub mod net;
pub mod nt;
pub mod pdh;
pub mod pick;
pub mod power;
pub mod programs;
pub mod registry;
pub mod security;
pub mod services;
pub mod signature;
pub mod smbios;
pub mod space;
pub mod spots;
pub mod sweep;
pub mod upkeep;
pub mod version;
pub mod wmi;
pub mod xml;

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{
    CloseHandle, E_ACCESSDENIED, ERROR_ACCESS_DENIED, ERROR_PRIVILEGE_NOT_HELD, FILETIME, HANDLE,
    SYSTEMTIME,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
    TzSpecificLocalTimeToSystemTime,
};
use windows::core::PCWSTR;

/// 100-nanosecond intervals per second, the unit of FILETIME.
pub const TICKS_PER_SEC: i64 = 10_000_000;
pub const DAY: i64 = 86_400 * TICKS_PER_SEC;

/// Why something is not known. What could not be read must never look like it is fine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Missing {
    /// Nobody has looked yet.
    NotRead,
    /// Windows shows this to administrators only.
    NeedsAdmin,
    Failed(String),
}

pub type Got<T> = Result<T, Missing>;

impl From<windows::core::Error> for Missing {
    fn from(e: windows::core::Error) -> Self {
        // WMI has a code of its own for the same thing.
        const WBEM_E_ACCESS_DENIED: i32 = 0x8004_1003_u32 as i32;
        let refused = [
            ERROR_ACCESS_DENIED.to_hresult(),
            ERROR_PRIVILEGE_NOT_HELD.to_hresult(),
            E_ACCESSDENIED,
        ];
        if (refused.contains(&e.code()) || e.code().0 == WBEM_E_ACCESS_DENIED) && !is_elevated() {
            return Self::NeedsAdmin;
        }
        let message = e.message();
        Self::Failed(match message.trim() {
            "" => format!("error 0x{:08X}", e.code().0),
            text => text.to_owned(),
        })
    }
}

impl From<std::io::Error> for Missing {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::PermissionDenied if !is_elevated() => Self::NeedsAdmin,
            _ => Self::Failed(e.to_string()),
        }
    }
}

/// A handle that closes itself.
#[derive(Debug)]
pub struct Handle(pub HANDLE);

// SAFETY: kernel handles are process-wide values and may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// A NUL-terminated UTF-16 copy for passing to Win32.
pub struct Wide(Vec<u16>);

impl Wide {
    pub fn new(s: impl AsRef<OsStr>) -> Self {
        Self(s.as_ref().encode_wide().chain([0]).collect())
    }

    pub fn as_pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
}

/// Decodes UTF-16 up to the first NUL.
pub fn from_wide(units: &[u16]) -> String {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// # Safety
/// `ptr` must be null or a NUL-terminated string.
pub unsafe fn from_pwstr(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { PCWSTR(ptr).to_string().unwrap_or_default() }
}

/// Lets this thread use COM. Harmless when it already does.
pub fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

/// What Windows calls an error, such as 5 for "Access is denied."
pub fn message(code: u32) -> String {
    use windows::core::{Error, HRESULT};
    // Large numbers are results already. Small ones have to be made into one.
    let result = if code >> 31 == 1 { HRESULT(code as i32) } else { HRESULT::from_win32(code) };
    let text = Error::from_hresult(result).message();
    if text.is_empty() { format!("error 0x{code:X}") } else { text.replace(['\r', '\n'], " ") }
}

/// `C:\Windows`, without a backslash at the end.
pub fn windows_folder() -> String {
    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
}

/// `C:`
pub fn system_drive() -> String {
    std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into())
}

pub fn filetime_to_i64(ft: FILETIME) -> i64 {
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

pub fn now() -> i64 {
    filetime_to_i64(unsafe { GetSystemTimeAsFileTime() })
}

/// A moment in UTC as a FILETIME, from a date in the usual calendar.
pub fn filetime_of(year: i64, month: i64, day: i64, seconds: i64) -> i64 {
    // Days since 1970, after Howard Hinnant's `days_from_civil`.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let of_era = y.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    const TO_1601: i64 = 11_644_473_600;
    (days * 86_400 + seconds + TO_1601) * TICKS_PER_SEC
}

/// A moment from what the clock on the wall showed.
pub fn from_local(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> Option<i64> {
    let local = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        ..Default::default()
    };
    let (mut utc, mut out) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut out).ok()?;
    }
    Some(filetime_to_i64(out))
}

/// A day that was meant as a day, such as that of a BIOS or a driver: `16 December 2026`. It is the
/// same in every time zone.
pub fn plain_date(ticks: i64) -> String {
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    if ticks <= 0 || unsafe { FileTimeToSystemTime(&ft, &mut utc) }.is_err() {
        return String::new();
    }
    let day = LocalTime { year: utc.wYear, month: utc.wMonth, day: utc.wDay, hour: 0, minute: 0 };
    day.date()
}

/// A FILETIME in the user's local time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
}

const MONTHS: [&str; 12] = [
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

impl LocalTime {
    pub fn from_filetime(ticks: i64) -> Option<Self> {
        if ticks <= 0 {
            return None;
        }
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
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
        })
    }

    fn month_name(&self) -> &'static str {
        MONTHS[(self.month as usize).clamp(1, 12) - 1]
    }

    /// `14:03`
    pub fn clock(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// `16 December`
    pub fn day(&self) -> String {
        format!("{} {}", self.day, self.month_name())
    }

    /// `16 Dec 14:03`, for tables.
    pub fn short(&self) -> String {
        format!("{:>2} {} {}", self.day, &self.month_name()[..3], self.clock())
    }

    /// `16 December 2026`
    pub fn date(&self) -> String {
        format!("{} {}", self.day(), self.year)
    }

    /// Days since 1970 in local time, to tell which calendar day something belongs to.
    pub fn day_number(&self) -> i64 {
        filetime_of(self.year as i64, self.month as i64, self.day as i64, 0) / DAY
    }
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let token = Handle(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0;
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok()
            && elevation.TokenIsElevated != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_become_filetimes() {
        // The first two are defined by Windows and Unix, the third is from an event of this kind.
        assert_eq!(filetime_of(1601, 1, 1, 0), 0);
        assert_eq!(filetime_of(1970, 1, 1, 0), 116_444_736_000_000_000);
        assert_eq!(filetime_of(2000, 2, 29, 0), filetime_of(2000, 3, 1, 0) - DAY);
        assert_eq!(filetime_of(2100, 2, 28, 0), filetime_of(2100, 3, 1, 0) - DAY, "no leap year");
        assert_eq!(filetime_of(2024, 12, 31, 86_400), filetime_of(2025, 1, 1, 0));
    }

    #[test]
    fn local_time_formats() {
        assert!(LocalTime::from_filetime(0).is_none());
        let t = LocalTime { year: 2026, month: 12, day: 6, hour: 4, minute: 7 };
        assert_eq!(t.day(), "6 December");
        assert_eq!(t.short(), " 6 Dec 04:07");
        assert_eq!(t.date(), "6 December 2026");
        let next = LocalTime { day: 7, hour: 0, ..t };
        assert_eq!(next.day_number() - t.day_number(), 1);
        assert!(LocalTime::from_filetime(now()).unwrap().year >= 2026);
    }

    #[test]
    fn local_times_there_and_back() {
        let at = from_local(2026, 6, 17, 3, 11).unwrap();
        let t = LocalTime::from_filetime(at).unwrap();
        assert_eq!((t.date(), t.clock()), ("17 June 2026".into(), "03:11".into()));
        assert_eq!(from_local(2026, 13, 1, 0, 0), None);
        // The last second of a day must not become the next one east of Greenwich.
        assert_eq!(plain_date(filetime_of(2028, 10, 10, 86_399)), "10 October 2028");
        assert_eq!(plain_date(0), "");
    }

    #[test]
    fn errors_have_words() {
        assert!(message(5).len() > 5 && !message(5).contains('\n'), "{}", message(5));
        assert_eq!(message(5), message(0x8007_0005), "the same error in both forms");
        assert_eq!(message(0x7654_3210), "error 0x76543210");
    }

    #[test]
    fn being_refused_is_not_the_same_as_failing() {
        let refused = windows::core::Error::from(ERROR_ACCESS_DENIED.to_hresult());
        let expected = is_elevated();
        assert_eq!(Missing::from(refused) != Missing::NeedsAdmin, expected);
        let other =
            windows::core::Error::from_hresult(windows::core::HRESULT(0x8000_4005_u32 as i32));
        assert!(matches!(Missing::from(other), Missing::Failed(m) if !m.is_empty()));
    }
}
