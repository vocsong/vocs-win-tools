//! Programs that start with Windows: registry, Startup folders, Store apps and logon tasks.
//!
//! Task Manager hides scheduled tasks, which is where updaters like to live.

use super::appx::Installed;
use super::registry::{self, Key};
use super::{Wide, from_wide};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
    STGM_READ,
};
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ITaskDefinition, ITaskFolder, ITaskService, TASK_DONT_ADD_PRINCIPAL_ACE,
    TASK_ENUM_HIDDEN, TASK_IGNORE_REGISTRATION_TRIGGERS, TASK_LOGON_INTERACTIVE_TOKEN_OR_PASSWORD,
    TASK_LOGON_PASSWORD, TASK_TRIGGER_BOOT, TASK_TRIGGER_LOGON, TASK_UPDATE, TaskScheduler,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{BSTR, Interface};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const STORE: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Source {
    RunUser,
    RunMachine,
    RunMachine32,
    FolderUser,
    FolderAll,
    Store,
    Task,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::RunUser => "Registry (you)",
            Self::RunMachine => "Registry (all users)",
            Self::RunMachine32 => "Registry (all users, 32-bit)",
            Self::FolderUser => "Startup folder (you)",
            Self::FolderAll => "Startup folder (all users)",
            Self::Store => "Store app",
            Self::Task => "Scheduled task",
        }
    }

    /// Where Windows records that an entry was switched off.
    fn approval(self) -> Option<(HKEY, String)> {
        let (root, name) = match self {
            Self::RunUser => (HKEY_CURRENT_USER, "Run"),
            Self::RunMachine => (HKEY_LOCAL_MACHINE, "Run"),
            Self::RunMachine32 => (HKEY_LOCAL_MACHINE, "Run32"),
            Self::FolderUser => (HKEY_CURRENT_USER, "StartupFolder"),
            Self::FolderAll => (HKEY_LOCAL_MACHINE, "StartupFolder"),
            Self::Store | Self::Task => return None,
        };
        Some((root, format!("{APPROVED}\\{name}")))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StartupEntry {
    pub name: String,
    /// Only for Store apps. Other programs say it in their file.
    pub publisher: Option<String>,
    pub command: String,
    pub exe: Option<PathBuf>,
    pub source: Source,
    /// The value, file, task or package this entry lives in.
    pub id: String,
    pub enabled: bool,
    /// The program is gone, so this entry does nothing.
    pub missing: bool,
}

pub fn list() -> Vec<StartupEntry> {
    let mut out = Vec::new();
    for (root, path, source) in [
        (HKEY_CURRENT_USER, RUN, Source::RunUser),
        (HKEY_LOCAL_MACHINE, RUN, Source::RunMachine),
        (HKEY_LOCAL_MACHINE, RUN32, Source::RunMachine32),
    ] {
        let Some(key) = Key::open(root, path) else { continue };
        for (name, command) in key.string_values() {
            if command.trim().is_empty() {
                continue;
            }
            out.push(entry(name.clone(), command, source, name));
        }
    }
    unsafe {
        // Harmless when COM is already running on this thread.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    for (var, source) in [("APPDATA", Source::FolderUser), ("ProgramData", Source::FolderAll)] {
        let Some(base) = std::env::var_os(var) else { continue };
        let folder = Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = file.path();
            let id = file.file_name().to_string_lossy().into_owned();
            if id.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let command = resolve_link(&path).unwrap_or_else(|| format!("\"{}\"", path.display()));
            out.push(entry(name, command, source, id));
        }
    }
    out.extend(store_apps());
    out.extend(logon_tasks().unwrap_or_default());
    out.sort_by_key(|e| (!e.enabled, e.name.to_lowercase()));
    out
}

/// Turns the names that programs make up for their entry into what a person would call them.
fn readable(name: &str) -> String {
    // Chrome and everything built on it: `GoogleChromeAutoLaunch_5C07D6AE…`.
    if let Some((app, id)) = name.split_once("AutoLaunch_")
        && id.len() >= 16
        && id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        let mut out = String::new();
        for c in app.chars() {
            if c.is_uppercase() && out.ends_with(char::is_lowercase) {
                out.push(' ');
            }
            out.push(c);
        }
        return out;
    }
    // What Electron does when the app does not choose a name.
    name.strip_prefix("electron.app.").unwrap_or(name).to_owned()
}

