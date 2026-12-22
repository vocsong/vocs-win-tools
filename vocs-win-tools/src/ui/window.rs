//! The window itself: its colours, its icon, and finding the one that is already open.

use super::theme::Palette;
use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, LR_DEFAULTCOLOR, LoadImageW,
    SM_CXICON, SM_CXSMICON, SW_RESTORE, SendMessageW, SetForegroundWindow, ShowWindow, WM_SETICON,
};
use windows::core::{PCWSTR, w};

pub const TITLE: &str = "vocs win tools";

#[derive(Clone, Copy)]
pub struct Window(HWND);

impl Window {
    pub fn of(source: &impl HasWindowHandle) -> Option<Self> {
        match source.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Self(HWND(h.hwnd.get() as _))),
            _ => None,
        }
    }

    /// The icon of the program file, in the sizes that are needed.
    pub fn use_program_icon(self) {
        const FIRST: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
        unsafe {
            let Ok(program) = GetModuleHandleW(None) else { return };
            let dpi = GetDpiForWindow(self.0);
            for (place, width) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
                let size = GetSystemMetricsForDpi(width, dpi);
                let module = Some(program.into());
                let icon = LoadImageW(module, FIRST, IMAGE_ICON, size, size, LR_DEFAULTCOLOR);
                if let Ok(icon) = icon {
                    let (place, icon) = (WPARAM(place as usize), LPARAM(icon.0 as isize));
                    SendMessageW(self.0, WM_SETICON, Some(place), Some(icon));
                }
            }
        }
    }

    pub fn colour_frame(self, p: &Palette, dark: bool) {
        let set = |what: DWMWINDOWATTRIBUTE, value: u32| unsafe {
            let _ = DwmSetWindowAttribute(self.0, what, (&raw const value).cast(), 4);
        };
        let bgr = |c: Color32| u32::from_le_bytes([c.r(), c.g(), c.b(), 0]);
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as u32);
        set(DWMWA_CAPTION_COLOR, bgr(p.page));
        set(DWMWA_BORDER_COLOR, bgr(p.line));
        set(DWMWA_TEXT_COLOR, bgr(p.dim));
    }
}

/// Brings the window of the copy that is already running to the front.
pub fn show_other() {
    unsafe {
        let Ok(window) = FindWindowW(None, w!("vocs win tools")) else { return };
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}
