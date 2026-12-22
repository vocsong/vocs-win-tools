//! Open handles of a process, with names.
//!
//! Asking Windows for the name of a file handle blocks while another thread is waiting on it, which
//! is the normal state of a pipe. Asking what kind of device it is never blocks, so pipes are
//! recognised first. The few remaining cases (a folder being watched) run on a helper thread with
//! a deadline. The caller keeps ownership of the duplicated handle and always closes it: holding
//! on to someone else's pipe could hang the programs using it.

use super::nt::{self, QueryBuf, SystemHandleEntry, UnicodeString};
use super::{DevicePaths, Handle};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, Ordering};
use windows::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CreateEventW, CreateThread, GetCurrentProcess, GetProcessId, GetProcessIdOfThread, GetThreadId,
    INFINITE, OpenProcess, PROCESS_DUP_HANDLE, SetEvent, THREAD_CREATION_FLAGS, TerminateThread,
    WaitForSingleObject,
};

const OBJECT_NAME: u32 = 1;
const OBJECT_TYPE: u32 = 2;
const NAME_DEADLINE_MS: u32 = 100;
/// After this many blocked handles the rest of the list goes without names.
const MAX_BLOCKED: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandleInfo {
    pub value: usize,
    pub kind: String,
    /// Empty if this stands for all handles of its kind that have no name.
    pub name: String,
    pub count: usize,
}

/// Every handle in the system. Tens of thousands of entries, so only on demand.
pub fn all_handles() -> Vec<SystemHandleEntry> {
    let mut buf = QueryBuf::with_capacity(16 << 20);
    let Ok(bytes) = buf.query_system(nt::SYSTEM_EXTENDED_HANDLE) else {
        return Vec::new();
    };
    let count = nt::read_at::<usize>(bytes, 0).unwrap_or(0);
    (0..count).map_while(|i| nt::read_at(bytes, 16 + i * size_of::<SystemHandleEntry>())).collect()
}

/// Copies a handle into this process so it can be examined.
pub fn duplicate(source: &Handle, value: usize) -> Option<Handle> {
    let mut copy = HANDLE::default();
    unsafe {
        DuplicateHandle(
            source.0,
            HANDLE(value as *mut _),
            GetCurrentProcess(),
            &mut copy,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .ok()?;
    Some(Handle(copy))
}

pub fn open_for_duplication(pid: u32) -> Option<Handle> {
    unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, pid) }.ok().map(Handle)
}

fn object_text(handle: HANDLE, class: u32) -> Option<String> {
    let mut buf = QueryBuf::with_capacity(1024);
    let bytes = buf
        .fill(|ptr, len, needed| unsafe { nt::NtQueryObject(handle, class, ptr, len, needed) })
        .ok()?;
    let s = nt::read_at::<UnicodeString>(bytes, 0)?;
    if s.length == 0 {
        return None;
    }
    nt::string_within(bytes, &s)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// A file or folder on a disk or network share.
    Disk,
    Pipe,
    Other,
}

/// What a file handle refers to. Never blocks, even while the handle is busy.
pub fn file_kind(handle: &Handle) -> FileKind {
    const DEVICE_INFORMATION: u32 = 4;
    let mut io = [0usize; 2];
    let mut info = [0u32; 2];
    let status = unsafe {
        nt::NtQueryVolumeInformationFile(
            handle.0,
            &mut io,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as u32,
            DEVICE_INFORMATION,
        )
    };
    match info[0] {
        _ if status < 0 => FileKind::Other,
        // CD-ROM, disk, redirector, network file system, DFS.
        0x02 | 0x07 | 0x10 | 0x14 | 0x35 => FileKind::Disk,
        0x11 => FileKind::Pipe,
        _ => FileKind::Other,
    }
}

/// Mailbox between a [`NameResolver`] and its helper thread.
struct Mailbox {
    ask: Handle,
    done: Handle,
    handle: AtomicPtr<c_void>,
    status: AtomicI32,
    quit: AtomicBool,
    buf: [u64; 8192],
}

/// Resolves object names, giving up on any single one after a deadline.
#[derive(Default)]
pub struct NameResolver {
    helper: Option<(Handle, *mut Mailbox)>,
    blocked: usize,
}