fn entry(name: String, command: String, source: Source, id: String) -> StartupEntry {
    let exe = program_of(&command);
    let missing = exe.as_ref().is_some_and(|p| p.is_absolute() && !p.exists());
    let enabled = source
        .approval()
        .and_then(|(root, path)| registry::read_binary(root, &path, &id))
        .is_none_or(|data| approved(&data));
    StartupEntry {
        name: if name.is_empty() { "(default)".into() } else { readable(&name) },
        publisher: None,
        missing,
        exe: exe.map(|exe| behind_updater(&exe, &command).unwrap_or(exe)),
        command,
        source,
        id,
        enabled,
    }
}

/// The first byte is even while an entry is allowed and odd once it was switched off.
fn approved(data: &[u8]) -> bool {
    data.first().is_none_or(|b| b & 1 == 0)
}

fn approval_value(enabled: bool, now: i64) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[0] = if enabled { 2 } else { 3 };
    if !enabled {
        out[4..].copy_from_slice(&now.to_le_bytes());
    }
    out
}

/// Pulls the program out of a command line, including unquoted paths with spaces.
pub fn program_of(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        return Some(PathBuf::from(&rest[..end]));
    }
    // Windows tries each space as a possible end, so `C:\Program Files\x.exe -a` works unquoted.
    let ends = command.match_indices(' ').map(|(i, _)| i).chain([command.len()]);
    let mut first = None;
    for end in ends {
        let candidate = &command[..end];
        if candidate.to_ascii_lowercase().ends_with(".exe") || Path::new(candidate).is_file() {
            return Some(PathBuf::from(candidate));
        }
        first.get_or_insert_with(|| PathBuf::from(candidate));
    }
    first.filter(|p| !p.as_os_str().is_empty())
}

/// Many apps are started as `Update.exe --processStart App.exe`. This finds the app itself, in its
/// newest version.
fn behind_updater(exe: &Path, command: &str) -> Option<PathBuf> {
    if !exe.file_name()?.eq_ignore_ascii_case("update.exe") {
        return None;
    }
    let (_, rest) = command.split_once("--processStart")?;
    let name = rest.trim_start_matches(['=', ' ', '"']).split(['"', ' ']).next()?;
    let versions = std::fs::read_dir(exe.parent()?).ok()?.flatten().filter_map(|folder| {
        let version = folder.file_name().to_string_lossy().strip_prefix("app-")?.to_owned();
        let numbers: Vec<u64> = version.split('.').filter_map(|n| n.parse().ok()).collect();
        let app = folder.path().join(name);
        app.is_file().then_some((numbers, app))
    });
    versions.max().map(|(_, app)| app)
}

/// Target and arguments of a `.lnk` file.
fn resolve_link(path: &Path) -> Option<String> {
    if !path.extension()?.eq_ignore_ascii_case("lnk") {
        return None;
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(Wide::new(path).as_pcwstr(), STGM_READ).ok()?;
        let mut target = [0u16; 1024];
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let mut args = [0u16; 2048];
        let _ = link.GetArguments(&mut args);
        let (target, args) = (from_wide(&target), from_wide(&args));
        if target.is_empty() {
            return None;
        }
        Some(format!("\"{target}\" {args}").trim().to_owned())
    }
}

fn store_apps() -> Vec<StartupEntry> {
    let Some(root) = Key::open(HKEY_CURRENT_USER, STORE) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let installed = Installed::read();
    for package in root.subkeys() {
        let path = format!("{STORE}\\{package}");
        let Some(key) = Key::open(HKEY_CURRENT_USER, &path) else { continue };
        for task in key.subkeys() {
            // Only startup tasks have a State value. 2 and 4 mean on.
            let Some(state) =
                registry::read_u32(HKEY_CURRENT_USER, &format!("{path}\\{task}"), "State")
            else {
                continue;
            };
            let found = installed.startup_task(&package, &task);
            out.push(StartupEntry {
                name: found.name,
                publisher: Some(found.publisher),
                command: format!("{package}!{task}"),
                exe: found.exe,
                source: Source::Store,
                id: format!("{package}\\{task}"),
                enabled: matches!(state, 2 | 4),
                missing: found.gone,
            });
        }
    }
    out
}

