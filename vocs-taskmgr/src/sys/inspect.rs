//! The deep view of one process: DLLs, threads and environment. Read only when someone looks.

use super::process::{RawThread, threads_of};
use super::procinfo::{Params, process_params, read_bytes, read_memory};
use super::{Handle, from_pwstr, from_wide, nt};
use std::sync::Arc;
use windows::Win32::Foundation::{HLOCAL, HMODULE, LocalFree};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModulesEx, GetModuleFileNameExW, GetModuleInformation, LIST_MODULES_ALL, MODULEINFO,
};
use windows::Win32::System::Threading::{
    GetThreadDescription, OpenProcess, OpenThread, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ,
    THREAD_QUERY_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub path: Arc<str>,
    pub base: usize,
    pub size: u32,
}

#[derive(Clone, Debug)]
pub struct ThreadInfo {
    pub raw: RawThread,
    /// Set by the program, such as "tokio-runtime-worker".
    pub description: String,
    /// Where the thread started, as `module.dll+0x1234`.
    pub start: String,
}

const NEEDS_ADMIN: &str =
    "Windows does not allow looking inside this process. Try running as administrator.";

fn open(pid: u32) -> Option<Handle> {
    unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) }.ok().map(Handle)
}

fn module_handles(process: &Handle) -> Vec<HMODULE> {
    let mut list = vec![HMODULE::default(); 512];
    loop {
        let capacity = (list.len() * size_of::<HMODULE>()) as u32;
        let mut needed = 0;
        let ok = unsafe {
            EnumProcessModulesEx(
                process.0,
                list.as_mut_ptr(),
                capacity,
                &mut needed,
                LIST_MODULES_ALL,
            )
        };
        if ok.is_err() {
            return Vec::new();
        }
        let count = needed as usize / size_of::<HMODULE>();
        if count <= list.len() {
            list.truncate(count);
            return list;
        }
        list.resize(count + 64, HMODULE::default());
    }
}

fn module_path(process: &Handle, module: HMODULE) -> String {
    let mut buf = [0u16; 1024];
    unsafe { GetModuleFileNameExW(Some(process.0), Some(module), &mut buf) };
    from_wide(&buf)
}

/// Paths only, for the lock finder. Empty when access is denied.
pub fn module_paths(pid: u32) -> Vec<String> {
    let Some(process) = open(pid) else { return Vec::new() };
    module_handles(&process).into_iter().map(|m| module_path(&process, m)).collect()
}

pub fn modules(pid: u32) -> Result<Vec<Module>, String> {
    let process = open(pid).ok_or(NEEDS_ADMIN)?;
    Ok(module_handles(&process)
        .into_iter()
        .map(|m| {
            let path = module_path(&process, m);
            let mut info = MODULEINFO::default();
            unsafe {
                let _ =
                    GetModuleInformation(process.0, m, &mut info, size_of::<MODULEINFO>() as u32);
            }
            Module {
                name: path.rsplit('\\').next().unwrap_or_default().to_owned(),
                path: path.into(),
                base: info.lpBaseOfDll as usize,
                size: info.SizeOfImage,
            }
        })
        .collect())
}

pub fn threads(pid: u32) -> Result<Vec<ThreadInfo>, String> {
    let raw = threads_of(pid).map_err(|s| format!("0x{s:08X}"))?;
    // Without access the threads are still listed, just without a module name.
    let modules = modules(pid).unwrap_or_default();
    Ok(raw
        .into_iter()
        .map(|t| {
            let (description, start) = thread_details(t.tid);
            ThreadInfo { description, start: locate(&modules, start), raw: t }
        })
        .collect())
}

pub fn locate(modules: &[Module], address: usize) -> String {
    if address == 0 {
        return String::new();
    }
    modules
        .iter()
        .find(|m| address.checked_sub(m.base).is_some_and(|o| o < m.size as usize))
        .map(|m| format!("{}+0x{:x}", m.name, address - m.base))
        .unwrap_or_else(|| format!("0x{address:x}"))
}

