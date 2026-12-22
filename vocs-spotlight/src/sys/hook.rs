//! Notices the hotkey before Windows does.
//!
//! Windows keeps Win+Space for switching keyboard layouts and does not give it to programs that ask
//! for it. So this looks at every key before it is delivered, and keeps the hotkey for itself.
//! It only ever looks at which key it is, and forgets it at once.

use crate::model::config::Hotkey;
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering::Relaxed};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    VK_SPACE,
};
use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HHOOK, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
    WM_TIMER,
};

/// Marks the keys we send ourselves.
const OURS: usize = 0x5650_5350;
/// A key that no keyboard has and no program listens to.
const NOTHING: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Held {
    win: bool,
    alt: bool,
    ctrl: bool,
    shift: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Pass,
    /// Nobody else gets to see it.
    Keep,
    Open,
}

/// Follows the space bar.
#[derive(Default)]
struct Watcher {
    /// It was pressed as part of the hotkey, so the rest of the press is ours too.
    ours: bool,
    /// It was pressed as a normal space, so whoever saw that has to see the rest.
    theirs: bool,
    /// When it was last heard of, in milliseconds.
    at: u32,
}

/// A key that is held down repeats sooner than this, whatever the settings.
const REPEATS: u32 = 1100;

impl Watcher {
    fn space(&mut self, down: bool, held: Held, hotkey: Hotkey, now: u32) -> Verdict {
        // If it was never seen coming up, as when the screen was locked, it did so by now.
        let repeats = !down || now.wrapping_sub(self.at) < REPEATS;
        self.ours &= repeats;
        self.theirs &= repeats;
        self.at = now;
        if !down {
            self.theirs = false;
            // Programs that saw it go down have to see it come up.
            return if std::mem::take(&mut self.ours) { Verdict::Keep } else { Verdict::Pass };
        }
        if self.ours {
            return Verdict::Keep;
        }
        let none = Held::default();
        let wanted = match hotkey {
            Hotkey::WinSpace => Held { win: true, ..none },
            Hotkey::AltSpace => Held { alt: true, ..none },
            Hotkey::CtrlSpace => Held { ctrl: true, ..none },
        };
        if self.theirs || held != wanted {
            self.theirs = true;
            return Verdict::Pass;
        }
        self.ours = true;
        Verdict::Open
    }
}

static HOTKEY: AtomicU8 = AtomicU8::new(0);

struct State {
    watcher: Watcher,
    open: Arc<dyn Fn() + Send + Sync>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn hotkey() -> Hotkey {
    match HOTKEY.load(Relaxed) {
        1 => Hotkey::AltSpace,
        2 => Hotkey::CtrlSpace,
        _ => Hotkey::WinSpace,
    }
}

unsafe extern "system" fn look(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for this kind of hook it always is one of these.
        let key = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        if key.vkCode == VK_SPACE.0 as u32 && key.dwExtraInfo != OURS {
            let down = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let verdict = STATE.with_borrow_mut(|state| {
                let Some(state) = state else { return Verdict::Pass };
                let verdict = state.watcher.space(down, held(), hotkey(), key.time);
                if verdict == Verdict::Open {
                    (state.open)();
                }
                verdict
            });
            if verdict == Verdict::Open {
                // Windows saw the Win key go down alone, and would open the Start menu when it
                // comes up. Another key in between prevents that. It also makes us the program
                // that had the last input, which is what lets us come to the front.
                tap(NOTHING);
            }
            if verdict != Verdict::Pass {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

fn held() -> Held {
    let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
    Held {
        win: down(VK_LWIN) || down(VK_RWIN),
        alt: down(VK_MENU),
        ctrl: down(VK_CONTROL),
        shift: down(VK_SHIFT),
    }
}

/// The window library asks for the raw input of keyboards, which nobody here uses. Windows then does
/// not call the hook of a program while that program is in front, so the hotkey could not close the
/// window. Call once the window exists.
pub fn stop_raw_input() {
    const KEYBOARD: RAWINPUTDEVICE = RAWINPUTDEVICE {
        usUsagePage: 1,
        usUsage: 6,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: HWND(std::ptr::null_mut()),
    };
    unsafe {
        let _ = RegisterRawInputDevices(&[KEYBOARD], size_of::<RAWINPUTDEVICE>() as u32);
    }
}

/// Presses and releases a key that means nothing.
pub fn tap_nothing() {
    tap(NOTHING);
}

fn tap(key: VIRTUAL_KEY) {
    let event = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: key, dwFlags: flags, dwExtraInfo: OURS, ..Default::default() },
        },
    };
    unsafe {
        SendInput(
            &[event(KEYBD_EVENT_FLAGS(0)), event(KEYEVENTF_KEYUP)],
            size_of::<INPUT>() as i32,
        );
    }
}

/// Listens for as long as it lives.
pub struct Hook {
    thread: Arc<AtomicU32>,
}

impl Hook {
    pub fn start(hotkey: Hotkey, open: Arc<dyn Fn() + Send + Sync>) -> Self {
        let thread = Arc::new(AtomicU32::new(0));
        let hook = Self { thread: thread.clone() };
        hook.listen_for(hotkey);
        let _ = std::thread::Builder::new().name("hotkey".into()).spawn(move || unsafe {
            // Every key on this PC waits for this thread.
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            STATE.set(Some(State { watcher: Watcher::default(), open }));
            thread.store(GetCurrentThreadId(), Relaxed);
            let mut now = install();
            // Windows drops a hook without a word if the PC once was too busy to answer in time.
            SetTimer(None, 0, 30_000, None);
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {
                if m.message == WM_TIMER {
                    let old = std::mem::replace(&mut now, install());
                    remove(old);
                }
            }
            remove(now);
        });
        hook
    }