fn task_service() -> windows::core::Result<ITaskService> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = Default::default();
        service.Connect(&none, &none, &none, &none)?;
        Ok(service)
    }
}

fn logon_tasks() -> windows::core::Result<Vec<StartupEntry>> {
    let service = task_service()?;
    let mut out = Vec::new();
    let mut folders = vec![unsafe { service.GetFolder(&BSTR::from("\\"))? }];
    while let Some(folder) = folders.pop() {
        unsafe {
            if let Ok(children) = folder.GetFolders(0) {
                for i in 1..=children.Count().unwrap_or(0) {
                    let child: ITaskFolder = children.get_Item(&i.into())?;
                    // Windows' own maintenance tasks would drown out everything else.
                    if !child.Path()?.to_string().starts_with(r"\Microsoft\Windows") {
                        folders.push(child);
                    }
                }
            }
            let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) else { continue };
            for i in 1..=tasks.Count().unwrap_or(0) {
                let task = tasks.get_Item(&i.into())?;
                if let Ok(Some(found)) = describe_task(&task) {
                    out.push(found);
                }
            }
        }
    }
    Ok(out)
}

/// Keep the original (one-based) positions. Other triggers are never edited.
#[derive(Default)]
struct StartupTriggers {
    startup: Vec<(i32, bool)>,
    other: bool,
}

impl StartupTriggers {
    fn read(definition: &ITaskDefinition) -> windows::core::Result<Self> {
        let mut found = Self::default();
        unsafe {
            let triggers = definition.Triggers()?;
            let mut count = 0;
            triggers.Count(&mut count)?;
            for i in 1..=count {
                let trigger = triggers.get_Item(i)?;
                let mut kind = Default::default();
                trigger.Type(&mut kind)?;
                if kind == TASK_TRIGGER_LOGON || kind == TASK_TRIGGER_BOOT {
                    let mut enabled = VARIANT_BOOL::default();
                    trigger.Enabled(&mut enabled)?;
                    found.startup.push((i, enabled.as_bool()));
                } else {
                    found.other = true;
                }
            }
        }
        Ok(found)
    }

    fn active(&self, task_on: bool) -> bool {
        task_on && self.startup.iter().any(|&(_, on)| on)
    }

    fn change(&self, task_on: bool, enable: bool) -> Result<TaskChange, String> {
        if self.startup.is_empty() {
            return Err("This task no longer has a startup trigger.".into());
        }
        if self.active(task_on) == enable {
            return Ok(TaskChange::None);
        }
        // A dedicated startup task with active startup triggers needs no re-registration.
        if !self.other && self.active(true) {
            return Ok(TaskChange::Task);
        }
        if !task_on {
            return Err("The whole task is off. Review all its schedules in Task Scheduler before enabling it.".into());
        }
        // A mixed task must keep running its other schedules. Clearing the last active
        // startup trigger would lose which of the others had been disabled deliberately.
        if self.other && self.active(true) && self.startup.iter().any(|&(_, on)| !on) {
            return Err("Only some startup triggers are enabled. Choose which ones to change in Task Scheduler.".into());
        }
        Ok(TaskChange::Triggers(
            self.startup.iter().filter_map(|&(i, on)| (on != enable).then_some(i)).collect(),
        ))
    }
}

#[derive(Debug, PartialEq)]
enum TaskChange {
    None,
    Task,
    Triggers(Vec<i32>),
}

