//! The window itself: where it was, how its frame looks, and keys that egui keeps to itself.

use super::theme::Palette;
use crate::sys::arrive;
use eframe::egui::{Color32, Context};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_DELETE, VK_SHIFT, VK_V,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsZoomed, LR_DEFAULTCOLOR, LoadImageW,
    SM_CXICON, SM_CXSMICON, SW_HIDE, SendMessageW, SetWindowPlacement, WINDOWPLACEMENT, WM_KEYDOWN,
    WM_SETICON,
};
use windows::core::PCWSTR;

#[derive(Clone, Copy)]
pub struct Window(HWND);

/// Smallest part of the title bar that must be on a screen to be able to grab it.
const GRIP: i32 = 80;

impl Window {
    pub fn of(source: &impl HasWindowHandle) -> Option<Self> {
        match source.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Self(HWND(h.hwnd.get() as _))),
            _ => None,
        }
    }

    pub fn number(self) -> isize {
        self.0.0 as isize
    }

    /// A place in the window, in pixels, as a place on the screen.
    pub fn on_screen(self, x: i32, y: i32) -> (i32, i32) {
        let mut at = windows::Win32::Foundation::POINT { x, y };
        unsafe {
            let _ = ClientToScreen(self.0, &mut at);
        }
        (at.x, at.y)
    }

    /// For `special_keys`.
    pub fn listen_for_keys(self) {
        unsafe {
            let _ = SetWindowSubclass(self.0, Some(notice_keys), 1, 0);
        }
    }

    /// The tabs go where the title was, and paths from other copies come here.
    pub fn take_title_bar(self, ctx: &Context, config: Option<&Path>) {
        super::frame::take_title_bar(self.0, ctx);
        let ctx = ctx.clone();
        arrive::listen(self.0, config, move || ctx.request_repaint());
    }

    /// The icon of the program file. It has a drawing for every size, which looks sharper than one
    /// picture scaled down.
    pub fn use_program_icon(self) {
        const FIRST: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
        unsafe {
            let Ok(program) = GetModuleHandleW(None) else { return };
            let dpi = GetDpiForWindow(self.0);
            for (place, width) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                let size = GetSystemMetricsForDpi(width, dpi);
                let icon = LoadImageW(
                    Some(program.into()),
                    FIRST,
                    IMAGE_ICON,
                    size,
                    size,
                    LR_DEFAULTCOLOR,
                );
                if let Ok(icon) = icon {
                    let (place, icon) = (WPARAM(place as usize), LPARAM(icon.0 as isize));
                    SendMessageW(self.0, WM_SETICON, Some(place), Some(icon));
                }
            }
        }
    }

    /// Puts it back where it was, unless that screen is gone. Call before it is shown.
    pub fn place(self, at: [i32; 4]) {
        let [x, y, width, height] = at;
        let rect = RECT { left: x, top: y, right: x + width, bottom: y + height };
        if width < 200 || height < 150 || !reachable(rect) {
            return;
        }
        let mut now = placement();
        unsafe {
            if GetWindowPlacement(self.0, &mut now).is_ok() {
                now.rcNormalPosition = rect;
                now.showCmd = SW_HIDE.0 as u32;
                let _ = SetWindowPlacement(self.0, &now);
            }
        }
    }

    /// Position when not maximised, and whether it is.
    pub fn placement(self) -> Option<([i32; 4], bool)> {
        let mut now = placement();
        unsafe {
            GetWindowPlacement(self.0, &mut now).ok()?;
            let r = now.rcNormalPosition;
            Some(([r.left, r.top, r.right - r.left, r.bottom - r.top], IsZoomed(self.0).as_bool()))
        }
    }

    /// Title bar and border in the app's own colours. Windows 10 ignores this.
    pub fn colour_frame(self, p: &Palette, dark: bool) {
        let set = |what: DWMWINDOWATTRIBUTE, value: u32| unsafe {
            let _ = DwmSetWindowAttribute(self.0, what, (&raw const value).cast(), 4);
        };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
        set(DWMWA_CAPTION_COLOR, bgr(p.page));
        set(DWMWA_BORDER_COLOR, bgr(p.line));
        set(DWMWA_TEXT_COLOR, bgr(p.dim));
    }
}

