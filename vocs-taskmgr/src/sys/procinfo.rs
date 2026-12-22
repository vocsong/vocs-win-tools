//! Details that need a handle to the process: path, command line, working folder, owner.
//!
//! These are read once per process and cached by the caller. Anything Windows refuses to share
//! without administrator rights stays `None`, so the UI can say "needs admin" instead of guessing.

use super::nt::{self, QueryBuf, UnicodeString};
use super::process::ProcKey;
use super::{DevicePaths, Handle, from_wide};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, FILETIME, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, LookupAccountSidW, PSID,
    SID_NAME_USE, TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenElevation,
    TokenIntegrityLevel, TokenUser,
};
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE_AMD64, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386,
    IMAGE_FILE_MACHINE_UNKNOWN,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, IsWow64Process2, OpenProcess, OpenProcessToken,
    PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_VM_READ,
    QueryFullProcessImageNameW, WaitForSingleObject,
};
use windows::core::PWSTR;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Integrity {
    #[default]
    Unknown,
    Untrusted,
    /// Sandboxed, such as a browser tab.
    Low,
    Medium,
    High,
    System,
}

impl Integrity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Untrusted => "Untrusted",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::System => "System",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum Arch {
    #[default]
    Unknown,
    X86,
    X64,
    Arm64,
}

impl Arch {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::X86 => "x86",
            Self::X64 => "x64",
            Self::Arm64 => "ARM64",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ProcInfo {
    pub path: Option<Arc<str>>,
    pub cmdline: Option<Arc<str>>,
    pub cwd: Option<Arc<str>>,
    pub user: Option<Arc<str>>,
    pub integrity: Integrity,
    pub elevated: Option<bool>,
    pub arch: Arch,
    pub package: Option<Arc<str>>,
    /// Ending this process stops Windows.
    pub critical: bool,
    /// Windows refused to open it without administrator rights.
    pub restricted: bool,
}

/// Opens a process with the most useful rights available, and checks it is still the same one.
pub fn open_checked(key: ProcKey, rights: PROCESS_ACCESS_RIGHTS) -> Result<Handle, String> {
    let handle = unsafe { OpenProcess(rights | PROCESS_QUERY_LIMITED_INFORMATION, false, key.pid) }
        .map(Handle)
        .map_err(|e| open_error(key.pid, &e))?;
    match creation_time(handle.0) {
        Some(start) if start == key.start => Ok(handle),
        _ => {
            Err(format!("PID {} now belongs to a different process, so nothing was done.", key.pid))
        }
    }
}

fn open_error(pid: u32, e: &windows::core::Error) -> String {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER};
    if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
        "Access denied. This needs administrator rights.".to_owned()
    } else if e.code() == ERROR_INVALID_PARAMETER.to_hresult() {
        format!("Process {pid} has already exited.")
    } else {
        e.message()
    }
}

