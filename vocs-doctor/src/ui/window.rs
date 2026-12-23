//! The window itself: where it was, how its frame looks, and being the only one.

use super::theme::Palette;
use crate::sys::{Handle, Wide};
use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowPlacement, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, IsZoomed,
    LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SW_HIDE, SW_RESTORE, SendMessageW,
    SetForegroundWindow, SetWindowPlacement, ShowWindow, WINDOWPLACEMENT, WM_SETICON,
};
use windows::core::PCWSTR;

pub const TITLE: &str = "vocs doctor";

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

/// Brings the window of the copy that is already running to the front.
pub fn show_other() {
    unsafe {
        let title = Wide::new(TITLE);
        let Ok(window) = FindWindowW(None, title.as_pcwstr()) else { return };
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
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
    format!("vocs-doctor-{:016x}", hasher.finish())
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
        let name = format!("vdr-test-{}", std::process::id());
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
    fn a_window_on_a_missing_screen_is_not_reachable() {
        let far = RECT { left: 90_000, top: 90_000, right: 91_000, bottom: 90_600 };
        assert!(!reachable(far));
    }
}
