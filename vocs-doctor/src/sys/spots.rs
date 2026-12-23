//! The places that can be cleaned up. There are no others: whoever asks for one names it, and only
//! this file knows where it is.

use super::sweep::Part;
use super::{DAY, from_pwstr, from_wide, now};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath,
};
use windows::core::GUID;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Spot {
    Temporary,
    WindowsTemporary,
    Updates,
    Crashes,
    Reports,
    Graphics,
    Chrome,
    Edge,
    Brave,
    Firefox,
    Npm,
    Yarn,
    Pip,
    NuGet,
    Gradle,
    Cargo,
    Go,
    Playwright,
    RecycleBin,
    WindowsCrashes,
    HuggingFace,
}

/// What it costs to be without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    /// Nothing. Windows and programs make it again by themselves.
    Safe,
    /// Time, as it has to be downloaded again.
    Download,
    /// Only its owner knows.
    Yours,
}

/// How long temporary files have to lie around before they count as forgotten.
const QUIET: i64 = 7 * DAY;

impl Spot {
    pub const ALL: [Self; 21] = [
        Self::Temporary,
        Self::WindowsTemporary,
        Self::Updates,
        Self::Crashes,
        Self::Reports,
        Self::Graphics,
        Self::Chrome,
        Self::Edge,
        Self::Brave,
        Self::Firefox,
        Self::Npm,
        Self::Yarn,
        Self::Pip,
        Self::NuGet,
        Self::Gradle,
        Self::Cargo,
        Self::Go,
        Self::Playwright,
        Self::RecycleBin,
        Self::WindowsCrashes,
        Self::HuggingFace,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Temporary => "Temporary files",
            Self::WindowsTemporary => "Temporary files of Windows",
            Self::Updates => "Downloaded updates",
            Self::Crashes => "Crash dumps of programs",
            Self::Reports => "Error reports",
            Self::Graphics => "Cache of the graphics driver",
            Self::Chrome => "Cache of Chrome",
            Self::Edge => "Cache of Edge",
            Self::Brave => "Cache of Brave",
            Self::Firefox => "Cache of Firefox",
            Self::Npm => "Cache of npm",
            Self::Yarn => "Cache of Yarn",
            Self::Pip => "Cache of pip",
            Self::NuGet => "Packages of NuGet",
            Self::Gradle => "Cache of Gradle",
            Self::Cargo => "Cache of Cargo",
            Self::Go => "Modules of Go",
            Self::Playwright => "Browsers of Playwright",
            Self::RecycleBin => "Recycle bin",
            Self::WindowsCrashes => "Large crash dumps of Windows",
            Self::HuggingFace => "Models of Hugging Face",
        }
    }

    /// What it is, for somebody who has never heard of it.
    pub fn about(self) -> &'static str {
        match self {
            Self::Temporary => "What programs left behind. Only what has not changed for a week",
            Self::WindowsTemporary => "The same for Windows and its services",
            Self::Updates => "Older than a week. Windows downloads again what it still needs",
            Self::Crashes => "They help the makers of programs to find out why",
            Self::Reports => "What Windows wrote down for Microsoft about errors",
            Self::Graphics => "Games may take longer to start once",
            Self::Chrome | Self::Edge | Self::Brave | Self::Firefox => {
                "Parts of websites. You stay signed in, and bookmarks stay"
            }
            Self::Npm | Self::Yarn => "Packages of JavaScript projects",
            Self::Pip => "Packages of Python projects",
            Self::NuGet => "Packages of .NET projects",
            Self::Gradle => "Packages of Java and Android projects",
            Self::Cargo => "Packages of Rust projects",
            Self::Go => "Packages of Go projects",
            Self::Playwright => "\"playwright install\" gets them again",
            Self::RecycleBin => "What you threw away, on all drives",
            Self::WindowsCrashes => "They help to find out why Windows crashed",
            Self::HuggingFace => "Models for AI. Large ones take long to download again",
        }
    }

    pub fn group(self) -> Group {
        match self {
            Self::Temporary
            | Self::WindowsTemporary
            | Self::Updates
            | Self::Graphics
            | Self::Chrome
            | Self::Edge
            | Self::Brave
            | Self::Firefox => Group::Safe,
            Self::Npm
            | Self::Yarn
            | Self::Pip
            | Self::NuGet
            | Self::Gradle
            | Self::Cargo
            | Self::Go
            | Self::Playwright => Group::Download,
            Self::RecycleBin
            | Self::Crashes
            | Self::Reports
            | Self::WindowsCrashes
            | Self::HuggingFace => Group::Yours,
        }
    }

    /// Belongs to the PC and not to this user, so it takes administrator rights.
    pub fn for_everyone(self) -> bool {
        matches!(
            self,
            Self::WindowsTemporary | Self::Updates | Self::Reports | Self::WindowsCrashes
        )
    }

    /// The program that has to be closed first, as it does not expect its files to go.
    pub fn program(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Chrome => Some(("chrome.exe", "Chrome")),
            Self::Edge => Some(("msedge.exe", "Edge")),
            Self::Brave => Some(("brave.exe", "Brave")),
            Self::Firefox => Some(("firefox.exe", "Firefox")),
            _ => None,
        }
    }

    /// Where it is. Empty for the recycle bin, which only Windows itself empties.
    pub fn parts(self) -> Vec<Part> {
        if self.for_everyone() {
            return Machine::of_this_pc().map(|m| m.parts(self)).unwrap_or_default();
        }
        User::of_this_pc().map(|u| u.parts(self)).unwrap_or_default()
    }
}