pub fn creation_time(process: HANDLE) -> Option<i64> {
    let (mut created, mut exited, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
    Some(super::filetime_to_i64(created))
}

/// Keeps shared lookups (accounts, drive letters) between processes.
pub struct InfoReader {
    accounts: HashMap<Vec<u8>, Arc<str>>,
    devices: DevicePaths,
    scratch: QueryBuf,
}

impl Default for InfoReader {
    fn default() -> Self {
        Self {
            accounts: HashMap::new(),
            devices: DevicePaths::load(),
            scratch: QueryBuf::with_capacity(8192),
        }
    }
}

impl InfoReader {
    /// Returns the details plus a handle to keep for cheap per-sample queries.
    pub fn read(&mut self, key: ProcKey) -> (ProcInfo, Option<Handle>) {
        let mut info = ProcInfo::default();
        if key.pid == 0 {
            return (info, None);
        }
        // Prefer full query rights (GPU statistics need them), then settle for less.
        let handle = [
            PROCESS_QUERY_INFORMATION | PROCESS_SYNCHRONIZE,
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            PROCESS_QUERY_LIMITED_INFORMATION,
        ]
        .into_iter()
        .find_map(|rights| unsafe { OpenProcess(rights, false, key.pid) }.ok().map(Handle));
        // The PID may have been reused between listing and opening.
        if let Some(h) = &handle
            && creation_time(h.0) != Some(key.start)
        {
            return (info, None);
        }
        let Some(h) = handle else {
            info.restricted = true;
            info.path = self.path_without_handle(key.pid);
            return (info, None);
        };
        info.path = image_path(h.0).or_else(|| self.path_without_handle(key.pid));
        info.cmdline = self.command_line(h.0);
        info.arch = arch_of(h.0);
        info.package = package_family(h.0);
        info.critical = nt::query_process::<u32>(h.0, nt::PROCESS_BREAK_ON_TERMINATION) == Some(1);
        self.read_token(h.0, &mut info);
        info.cwd = current_folder(key);
        (info, Some(h))
    }

    fn command_line(&mut self, process: HANDLE) -> Option<Arc<str>> {
        let bytes = self
            .scratch
            .fill(|ptr, len, needed| unsafe {
                nt::NtQueryInformationProcess(process, nt::PROCESS_COMMAND_LINE, ptr, len, needed)
            })
            .ok()?;
        let s = nt::read_at::<UnicodeString>(bytes, 0)?;
        let text = nt::string_within(bytes, &s)?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.into())
    }

    /// Works for every process, including the ones that cannot be opened.
    fn path_without_handle(&self, pid: u32) -> Option<Arc<str>> {
        #[repr(C)]
        struct ProcessIdInformation {
            pid: usize,
            name: UnicodeString,
        }
        let mut buf = [0u16; 1024];
        let mut query = ProcessIdInformation {
            pid: pid as usize,
            name: UnicodeString {
                length: 0,
                maximum_length: size_of_val(&buf) as u16,
                buffer: buf.as_mut_ptr(),
            },
        };
        let status = unsafe {
            nt::NtQuerySystemInformation(
                nt::SYSTEM_PROCESS_ID,
                (&raw mut query).cast(),
                size_of::<ProcessIdInformation>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status < 0 || query.name.length == 0 {
            return None;
        }
        let units = &buf[..(query.name.length as usize / 2).min(buf.len())];
        Some(self.devices.to_dos(&String::from_utf16_lossy(units)).into())
    }

    fn read_token(&mut self, process: HANDLE, info: &mut ProcInfo) {
        let mut token = HANDLE::default();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.is_err() {
            return;
        }
        let token = Handle(token);
        let mut buf = [0u64; 32];
        let size = size_of_val(&buf) as u32;
        let mut len = 0;
        unsafe {
            if GetTokenInformation(
                token.0,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                size,
                &mut len,
            )
            .is_ok()
            {
                let user = &*buf.as_ptr().cast::<TOKEN_USER>();
                info.user = self.account_name(user.User.Sid);
            }
            if GetTokenInformation(
                token.0,
                TokenIntegrityLevel,
                Some(buf.as_mut_ptr().cast()),
                size,
                &mut len,
            )
            .is_ok()
            {
                let label = &*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
                info.integrity = integrity_of(label.Label.Sid);
            }
            let mut elevation = TOKEN_ELEVATION::default();
            if GetTokenInformation(
                token.0,
                TokenElevation,
                Some((&raw mut elevation).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
            .is_ok()
            {
                info.elevated = Some(elevation.TokenIsElevated != 0);
            }
        }
    }

    /// Account lookups can go to a domain controller, so each SID is resolved once.
    unsafe fn account_name(&mut self, sid: PSID) -> Option<Arc<str>> {
        let len = unsafe { windows::Win32::Security::GetLengthSid(sid) } as usize;
        let key = unsafe { std::slice::from_raw_parts(sid.0.cast::<u8>(), len) }.to_vec();
        if let Some(name) = self.accounts.get(&key) {
            return Some(name.clone());
        }
        let name: Arc<str> = unsafe { lookup_account(sid) }?.into();
        self.accounts.insert(key, name.clone());
        Some(name)
    }
}

unsafe fn lookup_account(sid: PSID) -> Option<String> {
    let mut name = [0u16; 256];
    let mut domain = [0u16; 256];
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    let found = unsafe {
        LookupAccountSidW(
            None,
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
    };
    match found {
        Ok(()) => Some(from_wide(&name)),
        Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() => None,
        // No account behind the SID (a virtual or deleted account): show the SID itself.
        Err(_) => {
            let mut text = PWSTR::null();
            unsafe {
                windows::Win32::Security::Authorization::ConvertSidToStringSidW(sid, &mut text)
                    .ok()?;
                let s = text.to_string().ok();
                let _ = windows::Win32::Foundation::LocalFree(Some(
                    windows::Win32::Foundation::HLOCAL(text.0.cast()),
                ));
                s
            }
        }
    }
}

unsafe fn integrity_of(sid: PSID) -> Integrity {
    let rid = unsafe {
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 {
            return Integrity::Unknown;
        }
        *GetSidSubAuthority(sid, count as u32 - 1)
    };
    match rid {
        0..0x1000 => Integrity::Untrusted,
        0x1000..0x2000 => Integrity::Low,
        0x2000..0x3000 => Integrity::Medium,
        0x3000..0x4000 => Integrity::High,
        _ => Integrity::System,
    }
}

pub fn image_path(process: HANDLE) -> Option<Arc<str>> {
    let mut buf = vec![0u16; 1024];
    loop {
        let mut len = buf.len() as u32;
        let result = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        match result {
            Ok(()) => return Some(String::from_utf16_lossy(&buf[..len as usize]).into()),
            Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() && buf.len() < 40_000 => {
                buf.resize(buf.len() * 4, 0);
            }
            Err(_) => return None,
        }
    }
}

fn arch_of(process: HANDLE) -> Arch {
    let mut machine = IMAGE_FILE_MACHINE_UNKNOWN;
    let mut native = IMAGE_FILE_MACHINE_UNKNOWN;
    if unsafe { IsWow64Process2(process, &mut machine, Some(&mut native)) }.is_err() {
        return Arch::Unknown;
    }
    let effective = if machine == IMAGE_FILE_MACHINE_UNKNOWN { native } else { machine };
    match effective {
        IMAGE_FILE_MACHINE_I386 => Arch::X86,
        IMAGE_FILE_MACHINE_AMD64 => Arch::X64,
        IMAGE_FILE_MACHINE_ARM64 => Arch::Arm64,
        _ => Arch::Unknown,
    }
}

fn package_family(process: HANDLE) -> Option<Arc<str>> {
    let mut buf = [0u16; 128];
    let mut len = buf.len() as u32;
    let result = unsafe { GetPackageFamilyName(process, &mut len, Some(PWSTR(buf.as_mut_ptr()))) };
    (result.is_ok() && len > 1).then(|| from_wide(&buf).into())
}

pub fn read_memory<T: Copy>(process: HANDLE, address: usize) -> Option<T> {
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut read = 0;
    unsafe {
        ReadProcessMemory(
            process,
            address as *const c_void,
            value.as_mut_ptr().cast(),
            size_of::<T>(),
            Some(&mut read),
        )
        .ok()?;
        (read == size_of::<T>()).then(|| value.assume_init())
    }
}

pub fn read_bytes(process: HANDLE, address: usize, len: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut read = 0;
    unsafe {
        ReadProcessMemory(
            process,
            address as *const c_void,
            buf.as_mut_ptr().cast(),
            len,
            Some(&mut read),
        )
        .ok()?;
    }
    buf.truncate(read);
    Some(buf)
}

pub fn utf16_from_bytes(bytes: &[u8]) -> String {
    let units: Vec<u16> =
        bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// Where the process keeps its startup parameters. 32-bit processes maintain their own copy.
pub enum Params {
    Native(usize),
    Wow64(usize),
}

pub fn process_params(process: HANDLE) -> Option<Params> {
    if let Some(peb32) = nt::query_process::<usize>(process, nt::PROCESS_WOW64)
        && peb32 != 0
    {
        let params = read_memory::<u32>(process, peb32 + 0x10)?;
        return Some(Params::Wow64(params as usize));
    }
    let basic = nt::query_process::<[usize; 6]>(process, nt::PROCESS_BASIC)?;
    let peb = basic[1];
    if peb == 0 {
        return None;
    }
    let params = read_memory::<usize>(process, peb + 0x20)?;
    Some(Params::Native(params))
}

/// The current folder, through a handle that is closed again right away. The right to read another
/// program's memory is never kept, because anti-cheat and security tools object to that.
pub fn current_folder(key: ProcKey) -> Option<Arc<str>> {
    let h = open_checked(key, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ).ok()?;
    working_dir(h.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exit {
    pub code: u32,
    /// FILETIME.
    pub at: i64,
}

/// How and when the process ended, or `None` while it is still running.
pub fn exit_of(process: HANDLE) -> Option<Exit> {
    const STILL_ACTIVE: u32 = 259;
    let mut code = 0;
    unsafe { GetExitCodeProcess(process, &mut code) }.ok()?;
    // 259 is also a legal exit code, so in that case ask the handle itself.
    if code == STILL_ACTIVE && unsafe { WaitForSingleObject(process, 0) } != WAIT_OBJECT_0 {
        return None;
    }
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    unsafe { GetProcessTimes(process, created, exited, kernel, user) }.ok()?;
    Some(Exit { code, at: super::filetime_to_i64(*exited) })
}

/// For dev tools this says which project a `node` or `python` belongs to.
pub fn working_dir(process: HANDLE) -> Option<Arc<str>> {
    let (len, address) = match process_params(process)? {
        Params::Native(p) => {
            let s = read_memory::<[usize; 2]>(process, p + 0x38)?;
            ((s[0] & 0xFFFF), s[1])
        }
        Params::Wow64(p) => {
            let s = read_memory::<[u32; 2]>(process, p + 0x24)?;
            ((s[0] & 0xFFFF) as usize, s[1] as usize)
        }
    };
    if len == 0 || address == 0 {
        return None;
    }
    let text = utf16_from_bytes(&read_bytes(process, address, len)?);
    let text = text.trim_end_matches('\0').trim_start_matches("\\\\?\\");
    // Keep the slash on a drive root, drop it elsewhere.
    let text = if text.len() > 3 { text.trim_end_matches('\\') } else { text };
    (!text.is_empty()).then(|| text.into())
}

/// Total bytes sent and received since the process started, including packet overhead.
/// Windows tracks this per process for its energy report and shares it without admin rights.
pub fn network_bytes(process: HANDLE) -> Option<u64> {
    const NETWORK_TX_RX: usize = 0x58 / 8;
    let mut buf = [0u64; 64];
    // The structure grew over time and the call insists on an exact size.
    for len in [0x110u32, 0x1B0, 0x90, 0x140] {
        let mut returned = 0;
        let status = unsafe {
            nt::NtQueryInformationProcess(
                process,
                nt::PROCESS_ENERGY_VALUES,
                buf.as_mut_ptr().cast(),
                len,
                &mut returned,
            )
        };
        if status >= 0 {
            return Some(buf[NETWORK_TX_RX]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    fn key_of(pid: u32) -> ProcKey {
        super::super::process::ProcessReader::default()
            .read()
            .unwrap()
            .into_iter()
            .find(|p| p.key.pid == pid)
            .expect("child is listed")
            .key
    }

    #[test]
    fn reads_a_childs_command_line_and_folder() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/k", "rem taskmgr-marker"])
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        let (info, handle) = InfoReader::default().read(key_of(child.id()));
        drop(child.stdin.take());
        let _ = child.wait();
        assert!(handle.is_some());
        assert!(info.cmdline.unwrap().contains("taskmgr-marker"));
        assert!(info.path.unwrap().to_lowercase().ends_with("system32\\cmd.exe"));
        let want = dir.to_string_lossy().trim_start_matches("\\\\?\\").to_lowercase();
        assert_eq!(info.cwd.unwrap().to_lowercase(), want);
        assert_eq!(info.arch, Arch::X64);
        assert_eq!(info.user.unwrap().to_lowercase(), whoami());
        assert!(!info.restricted && !info.critical);
    }

    fn whoami() -> String {
        std::env::var("USERNAME").unwrap().to_lowercase()
    }

    #[test]
    fn reads_a_32_bit_childs_folder() {
        let exe = "C:\\Windows\\SysWOW64\\cmd.exe";
        if !std::path::Path::new(exe).exists() {
            return;
        }
        let mut child = Command::new(exe)
            .args(["/d", "/k", "cd /d C:\\Windows"])
            .current_dir("C:\\")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        // Wait for the prompt that proves the `cd` already ran.
        let mut out = child.stdout.take().unwrap();
        let mut seen = String::new();
        let mut byte = [0u8; 1];
        while !seen.contains("C:\\Windows>")
            && std::io::Read::read(&mut out, &mut byte).unwrap() == 1
        {
            seen.push(byte[0] as char);
        }
        let (info, _handle) = InfoReader::default().read(key_of(child.id()));
        drop(child.stdin.take());
        let _ = child.wait();
        assert_eq!(info.arch, Arch::X86);
        assert_eq!(info.cwd.as_deref(), Some("C:\\Windows"));
    }

    #[test]
    fn refuses_a_reused_pid() {
        let me = key_of(std::process::id());
        assert!(open_checked(me, PROCESS_QUERY_LIMITED_INFORMATION).is_ok());
        let stale = ProcKey { start: me.start - 1, ..me };
        let err = open_checked(stale, PROCESS_QUERY_LIMITED_INFORMATION).unwrap_err();
        assert!(err.contains("different process"), "{err}");
    }
}
