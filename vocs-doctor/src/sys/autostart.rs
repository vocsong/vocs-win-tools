//! Everything that starts by itself: registry, Startup folders, Store apps and scheduled tasks.
//!
//! Switching something off works the way Task Manager does it, so both always agree.

use super::appx::Installed;
use super::registry::{self, Key, MACHINE, USER};
use super::{Got, Missing, Wide, com, from_wide, local};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
};
use windows::Win32::System::Registry::HKEY;
use windows::Win32::System::TaskScheduler::{
    IExecAction, IRegisteredTask, ITaskFolder, ITaskService, TASK_ENUM_HIDDEN, TASK_TRIGGER_BOOT,
    TASK_TRIGGER_LOGON, TaskScheduler,
};
use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
use windows::core::{BSTR, Interface};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const STORE: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Source {
    #[default]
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
            Self::RunMachine | Self::RunMachine32 => "Registry (all users)",
            Self::FolderUser => "Startup folder (you)",
            Self::FolderAll => "Startup folder (all users)",
            Self::Store => "Store app",
            Self::Task => "Scheduled task",
        }
    }

    /// Where Windows records that an entry was switched off.
    pub fn approval(self) -> Option<(HKEY, String)> {
        let (root, name) = match self {
            Self::RunUser => (USER, "Run"),
            Self::RunMachine => (MACHINE, "Run"),
            Self::RunMachine32 => (MACHINE, "Run32"),
            Self::FolderUser => (USER, "StartupFolder"),
            Self::FolderAll => (MACHINE, "StartupFolder"),
            Self::Store | Self::Task => return None,
        };
        Some((root, format!("{APPROVED}\\{name}")))
    }

    /// Changing it needs administrator rights.
    pub fn for_everyone(self) -> bool {
        matches!(self, Self::RunMachine | Self::RunMachine32 | Self::FolderAll | Self::Task)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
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
    /// When somebody signs in or Windows starts. Tasks can also start at other times.
    pub at_start: bool,
}

