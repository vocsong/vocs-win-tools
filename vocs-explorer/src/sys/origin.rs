//! Where a file came from. Windows writes that down beside the contents of what was downloaded, and
//! warns before such a program starts.

use super::{Wide, long};
use std::io::Result;
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    FILE_WRITE_ATTRIBUTES, GetVolumeInformationW, GetVolumePathNameW,
};
use windows::core::PCWSTR;

/// Another stream of the same file.
fn beside(path: &Path) -> PathBuf {
    let mut name = long(path).into_os_string();
    name.push(":Zone.Identifier");
    name.into()
}

/// What Windows wrote down, if anything. Files that were made on this PC have nothing.
pub fn read(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(beside(path)).ok()
}

/// Whether the drive of this folder can keep it. Those of sticks often cannot, and then there is
/// nothing to be done. If nobody can tell, it is worth a try.
pub fn is_kept_in(folder: &Path) -> bool {
    const NAMED_STREAMS: u32 = 0x0004_0000;
    let name = Wide::new(long(folder));
    let (mut root, mut can) = ([0u16; 1024], 0);
    let asked = unsafe {
        GetVolumePathNameW(name.as_pcwstr(), &mut root).and_then(|()| {
            let root = PCWSTR(root.as_ptr());
            GetVolumeInformationW(root, None, None, None, Some(&mut can), None)
        })
    };
    asked.is_err() || can & NAMED_STREAMS != 0
}

pub fn write(path: &Path, origin: &[u8]) -> Result<()> {
    std::fs::write(beside(path), origin)
}

/// To a file that is finished. It may be write-protected, and it should not look changed.
pub fn add(path: &Path, origin: &[u8]) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let path = long(path);
    let before = std::fs::symlink_metadata(&path)?;
    let protect = |on: bool| {
        let mut rights = before.permissions();
        // Only on other systems, this would let everybody write.
        #[allow(clippy::permissions_set_readonly_false)]
        rights.set_readonly(on);
        std::fs::set_permissions(&path, rights)
    };
    let protected = before.permissions().readonly();
    if protected {
        protect(false)?;
    }
    let done = write(&path, origin);
    let times = std::fs::OpenOptions::new().access_mode(FILE_WRITE_ATTRIBUTES.0).open(&path);
    let _ = times.and_then(|file| file.set_modified(before.modified()?));
    if protected {
        protect(true)?;
    }
    done
}

/// From the internet, or from a place that Windows was told not to trust.
pub fn is_foreign(path: &Path) -> bool {
    read(path).is_some_and(|origin| {
        let text = String::from_utf8_lossy(&origin);
        let zone = text.lines().find_map(|l| l.trim().strip_prefix("ZoneId="));
        zone.is_some_and(|z| matches!(z.trim(), "3" | "4"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;
    use std::time::{Duration, SystemTime};

    #[test]
    fn only_what_was_downloaded_is_foreign() {
        let s = Scratch::new("zone");
        let file = s.file("a.txt", b"one");
        assert!(read(&file).is_none() && !is_foreign(&file));
        write(&file, b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/\r\n").unwrap();
        assert!(is_foreign(&file));
        write(&file, b"[ZoneTransfer]\r\nZoneId=1\r\n").unwrap();
        assert!(read(&file).is_some() && !is_foreign(&file));
        assert_eq!(std::fs::read(&file).unwrap(), b"one", "the contents stay as they are");
        assert!(is_kept_in(s.path()) && is_kept_in(Path::new(r"C:\not\there")));
    }

    #[test]
    fn a_finished_file_stays_as_it_is() {
        let s = Scratch::new("zone-late");
        let path = s.file("a.txt", b"one");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(then).unwrap();
        for protected in [false, true] {
            let mut rights = std::fs::metadata(&path).unwrap().permissions();
            rights.set_readonly(protected);
            std::fs::set_permissions(&path, rights).unwrap();
            let origin = format!("ZoneId={}", 3 + u8::from(protected));
            add(&path, origin.as_bytes()).unwrap();
            assert_eq!(read(&path).unwrap(), origin.as_bytes());
            let now = std::fs::metadata(&path).unwrap();
            assert_eq!((now.permissions().readonly(), now.modified().unwrap()), (protected, then));
        }
    }
}
