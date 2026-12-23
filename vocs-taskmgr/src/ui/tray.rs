//! The icon in the notification area: a small live CPU meter, and a way back to the window.

use super::theme::Palette;
use crate::model::files::Wake;
use crate::sys::Wide;
use std::sync::Mutex;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, ChangeWindowMessageFilterEx, CreateIconIndirect,
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    FindWindowExW, GetCursorPos, GetSystemMetrics, GetWindowThreadProcessId, HICON, ICONINFO,
    MF_SEPARATOR, MF_STRING, MSGFLT_ALLOW, PostMessageW, RegisterClassW, RegisterWindowMessageW,
    SM_CXSMICON, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_APP, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Show,
    Pause,
    Quit,
}

const CLASS: PCWSTR = w!("vocs-taskmgr-messages");
const FROM_ICON: u32 = WM_APP + 1;
/// Sent by a second copy that found this one running.
const SHOW_YOURSELF: u32 = WM_APP + 2;

/// Filled by the window procedure, which Windows calls on the UI thread between frames.
static ASKED: Mutex<Vec<Asked>> = Mutex::new(Vec::new());
static WAKE: Mutex<Option<Wake>> = Mutex::new(None);
/// Explorer broadcasts this after a crash. The icon has to be added again then.
static EXPLORER_STARTED: Mutex<u32> = Mutex::new(0);
static LOST: Mutex<bool> = Mutex::new(false);

fn ask(what: Asked) {
    ASKED.lock().unwrap().push(what);
    if let Some(wake) = &*WAKE.lock().unwrap() {
        wake();
    }
}

unsafe extern "system" fn receive(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        FROM_ICON if l.0 as u32 == WM_LBUTTONUP => ask(Asked::Show),
        FROM_ICON if l.0 as u32 == WM_RBUTTONUP => unsafe { menu(hwnd) },
        SHOW_YOURSELF => ask(Asked::Show),
        m if m != 0 && m == *EXPLORER_STARTED.lock().unwrap() => {
            *LOST.lock().unwrap() = true;
            if let Some(wake) = &*WAKE.lock().unwrap() {
                wake();
            }
        }
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}

unsafe fn menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Open"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Pause or resume"));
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
            2 => ask(Asked::Pause),
            3 => ask(Asked::Quit),
            _ => {}
        }
    }
}

/// Owns the hidden window that receives messages, and the icon while it is shown.
pub struct Tray {
    hwnd: HWND,
    icon: Option<HICON>,
    /// What the icon shows now: height of the bar, and the text.
    shown: (i32, String),
    retry: Option<std::time::Instant>,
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
            // TaskbarCreated is broadcast to top-level windows only. Never show this one.
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                title.as_pcwstr(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module),
                None,
            )
            .ok()?;
            // A copy without administrator rights may still wake one that has them.
            let _ = ChangeWindowMessageFilterEx(hwnd, SHOW_YOURSELF, MSGFLT_ALLOW, None);
            let message = *EXPLORER_STARTED.lock().unwrap();
            if message != 0 {
                let _ = ChangeWindowMessageFilterEx(hwnd, message, MSGFLT_ALLOW, None);
            }
            Some(Self { hwnd, icon: None, shown: (-1, String::new()), retry: None })
        }
    }

    pub fn take(&self) -> Vec<Asked> {
        std::mem::take(&mut ASKED.lock().unwrap())
    }

    /// Shows the icon with a bar for the processor load, or updates it.
    pub fn show(&mut self, cpu: f32, text: &str, p: &Palette) -> bool {
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
        let bar = ((cpu / 100.0).clamp(0.0, 1.0) * (size - 2) as f32).round() as i32;
        let lost = std::mem::take(&mut *LOST.lock().unwrap());
        if lost {
            self.retry = None;
            self.release(None);
        }
        if self.retry.is_some_and(|when| when > std::time::Instant::now()) {
            return false;
        }
        if self.icon.is_some() && self.shown.0 == bar && self.shown.1 == text {
            return true;
        }
        let Some(icon) = draw(size, bar, p) else { return false };
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        data.uCallbackMessage = FROM_ICON;
        data.hIcon = icon;
        for (to, from) in data.szTip.iter_mut().zip(text.encode_utf16().take(127)) {
            *to = from;
        }
        let (first, fallback) =
            if self.icon.is_none() { (NIM_ADD, NIM_MODIFY) } else { (NIM_MODIFY, NIM_ADD) };
        let ok = unsafe {
            Shell_NotifyIconW(first, &data).as_bool()
                || Shell_NotifyIconW(fallback, &data).as_bool()
        };
        if !ok {
            unsafe {
                let _ = DestroyIcon(icon);
            }
            self.retry = Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
            self.shown.0 = -1;
            return false;
        }
        self.retry = None;
        self.release(Some(icon));
        self.shown = (bar, text.to_owned());
        true
    }

    pub fn hide(&mut self) {
        if self.icon.is_some() {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            }
            self.release(None);
        }
    }

    fn release(&mut self, next: Option<HICON>) {
        if let Some(old) = std::mem::replace(&mut self.icon, next) {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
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
        self.hide();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// A frame with a bar that fills from the bottom, as BGRA rows from the top.
fn pixels(size: i32, bar: i32, p: &Palette) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let edge = x == 0 || y == 0 || x == size - 1 || y == size - 1;
            let c = if edge {
                p.dim
            } else if y >= size - 1 - bar {
                p.cpu
            } else {
                p.page
            };
            out.extend([c.b(), c.g(), c.r(), 255]);
        }
    }
    out
}

fn draw(size: i32, bar: i32, p: &Palette) -> Option<HICON> {
    let colour = pixels(size, bar, p);
    let mask = vec![0u8; (size * size) as usize];
    unsafe {
        let colour = CreateBitmap(size, size, 1, 32, Some(colour.as_ptr().cast()));
        let mask = CreateBitmap(size, size, 1, 1, Some(mask.as_ptr().cast()));
        let info =
            ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: colour, ..Default::default() };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(colour.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Brings the window of the copy that is already running to the front.
pub fn wake_other(name: &str) -> bool {
    let title = Wide::new(name);
    unsafe {
        let Ok(hwnd) = FindWindowExW(None, None, CLASS, title.as_pcwstr()) else {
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
    use super::super::theme::DARK;
    use super::*;

    #[test]
    fn the_bar_fills_from_the_bottom() {
        let at = |rows: &[u8], x: usize, y: usize| rows[(y * 16 + x) * 4..][..3].to_vec();
        let bgr = |c: eframe::egui::Color32| vec![c.b(), c.g(), c.r()];
        let half = pixels(16, 7, DARK);
        assert_eq!(half.len(), 16 * 16 * 4);
        assert_eq!(at(&half, 8, 14), bgr(DARK.cpu));
        assert_eq!(at(&half, 8, 8), bgr(DARK.cpu));
        assert_eq!(at(&half, 8, 7), bgr(DARK.page));
        assert_eq!(at(&pixels(16, 0, DARK), 8, 14), bgr(DARK.page));
        assert_eq!(at(&pixels(16, 14, DARK), 8, 1), bgr(DARK.cpu));
        assert!(draw(16, 7, DARK).is_some());
    }

    #[test]
    fn a_second_copy_reaches_the_first() {
        let name = format!("vtm-tray-test-{}", std::process::id());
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