/// Name and start address. The process list leaves the address blank without admin rights, but
/// asking each thread works for everything this user started.
fn thread_details(tid: u32) -> (String, usize) {
    unsafe {
        let open = |rights| OpenThread(rights, false, tid).map(Handle);
        let Ok(thread) =
            open(THREAD_QUERY_INFORMATION).or_else(|_| open(THREAD_QUERY_LIMITED_INFORMATION))
        else {
            return Default::default();
        };
        let start = nt::query_thread(thread.0, nt::THREAD_WIN32_START_ADDRESS).unwrap_or(0);
        let Ok(text) = GetThreadDescription(thread.0) else {
            return (String::new(), start);
        };
        let name = from_pwstr(text.0);
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        (name, start)
    }
}

/// The raw UTF-16 environment block, ready to start another process with.
pub fn environment_block(pid: u32) -> Result<Vec<u16>, String> {
    const MAX_BYTES: usize = 1 << 20;
    let process = open(pid).ok_or(NEEDS_ADMIN)?;
    let unreadable = || "The environment could not be read.".to_owned();
    let params = process_params(process.0).ok_or_else(unreadable)?;
    let address = match params {
        Params::Native(p) => read_memory::<usize>(process.0, p + 0x80),
        Params::Wow64(p) => read_memory::<u32>(process.0, p + 0x48).map(|a| a as usize),
    }
    .filter(|&a| a != 0)
    .ok_or_else(unreadable)?;
    // The block ends with an empty string. Read page by page until it shows up.
    let mut units: Vec<u16> = Vec::new();
    let mut at = address;
    while units.len() * 2 < MAX_BYTES {
        let chunk = 0x1000 - (at & 0xFFF);
        let Some(bytes) = read_bytes(process.0, at, chunk) else { break };
        let from = units.len().saturating_sub(1);
        units.extend(bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])));
        if let Some(end) = units[from..].windows(2).position(|w| w == [0, 0]) {
            units.truncate(from + end + 2);
            return Ok(units);
        }
        at += chunk;
    }
    Err(unreadable())
}

pub fn environment(pid: u32) -> Result<Vec<(String, String)>, String> {
    Ok(parse_environment(&environment_block(pid)?))
}

fn parse_environment(block: &[u16]) -> Vec<(String, String)> {
    let mut out: Vec<_> = block
        .split(|&c| c == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf16_lossy)
        // cmd.exe keeps per-drive folders in hidden variables that start with "=".
        .filter(|s| !s.starts_with('='))
        .filter_map(|s| s.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
        .collect();
    out.sort_by_key(|(k, _)| k.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn modules_threads_and_names() {
        let me = std::process::id();
        let list = modules(me).unwrap();
        assert!(list.iter().any(|m| m.name.eq_ignore_ascii_case("ntdll.dll") && m.size > 0));
        let done = Arc::new(std::sync::Barrier::new(2));
        let worker = std::thread::Builder::new()
            .name("vtm-named-thread".into())
            .spawn({
                let done = done.clone();
                move || {
                    done.wait();
                    done.wait();
                }
            })
            .unwrap();
        done.wait();
        let threads = threads(me).unwrap();
        done.wait();
        worker.join().unwrap();
        let named = threads.iter().find(|t| t.description == "vtm-named-thread");
        assert!(named.expect("thread name").start.contains("+0x"));
    }

    #[test]
    fn reads_another_process_environment() {
        let mut child = Command::new("cmd.exe")
            .args(["/d", "/k"])
            .env("VTM_TEST_VALUE", "a=b c")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let env = environment(child.id());
        drop(child.stdin.take());
        let _ = child.wait();
        let env = env.unwrap();
        assert!(env.contains(&("VTM_TEST_VALUE".into(), "a=b c".into())));
        assert!(env.iter().any(|(k, _)| k.eq_ignore_ascii_case("PATH")));
    }

    #[test]
    fn locates_addresses() {
        let m = [Module { name: "a.dll".into(), path: "".into(), base: 0x1000, size: 0x100 }];
        assert_eq!(locate(&m, 0x1010), "a.dll+0x10");
        assert_eq!(locate(&m, 0x1100), "0x1100");
        assert_eq!(locate(&m, 0), "");
    }

    #[test]
    fn hidden_variables_are_skipped() {
        let block: Vec<u16> = "=C:=C:\\x\0B=2\0a=1\0\0".encode_utf16().collect();
        let env = parse_environment(&block);
        assert_eq!(env, [("a".into(), "1".into()), ("B".into(), "2".into())]);
    }
}
