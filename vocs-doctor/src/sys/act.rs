//! Carries out what somebody has said yes to, and shows the output while it runs.
//!
//! What needs administrator rights runs in a second copy of this program, which does that one thing
//! and ends. It only takes the actions this app knows, and checks them before it does anything.

use super::{Handle, Wide, autostart, clean, is_elevated, registry, services};
use crate::model::cleanup::{Freed, Plan};
use crate::model::fix::Action;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateEventW, INFINITE, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

/// Starts a copy of this program for one action: the flag, the action, and the name of the line
/// between the two copies.
pub const HELPER_FLAG: &str = "--act";

/// The line between this copy and the one with administrator rights. A pipe carries the output one
/// way, and an event says stop the other way: with both in one pipe, waiting for the word to stop
/// would keep the output from going out.
struct Line(String);

impl Line {
    fn new() -> Self {
        use std::hash::{BuildHasher, Hasher, RandomState};
        // Different every time, and not to be guessed.
        let random = RandomState::new().build_hasher().finish();
        Self(format!("{}-{random:016x}", std::process::id()))
    }

    /// Only names this app makes up itself, so that no other pipe can be written to.
    fn named(name: &str) -> Option<Self> {
        let plain = name.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
        (plain && (10..40).contains(&name.len())).then(|| Self(name.to_owned()))
    }

    fn pipe(&self) -> String {
        format!(r"\\.\pipe\vocs-doctor-{}", self.0)
    }

    fn event(&self) -> Wide {
        Wide::new(format!(r"Local\vocs-doctor-{}", self.0))
    }

    /// The end that listens.
    fn listen(&self) -> Result<Handle, String> {
        let name = Wide::new(self.pipe());
        // Fails if somebody else has made a pipe of this name.
        let access = PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED;
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let pipe =
            unsafe { CreateNamedPipeW(name.as_pcwstr(), access, mode, 1, 4096, 4096, 0, None) };
        if pipe.is_invalid() {
            return Err("Could not talk to a copy with administrator rights.".into());
        }
        Ok(Handle(pipe))
    }
}

/// What somebody who watches gets to see. Both sides hold it.
#[derive(Clone, Default)]
pub struct Watched(Arc<Inner>);

#[derive(Default)]
struct Inner {
    lines: Mutex<Vec<String>>,
    /// The last line was a progress bar, which the next one replaces.
    passing: AtomicBool,
    stop: AtomicBool,
    done: Mutex<Option<Result<String, String>>>,
    /// How much room it gave, in bytes.
    freed: AtomicU64,
    /// Files that are in the recycle bin now.
    moved: Mutex<Vec<String>>,
}

impl Watched {
    /// One that nobody works on, and that has said this already.
    #[cfg(test)]
    pub fn saying(lines: &[&str]) -> Self {
        let watched = Self::default();
        lines.iter().for_each(|line| watched.say(line, false));
        watched
    }

    /// Ends it, as if the work were done.
    #[cfg(test)]
    pub fn end(&self, result: Result<String, String>) {
        *self.0.done.lock().unwrap() = Some(result);
    }

    /// The same, after it gave this much room.
    #[cfg(test)]
    pub fn end_with(&self, freed: u64, result: Result<String, String>) {
        self.0.freed.store(freed, Ordering::Relaxed);
        self.end(result);
    }

    pub fn lines(&self) -> Vec<String> {
        self.0.lines.lock().unwrap().clone()
    }