/// Keys that egui does not pass on as what they are.
#[derive(Clone, Copy, Debug, Default)]
pub struct Special {
    /// Ctrl+V, which it leaves out unless there is text or a picture on the clipboard.
    pub paste: bool,
    /// Shift+Delete, which it takes for "cut".
    pub erase: bool,
}

thread_local! {
    /// Of the window that belongs to this thread. No other one may take them for its own.
    static PRESSED: Cell<Special> = const { Cell::new(Special { paste: false, erase: false }) };
}

/// What was pressed since the last call.
pub fn special_keys() -> Special {
    PRESSED.take()
}

unsafe extern "system" fn notice_keys(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    unsafe {
        if message == WM_KEYDOWN {
            let down = |key: VIRTUAL_KEY| GetKeyState(i32::from(key.0)) < 0;
            let is = |key: VIRTUAL_KEY| w.0 == usize::from(key.0);
            let before = PRESSED.get();
            if is(VK_V) && down(VK_CONTROL) && !down(VK_SHIFT) {
                PRESSED.set(Special { paste: true, ..before });
            } else if is(VK_DELETE) && down(VK_SHIFT) {
                PRESSED.set(Special { erase: true, ..before });
            }
        }
        DefSubclassProc(window, message, w, l)
    }
}

fn placement() -> WINDOWPLACEMENT {
    WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() }
}

fn bgr(c: Color32) -> u32 {
    u32::from_le_bytes([c.r(), c.g(), c.b(), 0])
}

/// Whether enough of the title bar is on a screen that exists.
fn reachable(window: RECT) -> bool {
    let title = RECT { bottom: window.top + 32, ..window };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let monitor = MonitorFromRect(&title, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
    }
    let area = info.rcWork;
    let across = title.right.min(area.right) - title.left.max(area.left);
    across >= GRIP && title.top >= area.top - 16 && title.top + 16 <= area.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_on_a_missing_screen_is_not_reachable() {
        let far = RECT { left: 90_000, top: 90_000, right: 91_000, bottom: 90_600 };
        assert!(!reachable(far));
    }

    #[test]
    fn keys_that_egui_hides_are_noticed() {
        use windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows::core::w;
        // Never shown. Which keys are down is only pretended, and only for this thread.
        let window = unsafe {
            let none = (None, None, None, None);
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                none.0,
                none.1,
                none.2,
                none.3,
            )
        };
        let window = Window(window.unwrap());
        window.listen_for_keys();
        let press = |held: &[VIRTUAL_KEY], key: VIRTUAL_KEY, notice: fn() -> Special| unsafe {
            let mut keys = [0u8; 256];
            held.iter().for_each(|k| keys[usize::from(k.0)] = 0x80);
            SetKeyboardState(&keys).unwrap();
            SendMessageW(window.0, WM_KEYDOWN, Some(WPARAM(key.0.into())), Some(LPARAM(0)));
            SetKeyboardState(&[0; 256]).unwrap();
            let s = notice();
            (s.paste, s.erase)
        };
        assert_eq!(press(&[VK_CONTROL], VK_V, special_keys), (true, false));
        assert_eq!(press(&[VK_SHIFT], VK_DELETE, special_keys), (false, true));
        assert_eq!(press(&[], VK_DELETE, special_keys), (false, false));
        assert_eq!(press(&[], VK_V, special_keys), (false, false));
        // Another test that runs beside this one would paste what is really on the clipboard.
        let elsewhere = || std::thread::spawn(special_keys).join().unwrap();
        assert_eq!(press(&[VK_CONTROL], VK_V, elsewhere), (false, false));
        assert!(special_keys().paste);
        unsafe { DestroyWindow(window.0) }.unwrap();
    }
}
