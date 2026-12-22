//! Everything that talks to Windows. No UI types live here, so the CLI and tests use it directly.

pub mod actions;
pub mod appx;
pub mod conns;
pub mod cpu;
pub mod disk;
pub mod gpu;
pub mod handles;
pub mod icons;
pub mod inspect;
pub mod locks;
pub mod memory;
pub mod netif;
pub mod nt;
pub mod pdh;
pub mod pick;
pub mod process;
pub mod procinfo;
pub mod registry;
pub mod services;
pub mod signature;
pub mod smbios;
pub mod startup;
pub mod version;
pub mod winlist;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, LUID, SYSTEMTIME};
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LookupPrivilegeValueW, SE_DEBUG_NAME,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
    TokenElevation,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::PCWSTR;

/// 100-nanosecond intervals per second, the unit of FILETIME and NT process times.
pub const TICKS_PER_SEC: f64 = 10_000_000.0;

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

    pub fn as_mut_vec(&mut self) -> &mut Vec<u16> {
        &mut self.0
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

pub fn filetime_to_i64(ft: FILETIME) -> i64 {
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

pub fn now_filetime() -> i64 {
    filetime_to_i64(unsafe { GetSystemTimeAsFileTime() })
}

/// A FILETIME in the user's local time zone.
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
            second: local.wSecond,
        })
    }

    pub fn clock(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }

    pub fn full(&self) -> String {
        format!("{:04}-{:02}-{:02} {}", self.year, self.month, self.day, self.clock())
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

/// Lets an elevated instance open services and other users' processes. Fails quietly otherwise.
pub fn enable_debug_privilege() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token)
            .is_err()
        {
            return false;
        }
        let token = Handle(token);
        let mut luid = LUID::default();
        if LookupPrivilegeValueW(None, SE_DEBUG_NAME, &mut luid).is_err() {
            return false;
        }
        let mut privileges = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        privileges.Privileges[0].Luid = luid;
        privileges.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        AdjustTokenPrivileges(token.0, false, Some(&privileges), 0, None, None).is_ok()
            // Success is also reported when the privilege was not held, so check the detail.
            && windows::Win32::Foundation::GetLastError().is_ok()
    }
}

/// `\Device\HarddiskVolume3\...` and `\SystemRoot\...` to the drive letters people know.
pub struct DevicePaths {
    map: Vec<(String, String)>,
}

impl DevicePaths {
    pub fn load() -> Self {
        use windows::Win32::Storage::FileSystem::{GetLogicalDrives, QueryDosDeviceW};
        let mut map = Vec::new();
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26u8 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let drive = format!("{}:", (b'A' + i) as char);
            let mut buf = [0u16; 512];
            let name = Wide::new(&drive);
            let n = unsafe { QueryDosDeviceW(name.as_pcwstr(), Some(&mut buf)) };
            if n > 0 {
                map.push((from_wide(&buf), drive));
            }
        }
        // Longest first, so HarddiskVolume12 is not mistaken for HarddiskVolume1.
        map.sort_by_key(|(device, _)| std::cmp::Reverse(device.len()));
        Self { map }
    }

    pub fn to_dos(&self, path: &str) -> String {
        for (device, drive) in &self.map {
            if let Some(rest) = path.strip_prefix(device.as_str())
                && (rest.is_empty() || rest.starts_with('\\'))
            {
                return format!("{drive}{rest}");
            }
        }
        if let Some(rest) = path.strip_prefix("\\SystemRoot") {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
            return format!("{root}{rest}");
        }
        if let Some(rest) = path.strip_prefix("\\Device\\Mup") {
            return format!("\\{rest}");
        }
        path.strip_prefix("\\??\\").unwrap_or(path).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_paths_pick_the_longest_volume() {
        let paths = DevicePaths {
            map: vec![
                ("\\Device\\HarddiskVolume12".into(), "D:".into()),
                ("\\Device\\HarddiskVolume1".into(), "C:".into()),
            ],
        };
        assert_eq!(paths.to_dos("\\Device\\HarddiskVolume12\\a.exe"), "D:\\a.exe");
        assert_eq!(paths.to_dos("\\Device\\HarddiskVolume1\\a.exe"), "C:\\a.exe");
        // A volume that is not mounted stays as it is rather than being mislabelled.
        assert_eq!(
            paths.to_dos("\\Device\\HarddiskVolume123\\a.exe"),
            "\\Device\\HarddiskVolume123\\a.exe"
        );
        assert_eq!(paths.to_dos("\\Device\\Mup\\nas\\x"), "\\\\nas\\x");
        assert_eq!(paths.to_dos("\\??\\C:\\x"), "C:\\x");
    }

    #[test]
    fn local_time_formats() {
        assert!(LocalTime::from_filetime(0).is_none());
        let now = LocalTime::from_filetime(now_filetime()).unwrap();
        assert!(now.year >= 2026, "{now:?}");
        assert_eq!(now.clock().len(), 8);
    }
}
