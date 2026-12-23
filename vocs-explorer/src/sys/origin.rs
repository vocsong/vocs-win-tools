//! Where a file came from. Windows writes that down beside the contents of what was downloaded, and
//! warns before such a program starts.

use super::long;
use std::path::{Path, PathBuf};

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

/// Not every drive can keep it, and then there is nothing to be done.
pub fn write(path: &Path, origin: &[u8]) {
    let _ = std::fs::write(beside(path), origin);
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

    #[test]
    fn only_what_was_downloaded_is_foreign() {
        let s = Scratch::new("zone");
        let file = s.file("a.txt", b"one");
        assert!(read(&file).is_none() && !is_foreign(&file));
        write(&file, b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/\r\n");
        assert!(is_foreign(&file));
        write(&file, b"[ZoneTransfer]\r\nZoneId=1\r\n");
        assert!(read(&file).is_some() && !is_foreign(&file));
        assert_eq!(std::fs::read(&file).unwrap(), b"one", "the contents stay as they are");
    }
}
