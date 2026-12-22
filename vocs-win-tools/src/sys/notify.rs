//! A note in the corner of the screen when there is something new.

use super::Wide;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_LARGE_ICON, NIIF_USER, NIM_ADD, NIM_DELETE,
    NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, HICON,
    IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_LBUTTONUP,
    WM_RBUTTONUP, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

const FROM_ICON: u32 = WM_APP + 1;
static CLICKED: AtomicBool = AtomicBool::new(false);
static DISMISSED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn receive(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == FROM_ICON {
        match l.0 as u32 {
            WM_LBUTTONUP | NIN_BALLOONUSERCLICK => CLICKED.store(true, Relaxed),
            WM_RBUTTONUP => DISMISSED.store(true, Relaxed),
            _ => {}
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, w, l) }
}

/// Shows it with an icon that stays for a while. Whether it was clicked. A right click removes it.
pub fn tell(title: &str, text: &str, stay: Duration) -> bool {
    CLICKED.store(false, Relaxed);
    DISMISSED.store(false, Relaxed);
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return false };
        let module: HINSTANCE = module.into();
        let class = w!("vocs-win-tools-note");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(receive),
            hInstance: module,
            lpszClassName: class,
            ..Default::default()
        });
        // Not a message-only window, as those get no answers from notes.
        let made = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module),
            None,
        );
        let Ok(window) = made else { return false };
        const FIRST: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
        let icon = |size| {
            LoadImageW(Some(module), FIRST, IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
                .map_or(HICON::default(), |i| HICON(i.0))
        };
        let (small, large) = (icon(16), icon(48));
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_INFO,
            uCallbackMessage: FROM_ICON,
            hIcon: small,
            hBalloonIcon: large,
            dwInfoFlags: NIIF_USER | NIIF_LARGE_ICON,
            ..Default::default()
        };
        fill(&mut data.szTip, title);
        fill(&mut data.szInfoTitle, title);
        fill(&mut data.szInfo, text);
        let _ = Shell_NotifyIconW(NIM_ADD, &data);
        let until = Instant::now() + stay;
        while Instant::now() < until && !CLICKED.load(Relaxed) && !DISMISSED.load(Relaxed) {
            let left = until.saturating_duration_since(Instant::now()).as_millis();
            MsgWaitForMultipleObjects(None, false, left.min(60_000) as u32, QS_ALLINPUT);
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
        }
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
        for icon in [small, large].into_iter().filter(|i| !i.is_invalid()) {
            let _ = DestroyIcon(icon);
        }
        let _ = DestroyWindow(window);
    }
    CLICKED.load(Relaxed)
}

/// As much as there is room for, and always with an end.
fn fill(to: &mut [u16], text: &str) {
    let room = to.len() - 1;
    let wide = Wide::new(text);
    for (to, from) in to[..room].iter_mut().zip(&wide.0) {
        *to = *from;
    }
}
