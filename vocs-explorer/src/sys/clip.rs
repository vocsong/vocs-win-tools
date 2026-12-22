//! Files on the clipboard, in the form Explorer and everything else uses.

use super::Wide;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::Duration;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

const COPY: u32 = 1;
const MOVE: u32 = 2;
const LINK: u32 = 4;

struct Open;

impl Open {
    fn new(window: isize) -> Option<Self> {
        // Another program may have it open for a moment.
        for _ in 0..10 {
            let owner = (window != 0).then_some(HWND(window as _));
            if unsafe { OpenClipboard(owner) }.is_ok() {
                return Some(Self);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn effect_format() -> u32 {
    let name = Wide::new("Preferred DropEffect");
    unsafe { RegisterClipboardFormatW(name.as_pcwstr()) }
}

fn give(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return false };
        let to = GlobalLock(memory);
        if to.is_null() {
            let _ = GlobalFree(Some(memory));
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast(), bytes.len());
        let _ = GlobalUnlock(memory);
        let given = SetClipboardData(format, Some(HANDLE(memory.0))).is_ok();
        if !given {
            let _ = GlobalFree(Some(memory));
        }
        given
    }
}

/// The list of paths as Windows expects it: a header, then names that end with zeros.
fn hdrop(paths: &[PathBuf]) -> Vec<u8> {
    let mut out = Vec::new();
    for field in [20u32, 0, 0, 0, 1] {
        out.extend(field.to_le_bytes());
    }
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain([0]) {
            out.extend(unit.to_le_bytes());
        }
    }
    out.extend([0, 0]);
    out
}

pub fn put(window: isize, paths: &[PathBuf], cut: bool) -> bool {
    let Some(_open) = Open::new(window) else { return false };
    unsafe {
        if EmptyClipboard().is_err() {
            return false;
        }
    }
    let effect = if cut { MOVE } else { COPY | LINK };
    give(u32::from(CF_HDROP.0), &hdrop(paths)) && give(effect_format(), &effect.to_le_bytes())
}

/// The files, and whether they are to be moved.
pub fn take(window: isize) -> Option<(Vec<PathBuf>, bool)> {
    if unsafe { IsClipboardFormatAvailable(u32::from(CF_HDROP.0)) }.is_err() {
        return None;
    }
    let _open = Open::new(window)?;
    unsafe {
        let files = HDROP(GetClipboardData(u32::from(CF_HDROP.0)).ok()?.0);
        let count = DragQueryFileW(files, u32::MAX, None);
        let mut paths = Vec::new();
        for i in 0..count {
            let length = DragQueryFileW(files, i, None) as usize;
            let mut name = vec![0u16; length + 1];
            DragQueryFileW(files, i, Some(&mut name));
            paths.push(PathBuf::from(super::from_wide(&name)));
        }
        let effect = GetClipboardData(effect_format()).ok().and_then(|h| {
            let memory = HGLOBAL(h.0);
            let from = GlobalLock(memory);
            if from.is_null() || GlobalSize(memory) < 4 {
                return None;
            }
            let value = from.cast::<u32>().read_unaligned();
            let _ = GlobalUnlock(memory);
            Some(value)
        });
        let cut = effect.is_some_and(|e| e & MOVE != 0 && e & COPY == 0);
        (!paths.is_empty()).then_some((paths, cut))
    }
}

/// After moving, the files are not where the clipboard says any more.
pub fn clear(window: isize) {
    if let Some(_open) = Open::new(window) {
        unsafe {
            let _ = EmptyClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without touching the clipboard, which belongs to whoever uses this PC.
    #[test]
    fn the_list_has_the_form_windows_expects() {
        let bytes = hdrop(&[PathBuf::from("C:\\ü"), PathBuf::from("D:\\b")]);
        assert_eq!(bytes[..4], 20u32.to_le_bytes());
        assert_eq!(bytes[16..20], 1u32.to_le_bytes(), "wide letters");
        let units: Vec<u16> =
            bytes[20..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        assert_eq!(String::from_utf16(&units).unwrap(), "C:\\ü\0D:\\b\0\0");
    }

    /// The clipboard belongs to whoever uses this PC. A window station of its own has another one,
    /// but a program can only be in one of them, so this test runs itself again as a new program.
    #[test]
    fn files_come_back_from_the_clipboard() {
        const INSIDE: &str = "VOCS_EXPLORER_OWN_CLIPBOARD";
        if std::env::var_os(INSIDE).is_none() {
            let own = std::env::current_exe().unwrap();
            let name = "sys::clip::tests::files_come_back_from_the_clipboard";
            let out = std::process::Command::new(own)
                .args([name, "--exact", "--nocapture"])
                .env(INSIDE, "1")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.status.success() && text.contains("1 passed"), "{text}");
            return;
        }
        use windows::Win32::System::StationsAndDesktops::{
            CreateWindowStationW, SetProcessWindowStation,
        };
        const ALL: u32 = 0x37F;
        unsafe {
            let station = CreateWindowStationW(None, 0, ALL, None).unwrap();
            SetProcessWindowStation(station).unwrap();
        }
        assert_eq!(take(0), None, "another clipboard, and an empty one");
        let paths = vec![PathBuf::from("C:\\ü 1.txt"), PathBuf::from("D:\\b")];
        for cut in [true, false] {
            assert!(put(0, &paths, cut));
            assert_eq!(take(0), Some((paths.clone(), cut)));
        }
        clear(0);
        assert_eq!(take(0), None);
    }
}
