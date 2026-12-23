//! Handing files to other programs, and the menu that other programs put themselves into.

use super::com::Com;
use super::drag::Items;
use super::{Wide, from_wide};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CMF_CANRENAME, CMF_EXTENDEDVERBS, CMF_NORMAL, CMINVOKECOMMANDINFO,
    CMINVOKECOMMANDINFOEX, DefSubclassProc, IContextMenu, IContextMenu2, IContextMenu3,
    IShellLinkW, OAIF_EXEC, OPENASINFO, RemoveWindowSubclass, SEE_MASK_INVOKEIDLIST,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHOpenWithDialog, SetWindowSubclass, ShellExecuteExW,
    ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DestroyMenu, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
    PeekMessageW, SW_SHOWNORMAL, SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, TranslateMessage, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Interface, PCSTR, w};

/// Opening can take a while and can show windows, so it gets a thread of its own.
fn aside(work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("shell".into()).spawn(move || {
        let _com = Com::shell();
        work();
    });
}

fn execute(window: isize, path: &Path, verb: Option<&str>, arguments: &str, folder: &Path) {
    let (file, folder) = (Wide::new(path), Wide::new(folder));
    let (verb, arguments) = (verb.map(Wide::new), Wide::new(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        hwnd: HWND(window as _),
        lpFile: file.as_pcwstr(),
        lpDirectory: folder.as_pcwstr(),
        lpParameters: arguments.as_pcwstr(),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Some(verb) = &verb {
        info.lpVerb = verb.as_pcwstr();
        info.fMask |= SEE_MASK_INVOKEIDLIST;
    }
    unsafe {
        // Shows its own message if there is nothing to open it with.
        let _ = ShellExecuteExW(&mut info);
        settle();
    }
}

/// Windows that belong to this thread need its messages, for as long as they are open.
fn settle() {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(400);
    let mut message = MSG::default();
    while std::time::Instant::now() < until {
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

pub fn open(window: isize, path: PathBuf) {
    aside(move || {
        let folder = path.parent().unwrap_or(&path).to_owned();
        execute(window, &path, None, "", &folder);
    });
}

pub fn as_administrator(window: isize, path: PathBuf) {
    aside(move || {
        let folder = path.parent().unwrap_or(&path).to_owned();
        execute(window, &path, Some("runas"), "", &folder);
    });
}

pub fn choose_program(window: isize, path: PathBuf) {
    aside(move || {
        let file = Wide::new(&path);
        let info =
            OPENASINFO { pcszFile: file.as_pcwstr(), oaifInFlags: OAIF_EXEC, ..Default::default() };
        unsafe {
            let _ = SHOpenWithDialog(Some(HWND(window as _)), &info);
        }
    });
}

/// How Windows Terminal is told where to start. It takes a semicolon for the end of a command, also
/// between quotes, and would run the rest of the name.
fn starts_in(folder: &Path) -> String {
    // A backslash before the closing quote would escape it.
    let path = folder.display().to_string().replace('\\', "/").replace(';', r"\;");
    format!("-d \"{path}\"")
}

/// Windows Terminal if it is there, else PowerShell.
pub fn terminal(folder: PathBuf) {
    aside(move || {
        let has = |name: &str| {
            std::env::var_os("LOCALAPPDATA").is_some_and(|l| {
                Path::new(&l).join(r"Microsoft\WindowsApps").join(name).symlink_metadata().is_ok()
            })
        };
        if has("wt.exe") {
            execute(0, Path::new("wt.exe"), None, &starts_in(&folder), &folder);
        } else {
            execute(0, Path::new("powershell.exe"), None, "", &folder);
        }
    });
}

pub fn show_in_explorer(path: PathBuf) {
    aside(move || {
        let argument = format!("/select,\"{}\"", path.display());
        execute(0, Path::new("explorer.exe"), None, &argument, Path::new("C:\\"));
    });
}

/// In Explorer, which can put things back.
pub fn recycle_bin() {
    aside(|| {
        let bin = "shell:RecycleBinFolder";
        execute(0, Path::new("explorer.exe"), None, bin, Path::new("C:\\"));
    });
}

/// Where a shortcut goes.
pub fn target(link: &Path) -> Option<PathBuf> {
    let _com = Com::shell();
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let name = Wide::new(link);
        shell.cast::<IPersistFile>().ok()?.Load(name.as_pcwstr(), STGM_READ).ok()?;
        let mut path = [0u16; 1024];
        shell.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
        let path = from_wide(&path);
        (!path.is_empty()).then(|| path.into())
    }
}

/// Forwards what the owner of a menu is asked, so that submenus such as "Send to" fill up.
struct Helper {
    second: Option<IContextMenu2>,
    third: Option<IContextMenu3>,
}

unsafe extern "system" fn help(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: `data` is the helper on the stack of `menu`, which removes this before it ends.
    unsafe {
        let helper = &*(data as *const Helper);
        if matches!(message, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
            if let Some(third) = &helper.third {
                let mut result = LRESULT(0);
                if third.HandleMenuMsg2(message, w, l, Some(&mut result)).is_ok() {
                    return result;
                }
            } else if let Some(second) = &helper.second
                && second.HandleMenuMsg(message, w, l).is_ok()
            {
                return LRESULT(0);
            }
        }
        DefSubclassProc(window, message, w, l)
    }
}

/// Shows the full Windows menu at the mouse. `done` runs once it is closed.
pub fn menu(
    window: isize,
    paths: Vec<PathBuf>,
    at: (i32, i32),
    done: impl FnOnce() + Send + 'static,
) {
    aside(move || {
        let _ = show_menu(window, &paths, at);
        done();
    });
}

fn show_menu(window: isize, paths: &[PathBuf], at: (i32, i32)) -> Option<()> {
    const FIRST: u32 = 1;
    let items = Items::new(paths)?;
    let array = items.array()?;
    unsafe {
        let context: IContextMenu = array.BindToHandler(None, &BHID_SFUIObject).ok()?;
        let owner = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        let helper = Helper { second: context.cast().ok(), third: context.cast().ok() };
        let _ = SetWindowSubclass(owner, Some(help), 1, &raw const helper as usize);
        let menu = CreatePopupMenu().ok()?;
        let flags = (CMF_NORMAL | CMF_EXTENDEDVERBS) & !CMF_CANRENAME;
        let _ = context.QueryContextMenu(menu, 0, FIRST, 0x7FFF, flags);
        // A menu only closes on a click elsewhere if its window is in front.
        let _ = SetForegroundWindow(owner);
        let flags = (TPM_RETURNCMD | TPM_RIGHTBUTTON).0;
        let chosen = TrackPopupMenuEx(menu, flags, at.0, at.1, owner, None).0;
        let _ = SetForegroundWindow(HWND(window as _));
        if chosen >= FIRST as i32 {
            let verb = (chosen as u32 - FIRST) as usize;
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                hwnd: HWND(window as _),
                lpVerb: PCSTR(std::ptr::without_provenance(verb)),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            let _ = context.InvokeCommand((&raw const info).cast::<CMINVOKECOMMANDINFO>());
            settle();
        }
        let _ = RemoveWindowSubclass(owner, Some(help), 1);
        let _ = DestroyMenu(menu);
        let _ = DestroyWindow(owner);
    }
    Some(())
}

/// The window with everything Windows knows about a file.
pub fn properties(window: isize, path: PathBuf) {
    aside(move || {
        let folder = path.parent().unwrap_or(&path).to_owned();
        execute(window, &path, Some("properties"), "", &folder);
        // That window lives in this thread. Keep it going until it is closed.
        let mut message = MSG::default();
        let id = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        while has_windows(id) {
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    });
}

fn has_windows(thread: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindowVisible};
    use windows::core::BOOL;
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the flag below, alive for as long as Windows goes through the list.
        unsafe {
            if IsWindowVisible(window).as_bool() {
                *(found.0 as *mut bool) = true;
            }
        }
        true.into()
    }
    let mut found = false;
    unsafe {
        let _ = EnumThreadWindows(thread, Some(look), LPARAM(&raw mut found as isize));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name of a folder must not become a command.
    #[test]
    fn a_terminal_starts_in_the_folder_and_does_nothing_else() {
        assert_eq!(starts_in(Path::new(r"C:\my files")), r#"-d "C:/my files""#);
        assert_eq!(starts_in(Path::new("C:\\")), r#"-d "C:/""#);
        assert_eq!(starts_in(Path::new(r"C:\a;calc")), r#"-d "C:/a\;calc""#);
        assert_eq!(starts_in(Path::new(r"C:\a;;b;")), r#"-d "C:/a\;\;b\;""#);
    }
}
