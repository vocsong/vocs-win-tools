//! The window itself: where it is, how it gets in front, and being the only one.
//!
//! It is never really hidden. eframe slows hidden windows down, and Windows would show the last
//! picture for a moment when it comes back. Cloaked, it is ready at once.

use crate::sys::{Handle, Wide, hook};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY,
    DWMWA_TRANSITIONS_FORCEDISABLED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::System::Threading::{AttachThreadInput, CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, BringWindowToTop, CreatePopupMenu, DestroyMenu, GWL_EXSTYLE, GWL_STYLE,
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    IsWindow, MF_SEPARATOR, MF_STRING, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, TPM_NONOTIFY,
    TPM_RETURNCMD, TrackPopupMenu, WINDOW_STYLE, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCPAINT,
    WM_STYLECHANGING, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

#[derive(Clone, Copy)]
pub struct Window(HWND);

/// Another program's window, to give the keyboard back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Other(isize);

/// The part of a screen that is not covered by the taskbar, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl Window {
    pub fn of(source: &impl HasWindowHandle) -> Option<Self> {
        match source.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Self(HWND(h.hwnd.get() as _))),
            _ => None,
        }
    }

    fn set(self, what: DWMWINDOWATTRIBUTE, value: u32) {
        unsafe {
            let _ = DwmSetWindowAttribute(self.0, what, (&raw const value).cast(), 4);
        }
    }

    /// Without a frame, without animations, and not among the windows of Alt+Tab.
    pub fn prepare(self) {
        self.set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND.0 as u32);
        self.set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
        // Or it draws a square shadow around the window, though that is round and has its own.
        self.set(DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED.0 as u32);
        self.set(DWMWA_TRANSITIONS_FORCEDISABLED, 1);
        unsafe {
            let _ = SetWindowSubclass(self.0, Some(without_frame), 1, 0);
            // `without_frame` changes them on the way.
            for which in [GWL_STYLE, GWL_EXSTYLE] {
                SetWindowLongPtrW(self.0, which, GetWindowLongPtrW(self.0, which));
            }
            // Asks the question that `without_frame` answers.
            let how = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.0, None, 0, 0, 0, 0, how);
        }
    }

    /// Invisible and out of the way of the mouse, but still drawn.
    pub fn cloak(self, on: bool) {
        self.set(DWMWA_CLOAK, on as u32);
    }

    /// The screen the mouse is on.
    pub fn screen_of_mouse() -> Option<Area> {
        unsafe {
            let mut at = POINT::default();
            GetCursorPos(&mut at).ok()?;
            area(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST))
        }
    }

    pub fn screen(self) -> Option<Area> {
        area(unsafe { MonitorFromWindow(self.0, MONITOR_DEFAULTTONEAREST) })
    }

    /// Puts it in the upper part of this screen, with this much around it for the shadow. Whether it
    /// was there already.
    pub fn fit(self, screen: Area, width: i32, height: i32, around: i32) -> bool {
        let [x, y, width, height] = place(screen, width, height, around);
        let mut now = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.0, &mut now);
            if [now.left, now.top, now.right - now.left, now.bottom - now.top]
                == [x, y, width, height]
            {
                return true;
            }
            let how = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.0, None, x, y, width, height, how);
        }
        false
    }

    /// Where its upper left is on the screen.
    pub fn origin(self) -> [i32; 2] {
        let mut now = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.0, &mut now);
        }
        [now.left, now.top]
    }

    pub fn is_in_front(self) -> bool {
        unsafe { GetForegroundWindow() == self.0 }
    }

    /// Takes the keyboard. Windows only allows it to the program that had the last key press, so
    /// this presses a key that means nothing.
    pub fn to_front(self) {
        unsafe {
            hook::tap_nothing();
            if SetForegroundWindow(self.0).as_bool() && self.is_in_front() {
                return;
            }
            // The other way: for a moment, count as one with the program in front.
            let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let own = GetCurrentThreadId();
            if front != 0 && front != own && AttachThreadInput(own, front, true).as_bool() {
                let _ = BringWindowToTop(self.0);
                let _ = SetForegroundWindow(self.0);
                let _ = AttachThreadInput(own, front, false);
            }
        }
    }

    /// The menu of Windows, which may be larger than this window. The number of what was chosen.
    pub fn menu(self, items: &[Option<&str>]) -> Option<usize> {
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            for (i, item) in items.iter().enumerate() {
                let _ = match item {
                    Some(text) => AppendMenuW(menu, MF_STRING, i + 1, Wide::new(text).as_pcwstr()),
                    None => AppendMenuW(menu, MF_SEPARATOR, 0, None),
                };
            }
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            let how = TPM_RETURNCMD | TPM_NONOTIFY;
            let chosen = TrackPopupMenu(menu, how, at.x, at.y, None, self.0, None);
            let _ = DestroyMenu(menu);
            usize::try_from(chosen.0).ok()?.checked_sub(1)
        }
    }
}

