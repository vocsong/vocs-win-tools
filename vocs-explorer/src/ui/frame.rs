//! The title bar belongs to us, so that the tabs can be in it. Everything else about the frame stays
//! with Windows: moving, snapping, the edges to pull, the shadow and the menu on a right click.

use crate::sys::arrive;
use eframe::egui::{Context, Rect};
use std::mem::size_of;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, HTCAPTION, HTCLIENT, HTMAXBUTTON, HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed,
    NCCALCSIZE_PARAMS, SM_CXPADDEDBORDER, SM_CYSIZEFRAME, SW_MAXIMIZE, SW_RESTORE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    ShowWindow, WM_COPYDATA, WM_MOUSEMOVE, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK,
    WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
};

/// Which parts of the title bar are what, in pixels of the window.
#[derive(Clone, Debug, Default, PartialEq)]
struct Zones {
    height: f32,
    /// Tabs and buttons. The rest moves the window.
    ours: Vec<Rect>,
    /// Windows shows its layouts when the mouse rests on it, and so has to know where it is.
    maximize: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Zone {
    Ours,
    Maximize,
    Title,
}

impl Zones {
    fn at(&self, x: f32, y: f32) -> Zone {
        let at = eframe::egui::pos2(x, y);
        match () {
            () if self.maximize.is_some_and(|r| r.contains(at)) => Zone::Maximize,
            () if y >= self.height || self.ours.iter().any(|r| r.contains(at)) => Zone::Ours,
            () => Zone::Title,
        }
    }
}

static ZONES: Mutex<Zones> = Mutex::new(Zones { height: 0.0, ours: Vec::new(), maximize: None });
static HOT: AtomicBool = AtomicBool::new(false);
static DOWN: AtomicBool = AtomicBool::new(false);
static WAKE: Mutex<Option<Context>> = Mutex::new(None);

/// Says what was drawn where in this frame, in points.
pub fn set_zones(ctx: &Context, height: f32, ours: Vec<Rect>, maximize: Rect) {
    let scale = ctx.pixels_per_point();
    let pixels = |r: Rect| r * scale;
    let ours = ours.into_iter().map(pixels).collect();
    *ZONES.lock().unwrap() =
        Zones { height: height * scale, ours, maximize: Some(pixels(maximize)) };
}

/// Whether the mouse is on the button that maximises, and whether it is pressed. egui is not told.
pub fn maximize_button() -> (bool, bool) {
    (HOT.load(Relaxed), DOWN.load(Relaxed))
}

/// Call before the window is shown.
pub fn take_title_bar(window: HWND, ctx: &Context) {
    *WAKE.lock().unwrap() = Some(ctx.clone());
    unsafe {
        let _ = SetWindowSubclass(window, Some(frame), 2, 0);
        // Asks again how large the inside is.
        let how = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(window, None, 0, 0, 0, 0, how);
    }
}

fn hot(on: bool) {
    let changed = HOT.swap(on, Relaxed) != on;
    if !on {
        DOWN.store(false, Relaxed);
    }
    if changed {
        repaint();
    }
}

fn repaint() {
    if let Some(ctx) = &*WAKE.lock().unwrap() {
        ctx.request_repaint();
    }
}

/// How wide the edge is that one can pull.
fn edge(window: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(window);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

unsafe extern "system" fn frame(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let on_maximize = w.0 == HTMAXBUTTON as usize;
    unsafe {
        match message {
            WM_NCCALCSIZE if w.0 != 0 => {
                // SAFETY: this message always comes with one of these, to be changed here.
                let size = l.0 as *mut NCCALCSIZE_PARAMS;
                let top = (*size).rgrc[0].top;
                let answer = DefSubclassProc(window, message, w, l);
                // A maximised window sticks out over the screen by the width of its edge.
                let hidden = if IsZoomed(window).as_bool() { edge(window) } else { 0 };
                (*size).rgrc[0].top = top + hidden;
                return answer;
            }
            WM_NCHITTEST => {
                let answer = DefSubclassProc(window, message, w, l);
                if answer.0 != HTCLIENT as isize {
                    return answer;
                }
                return LRESULT(hit(window, l) as isize);
            }
            WM_NCMOUSEMOVE => {
                hot(on_maximize);
                if on_maximize {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                }
            }
            WM_NCMOUSELEAVE | WM_MOUSEMOVE => hot(false),
            // Windows would draw a button of its own here.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if on_maximize => {
                DOWN.store(true, Relaxed);
                repaint();
                return LRESULT(0);
            }
            WM_NCLBUTTONUP if on_maximize => {
                if DOWN.swap(false, Relaxed) {
                    let how = if IsZoomed(window).as_bool() { SW_RESTORE } else { SW_MAXIMIZE };
                    let _ = ShowWindow(window, how);
                    hot(false);
                }
                return LRESULT(0);
            }
            WM_COPYDATA => {
                if let Some(answer) = arrive::receive(window, l) {
                    return LRESULT(answer);
                }
            }
            _ => {}
        }
        DefSubclassProc(window, message, w, l)
    }
}

unsafe fn hit(window: HWND, l: LPARAM) -> u32 {
    let (x, y) = (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
    let mut rect = RECT::default();
    let mut at = POINT { x, y };
    let zoomed = unsafe {
        let _ = GetWindowRect(window, &mut rect);
        let _ = ScreenToClient(window, &mut at);
        IsZoomed(window).as_bool()
    };
    let zone = ZONES.lock().unwrap().at(at.x as f32, at.y as f32);
    let edge = edge(window);
    // The upper edge is inside now. It is thinner on tabs and buttons, which are easy to miss.
    let thick = if zone == Zone::Title { edge } else { edge / 3 };
    if !zoomed && y - rect.top < thick {
        return match () {
            () if x - rect.left < 2 * edge => HTTOPLEFT,
            () if rect.right - x < 2 * edge => HTTOPRIGHT,
            () => HTTOP,
        };
    }
    match zone {
        Zone::Ours => HTCLIENT,
        Zone::Maximize => HTMAXBUTTON,
        Zone::Title => HTCAPTION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetClientRect, HMENU, SendMessageW, WS_EX_TOOLWINDOW,
        WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    #[test]
    fn the_title_moves_the_window_and_tabs_do_not() {
        let r = |x: f32, w: f32| Rect::from_min_size(pos2(x, 0.0), vec2(w, 40.0));
        let zones =
            Zones { height: 40.0, ours: vec![r(200.0, 150.0)], maximize: Some(r(900.0, 46.0)) };
        assert_eq!(zones.at(50.0, 20.0), Zone::Title);
        assert_eq!(zones.at(250.0, 20.0), Zone::Ours);
        assert_eq!(zones.at(920.0, 20.0), Zone::Maximize);
        assert_eq!(zones.at(50.0, 41.0), Zone::Ours, "below the title bar");
    }

    #[test]
    fn the_window_starts_at_its_very_top_and_keeps_its_other_edges() {
        // Far outside every screen, and never shown.
        let (far, none) = (-30_000, (None::<HWND>, None::<HMENU>, None::<HINSTANCE>));
        unsafe {
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                // Those of dialogs answer like any window.
                w!("#32770"),
                w!("vx test"),
                WS_OVERLAPPEDWINDOW,
                far,
                far,
                600,
                400,
                none.0,
                none.1,
                none.2,
                None,
            )
            .unwrap();
            let inside = || {
                let mut r = RECT::default();
                GetClientRect(window, &mut r).unwrap();
                (r.right, r.bottom)
            };
            let before = inside();
            take_title_bar(window, &Context::default());
            let after = inside();
            assert_eq!(after.0, before.0, "the sides stay");
            assert!(after.1 > before.1 + 15, "the title bar is gone: {before:?} {after:?}");
            let mut r = RECT::default();
            GetWindowRect(window, &mut r).unwrap();
            let hit = |x: i32, y: i32| {
                let at = ((r.left + x) as u16 as u32 | ((r.top + y) as u16 as u32) << 16) as isize;
                SendMessageW(window, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(at))).0 as u32
            };
            assert_eq!((hit(300, 1), hit(3, 1)), (HTTOP, HTTOPLEFT), "can still be pulled");
            DestroyWindow(window).unwrap();
        }
    }
}