pub fn list() -> Got<Vec<Entry>> {
    com();
    let mut out = Vec::new();
    for (root, path, source) in [
        (USER, RUN, Source::RunUser),
        (MACHINE, RUN, Source::RunMachine),
        (MACHINE, RUN32, Source::RunMachine32),
    ] {
        let Some(key) = Key::open(root, path) else { continue };
        for (name, command) in key.string_values() {
            if !command.trim().is_empty() {
                out.push(entry(name.clone(), command, source, name));
            }
        }
    }
    for (var, source) in [("APPDATA", Source::FolderUser), ("ProgramData", Source::FolderAll)] {
        let Some(base) = std::env::var_os(var) else { continue };
        let folder = Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        if !local::path(&folder) {
            return Err(Missing::Failed("A Startup folder isn't on a known local disk.".into()));
        }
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
    out.extend(tasks()?);
    out.sort_by_key(|e| (!e.enabled, e.name.to_lowercase()));
    Ok(out)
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
    // Tasks for a single person carry the number of that person at the end.
    let name = name.split_once("-S-1-5-21-").map_or(name, |(name, _)| name);
    // What Electron does when the app does not choose a name.
    name.strip_prefix("electron.app.").unwrap_or(name).to_owned()
}

/// An inaccessible or skipped program isn't evidence of a broken entry.
fn known_missing(path: &Path) -> bool {
    local::path(path) && matches!(path.try_exists(), Ok(false))
}

fn entry(name: String, command: String, source: Source, id: String) -> Entry {
    let exe = program_of(&command);
    let missing = exe.as_deref().is_some_and(known_missing);
    let enabled = source
        .approval()
        .and_then(|(root, path)| registry::read_binary(root, &path, &id))
        .is_none_or(|data| approved(&data));
    Entry {
        name: if name.is_empty() { "(default)".into() } else { readable(&name) },
        publisher: None,
        missing,
        exe: exe.map(|exe| behind_updater(&exe, &command).unwrap_or(exe)),
        command,
        source,
        id,
        enabled,
        at_start: true,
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
        if candidate.to_ascii_lowercase().ends_with(".exe") || local::file(Path::new(candidate)) {
            return Some(PathBuf::from(candidate));
        }
        first.get_or_insert_with(|| PathBuf::from(candidate));
    }
    first.filter(|p| !p.as_os_str().is_empty())
}

/// Many apps are started as `Update.exe --processStart App.exe`. This finds the app itself, in its
/// newest version.
fn behind_updater(exe: &Path, command: &str) -> Option<PathBuf> {
    if !exe.file_name()?.eq_ignore_ascii_case("update.exe") || !local::path(exe) {
        return None;
    }
    let (_, rest) = command.split_once("--processStart")?;
    let name = rest.trim_start_matches(['=', ' ', '"']).split(['"', ' ']).next()?;
    let versions = std::fs::read_dir(exe.parent()?).ok()?.flatten().filter_map(|folder| {
        let version = folder.file_name().to_string_lossy().strip_prefix("app-")?.to_owned();
        let numbers: Vec<u64> = version.split('.').filter_map(|n| n.parse().ok()).collect();
        let app = folder.path().join(name);
        local::file(&app).then_some((numbers, app))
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
        // Read the stored path without resolving or checking the target.
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
        let mut args = [0u16; 2048];
        let _ = link.GetArguments(&mut args);
        let (target, args) = (registry::expand_env(&from_wide(&target)), from_wide(&args));
        if target.is_empty() {
            return None;
        }
        Some(format!("\"{target}\" {args}").trim().to_owned())
    }
}

fn store_apps() -> Vec<Entry> {
    let Some(root) = Key::open(USER, STORE) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let installed = Installed::read();
    for package in root.subkeys() {
        let path = format!("{STORE}\\{package}");
        let Some(key) = Key::open(USER, &path) else { continue };
        for task in key.subkeys() {
            // Only startup tasks have a State value. 2 and 4 mean on.
            let Some(state) = registry::read_u32(USER, &format!("{path}\\{task}"), "State") else {
                continue;
            };
            let found = installed.startup_task(&package, &task);
            out.push(Entry {
                name: found.name,
                publisher: Some(found.publisher),
                command: format!("{package}!{task}"),
                exe: found.exe,
                source: Source::Store,
                id: format!("{package}\\{task}"),
                enabled: matches!(state, 2 | 4),
                missing: found.gone,
                at_start: true,
            });
        }
    }
    out
}

fn task_service() -> windows::core::Result<ITaskService> {
    com();
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = Default::default();
        service.Connect(&none, &none, &none, &none)?;
        Ok(service)
    }
}

/// Every task that runs a program, also those of Windows itself: that is where things hide.
fn tasks() -> windows::core::Result<Vec<Entry>> {
    let service = task_service()?;
    let mut out = Vec::new();
    let mut folders = vec![unsafe { service.GetFolder(&BSTR::from("\\"))? }];
    while let Some(folder) = folders.pop() {
        unsafe {
            if let Ok(children) = folder.GetFolders(0) {
                for i in 1..=children.Count().unwrap_or(0) {
                    let child: ITaskFolder = children.get_Item(&i.into())?;
                    folders.push(child);
                }
            }
            let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) else { continue };
            for i in 1..=tasks.Count().unwrap_or(0) {
                let task = tasks.get_Item(&i.into())?;
                out.extend(describe_task(&task).ok().flatten());
            }
        }
    }
    Ok(out)
}

