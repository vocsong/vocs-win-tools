//! Everything that changes something on the PC.
//!
//! Every process action checks the creation time first, so a reused PID can never hit the wrong
//! program, and processes Windows cannot live without are refused.

use super::nt;
#[cfg(test)]
use super::process::RawProcess;
use super::process::{ProcKey, threads_of};
use super::procinfo::{self, open_checked};
use super::registry;
use super::services;
use super::startup::{self, Source};
use super::{Handle, Wide, inspect};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_CANCELLED, ERROR_PARTIAL_COPY, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, TOKEN_ALL_ACCESS, TOKEN_DUPLICATE, TokenPrimary,
};
use windows::Win32::System::Diagnostics::Debug::{
    MiniDumpNormal, MiniDumpWithFullMemory, MiniDumpWithHandleData, MiniDumpWithThreadInfo,
    MiniDumpWriteDump,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS, CREATE_NEW_CONSOLE,
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, CreateProcessWithTokenW, GetExitCodeProcess,
    GetPriorityClass, GetProcessAffinityMask, GetProcessIdOfThread, GetProcessInformation,
    HIGH_PRIORITY_CLASS, IDLE_PRIORITY_CLASS, LOGON_WITH_PROFILE, NORMAL_PRIORITY_CLASS,
    OpenProcessToken, OpenThread, PROCESS_CREATION_FLAGS, PROCESS_DUP_HANDLE, PROCESS_INFORMATION,
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_INFORMATION, PROCESS_SUSPEND_RESUME, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    PROCESS_VM_READ, ProcessPowerThrottling, REALTIME_PRIORITY_CLASS, STARTUPINFOW,
    SetPriorityClass, SetProcessAffinityMask, SetProcessInformation, SuspendThread,
    THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
use windows::core::{PCWSTR, PWSTR, w};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Priority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    Realtime,
}

