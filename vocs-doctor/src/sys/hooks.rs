//! The less known places where something can hook itself into Windows. Most of them are empty or
//! have the same value on every PC, so whatever else is there is worth a look.

use super::registry::{self, Key, MACHINE, USER};
use super::wmi;
use super::{Got, windows_folder};
use std::time::Duration;
use windows::Win32::System::Registry::HKEY;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Starts in place of another program.
    Debugger,
    /// Starts when another program ends.
    Watcher,
    /// Takes the place of the desktop, or comes along with it.
    Shell,
    /// A library that is loaded into other programs.
    Library,
    /// Gets to see passwords when somebody signs in.
    SignIn,
    /// Runs before Windows has started.
    Boot,
    /// Runs when something happens, from inside WMI.
    Wmi,
    /// Runs when somebody signs in.
    Script,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hook {
    pub kind: Kind,
    /// The program it is attached to, where there is one.
    pub target: String,
    pub value: String,
    /// Where it is, to find it in the registry editor.
    pub place: String,
}

const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const NT32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows NT\CurrentVersion";
const CONTROL: &str = r"SYSTEM\CurrentControlSet\Control";

/// Everything that is not as Windows sets it up.
pub fn list() -> Vec<Hook> {
    let mut out = Vec::new();
    for base in [NT, NT32] {
        let options = format!(r"{base}\Image File Execution Options");
        each_program(&options, "Debugger", Kind::Debugger, &mut out);
        each_program(
            &format!(r"{base}\SilentProcessExit"),
            "MonitorProcess",
            Kind::Watcher,
            &mut out,
        );
        libraries(base, &mut out);
    }
    let windows = windows_folder().to_lowercase();
    for (root, name) in
        [(MACHINE, "Shell"), (USER, "Shell"), (MACHINE, "Userinit"), (MACHINE, "Taskman")]
    {
        let path = format!(r"{NT}\Winlogon");
        let Some(value) = registry::read_string(root, &path, name) else { continue };
        if !as_windows_ships(name, &value, &windows) {
            out.push(hook(Kind::Shell, "", value, root, &path, name));
        }
    }
    let lsa = format!(r"{CONTROL}\Lsa");
    for name in ["Authentication Packages", "Security Packages", "Notification Packages"] {
        for value in registry::read_list(MACHINE, &lsa, name) {
            // The first one is what an empty list looks like.
            const OWN: [&str; 14] = [
                "\"\"",
                "msv1_0",
                "scecli",
                "rassfm",
                "kerberos",
                "schannel",
                "wdigest",
                "tspkg",
                "pku2u",
                "cloudap",
                "livessp",
                "negoexts",
                "sfc",
                "fveskybackup",
            ];
            if !OWN.contains(&value.to_lowercase().as_str()) {
                out.push(hook(Kind::SignIn, "", value, MACHINE, &lsa, name));
            }
        }
    }
    let session = format!(r"{CONTROL}\Session Manager");
    for value in registry::read_list(MACHINE, &session, "BootExecute") {
        // Also how Windows schedules a check of a drive.
        if !value.to_lowercase().starts_with("autocheck autochk") {
            out.push(hook(Kind::Boot, "", value, MACHINE, &session, "BootExecute"));
        }
    }
    let certs = format!(r"{session}\AppCertDlls");
    for (name, value) in Key::open(MACHINE, &certs).map(|k| k.string_values()).unwrap_or_default() {
        out.push(hook(Kind::Library, "", value, MACHINE, &certs, &name));
    }
    if let Some(value) = registry::read_string(USER, "Environment", "UserInitMprLogonScript") {
        out.push(hook(Kind::Script, "", value, USER, "Environment", "UserInitMprLogonScript"));
    }
    out
}

fn hook(kind: Kind, target: &str, value: String, root: HKEY, path: &str, name: &str) -> Hook {
    let root = if root == USER { "HKCU" } else { "HKLM" };
    Hook { kind, target: target.into(), value, place: format!(r"{root}\{path}, {name}") }
}

fn each_program(path: &str, name: &str, kind: Kind, out: &mut Vec<Hook>) {
    let Some(key) = Key::open(MACHINE, path) else { return };
    for program in key.subkeys() {
        let path = format!(r"{path}\{program}");
        if let Some(value) = registry::read_string(MACHINE, &path, name).filter(|v| !v.is_empty()) {
            // The 32-bit half shows the same entries again.
            if !out.iter().any(|h| h.kind == kind && h.target == program && h.value == value) {
                out.push(hook(kind, &program, value, MACHINE, &path, name));
            }
        }
    }
}

fn libraries(base: &str, out: &mut Vec<Hook>) {
    let path = format!(r"{base}\Windows");
    let on = registry::read_u32(MACHINE, &path, "LoadAppInit_DLLs") == Some(1);
    let value = registry::read_string(MACHINE, &path, "AppInit_DLLs").unwrap_or_default();
    if on && !value.trim().is_empty() {
        out.push(hook(Kind::Library, "", value, MACHINE, &path, "AppInit_DLLs"));
    }
}

fn as_windows_ships(name: &str, value: &str, windows: &str) -> bool {
    let value = value.to_lowercase();
    let mut parts = value.split(',').map(str::trim).filter(|p| !p.is_empty());
    match name {
        "Shell" => parts.all(|p| p == "explorer.exe" || p == format!(r"{windows}\explorer.exe")),
        "Userinit" => {
            parts.all(|p| p == "userinit.exe" || p == format!(r"{windows}\system32\userinit.exe"))
        }
        _ => parts.next().is_none(),
    }
}

/// Things that run on an event from inside WMI. Windows has none that starts a program.
pub fn wmi_consumers(patience: Duration) -> Got<Vec<Hook>> {
    let mut out = Vec::new();
    for (class, field) in [
        ("CommandLineEventConsumer", "CommandLineTemplate"),
        ("ActiveScriptEventConsumer", "ScriptText"),
    ] {
        for [name, value] in wmi::read("root/subscription", class, ["Name", field], patience)? {
            out.push(Hook {
                kind: Kind::Wmi,
                target: String::new(),
                value: value.text().chars().take(300).collect(),
                place: format!(r"WMI root\subscription, {class} {}", name.text()),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_windows_ships_is_not_a_hook() {
        let ok = |name, value| as_windows_ships(name, value, r"c:\windows");
        assert!(ok("Shell", "explorer.exe") && ok("Shell", r"C:\Windows\explorer.exe"));
        assert!(ok("Userinit", r"C:\Windows\system32\userinit.exe,"));
        assert!(ok("Taskman", ""));
        assert!(!ok("Shell", "explorer.exe, evil.exe"));
        assert!(!ok("Userinit", r"C:\Windows\system32\userinit.exe,C:\x.exe"));
        assert!(!ok("Taskman", "x.exe"));
    }

    #[test]
    fn this_pc_can_be_read() {
        for h in list() {
            assert!(!h.value.is_empty() && h.place.starts_with("HK"), "{h:?}");
            // The sign-in packages of Windows itself must all be known.
            assert!(h.kind != Kind::SignIn || !h.value.starts_with("msv1"), "{h:?}");
        }
        assert!(wmi_consumers(Duration::from_secs(20)).is_ok());
    }
}
