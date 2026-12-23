//! What takes up room and could be given back. It only adds up sizes.

use super::spots::{self, Group, Spot};
use super::{Wide, sweep, system_drive};
use crate::model::cleanup::Large;
use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, SHQUERYRBINFO, SHQueryRecycleBinW,
};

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
pub const PATIENCE: Duration = Duration::from_millis(2500);

/// Everything worth mentioning, the largest first.
pub fn places() -> Vec<Place> {
    let of = |var: &str, rest: &str| std::env::var_os(var).map(|base| Path::new(&base).join(rest));
    let drive = PathBuf::from(format!("{}\\", system_drive()));
    let folders = [
        ("The previous version of Windows", Some(drive.join("Windows.old")), Kind::Safe),
        ("Downloads", of("USERPROFILE", "Downloads"), Kind::Yours),
        ("Disks of Docker", of("LOCALAPPDATA", r"Docker\wsl"), Kind::Yours),
    ];
    let mut out: Vec<Place> = std::thread::scope(|scope| {
        let mut running: Vec<_> = folders
            .into_iter()
            .filter_map(|(name, path, kind)| Some((name, path?, kind)))
            .map(|(name, path, kind)| {
                scope.spawn(move || {
                    let (bytes, partly) = size_of_folder(&path, PATIENCE);
                    Place { name, path, kind, bytes, partly }
                })
            })
            .collect();
        // As the page Clean up counts them, so that both say the same.
        let spots = Spot::ALL.into_iter().filter(|s| *s != Spot::RecycleBin);
        running.extend(spots.map(|spot| scope.spawn(move || place(spot))));
        running.into_iter().filter_map(|thread| thread.join().ok()).collect()
    });
    for (name, file) in [
        ("For sleeping without power", drive.join("hiberfil.sys")),
        ("Page file", drive.join("pagefile.sys")),
    ] {
        let bytes = file_size(&file);
        out.push(Place { name, path: file, kind: Kind::System, bytes, partly: false });
    }
    let (name, bytes) = (Spot::RecycleBin.name(), recycle_bin(""));
    let path = PathBuf::from("shell:RecycleBinFolder");
    out.push(Place { name, path, kind: Kind::Yours, bytes, partly: false });
    const WORTH: u64 = 200 << 20;
    out.retain(|p| p.bytes >= WORTH);
    out.sort_by_key(|p| std::cmp::Reverse(p.bytes));
    out
}

fn place(spot: Spot) -> Place {
    let begin = Instant::now();
    let parts = spot.parts();
    let size = sweep::measure(&parts, &|| begin.elapsed() < PATIENCE, &AtomicU64::new(0));
    Place {
        name: spot.name(),
        path: parts.into_iter().next().map(|p| p.folder).unwrap_or_default(),
        kind: if spot.group() == Group::Yours { Kind::Yours } else { Kind::Safe },
        bytes: size.bytes,
        partly: size.partly,
    }
}

/// From here on a file is large.
pub const LARGE: u64 = 500 << 20;

/// The largest files in the folders where people keep theirs. `go` says whether to go on.
pub fn large_files(go: &dyn Fn() -> bool) -> Vec<Large> {
    let folders = [
        FOLDERID_Downloads,
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Videos,
        FOLDERID_Pictures,
        FOLDERID_Music,
    ];
    // What is deleted there is deleted in the cloud and on every other PC too.
    let clouds: Vec<PathBuf> = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
        .iter()
        .filter_map(|var| std::env::var_os(var).map(PathBuf::from))
        .collect();
    large_in(folders.iter().filter_map(spots::known).collect(), &clouds, LARGE, go)
}

fn large_in(
    mut open: Vec<PathBuf>,
    clouds: &[PathBuf],
    least: u64,
    go: &dyn Fn() -> bool,
) -> Vec<Large> {
    const MOST: usize = 100;
    // Offline, or fetched from somewhere as soon as it is read. Either takes up no room here.
    const ELSEWHERE: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;
    let mut out: Vec<Large> = Vec::new();
    // One of these folders can be in another one.
    let mut seen = HashSet::new();
    open.retain(|folder| super::local::path(folder));
    while let Some(folder) = open.pop().filter(|_| go()) {
        let known = !seen.insert(folder.to_string_lossy().to_lowercase());
        if known || clouds.iter().any(|cloud| folder.starts_with(cloud)) {
            continue;
        }
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                open.push(entry.path());
            } else if kind.is_file()
                && let Ok(m) = entry.metadata()
                && m.file_size() >= least
                && m.file_attributes() & ELSEWHERE == 0
            {
                let path = entry.path().to_string_lossy().into_owned();
                let (size, at) = (m.file_size(), m.last_write_time() as i64);
                out.push(Large { path, bytes: size, size, at });
            }
        }
    }
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    out.truncate(MOST);
    out
}

/// Files that Windows keeps open cannot be asked, but their folder knows their size.
pub fn file_size(path: &Path) -> u64 {
    let Some((folder, name)) = path.parent().zip(path.file_name()) else { return 0 };
    let mut files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let found = files.find(|f| f.file_name().eq_ignore_ascii_case(name));
    found.and_then(|f| f.metadata().ok()).map_or(0, |m| m.len())
}

/// Never follows links, and stops when it takes too long.
pub fn size_of_folder(path: &Path, patience: Duration) -> (u64, bool) {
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

/// What is in the recycle bin of a drive such as `C:\\`, or of all of them without one.
pub fn recycle_bin(drive: &str) -> u64 {
    let mut info =
        SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    let read = unsafe { SHQueryRecycleBinW(Wide::new(drive).as_pcwstr(), &mut info) };
    if read.is_ok() { info.i64Size as u64 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::super::sweep::testing::Scratch;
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

    #[test]
    fn large_files_of_this_pc_and_not_of_the_cloud() {
        let s = Scratch::new("large");
        s.file("small.bin", 1);
        s.file("film.bin", 80);
        s.file(r"deep\er\game.bin", 200);
        s.file(r"cloud\film.bin", 300);
        let folders = || vec![s.0.clone(), s.0.join("deep")];
        let clouds = [s.0.join("cloud")];
        let found = large_in(folders(), &clouds, 50 << 10, &|| true);
        let names: Vec<&str> = found.iter().map(|f| f.path.rsplit('\\').next().unwrap()).collect();
        assert_eq!(names, ["game.bin", "film.bin"], "each once, the largest first");
        assert_eq!(found[0].size, 200 << 10);
        assert!(large_in(folders(), &clouds, 50 << 10, &|| false).is_empty());
    }
}
