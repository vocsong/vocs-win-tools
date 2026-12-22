//! Lists folders, as fast as Windows can.

use super::{Handle, Wide};
use crate::model::index::Item;
use windows::Win32::Foundation::ERROR_NO_MORE_FILES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS, FILE_FULL_DIR_INFO, FILE_LIST_DIRECTORY,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileFullDirectoryInfo,
    FileFullDirectoryRestartInfo, GetDriveTypeW, GetFileInformationByHandleEx, GetLogicalDrives,
    OPEN_EXISTING,
};

/// Room for a few hundred names at once. Eight bytes at a time, as Windows wants it aligned.
pub type Buffer = Vec<u64>;

pub fn buffer() -> Buffer {
    vec![0; 8 * 1024]
}

/// Junctions and symbolic links. Files that are only in the cloud are marked in a similar way.
const LINKS: [u32; 2] = [0xA000_0003, 0xA000_000C];

/// A path that may be longer than 260 characters.
pub fn long(path: &str) -> String {
    match path.strip_prefix(r"\\") {
        Some(_) if path.starts_with(r"\\?\") => path.to_owned(),
        Some(share) => format!(r"\\?\UNC\{share}"),
        None => format!(r"\\?\{path}"),
    }
}

/// `None` if the folder is gone or closed to us.
pub fn list(path: &str, buffer: &mut Buffer) -> Option<Vec<Item>> {
    let name = Wide::new(long(path) + if path.ends_with('\\') { "" } else { "\\" });
    let folder = unsafe {
        CreateFileW(
            name.as_pcwstr(),
            FILE_LIST_DIRECTORY.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    };
    let folder = Handle(folder.ok()?);
    let mut out = Vec::new();
    let mut class = FileFullDirectoryRestartInfo;
    loop {
        let size = (buffer.len() * 8) as u32;
        let more = unsafe {
            GetFileInformationByHandleEx(folder.0, class, buffer.as_mut_ptr().cast(), size)
        };
        class = FileFullDirectoryInfo;
        if let Err(e) = more {
            let end = e.code() == ERROR_NO_MORE_FILES.to_hresult();
            // Half a list would look as if the other half had been deleted.
            return end.then_some(out);
        }
        let mut at = buffer.as_ptr().cast::<u8>();
        loop {
            // SAFETY: Windows filled the buffer with a chain of these, each followed by its name.
            let next = unsafe {
                let info = at.cast::<FILE_FULL_DIR_INFO>();
                let len = (*info).FileNameLength as usize / 2;
                let name = std::slice::from_raw_parts((&raw const (*info).FileName).cast(), len);
                out.extend(item(&*info, name));
                (*info).NextEntryOffset as usize
            };
            if next == 0 {
                break;
            }
            at = unsafe { at.add(next) };
        }
    }
}

fn item(info: &FILE_FULL_DIR_INFO, name: &[u16]) -> Option<Item> {
    if matches!(name, [46] | [46, 46]) {
        return None;
    }
    let has = |flag: u32| info.FileAttributes & flag != 0;
    // For these, Windows puts the kind of link where the size of the attributes would be.
    let link = has(FILE_ATTRIBUTE_REPARSE_POINT.0) && LINKS.contains(&info.EaSize);
    Some(Item {
        name: String::from_utf16_lossy(name),
        dir: has(FILE_ATTRIBUTE_DIRECTORY.0),
        hidden: has(FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0),
        link,
        time: super::unix_seconds(info.LastWriteTime).clamp(0, u32::MAX as i64) as u32,
    })
}

/// `C:`, `D:` and so on. Only drives that are always there.
pub fn drives() -> Vec<String> {
    const FIXED: u32 = 3;
    let there = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| there & (1 << i) != 0)
        .map(|i| format!("{}:", (b'A' + i) as char))
        .filter(|d| unsafe { GetDriveTypeW(Wide::new(format!("{d}\\")).as_pcwstr()) } == FIXED)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_what_the_standard_library_lists() {
        let root = std::env::var("SystemRoot").unwrap() + r"\System32";
        let mut ours: Vec<_> =
            list(&root, &mut buffer()).unwrap().into_iter().map(|i| (i.name, i.dir)).collect();
        let mut theirs: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap())
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.metadata().unwrap().is_dir()))
            .collect();
        ours.sort();
        theirs.sort();
        assert!(ours.len() > 1000);
        assert_eq!(ours, theirs);
        assert!(list(r"C:\there is no such folder", &mut buffer()).is_none());
    }

    #[test]
    fn links_are_told_apart() {
        // Every Windows has this junction.
        let items = list(r"C:\", &mut buffer()).unwrap();
        let old = items.iter().find(|i| i.name == "Documents and Settings").unwrap();
        assert!(old.link && old.dir && old.hidden);
        let users = items.iter().find(|i| i.name == "Users").unwrap();
        assert!(!users.link && users.dir && users.time > 0);
        assert!(drives().contains(&"C:".to_owned()));
    }
}
