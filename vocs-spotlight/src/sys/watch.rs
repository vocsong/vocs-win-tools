//! Tells which names on a drive changed.

use super::{Handle, Wide};
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::mpsc::Sender;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING, ReadDirectoryChangesW,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// A name was added or removed. Renaming reports both endpoints.
    Name(String),
    /// Too much happened at once to tell. Anything on this drive may have changed.
    Lost(String),
    /// The drive went away, or cannot be followed.
    Ended(String),
}

/// Reports changes below `root`, such as `C:`, until nobody listens any more.
pub fn watch(root: String, to: Sender<Change>) {
    let name = format!("watch {root}");
    let _ = std::thread::Builder::new().name(name).spawn(move || {
        follow(&root, &to);
        let _ = to.send(Change::Ended(root));
    });
}

fn follow(root: &str, to: &Sender<Change>) -> Option<()> {
    let name = Wide::new(format!("{root}\\"));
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
    let mut buffer = vec![0u32; 64 * 1024];
    loop {
        let mut len = 0;
        unsafe {
            ReadDirectoryChangesW(
                folder.0,
                buffer.as_mut_ptr().cast::<c_void>(),
                (buffer.len() * 4) as u32,
                true,
                FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
                Some(&mut len),
                None,
                None,
            )
        }
        .ok()?;
        if len == 0 {
            to.send(Change::Lost(root.to_owned())).ok()?;
            continue;
        }
        for path in names(&buffer[..(len as usize).div_ceil(4)]) {
            to.send(Change::Name(format!("{root}\\{path}"))).ok()?;
        }
    }
}

/// The paths named in a chain of `FILE_NOTIFY_INFORMATION`, each once.
fn names(data: &[u32]) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut at = 0;
    while let [next, _action, bytes, rest @ ..] = &data[at..] {
        let units = rest.iter().flat_map(|w| [*w as u16, (*w >> 16) as u16]);
        let path: Vec<u16> = units.take(*bytes as usize / 2).collect();
        let path = String::from_utf16_lossy(&path);
        out.insert(path);
        if *next == 0 || at + *next as usize / 4 >= data.len() {
            break;
        }
        at += *next as usize / 4;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn notices_a_new_file_and_a_new_name() {
        let folder = std::env::temp_dir().join(format!("vsp-watch-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        let root = folder.to_string_lossy().into_owned();
        let (to, changes) = std::sync::mpsc::channel();
        watch(root.clone(), to);
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(folder.join(r"inner\a.txt"), "").unwrap();
        std::fs::rename(folder.join(r"inner\a.txt"), folder.join("b.txt")).unwrap();
        let mut wanted = HashSet::from([format!(r"{root}\inner\a.txt"), format!(r"{root}\b.txt")]);
        let until = Instant::now() + Duration::from_secs(5);
        while !wanted.is_empty() && Instant::now() < until {
            if let Ok(Change::Name(path)) = changes.recv_timeout(Duration::from_millis(100)) {
                wanted.remove(&path);
            }
        }
        assert!(wanted.is_empty(), "not reported: {wanted:?}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
