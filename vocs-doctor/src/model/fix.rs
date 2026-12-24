//! What can be done about something with a click. Most of it only opens the right page. The rest
//! says exactly what it is going to change before it does.

use super::cleanup::Plan;
use super::format::{bytes, plural};
use crate::sys::autostart::Source;
use crate::sys::power::BALANCED;
use crate::sys::windows_folder;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fix {
    /// Changes nothing.
    Open(Page),
    Do(Action),
    /// A test in this app.
    Try(Trial),
    /// The page of this app where somebody chooses what to remove.
    CleanUp,
    /// Does the check-up again with administrator rights, which shows more.
    AsAdmin,
}

impl Fix {
    pub fn label(&self) -> String {
        match self {
            Self::Open(page) => page.label(),
            Self::Do(action) => action.button().into(),
            Self::Try(trial) => trial.button().into(),
            Self::CleanUp => "Choose what to remove".into(),
            Self::AsAdmin => "Check as administrator".into(),
        }
    }

    pub fn settings(page: &str) -> Self {
        Self::Open(Page::Settings(page.into()))
    }

    pub fn search(text: impl Into<String>) -> Self {
        Self::Open(Page::Search(text.into()))
    }

    pub fn show(file: impl Into<String>) -> Self {
        Self::Open(Page::File(file.into()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Trial {
    Memory,
    Processor,
    Drive,
    Connection,
}

impl Trial {
    pub fn button(self) -> &'static str {
        match self {
            Self::Memory => "Test the memory",
            Self::Processor => "Test the processor",
            Self::Drive => "Test the drives",
            Self::Connection => "Test the connection",
        }
    }
}

/// Programs of Windows that have a window of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    DeviceManager,
    /// Restarts the PC to test the memory, after asking when.
    MemoryDiagnostic,
    SystemProtection,
    WindowsFeatures,
    RemoteSettings,
    DiskCleanup,
    Services,
    Certificates,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Page {
    /// `windowsupdate`, for `ms-settings:windowsupdate`.
    Settings(String),
    /// A page of Windows Security: `threat`, `network`, `devicesecurity`, `appbrowser`.
    Security(String),
    Tool(Tool),
    /// Shows a file in its folder. Never starts it.
    File(String),
    Folder(String),
    /// Searches the web in the browser.
    Search(String),
    Web(String),
}

impl Page {
    pub fn label(&self) -> String {
        match self {
            Self::Settings(_) => "Open Settings".into(),
            Self::Security(_) => "Open Windows Security".into(),
            Self::Tool(tool) => match tool {
                Tool::DeviceManager => "Open Device Manager".into(),
                Tool::MemoryDiagnostic => "Windows Memory Diagnostic…".into(),
                Tool::SystemProtection => "Open System Protection".into(),
                Tool::WindowsFeatures => "Open Windows features".into(),
                Tool::RemoteSettings => "Open remote settings".into(),
                Tool::DiskCleanup => "Open Disk Cleanup".into(),
                Tool::Services => "Open Services".into(),
                Tool::Certificates => "Open the certificates".into(),
            },
            Self::File(_) => "Show the file".into(),
            Self::Folder(_) => "Open the folder".into(),
            Self::Search(_) => "Search the web".into(),
            Self::Web(_) => "Open the website".into(),
        }
    }

    /// The program and its arguments.
    pub fn target(&self) -> (String, String) {
        let system = |name: &str| format!(r"{}\System32\{name}", windows_folder());
        match self {
            Self::Settings(page) => (format!("ms-settings:{page}"), String::new()),
            Self::Security(page) => (format!("windowsdefender://{page}"), String::new()),
            Self::Tool(tool) => {
                let (file, arguments) = match tool {
                    Tool::DeviceManager => ("devmgmt.msc", ""),
                    Tool::MemoryDiagnostic => ("MdSched.exe", ""),
                    Tool::SystemProtection => ("SystemPropertiesProtection.exe", ""),
                    Tool::WindowsFeatures => ("OptionalFeatures.exe", ""),
                    Tool::RemoteSettings => ("SystemPropertiesRemote.exe", ""),
                    Tool::DiskCleanup => ("cleanmgr.exe", ""),
                    Tool::Services => ("services.msc", ""),
                    Tool::Certificates => ("certmgr.msc", ""),
                };
                (system(file), arguments.into())
            }
            Self::File(path) => {
                let explorer = format!(r"{}\explorer.exe", windows_folder());
                (explorer, format!("/select,\"{path}\""))
            }
            Self::Folder(path) => (path.clone(), String::new()),
            Self::Search(text) => {
                let text: String = text
                    .bytes()
                    .map(|b| match b {
                        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                            (b as char).to_string()
                        }
                        b' ' => "+".into(),
                        b => format!("%{b:02X}"),
                    })
                    .collect();
                (format!("https://www.google.com/search?q={text}"), String::new())
            }
            Self::Web(address) => (address.clone(), String::new()),
        }
    }
}

/// Everything this app can change or run. Nothing else is ever done, also not as administrator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Startup {
        source: Source,
        id: String,
        name: String,
        enabled: bool,
    },
    Trim(bool),
    Plan {
        id: String,
        name: String,
        /// What is in use now, to be able to go back.
        before: (String, String),
    },
    Proxy(bool),
    StartService {
        name: String,
        display: String,
    },
    Device {
        id: String,
        name: String,
        enabled: bool,
    },
    FindDevices,
    ForgetNames,
    UpdateSignatures,
    QuickScan,
    FullScan,
    CheckWindows,
    RepairWindows,
    CheckVolume(String),
    CleanUp(Plan),
}

