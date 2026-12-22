//! Top-level windows: which processes are apps, what they show, and which have stopped responding.

use super::from_wide;
use std::collections::HashMap;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongPtrW,
    GetWindowThreadProcessId, InternalGetWindowText, IsHungAppWindow, IsIconic, IsWindowVisible,
    PostMessageW, SW_RESTORE, SetForegroundWindow, ShowWindowAsync, WM_CLOSE, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, w};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub title: Arc<str>,
    pub hung: bool,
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
            // Store apps draw inside a frame that belongs to another process. Credit the app.
            if let Ok(inner) =
                FindWindowExW(Some(hwnd), None, w!("Windows.UI.Core.CoreWindow"), None)
            {
                GetWindowThreadProcessId(inner, Some(&mut pid));
            }
            out.push(WindowInfo {
                hwnd: hwnd.0 as isize,
                pid,
                title: from_wide(&title).into(),
                hung: IsHungAppWindow(hwnd).as_bool(),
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

pub fn by_process(windows: &[WindowInfo]) -> HashMap<u32, Vec<&WindowInfo>> {
    let mut map: HashMap<u32, Vec<&WindowInfo>> = HashMap::new();
    for w in windows {
        map.entry(w.pid).or_default().push(w);
    }
    map
}

/// Asks every window of the process to close, like clicking its X. Returns how many were asked.
pub fn request_close(pid: u32) -> usize {
    app_windows()
        .iter()
        .filter(|w| w.pid == pid)
        .filter(|w| unsafe {
            PostMessageW(Some(HWND(w.hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
        })
        .count()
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
    fn windows_have_titles_and_owners() {
        let list = app_windows();
        assert!(list.iter().all(|w| !w.title.is_empty() && w.pid != 0));
        let grouped: usize = by_process(&list).values().map(Vec::len).sum();
        assert_eq!(grouped, list.len());
    }
}