    pub fn listen_for(&self, hotkey: Hotkey) {
        HOTKEY.store(hotkey as u8, Relaxed);
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread.load(Relaxed), WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

fn install() -> Option<HHOOK> {
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(look), None, 0) }.ok()
}

fn remove(hook: Option<HHOOK>) {
    if let Some(hook) = hook {
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Held = Held { win: true, alt: false, ctrl: false, shift: false };

    #[test]
    fn keeps_the_whole_press_and_opens_once() {
        let mut w = Watcher::default();
        let mut space = |down, held| w.space(down, held, Hotkey::WinSpace, 0);
        assert_eq!(space(true, WIN), Verdict::Open);
        assert_eq!(space(true, WIN), Verdict::Keep, "held down");
        // Win may be let go first.
        assert_eq!(space(true, Held::default()), Verdict::Keep);
        assert_eq!(space(false, Held::default()), Verdict::Keep);
        assert_eq!(space(true, Held::default()), Verdict::Pass, "a normal space");
        assert_eq!(space(false, Held::default()), Verdict::Pass);
        assert_eq!(space(true, WIN), Verdict::Open, "and again");
    }

    #[test]
    fn other_shortcuts_with_space_stay_as_they_are() {
        let mut w = Watcher::default();
        let shift = Held { shift: true, ..WIN };
        let alt = Held { alt: true, ..Held::default() };
        assert_eq!(w.space(true, shift, Hotkey::WinSpace, 0), Verdict::Pass);
        assert_eq!(w.space(false, shift, Hotkey::WinSpace, 0), Verdict::Pass);
        assert_eq!(w.space(true, alt, Hotkey::WinSpace, 0), Verdict::Pass);
        assert_eq!(w.space(false, alt, Hotkey::WinSpace, 0), Verdict::Pass);
        assert_eq!(w.space(true, alt, Hotkey::AltSpace, 0), Verdict::Open);
    }

    #[test]
    fn a_press_that_began_as_a_normal_space_stays_one() {
        let mut w = Watcher::default();
        assert_eq!(w.space(true, Held::default(), Hotkey::WinSpace, 0), Verdict::Pass);
        assert_eq!(w.space(false, WIN, Hotkey::WinSpace, 0), Verdict::Pass);
    }

    #[test]
    fn adding_the_win_key_while_space_repeats_does_not_take_it_away() {
        let mut w = Watcher::default();
        let mut space = |down, held| w.space(down, held, Hotkey::WinSpace, 0);
        assert_eq!(space(true, Held::default()), Verdict::Pass);
        assert_eq!(space(true, WIN), Verdict::Pass, "the same press");
        assert_eq!(space(false, WIN), Verdict::Pass, "or the space would seem stuck");
        assert_eq!(space(true, WIN), Verdict::Open);
    }

    #[test]
    fn a_missed_release_does_not_block_the_next_press() {
        let mut w = Watcher::default();
        let mut space = |down, at| w.space(down, WIN, Hotkey::WinSpace, at);
        assert_eq!(space(true, u32::MAX - 100), Verdict::Open);
        assert_eq!(space(true, 400), Verdict::Keep, "repeats, and the clock starts over");
        assert_eq!(space(true, 430), Verdict::Keep);
        assert_eq!(space(true, 5000), Verdict::Open);
        assert_eq!(space(false, 9000), Verdict::Keep, "held for long without repeating");
    }
}
