//! The windows that are open.

use super::{Handle, from_wide};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW,
    GetWindowThreadProcessId, InternalGetWindowText, IsIconic, IsWindowVisible, SW_RESTORE,
    SetForegroundWindow, ShowWindowAsync, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PWSTR, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    /// The program file, if we may know.
    pub path: Option<String>,
}

/// Visible app windows, front to back. Never sends a message, so a frozen app cannot freeze us.
pub fn app_windows() -> Vec<WindowInfo> {
    unsafe extern "system" fn visit(hwnd: HWND, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the vector passed to EnumWindows below, alive for the whole call.
        let out = unsafe { &mut *(out.0 as *mut Vec<WindowInfo>) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool()
                || GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid())
                || GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0
                || cloaked(hwnd)
            {
                return true.into();
            }
            let mut title = [0u16; 512];
            if InternalGetWindowText(hwnd, &mut title) == 0 {
                return true.into();
            }
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                return true.into();
            }
            // Store apps draw inside a frame that belongs to another process. Credit the app.
            if let Ok(inner) =
                FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), None)
            {
                GetWindowThreadProcessId(inner, Some(&mut pid));
            }
            out.push(WindowInfo {
                hwnd: hwnd.0 as isize,
                title: from_wide(&title),
                path: program(pid),
            });
        }
        true.into()
    }
    let mut out: Vec<WindowInfo> = Vec::with_capacity(64);
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&raw mut out as isize));
    }
    out
}

/// Store apps keep invisible "cloaked" windows around while suspended.
unsafe fn cloaked(hwnd: HWND) -> bool {
    let mut value = 0u32;
    unsafe {
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut value).cast(), 4).is_ok() && value != 0
    }
}

fn program(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let process = Handle(process);
        let to = PWSTR(path.as_mut_ptr());
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, to, &mut len).ok()?;
    }
    Some(from_wide(&path))
}

pub fn bring_to_front(hwnd: isize) {
    let hwnd = HWND(hwnd as _);
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_have_titles_and_programs() {
        let list = app_windows();
        assert!(list.iter().all(|w| !w.title.is_empty() && w.hwnd != 0));
        assert!(list.is_empty() || list.iter().any(|w| w.path.is_some()));
    }
}
