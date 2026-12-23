//! What takes up room and could be given back. It only adds up sizes.

use super::{Wide, system_drive, windows_folder};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Windows and programs make it again when they need it.
    Safe,
    /// Belongs to somebody. Only they know whether it is still needed.
    Yours,
    /// Windows needs it, though settings can make it smaller.
    System,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: &'static str,
    pub path: PathBuf,
    pub kind: Kind,
    pub bytes: u64,
    /// There is more, but adding it up took too long.
    pub partly: bool,
}

/// How long one place may take.
const PATIENCE: Duration = Duration::from_millis(2500);

/// Everything worth mentioning, the largest first.
pub fn places() -> Vec<Place> {
    let of = |var: &str, rest: &str| std::env::var_os(var).map(|base| Path::new(&base).join(rest));
    let windows = PathBuf::from(windows_folder());
    let drive = PathBuf::from(format!("{}\\", system_drive()));
    let folders = [
        ("Temporary files", std::env::var_os("TEMP").map(PathBuf::from), Kind::Safe),
        ("Temporary files of Windows", Some(windows.join("Temp")), Kind::Safe),
        ("Downloaded updates", Some(windows.join(r"SoftwareDistribution\Download")), Kind::Safe),
        ("The previous version of Windows", Some(drive.join("Windows.old")), Kind::Safe),
        ("Crash reports", of("ProgramData", r"Microsoft\Windows\WER"), Kind::Safe),
        ("Crash reports of programs", of("LOCALAPPDATA", "CrashDumps"), Kind::Safe),
        ("Reports of drivers that hung", Some(windows.join("LiveKernelReports")), Kind::Safe),
        ("Cache of the graphics driver", of("LOCALAPPDATA", r"NVIDIA\DXCache"), Kind::Safe),
        (
            "Cache of Chrome",
            of("LOCALAPPDATA", r"Google\Chrome\User Data\Default\Cache"),
            Kind::Safe,
        ),
        (
            "Cache of Edge",
            of("LOCALAPPDATA", r"Microsoft\Edge\User Data\Default\Cache"),
            Kind::Safe,
        ),
        ("Cache of npm", of("LOCALAPPDATA", "npm-cache"), Kind::Safe),
        ("Cache of pip", of("LOCALAPPDATA", r"pip\Cache"), Kind::Safe),
        ("Cache of NuGet", of("USERPROFILE", r".nuget\packages"), Kind::Safe),
        ("Cache of Gradle", of("USERPROFILE", r".gradle\caches"), Kind::Safe),
        ("Cache of Hugging Face", of("USERPROFILE", r".cache\huggingface"), Kind::Yours),
        ("Downloads", of("USERPROFILE", "Downloads"), Kind::Yours),
        ("Disks of Docker", of("LOCALAPPDATA", r"Docker\wsl"), Kind::Yours),
    ];
    let mut out: Vec<Place> = std::thread::scope(|scope| {
        let running: Vec<_> = folders
            .into_iter()
            .filter_map(|(name, path, kind)| Some((name, path?, kind)))
            .map(|(name, path, kind)| {
                scope.spawn(move || {
                    let (bytes, partly) = size_of_folder(&path, PATIENCE);
                    Place { name, path, kind, bytes, partly }
                })
            })
            .collect();
        running.into_iter().filter_map(|thread| thread.join().ok()).collect()
    });
    for (name, file, kind) in [
        ("The last large crash dump", windows.join("MEMORY.DMP"), Kind::Safe),
        ("For sleeping without power", drive.join("hiberfil.sys"), Kind::System),
        ("Page file", drive.join("pagefile.sys"), Kind::System),
    ] {
        let bytes = file_size(&file);
        out.push(Place { name, path: file, kind, bytes, partly: false });
    }
    let bin = recycle_bin();
    let path = PathBuf::from("shell:RecycleBinFolder");
    out.push(Place { name: "Recycle bin", path, kind: Kind::Yours, bytes: bin, partly: false });
    const WORTH: u64 = 200 << 20;
    out.retain(|p| p.bytes >= WORTH);
    out.sort_by_key(|p| std::cmp::Reverse(p.bytes));
    out
}

/// Files that Windows keeps open cannot be asked, but their folder knows their size.
fn file_size(path: &Path) -> u64 {
    let Some((folder, name)) = path.parent().zip(path.file_name()) else { return 0 };
    let mut files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let found = files.find(|f| f.file_name().eq_ignore_ascii_case(name));
    found.and_then(|f| f.metadata().ok()).map_or(0, |m| m.len())
}

/// Never follows links, and stops when it takes too long.
fn size_of_folder(path: &Path, patience: Duration) -> (u64, bool) {
    let begin = Instant::now();
    let mut total = 0;
    let mut open = vec![path.to_owned()];
    while let Some(folder) = open.pop() {
        if begin.elapsed() > patience {
            return (total, true);
        }
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            // On Windows this comes with the list and costs nothing.
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                open.push(entry.path());
            } else if kind.is_file() {
                total += entry.metadata().map_or(0, |m| m.len());
            }
        }
    }
    (total, false)
}

fn recycle_bin() -> u64 {
    let mut info =
        SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // Without a path it is about all drives.
    let read = unsafe { SHQueryRecycleBinW(Wide::new("").as_pcwstr(), &mut info) };
    if read.is_ok() { info.i64Size as u64 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_up_a_folder() {
        let folder = std::env::temp_dir().join(format!("vdr-space-{}", std::process::id()));
        std::fs::create_dir_all(folder.join(r"a\b")).unwrap();
        std::fs::write(folder.join("one"), [0u8; 1000]).unwrap();
        std::fs::write(folder.join(r"a\b\two"), [0u8; 234]).unwrap();
        assert_eq!(size_of_folder(&folder, PATIENCE), (1234, false));
        assert_eq!(file_size(&folder.join("ONE")), 1000);
        assert_eq!(file_size(&folder.join("three")), 0);
        assert!(size_of_folder(&folder, Duration::ZERO).1, "says that it gave up");
        assert_eq!(size_of_folder(&folder.join("none"), PATIENCE), (0, false));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