/// What makes Windows draw a title bar with buttons. It does so for a moment whenever the window
/// comes to the front, in the style of long ago, even if there is no room for it.
const FRAME: WINDOW_STYLE = WINDOW_STYLE(
    WS_CAPTION.0 | WS_SYSMENU.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0,
);

/// All of the window is ours to draw. The window library asks for a frame and only hides it.
unsafe extern "system" fn without_frame(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: this message always comes with a structure of this kind, to be changed here.
    unsafe {
        match message {
            WM_NCCALCSIZE if w.0 != 0 => return LRESULT(0),
            WM_NCPAINT => return LRESULT(0),
            // -1 means not to draw the frame again.
            WM_NCACTIVATE => return DefSubclassProc(window, message, w, LPARAM(-1)),
            WM_STYLECHANGING => {
                let change = &mut *(l.0 as *mut STYLESTRUCT);
                if w.0 as i32 == GWL_STYLE.0 {
                    change.styleNew = (change.styleNew & !FRAME.0) | WS_POPUP.0;
                } else {
                    change.styleNew &= !(WS_EX_APPWINDOW.0 | WS_EX_WINDOWEDGE.0);
                    change.styleNew |= WS_EX_TOOLWINDOW.0;
                }
            }
            _ => {}
        }
        DefSubclassProc(window, message, w, l)
    }
}

impl Other {
    /// Whoever has the keyboard now, unless that is us.
    pub fn in_front(own: Window) -> Option<Self> {
        let front = unsafe { GetForegroundWindow() };
        (!front.is_invalid() && front != own.0).then_some(Self(front.0 as isize))
    }

    pub fn to_front(self) {
        let window = HWND(self.0 as _);
        unsafe {
            if IsWindow(Some(window)).as_bool() {
                let _ = SetForegroundWindow(window);
            }
        }
    }
}

fn area(monitor: HMONITOR) -> Option<Area> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool().then(|| {
        let r = info.rcWork;
        Area { left: r.left, top: r.top, width: r.right - r.left, height: r.bottom - r.top }
    })
}

/// Centred, with its top a fifth down. Never larger than the screen, except for the shadow.
pub fn place(screen: Area, width: i32, height: i32, around: i32) -> [i32; 4] {
    let width = width.min(screen.width);
    let top = screen.top + screen.height / 5;
    let height = height.min(screen.top + screen.height - top);
    let left = screen.left + (screen.width - width) / 2;
    [left - around, top - around, width + 2 * around, height + 2 * around]
}

/// Held while this is the only running copy with these settings.
pub struct Only {
    _mutex: Handle,
}

/// A name that differs between copies with settings of their own.
pub fn instance_name(config: Option<&Path>) -> String {
    let mut hasher = DefaultHasher::new();
    config.map(|p| p.to_string_lossy().to_lowercase()).hash(&mut hasher);
    format!("vocs-spotlight-{:016x}", hasher.finish())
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
        let name = format!("vsp-test-{}", std::process::id());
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
    fn no_frame_is_left() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetClientRect, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
        };
        use windows::core::w;
        let (class, name, far) = (w!("STATIC"), w!("vsp test"), -30_000);
        let style = (WINDOW_EX_STYLE(0), WS_OVERLAPPEDWINDOW);
        unsafe {
            let made = CreateWindowExW(
                style.0, class, name, style.1, far, far, 300, 200, None, None, None, None,
            );
            let window = Window(made.unwrap());
            let inside = || {
                let mut r = RECT::default();
                GetClientRect(window.0, &mut r).unwrap();
                (r.right, r.bottom)
            };
            assert!(inside().1 < 200, "starts with a title bar");
            window.prepare();
            assert_eq!(inside(), (300, 200));
            // The window library sets all of them again now and then.
            SetWindowLongPtrW(window.0, GWL_STYLE, WS_OVERLAPPEDWINDOW.0 as isize);
            SetWindowLongPtrW(window.0, GWL_EXSTYLE, WS_EX_APPWINDOW.0 as isize);
            let style = |which| GetWindowLongPtrW(window.0, which) as u32;
            assert_eq!(style(GWL_STYLE) & FRAME.0, 0, "nothing to draw a title bar for");
            assert_eq!(style(GWL_EXSTYLE) & WS_EX_APPWINDOW.0, 0, "not in Alt+Tab");
            DestroyWindow(window.0).unwrap();
        }
    }

    #[test]
    fn it_opens_in_the_upper_middle_of_the_screen() {
        let screen = Area { left: -1920, top: 0, width: 1920, height: 1000 };
        assert_eq!(place(screen, 720, 60, 0), [-1320, 200, 720, 60]);
        assert_eq!(place(screen, 720, 60, 40), [-1360, 160, 800, 140], "the same with a shadow");
        assert_eq!(place(screen, 4000, 4000, 0), [-1920, 200, 1920, 800]);
    }
}