unsafe fn describe_task(
    task: &windows::Win32::System::TaskScheduler::IRegisteredTask,
) -> windows::core::Result<Option<StartupEntry>> {
    unsafe {
        let definition = task.Definition()?;
        let triggers = StartupTriggers::read(&definition)?;
        if triggers.startup.is_empty() {
            return Ok(None);
        }
        let actions = definition.Actions()?;
        let mut count = 0;
        actions.Count(&mut count)?;
        let mut command = String::new();
        for i in 1..=count {
            if let Ok(exec) = actions.get_Item(i)?.cast::<IExecAction>() {
                let (mut path, mut args) = (BSTR::new(), BSTR::new());
                exec.Path(&mut path)?;
                exec.Arguments(&mut args)?;
                let path = registry::expand_env(path.to_string().trim_matches('"'));
                command = format!("\"{path}\" {args}").trim().to_owned();
                break;
            }
        }
        let exe = program_of(&command);
        Ok(Some(StartupEntry {
            name: task.Name()?.to_string(),
            publisher: None,
            missing: exe.as_ref().is_some_and(|p| p.is_absolute() && !p.exists()),
            exe,
            command,
            source: Source::Task,
            id: task.Path()?.to_string(),
            enabled: triggers.active(task.Enabled()?.as_bool()),
        }))
    }
}