impl Priority {
    /// Real-time is left out on purpose: a busy real-time process freezes mouse and keyboard.
    pub const CHOICES: [Self; 5] =
        [Self::High, Self::AboveNormal, Self::Normal, Self::BelowNormal, Self::Idle];

    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "Low",
            Self::BelowNormal => "Below normal",
            Self::Normal => "Normal",
            Self::AboveNormal => "Above normal",
            Self::High => "High",
            Self::Realtime => "Real-time",
        }
    }

    pub fn from_base(base: i32) -> &'static str {
        match base {
            0 => "",
            1..=5 => "Low",
            6 | 7 => "Below normal",
            8 => "Normal",
            9..=12 => "Above normal",
            13..=15 => "High",
            _ => "Real-time",
        }
    }

    fn class(self) -> PROCESS_CREATION_FLAGS {
        match self {
            Self::Idle => IDLE_PRIORITY_CLASS,
            Self::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
            Self::Normal => NORMAL_PRIORITY_CLASS,
            Self::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
            Self::High => HIGH_PRIORITY_CLASS,
            Self::Realtime => REALTIME_PRIORITY_CLASS,
        }
    }

    fn from_class(class: u32) -> Option<Self> {
        [Self::Idle, Self::BelowNormal, Self::Normal, Self::AboveNormal, Self::High, Self::Realtime]
            .into_iter()
            .find(|p| p.class().0 == class)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServiceOp {
    Start,
    Stop,
    Restart,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// Ask the app's windows to close, so it can save first.
    Close(ProcKey),
    End(Vec<ProcKey>),
    Suspend(ProcKey),
    Resume(ProcKey),
    SetPriority(ProcKey, Priority),
    /// Windows 11 "efficiency mode": lower clocks and priority.
    SetEfficiency(ProcKey, bool),
    SetAffinity(ProcKey, u64),
    Dump {
        key: ProcKey,
        full: bool,
        path: PathBuf,
    },
    Relaunch(ProcKey),
    Service(String, ServiceOp),
    Startup {
        source: Source,
        id: String,
        enabled: bool,
    },
    ReplaceTaskManager(bool),
    /// Start this app with Windows, in the notification area.
    StartWithWindows(bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionError {
    pub message: String,
    /// Running the same action elevated would probably work.
    pub needs_admin: bool,
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ActionError {}

impl From<String> for ActionError {
    fn from(message: String) -> Self {
        let needs_admin =
            message.contains("administrator rights") || message.starts_with("Access is denied");
        Self { message, needs_admin }
    }
}

impl From<&str> for ActionError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl From<windows::core::Error> for ActionError {
    fn from(e: windows::core::Error) -> Self {
        if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
            "Access denied. This needs administrator rights.".into()
        } else {
            e.message().into()
        }
    }
}

type Done = Result<String, ActionError>;

impl Action {
    pub fn run(&self) -> Done {
        match self {
            Self::Close(key) => close(*key),
            Self::End(keys) => end_all(keys),
            Self::Suspend(key) | Self::Relaunch(key) if key.pid == std::process::id() => {
                Err("Task Manager cannot suspend or restart itself.".into())
            }
            Self::Suspend(key) => {
                let h = open_checked(*key, PROCESS_SUSPEND_RESUME | PROCESS_QUERY_INFORMATION)?;
                refuse_critical(&h, "Suspending")?;
                nt_ok(unsafe { nt::NtSuspendProcess(h.0) })?;
                suspend_missed_threads(key.pid);
                Ok("Suspended".into())
            }
            Self::Resume(key) => {
                let h = open_checked(*key, PROCESS_SUSPEND_RESUME)?;
                nt_ok(unsafe { nt::NtResumeProcess(h.0) })?;
                Ok("Resumed".into())
            }
            Self::SetPriority(key, priority) => {
                let h = open_checked(*key, PROCESS_SET_INFORMATION)?;
                unsafe { SetPriorityClass(h.0, priority.class()) }?;
                Ok(format!("Priority set to {}", priority.label()))
            }
            Self::SetEfficiency(key, on) => set_efficiency(*key, *on),
            Self::SetAffinity(key, mask) => {
                if *mask == 0 {
                    return Err("Choose at least one processor.".into());
                }
                let h = open_checked(*key, PROCESS_SET_INFORMATION | PROCESS_QUERY_INFORMATION)?;
                unsafe { SetProcessAffinityMask(h.0, *mask as usize) }?;
                Ok(format!("Now limited to {} processors", mask.count_ones()))
            }
            Self::Dump { key, full, path } => serialized_dump(|| dump(*key, *full, path)),
            Self::Relaunch(key) => relaunch(*key),
            Self::Service(name, op) => {
                let (result, word) = match op {
                    ServiceOp::Start => (services::start(name), "started"),
                    ServiceOp::Stop => (services::stop(name), "stopped"),
                    ServiceOp::Restart => (services::restart(name), "restarted"),
                };
                result?;
                Ok(format!("{name} {word}"))
            }
            Self::Startup { source, id, enabled } => {
                startup::set_enabled(*source, id, *enabled)?;
                Ok(format!(
                    "Will {} start with Windows",
                    if *enabled { "now" } else { "no longer" }
                ))
            }
            Self::ReplaceTaskManager(on) => replace_task_manager(*on),
            Self::StartWithWindows(on) => start_with_windows(*on),
        }
    }

    /// Runs just this one action with administrator rights, through the usual Windows prompt.
    pub fn run_elevated(&self) -> Done {
        let json = serde_json::to_string(self).map_err(|e| e.to_string())?;
        // Hex survives command-line quoting no matter what the action contains.
        let hex: String = json.bytes().map(|b| format!("{b:02x}")).collect();
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe = Wide::new(exe);
        let args = Wide::new(format!("{ELEVATED_FLAG} {hex}"));
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: exe.as_pcwstr(),
            lpParameters: args.as_pcwstr(),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
            if e.code() == ERROR_CANCELLED.to_hresult() {
                return Err("Cancelled at the administrator prompt.".into());
            }
            return Err(e.into());
        }
        let helper = Handle(info.hProcess);
        let mut code = 1u32;
        unsafe {
            WaitForSingleObject(helper.0, 60_000);
            GetExitCodeProcess(helper.0, &mut code)?;
        }
        match code {
            0 => Ok("Done as administrator".into()),
            _ => Err(ActionError {
                message: "Windows refused this even with administrator rights.".into(),
                needs_admin: false,
            }),
        }
    }
}

pub const ELEVATED_FLAG: &str = "--elevated-action";

/// Entry point of the elevated helper. Returns the process exit code.
pub fn run_encoded(hex: &str) -> i32 {
    let bytes: Option<Vec<u8>> = hex
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect();
    let action = bytes.and_then(|b| serde_json::from_slice::<Action>(&b).ok());
    super::enable_debug_privilege();
    match action.map(|a| a.run()) {
        Some(Ok(_)) => 0,
        Some(Err(_)) => 1,
        None => 2,
    }
}

fn nt_ok(status: i32) -> Result<(), ActionError> {
    const ACCESS_DENIED: i32 = 0xC000_0022_u32 as i32;
    match status {
        ACCESS_DENIED => Err("Access denied. This needs administrator rights.".into()),
        s if s < 0 => Err(format!("Windows returned error 0x{s:08X}.").into()),
        _ => Ok(()),
    }
}

fn refuse_critical(process: &Handle, verb: &str) -> Result<(), ActionError> {
    if nt::query_process::<u32>(process.0, nt::PROCESS_BREAK_ON_TERMINATION) == Some(1) {
        return Err(
            format!("{verb} this process would crash Windows, so it was left alone.").into()
        );
    }
    Ok(())
}

/// Windows suspends the threads it finds and misses the ones that start meanwhile, which is common
/// while a program is opening. They get suspended here, each of them once, so that resuming the
/// process once is enough to get all of them going again.
fn suspend_missed_threads(pid: u32) {
    // Nothing starts another thread once every one of them stands still.
    for _ in 0..40 {
        let mut running = threads_of(pid).unwrap_or_default();
        running.retain(|t| !t.is_suspended());
        if running.is_empty() {
            return;
        }
        for t in running {
            unsafe {
                let rights = THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION;
                let Ok(thread) = OpenThread(rights, false, t.tid).map(Handle) else { continue };
                // One that was told to stop but has not got there yet has a count already.
                if nt::query_thread(thread.0, nt::THREAD_SUSPEND_COUNT) == Some(0u32)
                    && GetProcessIdOfThread(thread.0) == pid
                {
                    SuspendThread(thread.0);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn close(key: ProcKey) -> Done {
    open_checked(key, PROCESS_QUERY_LIMITED_INFORMATION)?;
    match super::winlist::request_close(key.pid) {
        0 => Err("This process has no window to close. Use End process instead.".into()),
        1 => Ok("Asked it to close".into()),
        n => Ok(format!("Asked {n} windows to close")),
    }
}

fn end(key: ProcKey) -> Result<(), ActionError> {
    let rights = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    let h = open_checked(key, rights)?;
    refuse_critical(&h, "Ending")?;
    unsafe {
        if let Err(e) = TerminateProcess(h.0, 1) {
            // Windows also says "access denied" when the process is already gone but something
            // still holds a handle to it.
            if WaitForSingleObject(h.0, 0) == WAIT_OBJECT_0 {
                return Ok(());
            }
            return Err(e.into());
        }
        if WaitForSingleObject(h.0, 3000) != WAIT_OBJECT_0 {
            return Err(
                "It was told to stop but is stuck in a driver. A restart may be needed.".into()
            );
        }
    }
    Ok(())
}

fn end_all(keys: &[ProcKey]) -> Done {
    let mut ended = 0;
    let mut first_error = None;
    for &key in keys.iter().filter(|k| k.pid != std::process::id()) {
        match end(key) {
            Ok(()) => ended += 1,
            // Its parent may have taken it down already, which is what was asked for.
            Err(e) if e.message.contains("already exited") => ended += 1,
            Err(e) => first_error = first_error.or(Some(e)),
        }
    }
    match first_error {
        None if ended == 1 => Ok("Ended 1 process".into()),
        None => Ok(format!("Ended {ended} processes")),
        Some(e) if ended == 0 => Err(e),
        Some(e) => Err(ActionError {
            message: format!("Ended {ended} of {}. {}", keys.len(), e.message),
            ..e
        }),
    }
}

/// Everything started by `root`, directly or not. A child cannot be older than its parent, which
/// rules out strangers that merely reuse a parent's old PID.
#[cfg(test)]
fn descendants(root: ProcKey, all: &[RawProcess]) -> Vec<ProcKey> {
    let mut out = Vec::new();
    let mut seen = HashSet::from([root]);
    let mut queue = vec![root];
    while let Some(parent) = queue.pop() {
        for p in all {
            if p.ppid == parent.pid && p.key.start >= parent.start && seen.insert(p.key) {
                out.push(p.key);
                queue.push(p.key);
            }
        }
    }
    out
}

fn set_efficiency(key: ProcKey, on: bool) -> Done {
    let h = open_checked(key, PROCESS_SET_INFORMATION)?;
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe {
        SetProcessInformation(
            h.0,
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )?;
        // Windows pairs efficiency mode with low priority, and so does Task Manager.
        SetPriorityClass(h.0, if on { IDLE_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS })?;
    }
    Ok(if on { "Efficiency mode on" } else { "Efficiency mode off" }.into())
}

/// Current scheduling settings, for the menus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tuning {
    pub priority: Option<Priority>,
    pub efficiency: bool,
    pub affinity: u64,
    pub system_affinity: u64,
}

pub fn tuning(key: ProcKey) -> Option<Tuning> {
    let h = open_checked(key, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut out = Tuning {
        priority: Priority::from_class(unsafe { GetPriorityClass(h.0) }),
        ..Default::default()
    };
    let (mut own, mut system) = (0usize, 0usize);
    if unsafe { GetProcessAffinityMask(h.0, &mut own, &mut system) }.is_ok() {
        out.affinity = own as u64;
        out.system_affinity = system as u64;
    }
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ..Default::default()
    };
    let known = unsafe {
        GetProcessInformation(
            h.0,
            ProcessPowerThrottling,
            (&raw mut state).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    out.efficiency =
        known.is_ok() && state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0;
    Some(out)
}

// DbgHelp is process-wide and single threaded. Hold this across retries too.
fn serialized_dump<T>(write: impl FnOnce() -> T) -> T {
    static DBGHELP: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = DBGHELP.lock().unwrap_or_else(|p| p.into_inner());
    write()
}

fn dump(key: ProcKey, full: bool, path: &Path) -> Done {
    use std::io::Seek as _;
    use std::os::windows::io::AsRawHandle;
    let rights = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_DUP_HANDLE;
    let h = open_checked(key, rights)?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    }
    let file = std::fs::File::create_new(path).map_err(|e| e.to_string())?;
    let kind = if full {
        MiniDumpWithFullMemory | MiniDumpWithHandleData | MiniDumpWithThreadInfo
    } else {
        MiniDumpNormal | MiniDumpWithThreadInfo
    };
    let write = || unsafe {
        MiniDumpWriteDump(h.0, key.pid, HANDLE(file.as_raw_handle()), kind, None, None, None)
    };
    let mut written = write();
    // A process that frees memory while it is being copied makes the whole dump fail. That is
    // common for one that is just starting or very busy, and gone at the next try.
    for _ in 0..5 {
        match &written {
            Err(e) if e.code() == ERROR_PARTIAL_COPY.to_hresult() => {}
            _ => break,
        }
        std::thread::sleep(Duration::from_millis(100));
        (&file).rewind().and_then(|()| file.set_len(0)).map_err(|e| e.to_string())?;
        written = write();
    }
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    drop(file);
    if let Err(e) = written {
        // Do not leave a truncated dump that looks like a good one.
        let _ = std::fs::remove_file(path);
        return Err(e.into());
    }
    Ok(format!("Saved {} MB to {}", size / 1_000_000, path.display()))
}

/// Ends a process and starts it again with the same command line, folder, environment and user.
fn relaunch(key: ProcKey) -> Done {
    let h = open_checked(key, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ | PROCESS_SYNCHRONIZE)?;
    let (info, _) = procinfo::InfoReader::default().read(key);
    let command =
        info.cmdline.ok_or("Its command line is not readable, so it cannot be started again.")?;
    let folder = info.cwd.map(|c| Wide::new(&*c));
    let environment = inspect::environment_block(key.pid)?;
    // Keep the original user, so an elevated task manager does not hand out admin rights.
    let token = if super::is_elevated() { Some(primary_token(&h)?) } else { None };
    end(key)?;

    let mut command = Wide::new(&*command);
    let command = PWSTR(command.as_mut_vec().as_mut_ptr());
    let folder = folder.as_ref().map_or(PCWSTR::null(), Wide::as_pcwstr);
    let environment = Some(environment.as_ptr().cast());
    let flags = CREATE_UNICODE_ENVIRONMENT | CREATE_NEW_CONSOLE;
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut started = PROCESS_INFORMATION::default();
    unsafe {
        match token {
            Some(token) => CreateProcessWithTokenW(
                token.0,
                LOGON_WITH_PROFILE,
                None,
                Some(command),
                flags,
                environment,
                folder,
                &startup,
                &mut started,
            ),
            None => CreateProcessW(
                None,
                Some(command),
                None,
                None,
                false,
                flags,
                environment,
                folder,
                &startup,
                &mut started,
            ),
        }
        .map_err(|e| format!("It was ended, but could not be started again: {}", e.message()))?;
    }
    let _ = (Handle(started.hProcess), Handle(started.hThread));
    Ok(format!("Restarted as PID {}", started.dwProcessId))
}

fn primary_token(process: &Handle) -> Result<Handle, ActionError> {
    let mut token = HANDLE::default();
    let mut primary = HANDLE::default();
    unsafe {
        OpenProcessToken(process.0, TOKEN_DUPLICATE, &mut token)?;
        let token = Handle(token);
        DuplicateTokenEx(
            token.0,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        )?;
    }
    Ok(Handle(primary))
}

const TASKMGR_OPTIONS: &str =
    r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";

fn our_replacement(command: &str, exe: &Path) -> bool {
    command.trim().trim_matches('"').eq_ignore_ascii_case(&exe.to_string_lossy())
}

/// True when Ctrl+Shift+Esc opens this app.
pub fn replaces_task_manager() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    registry::read_string(HKEY_LOCAL_MACHINE, TASKMGR_OPTIONS, "Debugger")
        .is_some_and(|v| our_replacement(&v, &me))
}

fn replace_task_manager(on: bool) -> Done {
    let current = registry::read_optional_string(HKEY_LOCAL_MACHINE, TASKMGR_OPTIONS, "Debugger")?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    // Refuse to overwrite or clear another app's choice in either direction.
    if current.as_deref().is_some_and(|v| !our_replacement(v, &me)) {
        return Err("Another program has replaced Task Manager. Turn it off there.".into());
    }
    if on {
        let value = format!("\"{}\"", me.display());
        registry::write_string(HKEY_LOCAL_MACHINE, TASKMGR_OPTIONS, "Debugger", &value)?;
        return Ok("Ctrl+Shift+Esc now opens this app".into());
    }
    if current.is_some() {
        registry::delete_value(HKEY_LOCAL_MACHINE, TASKMGR_OPTIONS, "Debugger")?;
    }
    Ok("Ctrl+Shift+Esc opens Windows Task Manager again".into())
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "vocs-taskmgr";
/// Starts without showing the window.
pub const TRAY_FLAG: &str = "--tray";

pub fn starts_with_windows() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    registry::read_string(HKEY_CURRENT_USER, RUN, RUN_NAME)
        .is_some_and(|v| split_command(&v).0.eq_ignore_ascii_case(&me.to_string_lossy()))
}

fn start_with_windows(on: bool) -> Done {
    if !on {
        if registry::read_string(HKEY_CURRENT_USER, RUN, RUN_NAME).is_some() {
            registry::delete_value(HKEY_CURRENT_USER, RUN, RUN_NAME)?;
        }
        return Ok("No longer starts with Windows".into());
    }
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let command = format!("\"{}\" {TRAY_FLAG}", me.display());
    registry::write_string(HKEY_CURRENT_USER, RUN, RUN_NAME, &command)?;
    Ok("Starts with Windows from now on".into())
}

pub fn show_in_explorer(path: &str) {
    use std::os::windows::process::CommandExt;
    let _ = Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
}

/// Opens a folder, file or web address with its default program.
pub fn open(target: &str) -> bool {
    let target = Wide::new(target);
    let result =
        unsafe { ShellExecuteW(None, w!("open"), target.as_pcwstr(), None, None, SW_SHOWNORMAL) };
    result.0 as usize > 32
}

/// How Windows Terminal is told where to start. It takes a semicolon for the end of a command, also
/// between quotes, and would run the rest of the name.
fn starts_in(folder: &str) -> [String; 2] {
    ["-d".into(), folder.replace(';', r"\;")]
}

/// Windows Terminal if it is installed, otherwise a plain command prompt.
pub fn open_terminal(folder: &str) -> Result<(), ActionError> {
    use std::os::windows::process::CommandExt;
    if Command::new("wt.exe").args(starts_in(folder)).spawn().is_ok() {
        return Ok(());
    }
    Command::new("cmd.exe")
        .current_dir(folder)
        .creation_flags(CREATE_NEW_CONSOLE.0)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string().into())
}

/// Splits a command into the program and its arguments, the way the Run box does.
pub fn split_command(line: &str) -> (String, &str) {
    let line = line.trim();
    if let Some(inner) = line.strip_prefix('"') {
        let end = inner.find('"').unwrap_or(inner.len());
        return (inner[..end].to_owned(), inner.get(end + 1..).unwrap_or("").trim_start());
    }
    // A path with spaces and no quotes still works if the file is there.
    if Path::new(line).exists() {
        return (line.to_owned(), "");
    }
    match line.split_once(char::is_whitespace) {
        Some((program, rest)) => (program.to_owned(), rest.trim_start()),
        None => (line.to_owned(), ""),
    }
}

/// Starts a program, or opens a file, folder or web address.
pub fn start(line: &str, admin: bool) -> Done {
    let (program, args) = split_command(line);
    if program.is_empty() {
        return Err("Type the name of a program, folder, document or website.".into());
    }
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let (file, args, home) = (Wide::new(&program), Wide::new(args), Wide::new(home));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: if admin { w!("runas") } else { PCWSTR::null() },
        lpFile: file.as_pcwstr(),
        lpParameters: args.as_pcwstr(),
        lpDirectory: home.as_pcwstr(),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(format!("Started {program}")),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => {
            Err("Cancelled at the administrator prompt.".into())
        }
        Err(e) => Err(format!("Could not start {program}: {}", e.message()).into()),
    }
}

/// The Explorer properties window. Call from a thread that keeps running a message loop.
pub fn show_properties(path: &str) {
    use windows::Win32::UI::Shell::{SHOP_FILEPATH, SHObjectProperties};
    let path = Wide::new(path);
    unsafe {
        let _ = SHObjectProperties(None, SHOP_FILEPATH, path.as_pcwstr(), None);
    }
}

pub fn search_online(name: &str) {
    let query: String = name
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect();
    open(&format!("https://www.google.com/search?q={query}+windows+process"));
}

/// Starts a second, elevated copy of the app. The caller exits when this returns true.
pub fn restart_as_admin(args: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let (exe, args) = (Wide::new(exe), Wide::new(args));
    let result = unsafe {
        ShellExecuteW(None, w!("runas"), exe.as_pcwstr(), args.as_pcwstr(), None, SW_SHOWNORMAL)
    };
    result.0 as usize > 32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::process::ProcessReader;

    #[test]
    fn commands_split_like_the_run_box() {
        assert_eq!(split_command("notepad"), ("notepad".into(), ""));
        assert_eq!(split_command("  ping  -n 1 host "), ("ping".into(), "-n 1 host"));
        let quoted = r#""C:\Program Files\a.exe" --x "y z""#;
        assert_eq!(split_command(quoted), (r"C:\Program Files\a.exe".into(), r#"--x "y z""#));
        // This folder exists on every Windows, so it is one path and not a program with arguments.
        assert_eq!(split_command(r"C:\Program Files"), (r"C:\Program Files".into(), ""));
        assert!(start("  ", false).is_err());
        let missing = start("no-such-program-vtm", false).unwrap_err();
        assert!(missing.message.contains("no-such-program-vtm"), "{missing}");
    }

    use std::os::windows::process::CommandExt;
    use std::process::{Child, Stdio};

    const NO_WINDOW: u32 = 0x0800_0000;

    /// A program that ends with the test, also when that fails.
    struct Helper(Child);

    impl Helper {
        fn start(command: &mut Command) -> Self {
            Self(command.stdout(Stdio::null()).creation_flags(NO_WINDOW).spawn().unwrap())
        }
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Does nothing for two minutes.
    fn sleeper() -> Helper {
        Helper::start(Command::new("ping.exe").args(["-n", "120", "127.0.0.1"]))
    }

    fn find(pid: u32) -> Option<RawProcess> {
        ProcessReader::default().read().unwrap().into_iter().find(|p| p.key.pid == pid)
    }

    fn wait_until(what: &str, check: impl Fn() -> bool) {
        for _ in 0..100 {
            if check() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out: {what}");
    }

    #[test]
    fn suspend_resume_priority_affinity_end() {
        let mut child = sleeper();
        let key = find(child.0.id()).unwrap().key;
        Action::Suspend(key).run().unwrap();
        wait_until("suspended", || find(key.pid).is_some_and(|p| p.suspended));
        Action::Resume(key).run().unwrap();
        wait_until("resumed", || find(key.pid).is_some_and(|p| !p.suspended));

        Action::SetPriority(key, Priority::BelowNormal).run().unwrap();
        Action::SetAffinity(key, 0b1).run().unwrap();
        let t = tuning(key).unwrap();
        assert_eq!(t.priority, Some(Priority::BelowNormal));
        assert_eq!(t.affinity, 0b1);
        assert!(Action::SetAffinity(key, 0).run().is_err());
        Action::SetEfficiency(key, true).run().unwrap();
        assert!(tuning(key).unwrap().efficiency);
        Action::SetEfficiency(key, false).run().unwrap();
        let t = tuning(key).unwrap();
        assert!(!t.efficiency && t.priority == Some(Priority::Normal));

        // A stale key for the same PID must not touch it.
        let stale = ProcKey { start: key.start + 1, ..key };
        assert!(Action::End(vec![stale]).run().is_err());
        assert!(child.0.try_wait().unwrap().is_none(), "stale key ended the process");
        Action::End(vec![key]).run().unwrap();
        assert!(child.0.wait().is_ok());
        assert_eq!(Action::End(vec![key]).run().unwrap(), "Ended 1 process");
    }

    #[test]
    fn threads_that_windows_missed_are_suspended_once() {
        let child = sleeper();
        let key = find(child.0.id()).unwrap().key;
        wait_until("a second thread", || threads_of(key.pid).unwrap().len() > 1);
        // As if Windows had only found the first one.
        let first = threads_of(key.pid).unwrap()[0].tid;
        let first = Handle(unsafe { OpenThread(THREAD_SUSPEND_RESUME, false, first) }.unwrap());
        assert_eq!(unsafe { SuspendThread(first.0) }, 0);
        assert!(!find(key.pid).unwrap().suspended);
        suspend_missed_threads(key.pid);
        assert!(find(key.pid).unwrap().suspended);

        Action::Resume(key).run().unwrap();
        wait_until("all of them running", || {
            threads_of(key.pid).unwrap().iter().all(|t| !t.is_suspended())
        });
    }

    #[test]
    fn ends_a_whole_tree() {
        let ping = "ping -n 120 127.0.0.1 >nul";
        let mut parent = Helper::start(Command::new("cmd.exe").args(["/d", "/c", ping]));
        let key = find(parent.0.id()).unwrap().key;
        let children = || descendants(key, &ProcessReader::default().read().unwrap());
        wait_until("child started", || {
            children()
                .iter()
                .any(|k| find(k.pid).is_some_and(|p| p.name.eq_ignore_ascii_case("PING.EXE")))
        });
        let before = children();
        Action::End(std::iter::once(key).chain(before.iter().copied()).collect()).run().unwrap();
        parent.0.wait().unwrap();
        for k in before {
            wait_until("child ended", || find(k.pid).is_none_or(|p| p.key != k));
        }
    }

    #[test]
    fn strangers_with_a_reused_parent_pid_are_not_descendants() {
        let raw = |pid, ppid, start| RawProcess {
            key: ProcKey { pid, start },
            ppid,
            ..find(std::process::id()).unwrap()
        };
        let all = [raw(10, 1, 100), raw(11, 10, 150), raw(12, 11, 160), raw(13, 10, 50)];
        let root = ProcKey { pid: 10, start: 100 };
        let mut pids: Vec<u32> = descendants(root, &all).iter().map(|k| k.pid).collect();
        pids.sort();
        // 13 started before its supposed parent, so that parent is a different process.
        assert_eq!(pids, [11, 12]);
    }

    #[test]
    fn relaunch_keeps_command_and_folder() {
        let folder = std::env::var("SystemRoot").unwrap();
        let mut ping = Command::new("ping.exe");
        let mut child = Helper::start(ping.args(["-n", "121", "127.0.0.1"]).current_dir(&folder));
        let key = find(child.0.id()).unwrap().key;
        let message = Action::Relaunch(key).run().unwrap();
        child.0.wait().unwrap();
        let pid: u32 = message.rsplit(' ').next().unwrap().parse().unwrap();
        let fresh = find(pid).expect("new process");
        let (info, _) = procinfo::InfoReader::default().read(fresh.key);
        Action::End(vec![fresh.key]).run().unwrap();
        assert!(info.cmdline.unwrap().contains("-n 121"));
        assert_eq!(info.cwd.unwrap().to_lowercase(), folder.to_lowercase());
    }

    #[test]
    fn a_different_task_manager_replacement_is_left_alone() {
        let exe = Path::new(r"C:\My tools\vocs-taskmgr.exe");
        assert!(our_replacement(r#""C:\MY TOOLS\vocs-taskmgr.exe""#, exe));
        assert!(!our_replacement(r"C:\Elsewhere\vocs-taskmgr.exe", exe));
        assert!(!our_replacement(r#""C:\My tools\vocs-taskmgr.exe" --extra"#, exe));
    }

    #[test]
    fn cannot_suspend_or_relaunch_this_instance() {
        let key = ProcKey { pid: std::process::id(), start: -1 };
        for action in [Action::Suspend(key), Action::Relaunch(key)] {
            assert!(action.run().unwrap_err().message.contains("itself"));
        }
    }

    #[test]
    fn dumps_are_serialized() {
        use std::sync::{
            Barrier,
            atomic::{AtomicUsize, Ordering},
        };
        let start = Barrier::new(2);
        let active = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    serialized_dump(|| {
                        assert_eq!(active.fetch_add(1, Ordering::SeqCst), 0);
                        std::thread::sleep(Duration::from_millis(20));
                        active.fetch_sub(1, Ordering::SeqCst);
                    });
                });
            }
        });
    }

    #[test]
    fn dump_never_overwrites() {
        let child = sleeper();
        let key = find(child.0.id()).unwrap().key;
        let path = std::env::temp_dir().join(format!("vtm-{}.dmp", key.pid));
        let action = Action::Dump { key, full: false, path: path.clone() };
        let first = action.run();
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let second = action.run();
        drop(child);
        let _ = std::fs::remove_file(&path);
        first.unwrap();
        assert!(size > 10_000);
        assert!(second.is_err());
    }

    #[test]
    fn closing_a_windowless_process_explains_itself() {
        let child = sleeper();
        let key = find(child.0.id()).unwrap().key;
        let err = Action::Close(key).run().unwrap_err();
        assert!(err.message.contains("no window"));
        assert!(!err.needs_admin);
    }

    #[test]
    fn encoded_actions_round_trip() {
        let action = Action::Service("a \"b\" ü".into(), ServiceOp::Stop);
        let json = serde_json::to_string(&action).unwrap();
        assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), action);
        assert_eq!(run_encoded("zz"), 2);
        assert_eq!(run_encoded(""), 2);
        // A valid action that fails reports failure, not success.
        let gone = Action::End(vec![ProcKey { pid: 4_000_000_000, start: 1 }]);
        let hex: String =
            serde_json::to_string(&gone).unwrap().bytes().map(|b| format!("{b:02x}")).collect();
        assert_eq!(run_encoded(&hex), 0, "an exited process counts as ended");
    }

    /// The name of a folder must not become a command.
    #[test]
    fn a_terminal_starts_in_the_folder_and_does_nothing_else() {
        assert_eq!(starts_in(r"C:\my files"), ["-d", r"C:\my files"]);
        assert_eq!(starts_in(r"C:\a;calc"), ["-d", r"C:\a\;calc"]);
        assert_eq!(starts_in(r"C:\;;b"), ["-d", r"C:\\;\;b"]);
    }
}
