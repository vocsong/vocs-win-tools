//! Folders to show that come from outside: from the command line, or from another copy that was
//! started with a path and hands it over to the window that is already open.

use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetPropW, GetWindowThreadProcessId, IsIconic,
    SMTO_ABORTIFHUNG, SW_RESTORE, SendMessageTimeoutW, SetForegroundWindow, SetPropW, ShowWindow,
    WM_COPYDATA,
};
use windows::core::{BOOL, PCWSTR, w};

/// What was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// A folder is shown, a file is selected in its folder.
    Open(PathBuf),
    /// Selected in the folder it is in, also if it is a folder itself.
    Select(PathBuf),
}

/// What is to be done about it, now that somebody has looked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arrival {
    Show(PathBuf),
    Select(PathBuf),
    Gone(PathBuf),
}

impl Ask {
    /// Looks at the disk, which can take long if it is on a network.
    pub fn look(self) -> Arrival {
        let there = |p: &Path| p.symlink_metadata().is_ok();
        match self {
            Self::Open(path) if path.is_dir() => Arrival::Show(path),
            // There is nothing around a drive to select it in.
            Self::Select(path) if path.parent().is_none() => Self::Open(path).look(),
            Self::Open(path) | Self::Select(path) if there(&path) => Arrival::Select(path),
            Self::Open(path) | Self::Select(path) => Arrival::Gone(path),
        }
    }
}

type Wake = Box<dyn Fn() + Send>;

static ARRIVED: Mutex<Vec<Arrival>> = Mutex::new(Vec::new());
static WAKE: Mutex<Option<Wake>> = Mutex::new(None);

pub fn take() -> Vec<Arrival> {
    std::mem::take(&mut ARRIVED.lock().unwrap())
}

/// Puts these where `take` finds them.
pub fn leave(asks: Vec<Ask>) {
    if asks.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let found: Vec<_> = asks.into_iter().map(Ask::look).collect();
        ARRIVED.lock().unwrap().extend(found);
        if let Some(wake) = &*WAKE.lock().unwrap() {
            wake();
        }
    });
}

/// Marks the windows of this program. They only talk to each other if they share their settings.
const MARK: PCWSTR = w!("vocs-explorer");
/// Tells our messages from those of others.
const OURS: usize = 0x5645_5831;
/// Far more than anybody selects at once.
const LONGEST: usize = 1 << 20;

fn number(config: Option<&Path>) -> isize {
    let mut hasher = DefaultHasher::new();
    config.map(|p| p.to_string_lossy().to_lowercase()).hash(&mut hasher);
    // Zero would mean that there is no mark.
    (hasher.finish() >> 1) as isize | 1
}

/// From now on, other copies hand over to this window.
pub fn listen(window: HWND, config: Option<&Path>, wake: impl Fn() + Send + 'static) {
    *WAKE.lock().unwrap() = Some(Box::new(wake));
    unsafe {
        let _ = SetPropW(window, MARK, Some(HANDLE(number(config) as *mut c_void)));
    }
}

/// Gives these to the window that was used last. Whether there was one that took them.
pub fn hand_over(asks: &[Ask], config: Option<&Path>) -> bool {
    struct Search {
        mark: isize,
        found: Option<HWND>,
    }
    unsafe extern "system" fn look(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: this is the one from below, which outlives the call.
        let search = unsafe { &mut *(search.0 as *mut Search) };
        if unsafe { GetPropW(window, MARK) }.0 as isize == search.mark {
            search.found = Some(window);
        }
        search.found.is_none().into()
    }
    let mut search = Search { mark: number(config), found: None };
    unsafe {
        // From front to back.
        let _ = EnumWindows(Some(look), LPARAM(&raw mut search as isize));
    }
    search.found.is_some_and(|window| send(window, asks))
}

