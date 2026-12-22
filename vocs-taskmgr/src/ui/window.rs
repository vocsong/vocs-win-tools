//! The window itself: where it was, how its frame looks, and being the only one.

use super::theme::Palette;
use crate::sys::{Handle, Wide};
use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, HIGH_PRIORITY_CLASS, SetPriorityClass,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetWindowPlacement, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsZoomed, LR_DEFAULTCOLOR,
    LoadImageW, SM_CXICON, SM_CXSMICON, STYLESTRUCT, SW_HIDE, SWP_SHOWWINDOW, SendMessageW,
    SetWindowPlacement, WINDOWPLACEMENT, WINDOWPOS, WM_SETICON, WM_STYLECHANGING,
    WM_WINDOWPOSCHANGING, WS_VISIBLE,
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

    /// Stays invisible, whoever tries to show it. eframe shows every window after its first frame,
    /// even one that was asked to start hidden.
    pub fn keep_hidden(self, hidden: bool) {
        unsafe {
            let _ = match hidden {
                true => SetWindowSubclass(self.0, Some(refuse_to_show), 1, 0),
                false => RemoveWindowSubclass(self.0, Some(refuse_to_show), 1),
            };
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

unsafe extern "system" fn refuse_to_show(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: these messages always come with a structure of this kind, to be changed here.
    unsafe {
        match message {
            WM_WINDOWPOSCHANGING => {
                let change = &mut *(l.0 as *mut WINDOWPOS);
                change.flags &= !SWP_SHOWWINDOW;
            }
            // winit also sets the bit by itself.
            WM_STYLECHANGING if w.0 as i32 == GWL_STYLE.0 => {
                let change = &mut *(l.0 as *mut STYLESTRUCT);
                change.styleNew &= !WS_VISIBLE.0;
            }
            _ => {}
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

/// Stays usable while other programs take every processor. Windows Task Manager does the same.
pub fn stay_responsive() {
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS);
    }
}

/// Held while this is the only running copy with these settings.
pub struct Only {
    _mutex: Handle,
}

/// A name that differs between copies with settings of their own.
pub fn instance_name(config: Option<&Path>) -> String {
    let mut hasher = DefaultHasher::new();
    config.map(|p| p.to_string_lossy().to_lowercase()).hash(&mut hasher);
    format!("vocs-taskmgr-{:016x}", hasher.finish())
}

impl Only {
    /// `None` if another copy runs. With `wait`, gives a copy that is closing time to finish.
    pub fn claim(name: &str, wait: bool) -> Option<Self> {
        let name = Wide::new(format!("Local\\{name}"));
        let begin = Instant::now();
        loop {
            let made = unsafe { CreateMutexW(None, false, name.as_pcwstr()) };
            let taken = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            match made {
                Ok(mutex) if !taken => return Some(Self { _mutex: Handle(mutex) }),
                // Only a handle to the other copy's. Let go, or it would live on.
                Ok(mutex) => drop(Handle(mutex)),
                // Made by an elevated copy, so it exists all the same.
                Err(_) => {}
            }
            if !wait || begin.elapsed() > Duration::from_secs(5) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_copy_at_a_time() {
        let name = format!("vtm-test-{}", std::process::id());
        let first = Only::claim(&name, false).expect("nobody else uses this name");
        assert!(Only::claim(&name, false).is_none());
        let waiting = std::thread::spawn({
            let name = name.clone();
            move || Only::claim(&name, true).is_some()
        });
        std::thread::sleep(Duration::from_millis(120));
        drop(first);
        assert!(waiting.join().unwrap(), "takes over once the first is gone");
    }

    #[test]
    fn copies_with_their_own_settings_are_separate() {
        let name = |p: &str| instance_name(Some(Path::new(p)));
        assert_eq!(name(r"C:\a\config.json"), name(r"c:\A\CONFIG.json"));
        assert_ne!(name(r"C:\a\config.json"), name(r"C:\b\config.json"));
    }

    #[test]
    fn a_window_kept_hidden_only_shows_when_allowed() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, IsWindowVisible, SW_SHOWNOACTIVATE, SetWindowLongW,
            ShowWindow, WS_EX_TOOLWINDOW, WS_POPUP,
        };
        use windows::core::w;
        // Far outside every screen, and not in the taskbar.
        let (class, name, far) = (w!("STATIC"), w!("vtm test"), -30_000);
        let make = |style| unsafe {
            let none = (None, None, None, None);
            CreateWindowExW(
                style, class, name, WS_POPUP, far, far, 10, 10, none.0, none.1, none.2, none.3,
            )
        };
        let window = Window(make(WS_EX_TOOLWINDOW).unwrap());
        let visible = || unsafe { IsWindowVisible(window.0).as_bool() };
        let show = || unsafe {
            let _ = ShowWindow(window.0, SW_SHOWNOACTIVATE);
        };
        window.keep_hidden(true);
        show();
        assert!(!visible());
        unsafe { SetWindowLongW(window.0, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as i32) };
        assert!(!visible(), "by its style");
        window.keep_hidden(false);
        show();
        assert!(visible());
        unsafe { DestroyWindow(window.0) }.unwrap();
    }

    #[test]
    fn a_window_on_a_missing_screen_is_not_reachable() {
        let far = RECT { left: 90_000, top: 90_000, right: 91_000, bottom: 90_600 };
        assert!(!reachable(far));
    }
}
