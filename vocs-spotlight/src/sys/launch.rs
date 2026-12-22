//! Opens things, and does what the PC itself can do.

use super::{Wide, registry};
use crate::model::commands::Command as Asked;
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::Win32::Foundation::{ERROR_CANCELLED, LPARAM, WPARAM};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::CREATE_NEW_CONSOLE;
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHERB_NOCONFIRMATION,
    SHEmptyRecycleBinW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL,
    SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{PCWSTR, w};

pub type Done = Result<(), String>;

/// Opens a file, folder, app or address with whatever is in charge of it. Needs `Com`.
pub fn open(target: &str, arguments: Option<&str>, as_admin: bool) -> Done {
    let file = Wide::new(target);
    let arguments = arguments.map(Wide::new);
    let folder = std::path::Path::new(target).parent().filter(|p| p.is_absolute()).map(Wide::new);
    let or_null = |w: &Option<Wide>| w.as_ref().map_or(PCWSTR::null(), Wide::as_pcwstr);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: if as_admin { w!("runas") } else { PCWSTR::null() },
        lpFile: file.as_pcwstr(),
        lpParameters: or_null(&arguments),
        lpDirectory: or_null(&folder),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        // What opens should be in front, not behind what was there before.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        match ShellExecuteExW(&mut info) {
            Ok(()) => Ok(()),
            // Said no when Windows asked for administrator rights.
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
            Err(e) => Err(e.message()),
        }
    }
}

pub fn app_address(id: &str) -> String {
    format!(r"shell:AppsFolder\{id}")
}

pub fn show_in_folder(path: &str) -> Done {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let select = format!("/select,\"{path}\"");
    Command::new("explorer.exe").raw_arg(select).spawn().map(drop).map_err(|e| e.to_string())
}

/// The program file of vocs-explorer.
pub const EXPLORER: &str = "vocs-explorer.exe";

/// The first of these that is there, or the one next to this program.
pub fn find_explorer(known: impl IntoIterator<Item = String>) -> Option<String> {
    let there = |path: &String| std::path::Path::new(path).is_file();
    known.into_iter().find(there).or_else(|| {
        let beside = std::env::current_exe().ok()?.with_file_name(EXPLORER);
        Some(beside.to_string_lossy().into_owned()).filter(there)
    })
}

/// Opens a folder in vocs-explorer, or with a file, its folder with the file selected. After
/// `--select`, a folder is selected as well.
pub fn explore(explorer: &str, what: &[String]) -> Done {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    let mut command = Command::new(explorer);
    // Not from the folder it opens, or that could not be deleted while it runs.
    if let Some(folder) = std::path::Path::new(explorer).parent() {
        command.current_dir(folder);
    }
    command.args(what).spawn().map(drop).map_err(|e| e.to_string())
}

/// Runs a line in a terminal that stays open. Needs `Com`.
pub fn run(line: &str, as_admin: bool) -> Done {
    if as_admin {
        return open("cmd.exe", Some(&format!("/k {line}")), true);
    }
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    Command::new("cmd.exe")
        .raw_arg(format!("/k {line}"))
        .current_dir(home)
        .creation_flags(CREATE_NEW_CONSOLE.0)
        .spawn()
        .map(drop)
        .map_err(|e| e.to_string())
}

/// The ones that only concern our own window are not for here.
pub fn command(what: Asked) -> Done {
    let shutdown = |how: &str| {
        const NO_WINDOW: u32 = 0x0800_0000;
        let mut command = Command::new("shutdown.exe");
        command.args([how, "/t", "0"]).creation_flags(NO_WINDOW);
        command.spawn().map(drop).map_err(|e| e.to_string())
    };
    unsafe {
        match what {
            Asked::Lock => LockWorkStation().map_err(|e| e.message()),
            Asked::Sleep => match SetSuspendState(false, false, false) {
                true => Ok(()),
                false => Err("Windows did not go to sleep".into()),
            },
            Asked::SignOut => {
                Command::new("shutdown.exe").arg("/l").spawn().map(drop).map_err(|e| e.to_string())
            }
            Asked::Restart => shutdown("/r"),
            Asked::ShutDown => shutdown("/s"),
            Asked::EmptyBin => {
                // An empty one is reported as a failure.
                let _ = SHEmptyRecycleBinW(None, None, SHERB_NOCONFIRMATION);
                Ok(())
            }
            Asked::DarkMode => switch_theme(),
            Asked::Screenshot => open("ms-screenclip:", None, false),
            Asked::Settings | Asked::Reindex | Asked::Quit => Ok(()),
        }
    }
}

fn switch_theme() -> Done {
    const PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let light = registry::read_u32(HKEY_CURRENT_USER, PATH, "AppsUseLightTheme") == Some(0);
    for name in ["AppsUseLightTheme", "SystemUsesLightTheme"] {
        registry::write_u32(HKEY_CURRENT_USER, PATH, name, light as u32)?;
    }
    let area = Wide::new("ImmersiveColorSet");
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(area.as_pcwstr().0 as isize),
            SMTO_ABORTIFHUNG,
            200,
            None,
        );
    }
    Ok(())
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "vocs-spotlight";
/// Starts without showing the window.
pub const QUIET_FLAG: &str = "--quiet";

fn run_command() -> Option<String> {
    Some(format!("\"{}\" {QUIET_FLAG}", std::env::current_exe().ok()?.display()))
}

pub fn starts_with_windows() -> bool {
    let is = registry::read_string(HKEY_CURRENT_USER, RUN, RUN_NAME);
    is.is_some() && is == run_command()
}

pub fn start_with_windows(on: bool) -> Done {
    match on {
        true => {
            let command = run_command().ok_or("The program file cannot be found")?;
            registry::write_string(HKEY_CURRENT_USER, RUN, RUN_NAME, &command)
        }
        false if registry::read_string(HKEY_CURRENT_USER, RUN, RUN_NAME).is_some() => {
            registry::delete_value(HKEY_CURRENT_USER, RUN, RUN_NAME)
        }
        false => Ok(()),
    }
}