/// Runs only system calls on memory that already exists. It holds no lock and never allocates, so
/// it can be terminated while blocked without leaving anything half-done.
unsafe extern "system" fn helper_main(mailbox: *mut c_void) -> u32 {
    let mailbox = mailbox.cast::<Mailbox>();
    unsafe {
        loop {
            WaitForSingleObject((*mailbox).ask.0, INFINITE);
            if (*mailbox).quit.load(Ordering::Acquire) {
                return 0;
            }
            let handle = HANDLE((*mailbox).handle.load(Ordering::Acquire));
            let buf = &raw mut (*mailbox).buf;
            let mut needed = 0;
            let size = size_of::<[u64; 8192]>() as u32;
            let status = nt::NtQueryObject(handle, OBJECT_NAME, buf.cast(), size, &mut needed);
            (*mailbox).status.store(status, Ordering::Release);
            let _ = SetEvent((*mailbox).done.0);
        }
    }
}

impl NameResolver {
    fn start() -> Option<(Handle, *mut Mailbox)> {
        let event = || unsafe { CreateEventW(None, false, false, None) }.ok().map(Handle);
        let mailbox = Box::into_raw(Box::new(Mailbox {
            ask: event()?,
            done: event()?,
            handle: AtomicPtr::new(std::ptr::null_mut()),
            status: AtomicI32::new(0),
            quit: AtomicBool::new(false),
            buf: [0; 8192],
        }));
        let thread = unsafe {
            CreateThread(
                None,
                64 << 10,
                Some(helper_main),
                Some(mailbox.cast()),
                THREAD_CREATION_FLAGS(0),
                None,
            )
        };
        match thread {
            Ok(thread) => Some((Handle(thread), mailbox)),
            Err(_) => {
                drop(unsafe { Box::from_raw(mailbox) });
                None
            }
        }
    }

    pub fn name(&mut self, handle: &Handle) -> Option<String> {
        if self.blocked >= MAX_BLOCKED {
            return None;
        }
        if self.helper.is_none() {
            self.helper = Self::start();
        }
        let mailbox = self.helper.as_ref()?.1;
        // SAFETY: the helper only touches the mailbox between `ask` and `done`, so this thread has
        // it to itself outside that window. It stays allocated until the helper has ended.
        unsafe {
            (*mailbox).handle.store(handle.0.0, Ordering::Release);
            let _ = SetEvent((*mailbox).ask.0);
            if WaitForSingleObject((*mailbox).done.0, NAME_DEADLINE_MS) != WAIT_OBJECT_0 {
                self.blocked += 1;
                self.stop(true);
                return None;
            }
            if (*mailbox).status.load(Ordering::Acquire) < 0 {
                return None;
            }
            let bytes = std::slice::from_raw_parts(
                (&raw const (*mailbox).buf).cast::<u8>(),
                size_of::<[u64; 8192]>(),
            );
            let name = nt::string_within(bytes, &nt::read_at::<UnicodeString>(bytes, 0)?)?;
            (!name.is_empty()).then_some(name)
        }
    }

    fn stop(&mut self, blocked: bool) {
        let Some((thread, mailbox)) = self.helper.take() else { return };
        unsafe {
            if blocked {
                let _ = TerminateThread(thread.0, 0);
            } else {
                (*mailbox).quit.store(true, Ordering::Release);
                let _ = SetEvent((*mailbox).ask.0);
            }
            // Free the mailbox only once nothing can write to it any more; leak it otherwise.
            if WaitForSingleObject(thread.0, 1000) == WAIT_OBJECT_0 {
                drop(Box::from_raw(mailbox));
            }
        }
    }
}

impl Drop for NameResolver {
    fn drop(&mut self) {
        self.stop(false);
    }
}

/// `\REGISTRY\MACHINE\Software` to `HKLM\Software`.
fn registry_name(name: &str) -> String {
    for (from, to) in [("\\REGISTRY\\MACHINE", "HKLM"), ("\\REGISTRY\\USER", "HKU")] {
        if let Some(head) = name.get(..from.len())
            && head.eq_ignore_ascii_case(from)
        {
            return format!("{to}{}", &name[from.len()..]);
        }
    }
    name.to_owned()
}

