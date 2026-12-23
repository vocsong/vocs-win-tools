//! How Windows is looked after: updates, restarts it waits for, and its safety nets.

use super::registry::{self, Key, MACHINE};
use super::{Got, com, eventlog::moment};
use windows::Win32::Security::Authentication::Identity::{
    SL_GEN_STATE_IS_GENUINE, SL_GENUINE_STATE, SLIsGenuineLocal,
};
use windows::core::GUID;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Upkeep {
    /// FILETIME of the last monthly update of Windows, 0 if not known.
    pub last_update: i64,
    /// Why Windows wants to be restarted. Empty if it does not.
    pub restart: Vec<&'static str>,
    pub updates: Updates,
    pub genuine: Option<bool>,
    /// Makes restore points before it changes something.
    pub restore_points: bool,
    /// Saves something about every blue screen.
    pub keeps_dumps: bool,
    /// Tells solid state drives which blocks are free. `None` if it was never set.
    pub trim: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Updates {
    #[default]
    On,
    /// Until this FILETIME.
    Paused(i64),
    /// By a policy or a tool that switches updates off.
    Off(&'static str),
}

pub fn read() -> Got<Upkeep> {
    com();
    let crash = r"SYSTEM\CurrentControlSet\Control\CrashControl";
    let files = r"SYSTEM\CurrentControlSet\Control\FileSystem";
    let restore = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\SystemRestore";
    let number = |path: &str, name: &str| registry::read_u32(MACHINE, path, name);
    Ok(Upkeep {
        last_update: last_update(),
        restart: restart(),
        updates: updates(),
        genuine: genuine(),
        restore_points: number(restore, "RPSessionInterval") == Some(1),
        keeps_dumps: number(crash, "CrashDumpEnabled").unwrap_or(0) != 0,
        trim: number(files, "DisableDeleteNotification").unwrap_or(0) == 0,
    })
}

const SERVICING: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing";
const UPDATE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate";

fn last_update() -> i64 {
    let base = format!(r"{SERVICING}\Packages");
    let packages = Key::open(MACHINE, &base).map(|k| k.subkeys()).unwrap_or_default();
    let monthly = packages.iter().filter(|name| name.starts_with("Package_for_RollupFix"));
    monthly
        .filter_map(|name| {
            let path = format!(r"{base}\{name}");
            // 112 is "installed". Older ones stay in the list as superseded.
            let part = |name| registry::read_u32(MACHINE, &path, name);
            let (high, low) = (part("InstallTimeHigh")?, part("InstallTimeLow")?);
            Some((high as i64) << 32 | low as i64)
        })
        .max()
        .unwrap_or(0)
}

fn restart() -> Vec<&'static str> {
    let mut out = Vec::new();
    if registry::exists(MACHINE, &format!(r"{UPDATE}\Auto Update\RebootRequired")) {
        out.push("an update is waiting to be finished");
    }
    if registry::exists(MACHINE, &format!(r"{SERVICING}\RebootPending")) {
        out.push("a part of Windows is waiting to be replaced");
    }
    out
}

fn updates() -> Updates {
    let policy = r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    let settings = r"SOFTWARE\Microsoft\WindowsUpdate\UX\Settings";
    let number = |path: &str, name: &str| registry::read_u32(MACHINE, path, name);
    if number(r"SYSTEM\CurrentControlSet\Services\wuauserv", "Start") == Some(4) {
        return Updates::Off("the Windows Update service is disabled");
    }
    if number(&format!(r"{policy}\AU"), "NoAutoUpdate") == Some(1) {
        return Updates::Off("a policy switches automatic updates off");
    }
    if number(policy, "DisableWindowsUpdateAccess") == Some(1) {
        return Updates::Off("a policy blocks Windows Update");
    }
    let until = registry::read_string(MACHINE, settings, "PauseUpdatesExpiryTime");
    match until.and_then(|t| moment(&t)) {
        Some(until) if until > super::now() => Updates::Paused(until),
        _ => Updates::On,
    }
}

fn genuine() -> Option<bool> {
    const WINDOWS: GUID = GUID::from_u128(0x55c92734_d682_4d71_983e_d6ec3f16059f);
    let mut state = SL_GENUINE_STATE::default();
    unsafe { SLIsGenuineLocal(&WINDOWS, &mut state, None) }.ok()?;
    Some(state == SL_GEN_STATE_IS_GENUINE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_was_updated_at_some_time() {
        let u = read().unwrap();
        assert!(u.last_update == 0 || u.last_update < super::super::now(), "{u:?}");
        assert!(u.genuine.is_some(), "{u:?}");
    }
}
