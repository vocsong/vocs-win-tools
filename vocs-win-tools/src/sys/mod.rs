//! Everything that talks to Windows. No UI types live here.

pub mod hash;
pub mod http;
pub mod notify;
pub mod programs;
pub mod registry;
pub mod shortcut;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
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

/// Held while this is the only running copy of its kind.
pub struct Only {
    _mutex: Handle,
}

impl Only {
    pub fn claim(name: &str) -> Option<Self> {
        let name = Wide::new(format!("Local\\{name}"));
        let made = unsafe { CreateMutexW(None, false, name.as_pcwstr()) };
        let taken = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let mutex = Handle(made.ok()?);
        (!taken).then_some(Self { _mutex: mutex })
    }
}
