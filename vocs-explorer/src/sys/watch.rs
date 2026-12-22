//! Noticing that something changed in a folder.

use super::{Handle, Wide, long};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY,
    FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
    FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING, ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};

/// Watches until it is dropped.
pub struct Watch {
    pub path: PathBuf,
    stop: Arc<Handle>,
}

/// Many changes in a row are told as one, at most this late.
const QUIET: Duration = Duration::from_millis(120);

impl Watch {
    /// `None` if the folder cannot be watched, as on some network drives.
    pub fn new(path: &Path, changed: impl Fn() + Send + 'static) -> Option<Self> {
        let name = Wide::new(long(path));
        let folder = unsafe {
            CreateFileW(
                name.as_pcwstr(),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        };
        let folder = Handle(folder.ok()?);
        let stop = Arc::new(Handle(unsafe { CreateEventW(None, true, false, None) }.ok()?));
        let ready = Handle(unsafe { CreateEventW(None, true, false, None) }.ok()?);
        let stopped = stop.clone();
        let (tell, armed) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("watch".into())
            .spawn(move || {
                run(&folder, &ready, &stopped, &changed, &move || {
                    let _ = tell.send(());
                })
            })
            .ok()?;
        // Windows only begins to take notes once it is asked. Whatever happened before that would be
        // missed, so do not go on until then.
        armed.recv().ok()?;
        Some(Self { path: path.to_owned(), stop })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = SetEvent(self.stop.0);
        }
    }
}

fn run(folder: &Handle, ready: &Handle, stop: &Handle, changed: &dyn Fn(), armed: &dyn Fn()) {
    let mut buffer = vec![0u32; 4096];
    let what = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;
    loop {
        let mut state = OVERLAPPED { hEvent: ready.0, ..Default::default() };
        unsafe {
            let _ = ResetEvent(ready.0);
            let size = (buffer.len() * 4) as u32;
            let asked = ReadDirectoryChangesW(
                folder.0,
                buffer.as_mut_ptr().cast(),
                size,
                false,
                what,
                None,
                Some(&mut state),
                None,
            );
            if asked.is_err() {
                return;
            }
            armed();
            let woken = WaitForMultipleObjects(&[stop.0, ready.0], false, INFINITE);
            let mut length = 0;
            if woken == WAIT_OBJECT_0 {
                // The buffer belongs to Windows until the request has really ended.
                let _ = CancelIoEx(folder.0, Some(&state));
                let _ = GetOverlappedResult(folder.0, &state, &mut length, true);
                return;
            }
            // Fails when the folder itself is deleted. Tell about it, then there is nothing left.
            let alive = GetOverlappedResult(folder.0, &state, &mut length, false).is_ok();
            if WaitForSingleObject(stop.0, QUIET.as_millis() as u32) != WAIT_TIMEOUT {
                return;
            }
            changed();
            if !alive {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Scratch;
    use super::*;
    use std::sync::mpsc::channel;

    /// However busy the PC is, nothing that happens after `new` is missed.
    #[test]
    fn is_ready_as_soon_as_it_is_made() {
        for _ in 0..30 {
            let s = Scratch::new("armed");
            let (tell, told) = channel();
            let _watch = Watch::new(s.path(), move || {
                let _ = tell.send(());
            })
            .unwrap();
            s.file("x", b"");
            told.recv_timeout(Duration::from_secs(5)).expect("noticed at once");
        }
    }

    #[test]
    fn tells_about_changes_until_dropped() {
        let s = Scratch::new("watch");
        let (tell, told) = channel();
        let watch = Watch::new(s.path(), move || tell.send(()).unwrap()).unwrap();
        s.file("new.txt", b"x");
        told.recv_timeout(Duration::from_secs(5)).expect("noticed the new file");
        while told.recv_timeout(Duration::from_millis(400)).is_ok() {}
        drop(watch);
        // The sender lives in the thread, so this ends as soon as the thread has.
        s.file("later.txt", b"x");
        let end = told.recv_timeout(Duration::from_secs(5));
        assert_eq!(end, Err(std::sync::mpsc::RecvTimeoutError::Disconnected));
    }
}
