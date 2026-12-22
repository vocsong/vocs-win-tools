//! Everything that talks to Windows. No UI types live here, so the CLI and tests use it directly.

pub mod apps;
pub mod hook;
pub mod images;
pub mod launch;
pub mod peek;
pub mod registry;
pub mod screen;
pub mod walk;
pub mod watch;
pub mod winlist;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
};
use windows::core::PCWSTR;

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

/// From 100-nanosecond steps since 1601, as Windows counts.
pub fn unix_seconds(ticks: i64) -> i64 {
    ticks / 10_000_000 - 11_644_473_600
}

pub fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs() as i64)
}

/// For work that can wait whenever somebody else needs the processor.
pub fn stay_behind() {
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

/// Lets this thread use the shell. Keep it for as long as anything from the shell is alive.
pub struct Com(bool);

impl Com {
    pub fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Default for Com {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}