/// Switches an entry on or off the same way Task Manager does, so both always agree.
pub fn set_enabled(source: Source, id: &str, enabled: bool) -> Result<(), String> {
    if let Some((root, path)) = source.approval() {
        let value = approval_value(enabled, super::now_filetime());
        return registry::write_binary(root, &path, id, &value);
    }
    match source {
        Source::Store => {
            let path = format!("{STORE}\\{id}");
            if registry::read_u32(HKEY_CURRENT_USER, &path, "State").is_none() {
                return Err("This Store app no longer has a startup entry.".into());
            }
            registry::write_u32(HKEY_CURRENT_USER, &path, "State", if enabled { 2 } else { 1 })
        }
        _ => unsafe {
            let service = task_service().map_err(|e| e.message())?;
            let folder = service.GetFolder(&BSTR::from("\\")).map_err(|e| e.message())?;
            let task = folder.GetTask(&BSTR::from(id)).map_err(|e| e.message())?;
            let definition = task.Definition().map_err(|e| e.message())?;
            let triggers = StartupTriggers::read(&definition).map_err(|e| e.message())?;
            let task_on = task.Enabled().map_err(|e| e.message())?.as_bool();
            let indices = match triggers.change(task_on, enabled)? {
                TaskChange::None => return Ok(()),
                TaskChange::Task => {
                    return task.SetEnabled(enabled.into()).map_err(|e| e.message());
                }
                TaskChange::Triggers(indices) => indices,
            };

            // Editing a trigger requires saving the definition. Keep the original
            // principal and ACL and never run a registration trigger while updating it.
            let mut logon = Default::default();
            definition
                .Principal()
                .and_then(|p| p.LogonType(&mut logon))
                .map_err(|e| e.message())?;
            if matches!(logon, TASK_LOGON_PASSWORD | TASK_LOGON_INTERACTIVE_TOKEN_OR_PASSWORD) {
                return Err(
                    "This task needs credentials. Edit its startup triggers in Task Scheduler."
                        .into(),
                );
            }
            let list = definition.Triggers().map_err(|e| e.message())?;
            for i in indices {
                list.get_Item(i)
                    .and_then(|trigger| trigger.SetEnabled(enabled.into()))
                    .map_err(|e| e.message())?;
            }
            let flags =
                TASK_UPDATE.0 | TASK_IGNORE_REGISTRATION_TRIGGERS.0 | TASK_DONT_ADD_PRINCIPAL_ACE.0;
            let none = Default::default();
            folder
                .RegisterTaskDefinition(
                    &BSTR::from(id),
                    &definition,
                    flags,
                    &none,
                    &none,
                    logon,
                    &none,
                )
                .map(|_| ())
                .map_err(|e| e.message())
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_startup_switch_leaves_other_schedules_alone() {
        // Trigger 1 is daily. Only trigger 2 is a logon trigger.
        let mut both = StartupTriggers { startup: vec![(2, true)], other: true };
        assert_eq!(both.change(true, false), Ok(TaskChange::Triggers(vec![2])));
        assert!(both.change(false, true).is_err());
        both.startup[0].1 = false;
        assert!(!both.active(true));
        assert_eq!(both.change(true, true), Ok(TaskChange::Triggers(vec![2])));
        both.other = false;
        both.startup[0].1 = true;
        assert_eq!(both.change(true, false), Ok(TaskChange::Task));
        assert_eq!(both.change(false, true), Ok(TaskChange::Task));
        assert!(StartupTriggers::default().change(true, true).is_err());
    }

    #[test]
    fn a_round_trip_must_preserve_individually_disabled_startup_triggers() {
        // Logon is enabled, boot is disabled and a nightly trigger also runs this task.
        let mut task = StartupTriggers { startup: vec![(1, true), (2, false)], other: true };
        assert!(task.change(true, false).unwrap_err().contains("Task Scheduler"));
        assert_eq!(task.change(true, true), Ok(TaskChange::None));

        // With no nightly trigger we can toggle the task while preserving both trigger states.
        task.other = false;
        assert_eq!(task.change(true, false), Ok(TaskChange::Task));
        assert_eq!(task.change(false, true), Ok(TaskChange::Task));
    }

    #[test]
    fn finds_the_program_in_a_command() {
        let p = |s: &str| program_of(s).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(p(r#""C:\Program Files\A\a.exe" --min"#).unwrap(), r"C:\Program Files\A\a.exe");
        assert_eq!(p(r"C:\Program Files\A\a.exe --min").unwrap(), r"C:\Program Files\A\a.exe");
        assert_eq!(p("rundll32 shell32,Foo").unwrap(), "rundll32");
        assert_eq!(p("   "), None);
    }

    #[test]
    fn made_up_names_become_readable() {
        assert_eq!(readable("GoogleChromeAutoLaunch_5C07D6AE12F04B3E"), "Google Chrome");
        assert_eq!(readable("MicrosoftEdgeAutoLaunch_0123456789abcdef0"), "Microsoft Edge");
        assert_eq!(readable("electron.app.Notion"), "Notion");
        for own in ["OneDrive", "MyAutoLaunch_Tool", "AutoLaunch_12", ""] {
            assert_eq!(readable(own), own, "names that people chose stay");
        }
    }

    #[test]
    fn looks_behind_an_updater() {
        let folder = std::env::temp_dir().join(format!("vtm-updater-{}", std::process::id()));
        for version in ["app-1.0.9", "app-1.0.10", "app-2.0.0"] {
            std::fs::create_dir_all(folder.join(version)).unwrap();
        }
        // The newest folder is not finished downloading.
        for version in ["app-1.0.9", "app-1.0.10"] {
            std::fs::write(folder.join(version).join("Chat.exe"), "").unwrap();
        }
        let updater = folder.join("Update.exe");
        let find = |args: &str| behind_updater(&updater, &format!("{} {args}", updater.display()));
        let newest = folder.join("app-1.0.10").join("Chat.exe");
        assert_eq!(find("--processStart Chat.exe"), Some(newest.clone()));
        assert_eq!(find("--processStart \"Chat.exe\" --hidden"), Some(newest));
        assert_eq!(find("--processStart Other.exe"), None);
        assert_eq!(find("--checkForUpdate"), None);
        assert_eq!(behind_updater(&folder.join("Chat.exe"), "--processStart Chat.exe"), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn approval_bytes_match_task_manager() {
        assert!(approved(&[2, 0, 0, 0]) && approved(&[6, 0, 0, 0]) && approved(&[]));
        assert!(!approved(&[3, 0, 0, 0]) && !approved(&[7, 0, 0, 0]));
        assert!(approved(&approval_value(true, 5)));
        let off = approval_value(false, 0x0102_0304_0506_0708);
        assert!(!approved(&off));
        assert_eq!(off[4..], 0x0102_0304_0506_0708i64.to_le_bytes());
    }

    #[test]
    fn lists_this_machine_without_failing() {
        for e in list() {
            assert!(!e.name.is_empty());
            assert!(
                !e.id.is_empty() || e.source == Source::RunUser || e.source == Source::RunMachine
            );
        }
    }
}