unsafe fn describe_task(task: &IRegisteredTask) -> windows::core::Result<Option<Entry>> {
    unsafe {
        let definition = task.Definition()?;
        let actions = definition.Actions()?;
        let mut count = 0;
        actions.Count(&mut count)?;
        let mut command = None;
        for i in 1..=count {
            if let Ok(exec) = actions.get_Item(i)?.cast::<IExecAction>() {
                let (mut path, mut args) = (BSTR::new(), BSTR::new());
                exec.Path(&mut path)?;
                exec.Arguments(&mut args)?;
                let path = registry::expand_env(path.to_string().trim_matches('"'));
                command = Some(format!("\"{path}\" {args}").trim().to_owned());
                break;
            }
        }
        // The rest calls parts of Windows by number, without a program.
        let Some(command) = command else { return Ok(None) };
        let triggers = definition.Triggers()?;
        let mut count = 0;
        triggers.Count(&mut count)?;
        let mut at_start = false;
        for i in 1..=count {
            let mut kind = Default::default();
            triggers.get_Item(i)?.Type(&mut kind)?;
            at_start |= kind == TASK_TRIGGER_LOGON || kind == TASK_TRIGGER_BOOT;
        }
        let exe = program_of(&command);
        Ok(Some(Entry {
            name: readable(&task.Name()?.to_string()),
            publisher: None,
            missing: exe.as_deref().is_some_and(known_missing),
            exe,
            command,
            source: Source::Task,
            id: task.Path()?.to_string(),
            enabled: task.Enabled()?.as_bool(),
            at_start,
        }))
    }
}

/// Switches an entry on or off the same way Task Manager does.
pub fn set_enabled(source: Source, id: &str, enabled: bool) -> Result<(), String> {
    if let Some((root, path)) = source.approval() {
        let value = approval_value(enabled, super::now());
        return registry::write_binary(root, &path, id, &value);
    }
    match source {
        Source::Store => {
            let path = format!("{STORE}\\{id}");
            if registry::read_u32(USER, &path, "State").is_none() {
                return Err("This Store app no longer has a startup entry.".into());
            }
            registry::write_u32(USER, &path, "State", if enabled { 2 } else { 1 })
        }
        _ => unsafe {
            let service = task_service().map_err(|e| e.message())?;
            let folder = service.GetFolder(&BSTR::from("\\")).map_err(|e| e.message())?;
            let task = folder.GetTask(&BSTR::from(id)).map_err(|e| e.message())?;
            task.SetEnabled(VARIANT_BOOL::from(enabled)).map_err(|e| e.message())
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_share_is_not_a_missing_program() {
        let exe = r"\\server\shared apps\Update.exe";
        let command = format!("{exe} --processStart Chat.exe");
        let item = entry("Chat".into(), command, Source::Task, "Chat".into());
        assert_eq!(item.exe.as_deref(), Some(Path::new(exe)));
        assert!(!item.missing);
    }

    #[test]
    fn offline_parser_does_not_probe_the_working_directory() {
        let command = "Cargo.toml helper.exe";
        assert_eq!(program_of(command), Some(PathBuf::from(command)));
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
        assert_eq!(readable("electron.app.Notion"), "Notion");
        assert_eq!(
            readable("OneDrive Startup Task-S-1-5-21-18-20-22-1001"),
            "OneDrive Startup Task"
        );
        for own in ["OneDrive", "MyAutoLaunch_Tool", "AutoLaunch_12", ""] {
            assert_eq!(readable(own), own, "names that people chose stay");
        }
    }

    #[test]
    fn looks_behind_an_updater() {
        let folder = std::env::temp_dir().join(format!("vdr-updater-{}", std::process::id()));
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
        assert_eq!(find("--processStart \"Chat.exe\" --hidden"), Some(newest));
        assert_eq!(find("--processStart Other.exe"), None);
        assert_eq!(find("--checkForUpdate"), None);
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
    fn lists_this_pc() {
        let all = list().unwrap();
        // Windows itself always has some.
        let of_windows =
            |e: &&Entry| e.source == Source::Task && e.id.starts_with(r"\Microsoft\Windows");
        assert!(all.iter().filter(of_windows).count() > 10, "{}", all.len());
        assert!(all.iter().all(|e| !e.name.is_empty()));
    }
}
