//! Services and drivers: what is installed, what runs, and how it ended.

use super::registry::{self, Key, MACHINE};
use super::{Got, Missing, Wide, from_pwstr, windows_folder};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_MORE_DATA};
use windows::Win32::System::Services::{
    CloseServiceHandle, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW, OpenSCManagerW,
    OpenServiceW, QueryServiceStatusEx, SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_DRIVER, SERVICE_QUERY_STATUS,
    SERVICE_START, SERVICE_STATE_ALL, SERVICE_STATUS_PROCESS, SERVICE_WIN32, StartServiceW,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StartType {
    /// By the loader or the kernel, before anything else.
    Boot,
    Automatic,
    #[default]
    Manual,
    Disabled,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Service {
    pub name: String,
    pub display: String,
    pub running: bool,
    pub pid: u32,
    pub start: StartType,
    /// Something else than the start of Windows sets it off.
    pub triggered: bool,
    pub command: String,
    /// The library that does the work, for services inside `svchost.exe`.
    pub library: Option<String>,
    /// What it said when it last ended. 0 is fine.
    pub exit: u32,
    /// Runs inside the heart of Windows, where a mistake is a blue screen.
    pub kernel: bool,
}

impl Service {
    /// The file with the code of this service.
    pub fn file(&self) -> Option<String> {
        if let Some(library) = &self.library {
            return Some(library.clone());
        }
        if self.kernel {
            return Some(driver_file(&self.command, &self.name));
        }
        super::autostart::program_of(&self.command).map(|p| p.to_string_lossy().into_owned())
    }
}

/// Drivers name their file in several ways, all of them relative to something.
pub fn driver_file(command: &str, name: &str) -> String {
    let windows = windows_folder();
    let command = command.trim().trim_matches('"');
    let lower = command.to_lowercase();
    if command.is_empty() {
        return format!(r"{windows}\System32\drivers\{name}.sys");
    }
    if let Some(rest) = lower.strip_prefix(r"\systemroot\") {
        return format!(r"{windows}\{}", &command[command.len() - rest.len()..]);
    }
    if lower.starts_with(r"system32\") || lower.starts_with(r"syswow64\") {
        return format!(r"{windows}\{command}");
    }
    if lower.starts_with(r"\??\unc\") {
        return format!(r"\\{}", &command[8..]);
    }
    command.strip_prefix(r"\??\").unwrap_or(command).to_owned()
}

struct ScHandle(SC_HANDLE);

impl Drop for ScHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";

pub fn list() -> Got<Vec<Service>> {
    let scm = ScHandle(unsafe {
        OpenSCManagerW(None, None, SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?
    });
    // The most that Windows accepts, which is enough for some 1000 of them at a time.
    let mut buf = vec![0u64; (256 << 10) / 8];
    let mut out = Vec::with_capacity(800);
    let mut resume = 0u32;
    loop {
        let (mut needed, mut count) = (0, 0);
        // SAFETY: the buffer is 8-byte aligned; strings point into it and are copied below.
        let result = unsafe {
            let bytes =
                std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8);
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32 | SERVICE_DRIVER,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                None,
            )
        };
        let more = matches!(&result, Err(e) if e.code() == ERROR_MORE_DATA.to_hresult());
        if !more {
            result?;
        }
        let entries = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                count as usize,
            )
        };
        out.extend(entries.iter().map(|e| unsafe { describe(e) }));
        if !more {
            break;
        }
        if count == 0 {
            return Err(Missing::Failed("Windows did not list its services".into()));
        }
    }
    Ok(out)
}

