//! Windows services: what is installed, what is running, and in which process.

use super::{Wide, from_pwstr, registry};
use serde::Serialize;
use std::sync::Arc;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_MORE_DATA};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, ENUM_SERVICE_STATUS_PROCESSW, EnumServicesStatusExW,
    OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfig2W, QueryServiceConfigW,
    QueryServiceStatusEx, SC_ENUM_PROCESS_INFO, SC_HANDLE, SC_MANAGER_CONNECT,
    SC_MANAGER_ENUMERATE_SERVICE, SC_STATUS_PROCESS_INFO, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTROL_STOP, SERVICE_DELAYED_AUTO_START_INFO,
    SERVICE_DESCRIPTIONW, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_START,
    SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_WIN32,
    StartServiceW,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum ServiceState {
    Running,
    Starting,
    Stopping,
    Paused,
    Stopped,
}

impl ServiceState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Starting => "Starting",
            Self::Stopping => "Stopping",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }

    fn from_raw(state: u32) -> Self {
        match state {
            4 => Self::Running,
            2 | 5 => Self::Starting,
            3 => Self::Stopping,
            6 | 7 => Self::Paused,
            _ => Self::Stopped,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum StartType {
    Automatic,
    AutomaticDelayed,
    #[default]
    Manual,
    Disabled,
    /// Loaded by the kernel at boot.
    Boot,
}

impl StartType {
    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::AutomaticDelayed => "Automatic (delayed)",
            Self::Manual => "Manual",
            Self::Disabled => "Disabled",
            Self::Boot => "Boot",
        }
    }
}

/// The parts that rarely change.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ServiceConfig {
    pub start: StartType,
    pub command: Arc<str>,
    pub account: Arc<str>,
    pub description: Arc<str>,
    /// A better name than the one Windows lists.
    pub friendly: Option<Arc<str>>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Service {
    pub name: Arc<str>,
    pub display: Arc<str>,
    pub state: ServiceState,
    pub pid: u32,
    #[serde(flatten)]
    pub config: Arc<ServiceConfig>,
}

struct ScHandle(SC_HANDLE);

impl Drop for ScHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn manager(access: u32) -> Result<ScHandle, String> {
    unsafe { OpenSCManagerW(None, None, access) }.map(ScHandle).map_err(|e| e.message())
}

/// Name, state and process of every service. Fast enough to run every few seconds.
pub fn list(config: impl Fn(&str) -> Arc<ServiceConfig>) -> Vec<Service> {
    let Ok(scm) = manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE) else {
        return Vec::new();
    };
    let mut buf = vec![0u64; 32 << 10];
    let mut out = Vec::with_capacity(400);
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
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                None,
            )
        };
        let more = matches!(&result, Err(e) if e.code() == ERROR_MORE_DATA.to_hresult());
        if result.is_err() && !more {
            break;
        }
        let entries = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
                count as usize,
            )
        };
        for e in entries {
            let name = unsafe { from_pwstr(e.lpServiceName.0) };
            let config = config(&name);
            out.push(Service {
                display: match &config.friendly {
                    Some(friendly) => friendly.clone(),
                    None => unsafe { from_pwstr(e.lpDisplayName.0) }.into(),
                },
                state: ServiceState::from_raw(e.ServiceStatusProcess.dwCurrentState.0),
                pid: e.ServiceStatusProcess.dwProcessId,
                config,
                name: name.into(),
            });
        }
        if !more {
            break;
        }
        if count == 0 {
            buf.resize(buf.len() * 2, 0);
        }
    }
    out.sort_by_key(|s| s.display.to_lowercase());
    out
}

/// Windows runs some services once per user, as `AarSvc_1a2b3`, and lists them under that name.
/// The real one is kept with the original they are copied from.
fn friendly_name(name: &str) -> Option<Arc<str>> {
    let (original, user) = name.rsplit_once('_')?;
    if user.is_empty() || !user.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let key = format!(r"SYSTEM\CurrentControlSet\Services\{original}");
    let text = registry::read_string(HKEY_LOCAL_MACHINE, &key, "DisplayName")?;
    let text = if text.starts_with('@') { registry::load_indirect(&text)? } else { text };
    Some(text.into())
}

