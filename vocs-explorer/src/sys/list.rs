//! Reading a folder. Everything a row shows comes with the listing, so no file is opened.

use super::{Wide, long};
use crate::model::entry::Entry;
use std::io;
use std::mem::offset_of;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, GetLastError, HANDLE, NO_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FULL_DIR_INFO,
    FILE_LIST_DIRECTORY, FileFullDirectoryInfo, GetCompressedFileSizeW,
    GetFileInformationByHandleEx, INVALID_FILE_SIZE,
};

const JUNCTION: u32 = 0xA000_0003;
const SYMLINK: u32 = 0xA000_000C;

/// Asks for the listing itself instead of using `FindFirstFile`, which leaves out how much of a
/// file is on the disk.
pub fn read(folder: &Path) -> io::Result<Vec<Entry>> {
    // The backslash at the end makes the top of a drive out of `C:`, and an error out of a file.
    let mut name = long(folder).into_os_string();
    if !name.to_string_lossy().ends_with('\\') {
        name.push("\\");
    }
    let open = std::fs::File::options()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(name)?;
    let handle = HANDLE(open.as_raw_handle());
    // Of numbers this wide, because the entries have to begin at multiples of 8.
    let mut buffer = vec![0u64; 8192];
    let bytes = size_of_val(&*buffer);
    let mut out = Vec::new();
    let mut name = String::new();
    loop {
        let start = buffer.as_mut_ptr().cast::<u8>();
        let more = unsafe {
            GetFileInformationByHandleEx(handle, FileFullDirectoryInfo, start.cast(), bytes as u32)
        };
        if more.is_err() {
            return match unsafe { GetLastError() } {
                // The top of an empty drive does not even have the usual two dots.
                ERROR_NO_MORE_FILES | ERROR_FILE_NOT_FOUND => Ok(out),
                e => Err(io::Error::from_raw_os_error(e.0 as i32)),
            };
        }
        let mut at = 0;
        loop {
            // SAFETY: Windows filled the buffer with entries, each saying where the next one is
            // and how many bytes its name has.
            let (data, units) = unsafe {
                let data = start.add(at).cast::<FILE_FULL_DIR_INFO>();
                let units = start.add(at + offset_of!(FILE_FULL_DIR_INFO, FileName)).cast::<u16>();
                let data = &*data;
                (data, std::slice::from_raw_parts(units, data.FileNameLength as usize / 2))
            };
            if !matches!(units, [0x2E] | [0x2E, 0x2E]) {
                name.clear();
                name.extend(
                    char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or('\u{FFFD}')),
                );
                let mut e = Entry::new(&name, data.FileAttributes);
                // For anything that leads elsewhere, this field says in which way.
                e.link = data.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                    && matches!(data.EaSize, JUNCTION | SYMLINK);
                e.size = data.EndOfFile as u64;
                e.disk = data.AllocationSize as u64;
                e.modified = data.LastWriteTime;
                e.created = data.CreationTime;
                out.push(e);
            }
            match data.NextEntryOffset {
                0 => break,
                next => at += next as usize,
            }
        }
    }
}

/// What a file really takes up. Slower than a listing, but also right for files that Windows has
/// packed (`compact /exe`), which are listed as if they took up nothing.
pub fn on_disk(path: &Path) -> Option<u64> {
    let path = Wide::new(long(path));
    let mut high = 0;
    let low = unsafe { GetCompressedFileSizeW(path.as_pcwstr(), Some(&mut high)) };
    if low == INVALID_FILE_SIZE && unsafe { GetLastError() } != NO_ERROR {
        return None;
    }
    Some((u64::from(high) << 32) | u64::from(low))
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
        assert!(read(Path::new(r"C:\Windows\win.ini")).is_err(), "a file is no folder");
    }

    #[test]
    fn a_drive_can_be_written_without_its_backslash() {
        let names = |p: &str| -> Vec<_> {
            read(Path::new(p)).unwrap().into_iter().map(|e| e.name.to_string()).collect()
        };
        assert!(names("C:").contains(&"Windows".to_owned()));
        assert_eq!(names("C:"), names("C:\\"));
    }

    #[test]
    fn many_files_need_more_than_one_answer() {
        let s = Scratch::new("many");
        for i in 0..1500 {
            s.file(&format!("a file with quite a long name, number {i}.txt"), b"");
        }
        let mut names: Vec<_> = read(s.path()).unwrap().into_iter().map(|e| e.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 1500);
    }

    #[test]
    fn says_how_much_is_on_the_disk() {
        let s = Scratch::new("disk");
        s.file("here.bin", &[7; 40_960]);
        s.in_the_cloud("away.bin", 5 << 20);
        let entries = read(s.path()).unwrap();
        let of = |n: &str| entries.iter().find(|e| &*e.name == n).unwrap();
        let (here, away) = (of("here.bin"), of("away.bin"));
        assert_eq!((here.size, here.disk, here.is_offline()), (40_960, 40_960, false));
        assert_eq!((away.size, away.disk, away.is_offline()), (5 << 20, 0, true));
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