unsafe fn describe(e: &ENUM_SERVICE_STATUS_PROCESSW) -> Service {
    const RUNNING: u32 = 4;
    const SPECIFIC: u32 = 1066;
    const NEVER_STARTED: u32 = 1077;
    let name = unsafe { from_pwstr(e.lpServiceName.0) };
    let status = &e.ServiceStatusProcess;
    let key = format!(r"{SERVICES}\{name}");
    let number = |value| registry::read_u32(MACHINE, &key, value);
    let library = registry::read_string(MACHINE, &format!(r"{key}\Parameters"), "ServiceDll");
    Service {
        display: unsafe { from_pwstr(e.lpDisplayName.0) },
        running: status.dwCurrentState.0 == RUNNING,
        pid: status.dwProcessId,
        start: match number("Start") {
            Some(0 | 1) => StartType::Boot,
            Some(2) => StartType::Automatic,
            Some(4) => StartType::Disabled,
            _ => StartType::Manual,
        },
        triggered: registry::exists(MACHINE, &format!(r"{key}\TriggerInfo")),
        command: registry::read_string(MACHINE, &key, "ImagePath").unwrap_or_default(),
        library: library.map(|l| registry::expand_env(&l)),
        exit: match status.dwWin32ExitCode {
            SPECIFIC => status.dwServiceSpecificExitCode,
            NEVER_STARTED => 0,
            code => code,
        },
        kernel: status.dwServiceType.0 & SERVICE_DRIVER.0 != 0,
        name,
    }
}

/// Starts a service and waits until it runs.
pub fn start(name: &str) -> Result<(), String> {
    let say = |e: windows::core::Error| {
        if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
            "Access denied. Starting a service needs administrator rights.".to_owned()
        } else {
            e.message()
        }
    };
    unsafe {
        let scm = ScHandle(OpenSCManagerW(None, None, SC_MANAGER_CONNECT).map_err(say)?);
        let wide = Wide::new(name);
        let rights = SERVICE_START | SERVICE_QUERY_STATUS;
        let service = ScHandle(OpenServiceW(scm.0, wide.as_pcwstr(), rights).map_err(say)?);
        StartServiceW(service.0, None).map_err(say)?;
        for _ in 0..100 {
            let mut status = SERVICE_STATUS_PROCESS::default();
            let bytes = std::slice::from_raw_parts_mut(
                (&raw mut status).cast::<u8>(),
                size_of::<SERVICE_STATUS_PROCESS>(),
            );
            let mut needed = 0;
            QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed)
                .map_err(say)?;
            match status.dwCurrentState.0 {
                4 => return Ok(()),
                1 => return Err("It started, and ended again at once.".into()),
                _ => std::thread::sleep(std::time::Duration::from_millis(200)),
            }
        }
    }
    Err("The service is taking too long to start.".into())
}

/// Whether Windows knows a service of this name.
pub fn known(name: &str) -> bool {
    Key::open(MACHINE, &format!(r"{SERVICES}\{name}")).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_driver_paths_do_not_turn_shares_into_relative_paths() {
        assert_eq!(driver_file(r"\??\UNC\server\share\a.sys", "a"), r"\\server\share\a.sys");
    }

    #[test]
    fn drivers_name_their_file_in_many_ways() {
        let root = windows_folder();
        let file = |command: &str| driver_file(command, "x");
        assert_eq!(file(""), format!(r"{root}\System32\drivers\x.sys"));
        assert_eq!(file(r"\SystemRoot\System32\a.sys"), format!(r"{root}\System32\a.sys"));
        assert_eq!(file(r"system32\DRIVERS\a.sys"), format!(r"{root}\system32\DRIVERS\a.sys"));
        assert_eq!(file(r"\??\C:\Program Files\A\a.sys"), r"C:\Program Files\A\a.sys");
        assert_eq!(file(r#""C:\a.sys""#), r"C:\a.sys");
    }

    #[test]
    fn lists_services_and_drivers() {
        let all = list().unwrap();
        // These run on every Windows.
        let log = all.iter().find(|s| s.name == "EventLog").unwrap();
        assert!(log.running && log.pid > 0 && log.start == StartType::Automatic, "{log:?}");
        assert!(log.library.as_ref().is_some_and(|l| l.to_lowercase().ends_with("wevtsvc.dll")));
        let ntfs = all.iter().find(|s| s.name.eq_ignore_ascii_case("ntfs")).unwrap();
        assert!(ntfs.kernel && ntfs.running, "{ntfs:?}");
        let file = ntfs.file().unwrap();
        assert!(std::path::Path::new(&file).is_file(), "{file}");
        assert!(all.iter().filter(|s| s.kernel).count() > 50);
        assert!(known("EventLog") && !known("vocs-no-such-service"));
    }

    #[test]
    fn unknown_service_is_an_error() {
        assert!(start("vocs-no-such-service").is_err());
    }
}