    pub fn stop(&self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopping(&self) -> bool {
        self.0.stop.load(Ordering::Relaxed)
    }

    /// How it ended, once it has.
    pub fn done(&self) -> Option<Result<String, String>> {
        self.0.done.lock().unwrap().clone()
    }

    pub fn has_moved(&self, file: &str) -> bool {
        self.0.moved.lock().unwrap().iter().any(|f| f == file)
    }

    pub fn freed(&self) -> u64 {
        self.0.freed.load(Ordering::Relaxed)
    }

    fn say(&self, line: &str, passing: bool) {
        const MOST: usize = 2000;
        let mut lines = self.0.lines.lock().unwrap();
        if self.0.passing.swap(passing, Ordering::Relaxed) {
            lines.pop();
        }
        if lines.len() < MOST {
            lines.push(line.to_owned());
        }
    }

    /// How far it is, taken from the last line that says so.
    pub fn percent(&self) -> Option<f32> {
        self.0.lines.lock().unwrap().iter().rev().take(3).find_map(|line| percent_in(line))
    }
}

/// `[===   20.5%   ]` or `Verification 20% complete.`
fn percent_in(line: &str) -> Option<f32> {
    let (before, _) = line.split_once('%')?;
    let start = before
        .trim_end()
        .rfind(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .map_or(0, |i| i + 1);
    let number = before.get(start..)?.trim().replace(',', ".");
    number.parse::<f32>().ok().filter(|p| (0.0..=100.0).contains(p))
}

/// Does it in the background. `wake` is called whenever there is something new to see.
pub fn start(action: Action, wake: impl Fn() + Send + Sync + 'static) -> Watched {
    let watched = Watched::default();
    let own = watched.clone();
    std::thread::spawn(move || {
        // A scan can take hours.
        let _awake = action.takes_long().then(super::power::Awake::keep);
        let work = std::panic::AssertUnwindSafe(|| {
            if let Action::CleanUp(plan) = &action {
                clean_up(plan, &own, &wake)
            } else if action.needs_admin() && !is_elevated() {
                through_helper(&action, &own, &wake)
            } else {
                perform(&action, &|line, passing| {
                    own.say(line, passing);
                    wake();
                    !own.is_stopping()
                })
            }
        });
        let result = std::panic::catch_unwind(work)
            .unwrap_or_else(|_| Err("Something went wrong in this app.".into()));
        *own.0.done.lock().unwrap() = Some(result);
        wake();
    });
    watched
}

/// What belongs to the PC goes through a copy with administrator rights, and everything else does
/// not. Whoever says no to that copy keeps all of it.
fn clean_up(plan: &Plan, watched: &Watched, wake: &(dyn Fn() + Sync)) -> Result<String, String> {
    if !plan.is_sound() {
        return Err("This is not something this app would do.".into());
    }
    let (machine, own) = plan.split();
    let (first, rest) = match machine.spots.is_empty() || is_elevated() {
        true => (Freed::default(), plan),
        false => {
            let code = through_helper(&Action::CleanUp(machine), watched, wake)?;
            (Freed::from_code(&code).unwrap_or_default(), &own)
        }
    };
    let mut freed = first;
    if !first.stopped && rest.is_sound() {
        let tell = |line: &str, passing: bool| {
            watched.say(line, passing);
            wake();
            !watched.is_stopping()
        };
        let mut moved = Vec::new();
        freed = first.plus(clean::run(rest, first.bytes, &tell, &mut moved));
        *watched.0.moved.lock().unwrap() = moved;
    }
    watched.0.freed.store(freed.bytes, Ordering::Relaxed);
    Ok(freed.sentence())
}

/// Hands over a line of output, and whether the next one replaces it. Says whether to go on.
type Tell<'a> = &'a dyn Fn(&str, bool) -> bool;

fn perform(action: &Action, tell: Tell<'_>) -> Result<String, String> {
    if !action.is_sound() {
        return Err("This is not something this app would do.".into());
    }
    match action {
        Action::Startup { source, id, enabled, .. } => {
            super::com();
            autostart::set_enabled(*source, id, *enabled)?;
        }
        Action::Proxy(on) => {
            let path = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
            registry::write_u32(registry::USER, path, "ProxyEnable", u32::from(*on))?;
        }
        Action::StartService { name, .. } => services::start(name)?,
        // Only the helper comes here, and only for what belongs to the PC.
        Action::CleanUp(plan) => {
            if !plan.only_for_everyone() {
                return Err("This is not something this app would do.".into());
            }
            return Ok(clean::run(plan, 0, tell, &mut Vec::new()).code());
        }
        _ => {
            for (program, args) in action.commands() {
                run(&program, &args, tell)?;
            }
        }
    }
    Ok(action.done())
}

/// Ends everything a program has started when it is dropped.
struct Job(Handle);

impl Job {
    fn new() -> Option<Self> {
        unsafe {
            let job = Self(Handle(CreateJobObjectW(None, PCWSTR::null()).ok()?));
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of_val(&limits) as u32;
            let kind = JobObjectExtendedLimitInformation;
            SetInformationJobObject(job.0.0, kind, (&raw const limits).cast(), size).ok()?;
            Some(job)
        }
    }
}

fn run(program: &str, args: &[String], tell: Tell<'_>) -> Result<(), String> {
    let name = program.rsplit('\\').next().unwrap_or(program);
    tell(&format!("> {name} {}", args.join(" ")), false);
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| format!("{name} could not be started: {e}"))?;
    let job = Job::new();
    if let Some(job) = &job {
        unsafe {
            let _ = AssignProcessToJobObject(job.0.0, HANDLE(child.as_raw_handle()));
        }
    }
    let errors = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut raw = Vec::new();
            let _ = pipe.read_to_end(&mut raw);
            decode(&raw)
        })
    });
    let mut stopped = false;
    if let Some(out) = child.stdout.take() {
        // Output that comes in bits must not keep a click on Stop waiting, so it is read elsewhere.
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = out;
            let mut chunk = [0u8; 4096];
            while let Ok(n @ 1..) = out.read(&mut chunk) {
                if send.send(chunk[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut lines = Lines::default();
        loop {
            match receive.recv_timeout(Duration::from_millis(200)) {
                Ok(raw) => {
                    for (line, passing) in lines.push(&raw) {
                        stopped |= !tell(&line, passing);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    // Nothing new, but somebody may have clicked on Stop.
                    stopped |= !tell("", true);
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if stopped {
                // Also ends a scan: the antivirus gives up as soon as its program is gone.
                drop(job);
                let _ = child.kill();
                let _ = child.wait();
                return Err("Stopped.".into());
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let errors = errors.and_then(|t| t.join().ok()).unwrap_or_default();
    for line in errors.lines().map(str::trim).filter(|l| !l.is_empty()) {
        tell(line, false);
    }
    match status.code() {
        Some(0) => Ok(()),
        // Tools of Windows say with these that all went well, and that a restart is needed.
        Some(3010 | 1641) => Ok(()),
        Some(code) => Err(explain(name, code as u32)),
        None => Err(format!("{name} was ended by something else.")),
    }
}

fn explain(program: &str, code: u32) -> String {
    match (program.to_lowercase().as_str(), code) {
        ("chkdsk.exe", 1) => "It found errors and repaired them.".into(),
        ("chkdsk.exe", 2 | 3) => {
            "It found errors that can only be repaired while Windows does not run. Restart Windows \
             for that."
                .into()
        }
        ("mpcmdrun.exe", 2) => {
            "The antivirus found something, or could not finish. Open Windows Security to see what."
                .into()
        }
        ("sfc.exe", 1) => {
            "It found damaged files, or could not finish. The last lines above say which.".into()
        }
        _ => format!("{program} ended with an error: {}", super::message(code)),
    }
}

/// Cuts output into lines. A line that ends with a carriage return is about to be replaced.
#[derive(Default)]
struct Lines {
    rest: Vec<u8>,
    /// `sfc` writes UTF-16. Everything else uses the code page of the console.
    wide: Option<bool>,
}

impl Lines {
    fn push(&mut self, raw: &[u8]) -> Vec<(String, bool)> {
        self.rest.extend_from_slice(raw);
        if self.wide.is_none() && self.rest.len() >= 2 {
            self.wide = Some(is_wide(&self.rest));
        }
        let step = if self.wide == Some(true) { 2 } else { 1 };
        let mut out = Vec::new();
        let mut begin = 0;
        let mut at = 0;
        while at + step <= self.rest.len() {
            let end = match step {
                2 if self.rest[at + 1] != 0 => 0,
                _ => self.rest[at],
            };
            if end == b'\n' || end == b'\r' {
                let line = decode(&self.rest[begin..at]);
                if !line.trim().is_empty() {
                    // `\r\n` is an ordinary end. It may be cut in two, and then the line is only
                    // taken for a passing one until the next comes.
                    let next = self.rest.get(at + step).copied();
                    out.push((line.trim_end().to_owned(), end == b'\r' && next != Some(b'\n')));
                }
                begin = at + step;
            }
            at += step;
        }
        self.rest.drain(..begin);
        out
    }
}

fn is_wide(raw: &[u8]) -> bool {
    let pairs = raw.as_chunks::<2>().0;
    !pairs.is_empty() && pairs.iter().filter(|p| p[1] == 0).count() * 2 > pairs.len()
}

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetOEMCP() -> u32;
    fn MultiByteToWideChar(
        page: u32,
        flags: u32,
        from: *const u8,
        len: i32,
        to: *mut u16,
        max: i32,
    ) -> i32;
}

fn decode(raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }
    if is_wide(raw) {
        let units: Vec<u16> =
            raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return String::from_utf16_lossy(&units).trim_start_matches('\u{feff}').to_owned();
    }
    let mut out = vec![0u16; raw.len() + 1];
    let n = unsafe {
        MultiByteToWideChar(
            GetOEMCP(),
            0,
            raw.as_ptr(),
            raw.len() as i32,
            out.as_mut_ptr(),
            out.len() as i32,
        )
    };
    String::from_utf16_lossy(&out[..n.max(0) as usize])
}

/// Set once somebody wants the helper to stop.
fn stop_event(line: &Line) -> Result<Handle, String> {
    let made = unsafe { CreateEventW(None, true, false, line.event().as_pcwstr()) };
    made.map(Handle).map_err(|e| e.message())
}

/// What goes through the pipe, one line each: `=` and `~` are output that stays or passes, `+` and
/// `-` are how it ended. `.` only shows that somebody is still there.
fn through_helper(
    action: &Action,
    watched: &Watched,
    wake: &(dyn Fn() + Sync),
) -> Result<String, String> {
    let line = Line::new();
    let (pipe, stop) = (line.listen()?, stop_event(&line)?);
    let json = serde_json::to_string(action).map_err(|e| e.to_string())?;
    // Hex survives command-line quoting no matter what the action contains.
    let hex: String = json.bytes().map(|b| format!("{b:02x}")).collect();
    let helper = start_elevated(&format!("{HELPER_FLAG} {hex} {}", line.0))?;
    wait_for_helper(&pipe, &helper)?;
    listen_to(pipe, &stop, watched, wake)
}

fn listen_to(
    pipe: Handle,
    stop: &Handle,
    watched: &Watched,
    wake: &(dyn Fn() + Sync),
) -> Result<String, String> {
    // The file closes the pipe from here on.
    let raw = std::mem::ManuallyDrop::new(pipe).0.0;
    // SAFETY: the handle is open and nobody else closes it.
    let file = unsafe { File::from_raw_handle(raw) };
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        let (kind, text) = line.split_at_checked(1).unwrap_or(("", ""));
        match kind {
            "=" => watched.say(text, false),
            "~" => watched.say(text, true),
            "+" => return Ok(text.to_owned()),
            "-" => return Err(text.to_owned()),
            _ => {}
        }
        wake();
        if watched.is_stopping() {
            unsafe {
                let _ = SetEvent(stop.0);
            }
        }
    }
    Err("The copy with administrator rights ended too early.".into())
}

/// Starts a copy of this program through the usual question of Windows.
fn start_elevated(args: &str) -> Result<Handle, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (exe, args) = (Wide::new(exe), Wide::new(args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: exe.as_pcwstr(),
        lpParameters: args.as_pcwstr(),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    super::com();
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(Handle(info.hProcess)),
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => {
            Err("You said no to administrator rights, so nothing was changed.".into())
        }
        Err(e) => Err(e.message()),
    }
}

fn wait_for_helper(pipe: &Handle, helper: &Handle) -> Result<(), String> {
    let failed = || "The copy with administrator rights did not answer.".to_owned();
    unsafe {
        let event =
            Handle(CreateEventW(None, true, false, PCWSTR::null()).map_err(|e| e.message())?);
        let mut overlapped = OVERLAPPED { hEvent: event.0, ..Default::default() };
        match ConnectNamedPipe(pipe.0, Some(&mut overlapped)) {
            Ok(()) => return Ok(()),
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => return Ok(()),
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {}
            Err(_) => return Err(failed()),
        }
        // Whichever comes first: it reports, or it is gone.
        let first = WaitForMultipleObjects(&[event.0, helper.0], false, INFINITE);
        if first == WAIT_OBJECT_0 {
            return Ok(());
        }
        // Windows writes into `overlapped` until it has let go of it.
        let _ = CancelIoEx(pipe.0, Some(&overlapped));
        let mut none = 0;
        let _ = GetOverlappedResult(pipe.0, &overlapped, &mut none, true);
        Err(failed())
    }
}

/// The other side: does the action it was started for, and reports through the pipe. Returns the
/// exit code of the process.
pub fn help(hex: &str, line: &str) -> i32 {
    let Some(line) = Line::named(line) else { return 2 };
    let raw: Option<Vec<u8>> = hex
        .as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
        .collect();
    let Some(action) = raw.and_then(|b| serde_json::from_slice::<Action>(&b).ok()) else {
        return 2;
    };
    // Lets the other side know who this is, but not act in its name.
    const IDENTIFICATION: u32 = 0x0001_0000;
    let open = std::fs::OpenOptions::new()
        .write(true)
        .security_qos_flags(IDENTIFICATION)
        .open(line.pipe());
    let Ok(file) = open else { return 2 };
    let stop = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, line.event().as_pcwstr()) };
    let stop = stop.ok().map(Handle);
    let send = |kind: char, text: &str| {
        let line = format!("{kind}{}\n", text.replace(['\r', '\n'], " "));
        (&file).write_all(line.as_bytes()).is_ok()
    };
    let result = perform(&action, &|line, passing| {
        let kind = match (line.is_empty(), passing) {
            (true, _) => '.',
            (_, true) => '~',
            _ => '=',
        };
        // Also ends when the other side is gone, as nobody would see how it went.
        let asked =
            stop.as_ref().is_some_and(|e| unsafe { WaitForSingleObject(e.0, 0) } == WAIT_OBJECT_0);
        send(kind, line) && !asked
    });
    let (kind, text, code) = match result {
        Ok(text) => ('+', text, 0),
        Err(text) => ('-', text, 1),
    };
    send(kind, &text);
    code
}

/// Opens a page, a program or a folder of Windows.
pub fn open(page: &crate::model::fix::Page) -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    super::com();
    let (file, args) = page.target();
    let (file, args) = (Wide::new(file), Wide::new(args));
    let result = unsafe {
        ShellExecuteW(None, w!("open"), file.as_pcwstr(), args.as_pcwstr(), None, SW_SHOWNORMAL)
    };
    result.0 as usize > 32
}

/// Starts a second copy of the app with administrator rights. The first one closes if this worked.
pub fn restart_as_admin(flag: &str) -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let Ok(exe) = std::env::current_exe() else { return false };
    let (exe, args) = (Wide::new(exe), Wide::new(flag));
    super::com();
    let result = unsafe {
        ShellExecuteW(None, w!("runas"), exe.as_pcwstr(), args.as_pcwstr(), None, SW_SHOWNORMAL)
    };
    result.0 as usize > 32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::cleanup::Large;
    use crate::sys::spots::Spot;

    #[test]
    fn progress_in_the_words_of_different_tools() {
        assert_eq!(percent_in("[=====      9.5%          ]"), Some(9.5));
        assert_eq!(percent_in("Verification 42% complete."), Some(42.0));
        assert_eq!(percent_in("[==== 100,0% ====]"), Some(100.0));
        assert_eq!(percent_in("no number % here"), None);
        assert_eq!(percent_in("250% of it"), None);
    }

    #[test]
    fn output_is_cut_into_lines() {
        let mut l = Lines::default();
        assert_eq!(
            l.push(b"one\r\ntwo 10%\rtwo 20%\rthr"),
            [("one".into(), false), ("two 10%".into(), true), ("two 20%".into(), true)]
        );
        assert_eq!(l.push(b"ee\n\n"), [("three".into(), false)]);
        // `sfc` writes two bytes for each letter, and the pieces may end anywhere.
        let wide: Vec<u8> =
            "Beginning\r\nVerification 5%\r".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut l = Lines::default();
        let mut out = l.push(&wide[..25]);
        out.extend(l.push(&wide[25..]));
        assert_eq!(out, [("Beginning".into(), false), ("Verification 5%".into(), true)]);
    }

    #[test]
    fn a_passing_line_is_replaced() {
        let w = Watched::default();
        w.say("> tool", false);
        w.say("10%", true);
        w.say("55%", true);
        assert_eq!((w.lines(), w.percent()), (vec!["> tool".into(), "55%".into()], Some(55.0)));
        w.say("Done", false);
        assert_eq!(w.lines(), ["> tool", "Done"]);
    }

    fn collect(program: &str, args: &[&str]) -> (Result<(), String>, Vec<String>) {
        let lines = Mutex::new(Vec::new());
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let result = run(program, &args, &|line, _| {
            if !line.is_empty() {
                lines.lock().unwrap().push(line.to_owned());
            }
            true
        });
        (result, lines.into_inner().unwrap())
    }

    #[test]
    fn runs_a_tool_of_windows() {
        let cmd = format!(r"{}\System32\cmd.exe", super::super::windows_folder());
        let (result, lines) = collect(&cmd, &["/c", "echo first& echo second"]);
        assert_eq!(result, Ok(()));
        assert_eq!(lines, ["> cmd.exe /c echo first& echo second", "first", "second"]);
        let (result, lines) = collect(&cmd, &["/c", "echo no 1>&2& exit 5"]);
        assert!(result.unwrap_err().contains("cmd.exe ended with an error: "));
        assert_eq!(lines[1], "no", "what it complains about is shown too");
        assert!(collect(r"C:\no\such.exe", &[]).0.unwrap_err().contains("could not be started"));
    }

    #[test]
    fn a_long_job_can_be_stopped() {
        let ping = format!(r"{}\System32\PING.EXE", super::super::windows_folder());
        let args = ["-n", "60", "127.0.0.1"].map(str::to_owned);
        let begin = std::time::Instant::now();
        let result = run(&ping, &args, &|_, _| begin.elapsed() < Duration::from_millis(700));
        assert_eq!(result, Err("Stopped.".into()));
        assert!(begin.elapsed() < Duration::from_secs(5), "{:?}", begin.elapsed());
    }

    /// Both sides of the line, without the question for administrator rights.
    fn talk(action: &Action, watched: &Watched) -> (Result<String, String>, i32) {
        let line = Line::new();
        let (pipe, stop) = (line.listen().unwrap(), stop_event(&line).unwrap());
        let json = serde_json::to_string(action).unwrap();
        let hex: String = json.bytes().map(|b| format!("{b:02x}")).collect();
        let helper = std::thread::spawn(move || help(&hex, &line.0));
        // Stands for the process that is waited for next to the pipe. It never ends.
        let nobody = Handle(unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.unwrap());
        wait_for_helper(&pipe, &nobody).unwrap();
        let result = listen_to(pipe, &stop, watched, &|| {});
        (result, helper.join().unwrap())
    }

    /// Chooses the power plan that is in use anyway.
    fn harmless() -> Action {
        let plan = super::super::power::read().unwrap().plan;
        let before = (plan.id.clone(), plan.name.clone());
        Action::Plan { id: plan.id, name: plan.name, before }
    }

    #[test]
    fn the_helper_reports_through_its_pipe() {
        let watched = Watched::default();
        let action = harmless();
        let (result, code) = talk(&action, &watched);
        assert_eq!((result, code), (Ok(action.done()), 0));
        assert!(
            watched.lines()[0].starts_with("> powercfg.exe /setactive "),
            "{:?}",
            watched.lines()
        );
    }

    #[test]
    fn the_helper_can_be_stopped() {
        let watched = Watched::default();
        watched.stop();
        let (result, code) = talk(&harmless(), &watched);
        // It may be done before the word arrives, but it never hangs.
        assert!(result.as_ref().is_ok() || result == Err("Stopped.".into()), "{result:?}");
        assert!(code <= 1);
    }

    #[test]
    fn the_helper_refuses_what_it_does_not_know() {
        let ok = Line::new().0;
        assert_eq!(help("zz", &ok), 2);
        assert_eq!(help("7b7d", &ok), 2, "not an action");
        for odd in [r"..\other", "", "1", r"\\.\pipe\x", "0123456789012345678901234567890123456789"]
        {
            assert!(Line::named(odd).is_none(), "{odd}");
        }
        assert!(Line::named(&ok).is_some());
        let bad = Action::CheckVolume("C: /f".into());
        assert!(perform(&bad, &|_, _| true).is_err());
        // It has no business with files of people, whoever asks.
        let film = Large { path: r"C:\no\film.mkv".into(), ..Large::default() };
        for plan in [
            Plan { files: vec![film], ..Plan::default() },
            Plan { spots: vec![Spot::Updates, Spot::RecycleBin], ..Plan::default() },
            Plan { spots: vec![Spot::Temporary], ..Plan::default() },
            Plan::default(),
        ] {
            let tell = |line: &str, _| panic!("it began with {line}");
            assert!(perform(&Action::CleanUp(plan), &tell).is_err());
        }
    }

    #[test]
    fn small_changes_and_back() {
        // Only the value itself, without telling anybody, in the key of this user.
        let before = registry::read_u32(
            registry::USER,
            r"Software\Microsoft\Windows\CurrentVersion\Internet Settings",
            "ProxyEnable",
        );
        if before == Some(0) {
            assert_eq!(perform(&Action::Proxy(false), &|_, _| true), Ok("The proxy is off".into()));
        }
    }
}
