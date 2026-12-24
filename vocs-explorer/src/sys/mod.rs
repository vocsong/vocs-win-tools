//! Everything that talks to Windows. No drawing in here.

pub mod arrive;
pub mod bin;
pub mod clip;
pub mod com;
pub mod drag;
pub mod git;
pub mod list;
pub mod media;
pub mod open;
pub mod ops;
pub mod origin;
pub mod pdf;
pub mod places;
pub mod props;
pub mod sqlite;
pub mod thumbs;
pub mod time;
pub mod version;
pub mod watch;
pub mod wic;

#[cfg(test)]
pub mod testing;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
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

/// Lets everybody else go first. For work that nobody waits for.
pub fn stay_behind() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
    };
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

/// Decodes UTF-16 up to the first NUL.
pub fn from_wide(units: &[u16]) -> String {
    let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// With the prefix that lifts the limit of 260 letters.
pub fn long(path: &Path) -> PathBuf {
    // With the prefix, Windows takes a forward slash for a part of a name.
    let text = path.to_string_lossy().replace('/', "\\");
    if text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
        path.to_owned()
    } else if let Some(share) = text.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{share}"))
    } else if text.as_bytes().get(1) == Some(&b':') {
        PathBuf::from(format!(r"\\?\{text}"))
    } else {
        path.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_paths_get_their_prefix_once() {
        let is = |p: &str| long(Path::new(p)).to_string_lossy().into_owned();
        assert_eq!(is(r"C:\a"), r"\\?\C:\a");
        assert_eq!(is("C:/a/b"), r"\\?\C:\a\b");
        assert_eq!(is(r"\\nas\x"), r"\\?\UNC\nas\x");
        assert_eq!(is(r"\\?\C:\a"), r"\\?\C:\a");
    }
}
