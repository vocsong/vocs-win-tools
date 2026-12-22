//! The icon in the notification area, and messages from other copies and from the hotkey.

use crate::model::engine::Wake;
use crate::sys::Wide;
use std::sync::Mutex;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, ChangeWindowMessageFilterEx, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, FindWindowExW,
    GetCursorPos, GetSystemMetrics, GetWindowThreadProcessId, HICON, HWND_MESSAGE, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadImageW, MF_SEPARATOR, MF_STRING, MSGFLT_ALLOW, PostMessageW,
    RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY,
    TPM_RETURNCMD, TrackPopupMenu, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_LBUTTONUP,
    WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The hotkey: open, or close if it is open.
    Toggle,
    Show,
    Settings,
    Quit,
}

const CLASS: PCWSTR = w!("vocs-spotlight-messages");
const FROM_ICON: u32 = WM_APP + 1;
/// Sent by a second copy that found this one running.
const SHOW_YOURSELF: u32 = WM_APP + 2;

/// Filled by the window procedure, which Windows calls on the UI thread between frames.
static ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());
static WAKE: Mutex<Option<Wake>> = Mutex::new(None);
/// Explorer broadcasts this after a crash. The icon has to be added again then.
static EXPLORER_STARTED: Mutex<u32> = Mutex::new(0);
static LOST: Mutex<bool> = Mutex::new(false);

pub fn ask(what: Asked) {
    ASKED.lock().unwrap().push(what);
    if let Some(wake) = &*WAKE.lock().unwrap() {
        wake();
    }
}

unsafe extern "system" fn receive(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        FROM_ICON if l.0 as u32 == WM_LBUTTONUP => ask(Asked::Toggle),
        FROM_ICON if l.0 as u32 == WM_RBUTTONUP => unsafe { menu(hwnd) },
        SHOW_YOURSELF => ask(Asked::Show),
        m if m != 0 && m == *EXPLORER_STARTED.lock().unwrap() => *LOST.lock().unwrap() = true,
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

unsafe fn menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Exit"));
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu stays open when clicking elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let chosen =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, at.x, at.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        match chosen.0 {
            1 => ask(Asked::Show),
            2 => ask(Asked::Settings),
            3 => ask(Asked::Quit),
            _ => {}
        }
    }
}

/// Owns the hidden window that receives messages, and the icon.
pub struct Tray {
    hwnd: HWND,
    icon: Option<HICON>,
    /// What the icon says now.
    text: String,
}

impl Tray {
    /// Call on the UI thread, so that its message loop serves this window too.
    pub fn new(name: &str, wake: Wake) -> Option<Self> {
        *WAKE.lock().unwrap() = Some(wake);
        unsafe {
            *EXPLORER_STARTED.lock().unwrap() = RegisterWindowMessageW(w!("TaskbarCreated"));
            let module: HINSTANCE = GetModuleHandleW(None).ok()?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(receive),
                hInstance: module,
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
            let title = Wide::new(name);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                title.as_pcwstr(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(module),
                None,
            )
            .ok()?;
            // A copy without administrator rights may still wake one that has them.
            let _ = ChangeWindowMessageFilterEx(hwnd, SHOW_YOURSELF, MSGFLT_ALLOW, None);
            Some(Self { hwnd, icon: None, text: String::new() })
        }
    }

    pub fn take(&self) -> Vec<Asked> {
        std::mem::take(&mut ASKED.lock().unwrap())
    }

    /// Shows the icon, or updates what it says.
    pub fn show(&mut self, text: &str) {
        let lost = std::mem::take(&mut *LOST.lock().unwrap());
        if self.icon.is_some() && !lost && self.text == text {
            return;
        }
        let new = self.icon.is_none() || lost;
        if self.icon.is_none() {
            self.icon = program_icon();
        }
        let Some(icon) = self.icon else { return };
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = FROM_ICON;
        data.hIcon = icon;
        for (to, from) in data.szTip.iter_mut().zip(text.encode_utf16().take(127)) {
            *to = from;
        }
        unsafe {
            let _ = Shell_NotifyIconW(if new { NIM_ADD } else { NIM_MODIFY }, &data);
        }
        text.clone_into(&mut self.text);
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            if let Some(icon) = self.icon.take() {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
                let _ = DestroyIcon(icon);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The icon in the program file, in the size the notification area wants.
fn program_icon() -> Option<HICON> {
    const FIRST: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
    unsafe {
        let program = GetModuleHandleW(None).ok()?;
        let size = GetSystemMetrics(SM_CXSMICON);
        let icon = LoadImageW(Some(program.into()), FIRST, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
        icon.ok().map(|i| HICON(i.0))
    }
}

/// Brings the window of the copy that is already running to the front.
pub fn wake_other(name: &str) -> bool {
    let title = Wide::new(name);
    unsafe {
        let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, CLASS, title.as_pcwstr()) else {
            return false;
        };
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // Windows only lets a program come to the front if the active one agrees.
        let _ = AllowSetForegroundWindow(pid);
        PostMessageW(Some(hwnd), SHOW_YOURSELF, WPARAM(0), LPARAM(0)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_copy_reaches_the_first() {
        let name = format!("vsp-tray-test-{}", std::process::id());
        assert!(!wake_other(&name), "nobody there yet");
        let tray = Tray::new(&name, std::sync::Arc::new(|| {})).unwrap();
        assert!(wake_other(&name));
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
            };
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
        }
        assert_eq!(tray.take(), [Asked::Show]);
    }
}
