//! "What is using this file or folder?"

use super::handles::{self, FileKind, NameResolver};
use super::inspect;
use super::nt;
use super::process::{ProcKey, ProcessReader};
use super::{DevicePaths, Handle, Wide};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockHit {
    pub pid: u32,
    /// Bound before querying handles. A late-arriving PID is display-only.
    pub key: Option<ProcKey>,
    pub name: String,
    /// What it holds: files under the folder, or a note for the exact path.
    pub items: Vec<String>,
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU32,
    pub total: AtomicU32,
    pub cancel: AtomicBool,
}

/// Asks the file system which processes have this exact file or folder open. Fast and complete,
/// including services, and needs no admin rights.
fn users_of(path: &str) -> Result<Vec<u32>, String> {
    let wide = Wide::new(path);
    let file = unsafe {
        CreateFileW(
            wide.as_pcwstr(),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .map(Handle)
    .map_err(|e| e.message())?;
    let mut buf = vec![0u64; 8192];
    let mut io = [0usize; 2];
    let status = unsafe {
        nt::NtQueryInformationFile(
            file.0,
            &mut io,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            nt::FILE_PROCESS_IDS_USING_FILE,
        )
    };
    if status < 0 {
        return Err(format!("The file system does not support this query (0x{status:08X})."));
    }
    let count = (buf[0] as u32) as usize;
    let me = std::process::id();
    Ok(buf[1..].iter().take(count).map(|&p| p as u32).filter(|&p| p != 0 && p != me).collect())
}

fn is_under(path: &str, folder: &str) -> bool {
    // Compare without case, the way NTFS does, and only on whole path components.
    path.len() > folder.len()
        && path.is_char_boundary(folder.len())
        && path[..folder.len()].eq_ignore_ascii_case(folder)
        && path.as_bytes()[folder.len()] == b'\\'
}

fn full_path(path: &str) -> Result<PathBuf, String> {
    let path = path.trim().trim_matches('"');
    // To Windows `D:` is the current folder on that drive, but nobody asking means that.
    let slash = if path.len() == 2 && path.ends_with(':') { "\\" } else { "" };
    std::path::absolute(format!("{path}{slash}")).map_err(|e| e.to_string())
}

pub fn find(path: &str, progress: &Progress) -> Result<Vec<LockHit>, String> {
    if path.trim().is_empty() {
        return Err("Enter a file or folder path.".into());
    }
    let full = full_path(path)?;
    let is_dir = full.is_dir();
    if !full.exists() {
        return Err(format!("Not found: {}", full.display()));
    }
    let full = full.to_string_lossy().trim_end_matches('\\').to_owned();
    // A bare drive needs its slash back.
    let query = if full.ends_with(':') { format!("{full}\\") } else { full.clone() };
    let names: HashMap<u32, (ProcKey, String)> = ProcessReader::default()
        .read()
        .map_err(|s| format!("0x{s:08X}"))?
        .into_iter()
        .map(|p| (p.key.pid, (p.key, p.name)))
        .collect();

    let mut found: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for pid in users_of(&query)? {
        found.entry(pid).or_default();
    }
    if is_dir {
        scan_folder(&full, &names, progress, &mut found);
    }
    let mut out: Vec<LockHit> = found
        .into_iter()
        .map(|(pid, mut items)| {
            items.sort();
            items.dedup();
            LockHit {
                pid,
                key: names.get(&pid).map(|(k, _)| *k).filter(|k| k.start > 0),
                name: names
                    .get(&pid)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_else(|| format!("PID {pid}")),
                items,
            }
        })
        .collect();
    out.sort_by_key(|h| (std::cmp::Reverse(h.items.len()), h.name.to_lowercase()));
    Ok(out)
}

/// Open handles, loaded DLLs and running programs anywhere below `folder`.
fn scan_folder(
    folder: &str,
    names: &HashMap<u32, (ProcKey, String)>,
    progress: &Progress,
    found: &mut BTreeMap<u32, Vec<String>>,
) {
    let paths = DevicePaths::load();
    let me = std::process::id();
    let Some(file_type) = file_type_index() else { return };
    let mut by_process: HashMap<u32, Vec<usize>> = HashMap::new();
    for h in handles::all_handles() {
        let pid = h.process_id as u32;
        if h.object_type_index == file_type && pid != me {
            by_process.entry(pid).or_default().push(h.handle);
        }
    }
    let pids: Vec<u32> = names.keys().copied().filter(|&p| p > 4 && p != me).collect();
    progress.total.store(pids.len() as u32, Ordering::Relaxed);
    let mut resolver = NameResolver::default();
    for pid in pids {
        if progress.cancel.load(Ordering::Relaxed) {
            return;
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
        let mut add = |item: String| found.entry(pid).or_default().push(item);
        // Loaded DLLs and the program itself block deletion just like an open file does.
        for module in inspect::module_paths(pid) {
            if is_under(&module, folder) {
                add(module);
            }
        }
        let Some(open) = by_process.get(&pid) else { continue };
        let Some(source) = handles::open_for_duplication(pid) else { continue };
        for &value in open {
            let Some(copy) = handles::duplicate(&source, value) else { continue };
            if handles::file_kind(&copy) != FileKind::Disk {
                continue;
            }
            if let Some(name) = resolver.name(&copy) {
                let path = paths.to_dos(&name);
                let path = path.trim_end_matches('\\');
                if is_under(path, folder) {
                    add(path.to_owned());
                }
            }
        }
    }
}

/// The number Windows uses for "File" objects changes between versions, so look at one of ours.
fn file_type_index() -> Option<u16> {
    use std::os::windows::io::AsRawHandle;
    let file = std::fs::File::open(std::env::current_exe().ok()?).ok()?;
    let value = file.as_raw_handle() as usize;
    let me = std::process::id() as usize;
    handles::all_handles()
        .iter()
        .find(|h| h.process_id == me && h.handle == value)
        .map(|h| h.object_type_index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::{Command, Stdio};

    #[test]
    fn component_boundaries() {
        assert!(is_under(r"C:\Work\app\x.txt", r"c:\work\APP"));
        assert!(!is_under(r"C:\Work\app2\x.txt", r"C:\Work\app"));
        assert!(!is_under(r"C:\Work\app", r"C:\Work\app"));
        assert!(!is_under(r"C:\é", r"C:\ab"));
    }

    #[test]
    fn finds_the_process_sitting_in_a_folder() {
        let dir = std::env::temp_dir().join(format!("vtm-lock-{}", std::process::id()));
        let inner = dir.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("held.txt"), "x").unwrap();
        // cmd keeps its working folder open, and `<` keeps the file open.
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/c", "pause < held.txt & ping -n 30 127.0.0.1"])
            .current_dir(&inner)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(400));
        let exact = find(&inner.to_string_lossy(), &Progress::default());
        let parent = find(&dir.to_string_lossy(), &Progress::default());
        let _ = Command::new("taskkill")
            .args(["/f", "/t", "/pid", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = child.wait();
        let gone = std::fs::remove_dir_all(&dir);
        assert!(exact.unwrap().iter().any(|h| h.pid == child.id()));
        let parent = parent.unwrap();
        let hit = parent.iter().find(|h| h.pid == child.id()).expect("found from the parent");
        assert!(hit.items.iter().any(|i| i.to_lowercase().ends_with("inner")), "{:?}", hit.items);
        gone.unwrap();
    }

    #[test]
    fn a_drive_letter_means_the_whole_drive() {
        assert_eq!(full_path("c:").unwrap(), Path::new(r"c:\"));
        assert_eq!(full_path(r#" "C:\Windows\..\Windows\" "#).unwrap(), Path::new(r"C:\Windows\"));
    }

    #[test]
    fn missing_paths_are_reported() {
        let err = find(r"C:\no\such\thing", &Progress::default()).unwrap_err();
        assert!(err.starts_with("Not found"));
        assert!(find("  ", &Progress::default()).is_err());
    }
}