/// Start type, command line, account and description of one service.
pub fn config_of(name: &str) -> ServiceConfig {
    let mut out = ServiceConfig { friendly: friendly_name(name), ..Default::default() };
    let Ok(scm) = manager(SC_MANAGER_CONNECT) else { return out };
    let wide = Wide::new(name);
    let Ok(service) = (unsafe { OpenServiceW(scm.0, wide.as_pcwstr(), SERVICE_QUERY_CONFIG) })
    else {
        return out;
    };
    let service = ScHandle(service);
    let mut buf = vec![0u64; 1024];
    let size = (buf.len() * 8) as u32;
    let mut needed = 0;
    unsafe {
        let config = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        if QueryServiceConfigW(service.0, Some(config), size, &mut needed).is_ok() {
            let c = &*config;
            out.start = match c.dwStartType.0 {
                0 | 1 => StartType::Boot,
                2 => StartType::Automatic,
                4 => StartType::Disabled,
                _ => StartType::Manual,
            };
            out.command = from_pwstr(c.lpBinaryPathName.0).into();
            out.account = from_pwstr(c.lpServiceStartName.0).into();
        }
        if out.start == StartType::Automatic {
            let bytes =
                std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8);
            if QueryServiceConfig2W(
                service.0,
                SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
                Some(bytes),
                &mut needed,
            )
            .is_ok()
                && (*buf.as_ptr().cast::<SERVICE_DELAYED_AUTO_START_INFO>())
                    .fDelayedAutostart
                    .as_bool()
            {
                out.start = StartType::AutomaticDelayed;
            }
        }
        let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8);
        if QueryServiceConfig2W(service.0, SERVICE_CONFIG_DESCRIPTION, Some(bytes), &mut needed)
            .is_ok()
        {
            let d = &*buf.as_ptr().cast::<SERVICE_DESCRIPTIONW>();
            out.description = from_pwstr(d.lpDescription.0).into();
        }
    }
    out
}

fn open(name: &str, access: u32) -> Result<(ScHandle, ScHandle), String> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    let wide = Wide::new(name);
    let service =
        unsafe { OpenServiceW(scm.0, wide.as_pcwstr(), access) }.map_err(service_error)?;
    Ok((scm, ScHandle(service)))
}

fn service_error(e: windows::core::Error) -> String {
    if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
        "Access denied. Changing services needs administrator rights.".into()
    } else {
        e.message()
    }
}

fn wait_for(service: &ScHandle, target: u32, seconds: u32) -> Result<(), String> {
    for _ in 0..seconds * 5 {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(
                (&raw mut status).cast::<u8>(),
                size_of::<SERVICE_STATUS_PROCESS>(),
            )
        };
        unsafe {
            QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut needed)
        }
        .map_err(service_error)?;
        if status.dwCurrentState.0 == target {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Err("The service is taking too long to respond.".into())
}

pub fn start(name: &str) -> Result<(), String> {
    let (_scm, service) = open(name, SERVICE_START | SERVICE_QUERY_STATUS)?;
    unsafe { StartServiceW(service.0, None) }.map_err(service_error)?;
    wait_for(&service, 4, 30)
}

pub fn stop(name: &str) -> Result<(), String> {
    let (_scm, service) = open(name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
    let mut status = SERVICE_STATUS::default();
    unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) }
        .map_err(service_error)?;
    wait_for(&service, 1, 30)
}

pub fn restart(name: &str) -> Result<(), String> {
    stop(name)?;
    start(name)
}

/// For `svchost.exe`, the `-k` group in the command line.
pub fn host_group(command: &str) -> Option<&str> {
    let (_, rest) = command.split_once(" -k ")?;
    rest.split_whitespace().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_running_services_with_their_process() {
        let all = list(|name| Arc::new(config_of(name)));
        assert!(all.len() > 50, "{}", all.len());
        // The event log service runs on every Windows installation.
        let log = all.iter().find(|s| &*s.name == "EventLog").unwrap();
        assert_eq!(log.state, ServiceState::Running);
        assert!(log.pid > 0);
        assert!(log.config.command.to_lowercase().contains("svchost"));
        assert!(!log.config.description.is_empty());
        for s in &all {
            assert_eq!(s.state == ServiceState::Stopped, s.pid == 0, "{}", s.name);
        }
    }

    #[test]
    fn per_user_copies_get_their_real_name() {
        assert_eq!(friendly_name("EventLog"), None);
        assert_eq!(friendly_name("My_Service"), None, "not a user number");
        // Part of every Windows installation, and copied for each user.
        let copy = friendly_name("cbdhsvc_1a2b3").unwrap();
        assert!(!copy.is_empty() && !copy.contains("cbdhsvc") && !copy.starts_with('@'), "{copy}");
    }

    #[test]
    fn host_groups() {
        let cmd = r"C:\WINDOWS\System32\svchost.exe -k LocalServiceNetworkRestricted -p";
        assert_eq!(host_group(cmd), Some("LocalServiceNetworkRestricted"));
        assert_eq!(host_group("notepad.exe"), None);
    }

    #[test]
    fn unknown_service_is_an_error() {
        assert!(start("vocs-no-such-service").is_err());
    }
}