impl Action {
    /// What the button says.
    pub fn button(&self) -> &'static str {
        match self {
            Self::Startup { enabled: false, .. } => "Switch off…",
            Self::Startup { .. } => "Switch on…",
            Self::Trim(_) => "Switch TRIM on…",
            Self::Plan { .. } => "Use the balanced plan…",
            Self::Proxy(false) => "Switch the proxy off…",
            Self::Proxy(true) => "Switch the proxy on…",
            Self::StartService { .. } => "Start it…",
            Self::Device { enabled: true, .. } => "Switch it on…",
            Self::Device { .. } => "Switch it off…",
            Self::FindDevices => "Look for devices again…",
            Self::ForgetNames => "Clear the DNS cache…",
            Self::UpdateSignatures => "Update the antivirus…",
            Self::QuickScan => "Quick scan…",
            Self::FullScan => "Full scan…",
            Self::CheckWindows => "Check Windows' files…",
            Self::RepairWindows => "Repair Windows' files…",
            Self::CheckVolume(_) => "Check the file system…",
            Self::CleanUp(_) => "Clean up…",
        }
    }

    pub fn title(&self) -> String {
        match self {
            Self::Startup { name, enabled: false, .. } => {
                format!("Stop {name} from starting by itself?")
            }
            Self::Startup { name, .. } => format!("Let {name} start by itself again?"),
            Self::Trim(true) => "Switch TRIM on?".into(),
            Self::Trim(false) => "Switch TRIM off again?".into(),
            Self::Plan { name, .. } => format!("Use the power plan \"{name}\"?"),
            Self::Proxy(false) => "Switch the proxy off?".into(),
            Self::Proxy(true) => "Switch the proxy on again?".into(),
            Self::StartService { display, .. } => format!("Start {display}?"),
            Self::Device { name, enabled: true, .. } => format!("Switch {name} on?"),
            Self::Device { name, .. } => format!("Switch {name} off again?"),
            Self::FindDevices => "Look for devices again?".into(),
            Self::ForgetNames => "Clear the DNS cache?".into(),
            Self::UpdateSignatures => "Update the signatures of the antivirus?".into(),
            Self::QuickScan => "Start a quick scan?".into(),
            Self::FullScan => "Start a full scan?".into(),
            Self::CheckWindows => "Check the files of Windows?".into(),
            Self::RepairWindows => "Repair the files of Windows?".into(),
            Self::CheckVolume(letter) => format!("Check the file system of {letter}?"),
            Self::CleanUp(plan) if plan.spots.is_empty() => {
                let files = plural(plan.files.len(), "file", "files");
                format!("Move {files} to the recycle bin?")
            }
            Self::CleanUp(plan) if plan.bytes == 0 => "Clean this up?".into(),
            Self::CleanUp(plan) => format!("Clean up {}?", bytes(plan.bytes)),
        }
    }

    /// What it means for the person in front of the PC.
    pub fn explain(&self) -> &'static str {
        match self {
            Self::Startup { enabled: false, .. } => {
                "It stays installed, and you can still open it yourself. Task Manager shows it as \
                 switched off too."
            }
            Self::Startup { .. } => "It starts with Windows again from the next time on.",
            Self::Trim(_) => {
                "Windows then tells solid state drives which blocks are free, which keeps them fast. \
                 This is how Windows is set up by default."
            }
            Self::Plan { .. } => {
                "The processor saves power while there is little to do, and still runs at full \
                 speed when it is needed."
            }
            Self::Proxy(false) => {
                "Browsers and other programs connect directly again. Leave it on if your company or \
                 school told you to use it."
            }
            Self::Proxy(true) => "Browsers and other programs go through the proxy again.",
            Self::StartService { .. } => "It runs until it ends or Windows is restarted.",
            Self::Device { enabled: true, .. } => "Windows starts using it right away.",
            Self::Device { .. } => "Windows stops using it.",
            Self::FindDevices => {
                "Windows looks at everything that is connected, and installs drivers it has itself."
            }
            Self::ForgetNames => {
                "Windows asks again for the addresses of websites. Nothing is lost."
            }
            Self::UpdateSignatures => "Windows downloads the latest ones from Microsoft.",
            Self::QuickScan => {
                "Windows' own antivirus looks at the places where malware usually sits. Takes a few \
                 minutes. You can go on working."
            }
            Self::FullScan => {
                "Windows' own antivirus looks at every file on every drive. This can take hours and \
                 slows the PC down. You can go on working."
            }
            Self::CheckWindows => {
                "Compares the files of Windows with the originals and repairs nothing yet. Takes 5 \
                 to 20 minutes."
            }
            Self::RepairWindows => {
                "Replaces damaged files of Windows, and downloads the originals from Microsoft if it \
                 has to. Your own files are left alone. Takes 10 to 40 minutes."
            }
            Self::CheckVolume(_) => {
                "Looks for errors while Windows runs, and repairs what it can. The drive stays \
                 usable. Takes a few minutes, or longer with many files."
            }
            Self::CleanUp(plan) if plan.spots.is_empty() => {
                "You can still take them back from there. The room is only free once you empty the \
                 recycle bin."
            }
            Self::CleanUp(plan) if plan.files.is_empty() => {
                "This is deleted for good, and does not go to the recycle bin. What is in use stays."
            }
            Self::CleanUp(_) => {
                "The places are deleted for good. Your large files only go to the recycle bin, and \
                 give room once you empty it. What is in use stays."
            }
        }
    }

    /// Precisely what will be changed or run, for those who want to know.
    pub fn exactly(&self) -> Vec<String> {
        let commands = self.commands();
        if !commands.is_empty() {
            return commands
                .iter()
                .map(|(program, args)| {
                    let name = program.rsplit('\\').next().unwrap_or(program);
                    format!("{name} {}", args.join(" ")).trim().to_owned()
                })
                .collect();
        }
        let settings = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
        match self {
            Self::Startup { source, id, enabled, .. } => match source.approval() {
                Some((_, path)) => {
                    let root = if source.for_everyone() { "HKLM" } else { "HKCU" };
                    vec![format!(r"{root}\{path}, {id}: {}", if *enabled { "02" } else { "03" })]
                }
                None if *source == Source::Task => {
                    vec![format!("Scheduled task {id}: {}", if *enabled { "on" } else { "off" })]
                }
                None => vec![format!("Startup of {id}: {}", if *enabled { "on" } else { "off" })],
            },
            Self::Proxy(on) => vec![format!("{settings}, ProxyEnable: {}", u8::from(*on))],
            Self::StartService { name, .. } => vec![format!("Service {name}: start")],
            Self::CleanUp(plan) => {
                let spots = plan.spots.iter().map(|spot| {
                    let parts = spot.parts();
                    let places: Vec<String> = parts
                        .iter()
                        .map(|p| p.folder.join(p.only.unwrap_or_default()).display().to_string())
                        .collect();
                    let quiet = parts.iter().any(|p| p.untouched_since.is_some());
                    let only = if quiet { ", only what has not changed for a week" } else { "" };
                    match places.is_empty() {
                        true => format!("{}: all of it", spot.name()),
                        false => format!("{}: {}{only}", spot.name(), places.join(", ")),
                    }
                });
                let files = plan.files.iter().map(|f| format!("To the recycle bin: {}", f.path));
                spots.chain(files).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The programs of Windows that do it. Always with their full path, so that nothing else with
    /// the same name can be started instead.
    pub fn commands(&self) -> Vec<(String, Vec<String>)> {
        let system = |name: &str, args: &[&str]| {
            let program = format!(r"{}\System32\{name}", windows_folder());
            (program, args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
        };
        let antivirus = |args: &[&str]| {
            let base = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
            let program = format!(r"{base}\Windows Defender\MpCmdRun.exe");
            (program, args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
        };
        match self {
            Self::Trim(on) => {
                let value = if *on { "0" } else { "1" };
                vec![system("fsutil.exe", &["behavior", "set", "DisableDeleteNotify", value])]
            }
            Self::Plan { id, .. } => vec![system("powercfg.exe", &["/setactive", id])],
            Self::Device { id, enabled, .. } => {
                let what = if *enabled { "/enable-device" } else { "/disable-device" };
                vec![system("pnputil.exe", &[what, id])]
            }
            Self::FindDevices => vec![system("pnputil.exe", &["/scan-devices"])],
            Self::ForgetNames => vec![system("ipconfig.exe", &["/flushdns"])],
            Self::UpdateSignatures => vec![antivirus(&["-SignatureUpdate"])],
            Self::QuickScan => vec![antivirus(&["-Scan", "-ScanType", "1"])],
            Self::FullScan => vec![antivirus(&["-Scan", "-ScanType", "2"])],
            Self::CheckWindows => vec![
                system("Dism.exe", &["/Online", "/Cleanup-Image", "/ScanHealth"]),
                system("sfc.exe", &["/verifyonly"]),
            ],
            // First what the files are repaired from, then the files.
            Self::RepairWindows => vec![
                system("Dism.exe", &["/Online", "/Cleanup-Image", "/RestoreHealth"]),
                system("sfc.exe", &["/scannow"]),
            ],
            Self::CheckVolume(letter) => vec![system("chkdsk.exe", &[letter, "/scan"])],
            Self::Startup { .. }
            | Self::Proxy(_)
            | Self::StartService { .. }
            | Self::CleanUp(_) => Vec::new(),
        }
    }

    pub fn needs_admin(&self) -> bool {
        match self {
            Self::Startup { source, .. } => source.for_everyone(),
            Self::CleanUp(plan) => plan.spots.iter().any(|s| s.for_everyone()),
            Self::Plan { .. }
            | Self::Proxy(_)
            | Self::UpdateSignatures
            | Self::QuickScan
            | Self::FullScan => false,
            _ => true,
        }
    }

    /// What puts things back as they were. Scans and repairs have nothing to go back to.
    pub fn undo(&self) -> Option<Self> {
        match self {
            Self::Startup { source, id, name, enabled } => Some(Self::Startup {
                source: *source,
                id: id.clone(),
                name: name.clone(),
                enabled: !enabled,
            }),
            Self::Trim(on) => Some(Self::Trim(!on)),
            Self::Plan { id, name, before } => Some(Self::Plan {
                id: before.0.clone(),
                name: before.1.clone(),
                before: (id.clone(), name.clone()),
            }),
            Self::Proxy(on) => Some(Self::Proxy(!on)),
            Self::Device { id, name, enabled } => {
                Some(Self::Device { id: id.clone(), name: name.clone(), enabled: !enabled })
            }
            _ => None,
        }
    }

    /// Runs for a while and has something to show meanwhile.
    pub fn takes_long(&self) -> bool {
        matches!(
            self,
            Self::UpdateSignatures
                | Self::QuickScan
                | Self::FullScan
                | Self::CheckWindows
                | Self::RepairWindows
                | Self::CheckVolume(_)
                | Self::CleanUp(_)
        )
    }

    /// What it says in the list of changes afterwards.
    pub fn done(&self) -> String {
        match self {
            Self::Startup { name, enabled: false, .. } => {
                format!("{name} no longer starts by itself")
            }
            Self::Startup { name, .. } => format!("{name} starts by itself again"),
            Self::Trim(true) => "TRIM is on".into(),
            Self::Trim(false) => "TRIM is off".into(),
            Self::Plan { name, .. } => format!("The power plan is \"{name}\""),
            Self::Proxy(true) => "The proxy is on".into(),
            Self::Proxy(false) => "The proxy is off".into(),
            Self::StartService { display, .. } => format!("{display} runs"),
            Self::Device { name, enabled: true, .. } => format!("{name} is on"),
            Self::Device { name, .. } => format!("{name} is off"),
            Self::FindDevices => "Windows looked for devices".into(),
            Self::ForgetNames => "The DNS cache is empty".into(),
            Self::UpdateSignatures => "The signatures of the antivirus are up to date".into(),
            Self::QuickScan => "The quick scan is done".into(),
            Self::FullScan => "The full scan is done".into(),
            Self::CheckWindows => "The files of Windows were checked".into(),
            Self::RepairWindows => "The files of Windows were repaired".into(),
            Self::CheckVolume(letter) => format!("The file system of {letter} was checked"),
            Self::CleanUp(plan) => match (plan.bytes, plan.files.len()) {
                (0, 0) => "Cleaned up".into(),
                (0, n) => format!("Moved {} to the recycle bin", plural(n, "file", "files")),
                (n, _) => format!("Cleaned up {}", bytes(n)),
            },
        }
    }

    /// Whether every part of it is something this app would ask for. An elevated copy checks this
    /// before it does anything, as anybody could have started it.
    pub fn is_sound(&self) -> bool {
        let guid = |id: &str| {
            id.len() == BALANCED.len() && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        };
        match self {
            Self::Plan { id, .. } => guid(id),
            Self::CheckVolume(letter) => {
                matches!(letter.as_bytes(), [b'A'..=b'Z', b':'])
            }
            // An instance id has no quotes or control characters, and starts with its bus.
            Self::Device { id, .. } => {
                id.contains('\\') && !id.starts_with(['/', '-']) && !id.contains(['"', '\n', '\r'])
            }
            Self::CleanUp(plan) => plan.is_sound(),
            Self::Startup { id, .. } | Self::StartService { name: id, .. } => {
                !id.contains(['\0', '\n', '\r'])
            }
            _ => true,
        }
    }
}

#[cfg(test)]
pub mod testing {
    use super::super::cleanup::Large;
    use super::*;
    use crate::sys::spots::Spot;

    /// One of each kind.
    pub fn every_action() -> Vec<Action> {
        let startup = |source, enabled| Action::Startup {
            source,
            id: "Tool".into(),
            name: "Tool".into(),
            enabled,
        };
        vec![
            startup(Source::RunUser, false),
            startup(Source::RunMachine, true),
            startup(Source::Task, false),
            startup(Source::Store, false),
            Action::Trim(true),
            Action::Plan {
                id: BALANCED.into(),
                name: "Balanced".into(),
                before: (crate::sys::power::SAVER.into(), "Power saver".into()),
            },
            Action::Proxy(false),
            Action::StartService { name: "Spooler".into(), display: "Print Spooler".into() },
            Action::Device { id: r"PCI\VEN_1\2".into(), name: "Card".into(), enabled: true },
            Action::FindDevices,
            Action::ForgetNames,
            Action::UpdateSignatures,
            Action::QuickScan,
            Action::FullScan,
            Action::CheckWindows,
            Action::RepairWindows,
            Action::CheckVolume("C:".into()),
            Action::CleanUp(Plan {
                spots: vec![Spot::Temporary, Spot::Updates, Spot::RecycleBin],
                files: vec![Large { path: r"C:\Films\a.mkv".into(), ..Large::default() }],
                bytes: 5 << 30,
            }),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::testing::every_action;
    use super::*;
    use std::path::Path;

    #[test]
    fn everything_is_explained_before_it_is_done() {
        for a in every_action() {
            assert!(a.title().ends_with('?'), "{a:?}");
            assert!(!a.explain().is_empty() && !a.done().is_empty(), "{a:?}");
            assert!(a.button().ends_with('…'), "{a:?} asks first, and its button says so");
            assert!(!a.exactly().is_empty(), "{a:?} does not say what it does");
            assert!(a.is_sound(), "{a:?}");
        }
    }

    #[test]
    fn undoing_twice_is_where_it_began() {
        let undoable: Vec<Action> =
            every_action().into_iter().filter(|a| a.undo().is_some()).collect();
        assert!(undoable.len() >= 6);
        for a in undoable {
            let back = a.undo().unwrap();
            assert_ne!(back, a);
            assert_eq!(back.undo(), Some(a));
        }
    }

    #[test]
    fn only_programs_of_windows_are_started() {
        let root = windows_folder().to_lowercase();
        for a in every_action() {
            for (program, _) in a.commands() {
                assert!(Path::new(&program).is_absolute(), "{program}");
                let own = program.to_lowercase().starts_with(&root);
                assert!(own || program.contains("Windows Defender"), "{program}");
                assert!(Path::new(&program).is_file(), "{program} is not on this PC");
            }
        }
        for tool in [
            Tool::DeviceManager,
            Tool::MemoryDiagnostic,
            Tool::SystemProtection,
            Tool::WindowsFeatures,
            Tool::RemoteSettings,
            Tool::DiskCleanup,
            Tool::Services,
            Tool::Certificates,
        ] {
            let (file, _) = Page::Tool(tool).target();
            assert!(Path::new(&file).is_file(), "{file} is not on this PC");
        }
    }

    #[test]
    fn made_up_requests_are_refused() {
        let device =
            |id: &str| Action::Device { id: id.into(), name: String::new(), enabled: true };
        assert!(!device("/remove-device").is_sound() && !device("a\\b\" /x").is_sound());
        assert!(!Action::CheckVolume("C: /f".into()).is_sound());
        assert!(!Action::CheckVolume("..".into()).is_sound());
        let plan = Action::Plan {
            id: "x /delete 381b4222-f694-41f0-9685-ff5".into(),
            name: String::new(),
            before: Default::default(),
        };
        assert!(!plan.is_sound());
    }

    #[test]
    fn actions_survive_being_written_down() {
        for a in every_action() {
            let text = serde_json::to_string(&Fix::Do(a.clone())).unwrap();
            assert_eq!(serde_json::from_str::<Fix>(&text).unwrap(), Fix::Do(a));
        }
    }

    #[test]
    fn web_searches_are_encoded() {
        let (address, _) = Page::Search("B760 PRO & drivers".into()).target();
        assert_eq!(address, "https://www.google.com/search?q=B760+PRO+%26+drivers");
        assert!(Page::File(r"C:\a b\c.exe".into()).target().1.ends_with("\"C:\\a b\\c.exe\""));
    }
}