/// The open handles of a process by kind. Those without a name only say how many there are, which
/// is what gives a leak away.
pub fn list_for(pid: u32) -> Result<Vec<HandleInfo>, String> {
    let source = open_for_duplication(pid).ok_or(
        "Windows does not allow reading this process's handles. Try running as administrator.",
    )?;
    let paths = DevicePaths::load();
    let mut names = NameResolver::default();
    let mut kinds: HashMap<u16, String> = HashMap::new();
    let mut out = Vec::new();
    let mut nameless: HashMap<String, HandleInfo> = HashMap::new();
    for entry in all_handles().into_iter().filter(|h| h.process_id == pid as usize) {
        let Some(copy) = duplicate(&source, entry.handle) else {
            continue;
        };
        let kind = kinds
            .entry(entry.object_type_index)
            .or_insert_with(|| object_text(copy.0, OBJECT_TYPE).unwrap_or_default())
            .clone();
        let name = match kind.as_str() {
            "Process" => match unsafe { GetProcessId(copy.0) } {
                0 => String::new(),
                pid => format!("PID {pid}"),
            },
            "Thread" => unsafe {
                format!("TID {} in PID {}", GetThreadId(copy.0), GetProcessIdOfThread(copy.0))
            },
            "File" => match (file_kind(&copy), names.name(&copy)) {
                (_, Some(n)) => paths.to_dos(&n),
                (FileKind::Pipe, None) => "(pipe)".into(),
                _ => String::new(),
            },
            "Key" => names.name(&copy).map(|n| registry_name(&n)).unwrap_or_default(),
            _ => names.name(&copy).unwrap_or_default(),
        };
        if name.is_empty() {
            let new = || HandleInfo { value: entry.handle, kind: kind.clone(), name, count: 0 };
            nameless.entry(kind.clone()).or_insert_with(new).count += 1;
        } else {
            out.push(HandleInfo { value: entry.handle, kind, name, count: 1 });
        }
    }
    out.extend(nameless.into_values());
    let order = |h: &HandleInfo| (h.kind.clone(), h.name.is_empty(), h.name.clone());
    out.sort_by_cached_key(order);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{Duration, Instant};

    #[test]
    fn finds_an_open_file_by_name() {
        let path = std::env::temp_dir().join(format!("vtm-handle-{}.txt", std::process::id()));
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(b"x").unwrap();
        let list = list_for(std::process::id()).unwrap();
        let want = path.file_name().unwrap().to_string_lossy().to_lowercase();
        let hit = list.iter().find(|h| h.name.to_lowercase().ends_with(&want));
        drop(file);
        std::fs::remove_file(&path).unwrap();
        let hit = hit.expect("our own open file is listed");
        assert_eq!(hit.kind, "File");
        assert!(hit.name.as_bytes()[1] == b':', "drive letter in {}", hit.name);
    }

    #[test]
    fn handles_without_a_name_are_counted() {
        use windows::Win32::System::JobObjects::CreateJobObjectW;
        let count = || {
            let list = list_for(std::process::id()).unwrap();
            let rows: Vec<_> =
                list.iter().filter(|h| h.kind == "Job" && h.name.is_empty()).collect();
            assert!(rows.len() <= 1, "one row for all of them");
            rows.first().map_or(0, |h| h.count)
        };
        // Jobs, because nothing else in this process opens any while the other tests run.
        let before = count();
        let jobs: Vec<_> =
            (0..500).map(|_| Handle(unsafe { CreateJobObjectW(None, None) }.unwrap())).collect();
        let after = count();
        drop(jobs);
        assert_eq!(after, before + 500);
    }

    #[test]
    fn a_blocked_pipe_does_not_hang_the_list() {
        use std::process::{Command, Stdio};
        // `more` sits in a synchronous read on a pipe, the classic way to hang a naive lister.
        let mut child =
            Command::new("more.com").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        let list = list_for(child.id());
        let took = started.elapsed();
        drop(child.stdin.take());
        let _ = child.wait();
        assert!(!list.unwrap().is_empty());
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn a_blocked_handle_times_out_and_the_next_one_still_resolves() {
        use std::io::Read;
        use std::os::windows::io::AsRawHandle;
        let (mut reader, mut writer) = std::io::pipe().unwrap();
        let raw = reader.as_raw_handle() as usize;
        let blocked = std::thread::spawn(move || reader.read(&mut [0u8; 1]).unwrap());
        std::thread::sleep(Duration::from_millis(150));
        let source = open_for_duplication(std::process::id()).unwrap();
        let mut names = NameResolver::default();
        let pipe = duplicate(&source, raw).unwrap();
        assert_eq!(file_kind(&pipe), FileKind::Pipe, "recognised without blocking");
        assert_eq!(names.name(&pipe), None);
        assert_eq!(names.blocked, 1, "the pipe really was blocked");

        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let copy = duplicate(&source, file.as_raw_handle() as usize).unwrap();
        assert_eq!(file_kind(&copy), FileKind::Disk);
        assert!(names.name(&copy).unwrap().ends_with(".exe"));
        writer.write_all(b"x").unwrap();
        assert_eq!(blocked.join().unwrap(), 1, "the owner of the pipe was not disturbed");
    }

    #[test]
    fn registry_names() {
        assert_eq!(registry_name(r"\REGISTRY\MACHINE\SOFTWARE\X"), r"HKLM\SOFTWARE\X");
        assert_eq!(registry_name(r"\Registry\User\S-1-5"), r"HKU\S-1-5");
        assert_eq!(registry_name("é"), "é");
    }
}