fn send(window: HWND, asks: &[Ask]) -> bool {
    let text = write(asks);
    let data = COPYDATASTRUCT {
        dwData: OURS,
        cbData: (text.len() * 2) as u32,
        lpData: text.as_ptr() as *mut c_void,
    };
    let mut answer = 0;
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        // Windows only lets a program come to the front if the active one agrees.
        let _ = AllowSetForegroundWindow(pid);
        let l = LPARAM(&raw const data as isize);
        let how = SMTO_ABORTIFHUNG;
        SendMessageTimeoutW(window, WM_COPYDATA, WPARAM(0), l, how, 3000, Some(&mut answer));
    }
    answer == OURS
}

/// For the window procedure. What to answer, if this message was for us.
///
/// # Safety
/// `l` must be from a `WM_COPYDATA`.
pub unsafe fn receive(window: HWND, l: LPARAM) -> Option<isize> {
    // SAFETY: Windows copied it into this process, for as long as the message lasts.
    let data = unsafe { (l.0 as *const COPYDATASTRUCT).as_ref() }?;
    let units = data.cbData as usize / 2;
    if data.dwData != OURS || data.lpData.is_null() || units > LONGEST {
        return None;
    }
    let text = unsafe { std::slice::from_raw_parts(data.lpData.cast::<[u8; 2]>(), units) };
    let text: Vec<u16> = text.iter().map(|b| u16::from_ne_bytes(*b)).collect();
    leave(read(&text)?);
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
    Some(OURS as isize)
}

/// One line each. No path has a line break in it.
fn write(asks: &[Ask]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut out = Vec::new();
    for ask in asks {
        let (sign, path) = match ask {
            Ask::Open(path) => ('o', path),
            Ask::Select(path) => ('s', path),
        };
        out.push(sign as u16);
        out.extend(path.as_os_str().encode_wide());
        out.push('\n' as u16);
    }
    out
}

fn read(text: &[u16]) -> Option<Vec<Ask>> {
    use std::os::windows::ffi::OsStringExt;
    let lines = text.split(|&u| u == '\n' as u16).filter(|l| !l.is_empty());
    let asks: Option<Vec<Ask>> = lines
        .map(|line| {
            let path = PathBuf::from(std::ffi::OsString::from_wide(&line[1..]));
            match char::from_u32(line[0].into())? {
                _ if !path.is_absolute() => None,
                'o' => Some(Ask::Open(path)),
                's' => Some(Ask::Select(path)),
                _ => None,
            }
        })
        .collect();
    asks.filter(|a| !a.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_can_be_read() {
        let asks = vec![
            Ask::Open(r"C:\Übung\a b".into()),
            Ask::Select(r"\\nas\share\x.txt".into()),
            Ask::Open(r"D:\".into()),
        ];
        assert_eq!(read(&write(&asks)), Some(asks));
    }

    #[test]
    fn nonsense_is_refused() {
        let read = |text: &str| read(&text.encode_utf16().collect::<Vec<_>>());
        for text in ["", "\n\n", "o", "oC:", "orelative\\path\n", "xC:\\a\n", "oC:\\a\nsb\n"] {
            assert_eq!(read(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_look_at_the_disk_decides() {
        let s = crate::sys::testing::Scratch::new("arrive");
        let (dir, file) = (s.path().join("dir"), s.path().join("file.txt"));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(&file, "x").unwrap();
        assert_eq!(Ask::Open(dir.clone()).look(), Arrival::Show(dir.clone()));
        assert_eq!(Ask::Select(dir.clone()).look(), Arrival::Select(dir));
        assert_eq!(Ask::Open(file.clone()).look(), Arrival::Select(file));
        let gone = s.path().join("gone");
        assert_eq!(Ask::Open(gone.clone()).look(), Arrival::Gone(gone));
        assert_eq!(Ask::Select(r"C:\".into()).look(), Arrival::Show(r"C:\".into()));
    }

    #[test]
    fn copies_with_their_own_settings_stay_apart() {
        let of = |p: &str| number(Some(Path::new(p)));
        assert_eq!(of(r"C:\a\config.json"), of(r"c:\A\CONFIG.json"));
        assert_ne!(of(r"C:\a\config.json"), of(r"C:\b\config.json"));
        let nobody = std::env::temp_dir().join("vx-no-such-config.json");
        assert!(!hand_over(&[Ask::Open(r"C:\".into())], Some(&nobody)));
    }
}