/// Folders of the PC. Asked from Windows and not taken from variables, which anybody can set for a
/// program that is about to get administrator rights.
struct Machine {
    windows: PathBuf,
    data: PathBuf,
}

/// Folders of whoever runs this.
struct User {
    profile: PathBuf,
    local: PathBuf,
}

pub fn known(folder: &GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None).ok()?;
        let text = from_pwstr(path.0);
        CoTaskMemFree(Some(path.0.cast()));
        (!text.is_empty()).then(|| PathBuf::from(text))
    }
}

fn quiet(folder: PathBuf) -> Part {
    Part { untouched_since: Some(now() - QUIET), ..Part::all(folder) }
}

impl Machine {
    fn of_this_pc() -> Option<Self> {
        let mut windows = [0u16; 260];
        let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut windows)) } as usize;
        let known_length = (1..windows.len()).contains(&n);
        let windows = known_length.then(|| PathBuf::from(from_wide(&windows)))?;
        Some(Self { windows, data: known(&FOLDERID_ProgramData)? })
    }

    fn parts(&self, spot: Spot) -> Vec<Part> {
        let windows = |rest: &str| self.windows.join(rest);
        let reports = |rest: &str| self.data.join(r"Microsoft\Windows\WER").join(rest);
        match spot {
            Spot::WindowsTemporary => vec![quiet(windows("Temp"))],
            Spot::Updates => vec![quiet(windows(r"SoftwareDistribution\Download"))],
            Spot::Reports => ["ReportArchive", "ReportQueue"].map(|r| Part::all(reports(r))).into(),
            Spot::WindowsCrashes => vec![
                Part { only: Some("MEMORY.DMP"), ..Part::all(self.windows.clone()) },
                Part::all(windows("LiveKernelReports")),
            ],
            _ => Vec::new(),
        }
    }
}

impl User {
    fn of_this_pc() -> Option<Self> {
        Some(Self { profile: known(&FOLDERID_Profile)?, local: known(&FOLDERID_LocalAppData)? })
    }

