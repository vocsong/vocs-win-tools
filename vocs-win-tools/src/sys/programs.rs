//! Programs on this PC: which version they are, and which of them run.

use super::{Handle, Wide, from_wide};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;
use std::process::{Child, Command};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
    WM_CLOSE,
};
use windows::core::{BOOL, PWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    /// Where its file is now, also if that was renamed since it started.
    pub path: String,
}

/// The version in the file. `None` if it is not there.
pub fn version(path: &Path) -> Option<[u32; 3]> {
    let name = Wide::new(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_pcwstr(), None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(name.as_pcwstr(), None, size, block.as_mut_ptr().cast()).ok()?;
        let (mut at, mut length) = (std::ptr::null_mut::<c_void>(), 0u32);
        let found = VerQueryValueW(block.as_ptr().cast(), w!("\\"), &mut at, &mut length);
        if !found.as_bool() || (length as usize) < size_of::<VS_FIXEDFILEINFO>() {
            return None;
        }
        let info = at.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (high, low) = (info.dwFileVersionMS, info.dwFileVersionLS);
        Some([high >> 16, high & 0xffff, low >> 16])
    }
}

/// Every running copy of these programs, also of those that were renamed to step aside.
pub fn running(names: &[&str]) -> Vec<Running> {
    let mut out = Vec::new();
    unsafe {
        let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let all = Handle(all);
        let mut entry =
            PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(all.0, &mut entry);
        while more.is_ok() {
            let name = from_wide(&entry.szExeFile).to_lowercase();
            if names.iter().any(|n| name.starts_with(n))
                && let Some(path) = path_of(entry.th32ProcessID)
            {
                out.push(Running { pid: entry.th32ProcessID, path });
            }
            more = Process32NextW(all.0, &mut entry);
        }
    }
    out
}

fn path_of(pid: u32) -> Option<String> {
    unsafe {
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        path_in(&process)
    }
}

unsafe fn path_in(process: &Handle) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let to = PWSTR(path.as_mut_ptr());
    unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, to, &mut len) }.ok()?;
    Some(from_wide(&path))
}

/// Ends it and waits until it is gone. Not if the number belongs to another program by now.
pub fn end(program: &Running) -> bool {
    let access = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    unsafe {
        let Ok(process) = OpenProcess(access, false, program.pid) else {
            return path_of(program.pid).is_none();
        };
        let process = Handle(process);
        if path_in(&process).as_deref() != Some(program.path.as_str()) {
            return true;
        }
        let _ = TerminateProcess(process.0, 0);
        WaitForSingleObject(process.0, 5000).0 == 0
    }
}

/// Waits until it closed by itself.
pub fn wait(pid: u32, milliseconds: u32) -> bool {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return true };
        WaitForSingleObject(Handle(process).0, milliseconds).0 == 0
    }
}

/// Its windows that can be seen.
fn windows_of(pid: u32) -> Vec<HWND> {
    struct Search {
        pid: u32,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: this is the one from below, which outlives the call.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if pid == search.pid
                && IsWindowVisible(window).as_bool()
                && GetWindowTextLengthW(window) > 0
            {
                search.found.push(window);
            }
        }
        true.into()
    }
    let mut search = Search { pid, found: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(look), LPARAM(&raw mut search as isize));
    }
    search.found
}

pub fn has_window(pid: u32) -> bool {
    !windows_of(pid).is_empty()
}

/// Like clicking its X. It may ask something first.
pub fn ask_to_close(pid: u32) {
    for window in windows_of(pid) {
        unsafe {
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Starts it and stays to see that it does not fail right away.
pub fn start_well(path: &Path, arguments: &[&str]) -> Result<(), String> {
    let mut child = spawn(path, arguments)?;
    for _ in 0..15 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        match child.try_wait() {
            // One that ends well may have handed over to another copy.
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("The new version stopped at once ({status}).")),
            _ => {}
        }
    }
    Ok(())
}

/// A handoff is ready only after the new process initializes its native UI. Ordinary startup
/// success (including an immediate zero exit) isn't an acknowledgement.
pub fn successor(path: &Path) -> Result<Child, String> {
    let parent = std::process::id().to_string();
    let signal = path.with_file_name(format!(".ready-{parent}"));
    if signal.try_exists().map_err(|e| e.to_string())? {
        std::fs::remove_file(&signal).map_err(|e| e.to_string())?;
    }
    let mut child = spawn(path, &[crate::ui::AFTER_FLAG, &parent, "--confirm"])?;
    let timeout = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let result = loop {
        match child.try_wait() {
            Ok(Some(_)) => break Err("The new installer closed before it was ready".into()),
            Err(e) => break Err(e.to_string()),
            Ok(None) => {}
        }
        if signal.is_file() {
            break Ok(());
        }
        if std::time::Instant::now() >= timeout {
            break Err("The new installer did not become ready".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let _ = std::fs::remove_file(signal);
    if let Err(why) = result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(why);
    }
    Ok(child)
}

pub fn start(path: &Path, arguments: &[&str]) -> Result<(), String> {
    spawn(path, arguments).map(drop)
}

fn spawn(path: &Path, arguments: &[&str]) -> Result<Child, String> {
    let mut command = Command::new(path);
    command.args(arguments);
    if let Some(folder) = path.parent() {
        command.current_dir(folder);
    }
    command.spawn().map_err(|e| format!("It did not start: {e}."))
}

pub fn show_in_folder(path: &Path) {
    use std::os::windows::process::CommandExt;
    let select = format!("/select,\"{}\"", path.display());
    let _ = Command::new("explorer.exe").raw_arg(select).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::place::tests::Scratch;

    #[test]
    fn handoff_rejects_launch_failure_and_early_exit() {
        let s = Scratch::new("handoff");
        let path = s.0.join("test.exe");
        assert!(successor(&path).is_err());
        std::fs::copy(r"C:\Windows\System32\whoami.exe", &path).unwrap();
        assert!(successor(&path).is_err());
    }

    #[test]
    fn programs_know_their_version() {
        // Programs that do not say which Windows they know, as this test, are told an older one.
        assert!(version(Path::new(r"C:\Windows\explorer.exe")).unwrap()[0] >= 6);
        assert_eq!(version(Path::new(r"C:\Windows\win.ini")), None);
        assert_eq!(version(Path::new(r"C:\no such.exe")), None);
    }

    #[test]
    fn a_running_program_is_found_under_its_new_name_and_ended() {
        let s = Scratch::new("programs");
        let name = format!("vwt-ping-{}.exe", std::process::id());
        let path = s.0.join(&name);
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &path).unwrap();
        let mut child = Command::new(&path)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let found = running(&[&name]);
        assert_eq!((found.len(), found[0].pid), (1, child.id()));
        std::fs::rename(&path, s.0.join(format!("{name}.old-1"))).unwrap();
        let found = running(&[&name]);
        assert!(found[0].path.ends_with(".old-1"), "{found:?}");
        assert!(!has_window(child.id()));
        // Another program with this number must not be hit.
        assert!(end(&Running { pid: child.id(), path: r"C:\other.exe".into() }));
        assert!(child.try_wait().unwrap().is_none());
        assert!(end(&found[0]));
        assert!(child.wait().is_ok() && running(&[&name]).is_empty());
    }
}
