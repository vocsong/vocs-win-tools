//! Reading a folder. Everything a row shows comes with the listing, so no file is opened.

use super::{Wide, long, time::ticks};
use crate::model::entry::Entry;
use std::io;
use std::path::Path;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, GetLastError, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
    FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
};

struct Finder(HANDLE);

impl Drop for Finder {
    fn drop(&mut self) {
        unsafe {
            let _ = FindClose(self.0);
        }
    }
}

const JUNCTION: u32 = 0xA000_0003;
const SYMLINK: u32 = 0xA000_000C;

pub fn read(folder: &Path) -> io::Result<Vec<Entry>> {
    let pattern = Wide::new(long(folder).join("*"));
    let mut data = WIN32_FIND_DATAW::default();
    let found = unsafe {
        FindFirstFileExW(
            pattern.as_pcwstr(),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    let finder = match found {
        Ok(handle) => Finder(handle),
        // The top of an empty drive does not even have the usual two dots.
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return Ok(Vec::new()),
        Err(e) => return Err(io::Error::from_raw_os_error(e.code().0 & 0xFFFF)),
    };
    let mut out = Vec::new();
    let mut name = String::new();
    loop {
        let units = &data.cFileName;
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        if !matches!(units[..end], [0x2E] | [0x2E, 0x2E]) {
            name.clear();
            name.extend(
                char::decode_utf16(units[..end].iter().copied()).map(|c| c.unwrap_or('\u{FFFD}')),
            );
            let mut e = Entry::new(&name, data.dwFileAttributes);
            e.link = data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                && matches!(data.dwReserved0, JUNCTION | SYMLINK);
            e.size = (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow);
            e.modified = ticks(data.ftLastWriteTime);
            e.created = ticks(data.ftCreationTime);
            out.push(e);
        }
        if unsafe { FindNextFileW(finder.0, &mut data) }.is_err() {
            return match unsafe { GetLastError() } {
                ERROR_NO_MORE_FILES => Ok(out),
                e => Err(io::Error::from_raw_os_error(e.0 as i32)),
            };
        }
    }
}

/// One entry by its path.
pub fn one(path: &Path) -> Option<Entry> {
    use std::os::windows::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    let name = path.file_name().map_or_else(|| path.to_string_lossy(), |n| n.to_string_lossy());
    let mut e = Entry::new(&name, meta.file_attributes());
    e.size = meta.file_size();
    e.modified = meta.last_write_time() as i64;
    e.created = meta.creation_time() as i64;
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::super::testing::Scratch;
    use super::*;

    #[test]
    fn agrees_with_the_standard_library() {
        let folder = Path::new(r"C:\Windows");
        let mut ours: Vec<(String, u64, bool)> = read(folder)
            .unwrap()
            .into_iter()
            .map(|e| (e.name.to_string(), e.size, e.is_folder()))
            .filter(|(name, ..)| !name.ends_with(".log"))
            .collect();
        let mut theirs: Vec<(String, u64, bool)> = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let m = e.metadata().unwrap();
                (e.file_name().to_string_lossy().into_owned(), m.len(), m.is_dir())
            })
            .filter(|(name, ..)| !name.ends_with(".log"))
            .collect();
        ours.sort();
        theirs.sort();
        assert_eq!(ours, theirs);
    }

    #[test]
    fn long_and_unusual_names_work() {
        let s = Scratch::new("names");
        let deep = (0..8).fold(s.path().to_owned(), |p, _| p.join("x".repeat(60)));
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("ü 漢字 😀.txt"), b"hello").unwrap();
        let entries = read(&deep).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!((&*entries[0].name, entries[0].size), ("ü 漢字 😀.txt", 5));
        assert!(entries[0].modified > 0);
        let one = one(&deep.join(&*entries[0].name)).unwrap();
        assert_eq!((one.size, one.modified), (5, entries[0].modified));
    }

    #[test]
    fn a_missing_folder_says_so() {
        let e = read(Path::new(r"C:\no such folder here")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn junctions_are_links() {
        let s = Scratch::new("junction");
        std::fs::create_dir(s.path().join("real")).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J", "link", "real"])
            .current_dir(s.path())
            .output()
            .unwrap();
        assert!(made.status.success());
        let entries = read(s.path()).unwrap();
        let link = |n: &str| entries.iter().find(|e| &*e.name == n).unwrap().link;
        assert!(link("link") && !link("real"));
        std::fs::remove_dir(s.path().join("link")).unwrap();
    }
}