    fn parts(&self, spot: Spot) -> Vec<Part> {
        let local = |rest: &str| Part::all(self.local.join(rest));
        let home = |rest: &str| Part::all(self.profile.join(rest));
        match spot {
            Spot::Temporary => vec![quiet(self.local.join("Temp"))],
            Spot::Crashes => vec![local("CrashDumps")],
            Spot::Graphics => vec![
                local("D3DSCache"),
                local(r"NVIDIA\DXCache"),
                local(r"NVIDIA\GLCache"),
                local(r"AMD\DxCache"),
            ],
            Spot::Chrome => chromium(&self.local.join(r"Google\Chrome\User Data")),
            Spot::Edge => chromium(&self.local.join(r"Microsoft\Edge\User Data")),
            Spot::Brave => chromium(&self.local.join(r"BraveSoftware\Brave-Browser\User Data")),
            Spot::Firefox => folders_in(&self.local.join(r"Mozilla\Firefox\Profiles"))
                .map(|profile| Part::all(profile.join("cache2")))
                .collect(),
            Spot::Npm => vec![local(r"npm-cache\_cacache")],
            Spot::Yarn => vec![local(r"Yarn\Cache")],
            Spot::Pip => vec![local(r"pip\Cache")],
            Spot::NuGet => vec![home(r".nuget\packages")],
            Spot::Gradle => vec![home(r".gradle\caches")],
            Spot::Cargo => vec![home(r".cargo\registry\cache"), home(r".cargo\registry\src")],
            Spot::Go => vec![home(r"go\pkg\mod")],
            Spot::Playwright => vec![local("ms-playwright")],
            Spot::HuggingFace => vec![home(r".cache\huggingface\hub")],
            _ => Vec::new(),
        }
    }
}

fn folders_in(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let known = super::local::path(folder);
    let all = known.then(|| std::fs::read_dir(folder).ok()).flatten();
    let folders = all.into_iter().flatten().flatten();
    folders.filter(|f| f.file_type().is_ok_and(|t| t.is_dir())).map(|f| f.path())
}

/// The caches of each person who uses the browser. What else is in there is theirs.
fn chromium(data: &Path) -> Vec<Part> {
    let people = folders_in(data).filter(|folder| {
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        name == "Default" || name.starts_with("Profile ")
    });
    let caches = ["Cache", "Code Cache", "GPUCache"];
    people.flat_map(|person| caches.map(|cache| Part::all(person.join(cache)))).collect()
}

#[cfg(test)]
mod tests {
    use super::super::sweep::testing::Scratch;
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_place_is_listed_once_and_described() {
        let names: HashSet<&str> = Spot::ALL.iter().map(|s| s.name()).collect();
        assert_eq!(names.len(), Spot::ALL.len());
        assert!(Spot::ALL.iter().all(|s| !s.about().is_empty() && !s.about().ends_with('.')));
    }

    /// The most that could ever be lost to a mistake in here.
    #[test]
    fn no_place_is_a_folder_that_holds_something_else() {
        let (machine, user) = (Machine::of_this_pc().unwrap(), User::of_this_pc().unwrap());
        for spot in Spot::ALL {
            let parts = spot.parts();
            if matches!(spot, Spot::Chrome | Spot::Edge | Spot::Brave | Spot::Firefox) {
                // Depends on who uses it. Another test looks at these.
                continue;
            }
            assert_eq!(parts.is_empty(), spot == Spot::RecycleBin, "{spot:?}");
            for p in parts {
                let bases = match spot.for_everyone() {
                    true => [&machine.windows, &machine.data],
                    false => [&user.local, &user.profile],
                };
                let below = bases.iter().find_map(|b| p.folder.strip_prefix(b).ok()).unwrap();
                let named = below.components().count() > 0 || p.only == Some("MEMORY.DMP");
                assert!(named, "{spot:?} would be all of {}", p.folder.display());
            }
        }
    }

    #[test]
    fn temporary_files_of_the_last_week_are_not_forgotten_ones() {
        for spot in [Spot::Temporary, Spot::WindowsTemporary, Spot::Updates] {
            let since = spot.parts()[0].untouched_since.expect("only old ones");
            assert!((now() - since - 7 * DAY).abs() < DAY / 24, "{spot:?}");
        }
    }

    #[test]
    fn only_caches_of_a_browser_and_of_everyone_who_uses_it() {
        let s = Scratch::new("browser");
        for folder in ["Default", "Profile 2", "System Profile", "Crashpad"] {
            s.file(&format!(r"{folder}\Cache\a"), 1);
            s.file(&format!(r"{folder}\Login Data"), 1);
        }
        let found: HashSet<PathBuf> = chromium(&s.0).into_iter().map(|p| p.folder).collect();
        let expected = ["Default", "Profile 2"]
            .iter()
            .flat_map(|p| ["Cache", "Code Cache", "GPUCache"].map(|c| s.0.join(p).join(c)))
            .collect();
        assert_eq!(found, expected);
    }
}
