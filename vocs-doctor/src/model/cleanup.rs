//! What could be cleaned up on this PC, and what somebody chose of it.

use super::finding::join;
use super::fix::{Fix, Page};
use super::format::{bytes, plural};
use crate::sys::drives::{self, Volume};
use crate::sys::spots::Spot;
use crate::sys::sweep::{self, Measured};
use crate::sys::{load, space, system_drive};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// A large file of the user.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Large {
    pub path: String,
    /// What it takes up on the drive.
    pub bytes: u64,
    /// How long it is.
    pub size: u64,
    /// When it was last written to, as a FILETIME.
    pub at: i64,
}

/// What somebody chose.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Deleted for good.
    pub spots: Vec<Spot>,
    /// Moved to the recycle bin.
    pub files: Vec<Large>,
    /// How much room that should give, and once it is done, how much it gave.
    pub bytes: u64,
}

impl Plan {
    /// Whether a copy with administrator rights may do it. That one touches no files of anybody, and
    /// takes no paths from anybody.
    pub fn only_for_everyone(&self) -> bool {
        self.files.is_empty() && self.spots.iter().all(|s| s.for_everyone())
    }

    /// What takes administrator rights, and the rest.
    pub fn split(&self) -> (Self, Self) {
        let (machine, own) = self.spots.iter().partition(|s| s.for_everyone());
        let part = |spots, files| Self { spots, files, bytes: self.bytes };
        (part(machine, Vec::new()), part(own, self.files.clone()))
    }

    pub fn is_sound(&self) -> bool {
        let once = |i: usize| !self.spots[..i].contains(&self.spots[i]);
        let whole = |f: &Large| Path::new(&f.path).is_absolute() && !f.path.contains(['\0', '\n']);
        (0..self.spots.len()).all(once)
            && self.files.iter().all(whole)
            && !(self.spots.is_empty() && self.files.is_empty())
    }
}

/// What came of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Freed {
    pub bytes: u64,
    /// Moved to the recycle bin, where it still takes up room.
    pub recycled: u64,
    /// How many files could not be removed.
    pub left: u64,
    pub stopped: bool,
}

impl Freed {
    pub fn plus(self, other: Self) -> Self {
        Self {
            bytes: self.bytes + other.bytes,
            recycled: self.recycled + other.recycled,
            left: self.left + other.left,
            stopped: self.stopped || other.stopped,
        }
    }

    /// For the way from one copy of this app to the other.
    pub fn code(self) -> String {
        format!("{} {} {} {}", self.bytes, self.recycled, self.left, u8::from(self.stopped))
    }

    pub fn from_code(text: &str) -> Option<Self> {
        let numbers: Vec<u64> = text.split(' ').map(|n| n.parse().ok()).collect::<Option<_>>()?;
        let [bytes, recycled, left, stopped] = numbers[..] else { return None };
        Some(Self { bytes, recycled, left, stopped: stopped > 0 })
    }

    pub fn sentence(self) -> String {
        let mut out = match (self.stopped, self.bytes) {
            (true, 0) if self.recycled > 0 => "Stopped.".to_owned(),
            (true, 0) => "Stopped before anything was removed.".to_owned(),
            (true, n) => format!("Stopped. Until then it freed {}.", bytes(n)),
            (false, 0) if self.recycled > 0 => String::new(),
            (false, 0) => "Nothing was removed.".into(),
            (false, n) => format!("Freed {}.", bytes(n)),
        };
        if self.recycled > 0 {
            let went = bytes(self.recycled);
            out += &format!(" {went} went to the recycle bin. Empty it to get that room too.");
        }
        if self.left > 0 {
            let stay = if self.left == 1 { "stays" } else { "stay" };
            let files = plural(self.left as usize, "file", "files");
            out += &format!(" {files} {stay}, in use or changed since.");
        }
        out.trim_start().to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub spot: Spot,
    /// Nothing while it is still being added up.
    pub size: Option<Measured>,
    /// How much it is at least, while it is still being added up.
    pub so_far: u64,
    /// How much of it is on the drive with Windows.
    pub here: u64,
    /// Its program is open, and has to be closed first.
    pub busy: bool,
}

/// Something large that this app does not remove, and how it can be done instead.
#[derive(Clone, Debug, PartialEq)]
pub struct Other {
    pub name: &'static str,
    pub bytes: u64,
    pub how: String,
    pub fix: Fix,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub rows: Vec<Row>,
    /// The largest first. Nothing while it still looks for them.
    pub files: Option<Vec<Large>>,
    pub others: Vec<Other>,
    /// The drive with Windows.
    pub volume: Option<Volume>,
    /// Nothing more comes.
    pub done: bool,
}

impl Seen {
    /// How many of the places are added up.
    pub fn known(&self) -> usize {
        self.rows.iter().filter(|r| r.size.is_some()).count()
    }

    fn adds(&mut self, others: &[Other]) {
        self.others.extend_from_slice(others);
        self.others.sort_by_key(|o| std::cmp::Reverse(o.bytes));
    }
}

type Counts = [AtomicU64; Spot::ALL.len()];

/// Looks at everything in the background, until it is dropped.
pub struct Scan {
    seen: Arc<Mutex<Seen>>,
    /// In the order of `Spot::ALL`.
    counts: Arc<Counts>,
    stop: Arc<AtomicBool>,
    /// Whether there is a real PC behind it.
    live: bool,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn lock(seen: &Mutex<Seen>) -> MutexGuard<'_, Seen> {
    seen.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Scan {
    pub fn start(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let running = load::names();
        let row = |spot: Spot| {
            let busy = spot.program().is_some_and(|(exe, _)| running.contains(exe));
            Row { spot, size: None, so_far: 0, here: 0, busy }
        };
        let first = Seen { rows: Spot::ALL.map(row).into(), ..Seen::default() };
        let scan = Self::of(first, true);
        let (seen, counts, stop) = (scan.seen.clone(), scan.counts.clone(), scan.stop.clone());
        std::thread::spawn(move || look(&seen, &counts, &stop, &wake));
        scan
    }

    /// One that has seen this already.
    #[cfg(test)]
    pub fn still(seen: Seen) -> Self {
        Self::of(seen, false)
    }

    fn of(seen: Seen, live: bool) -> Self {
        let counts = Arc::new(std::array::from_fn(|_| AtomicU64::new(0)));
        Self { seen: Arc::new(Mutex::new(seen)), counts, stop: Arc::default(), live }
    }

    pub fn seen(&self) -> Seen {
        let mut seen = lock(&self.seen).clone();
        if self.live {
            for (row, count) in seen.rows.iter_mut().zip(self.counts.iter()) {
                row.so_far = count.load(Relaxed);
            }
        }
        seen
    }

    /// Looks again which programs are open.
    pub fn look_who_runs(&self) {
        if !self.live {
            return;
        }
        let running = load::names();
        for row in &mut lock(&self.seen).rows {
            row.busy = row.spot.program().is_some_and(|(exe, _)| running.contains(exe));
        }
    }
}

fn look(seen: &Mutex<Seen>, counts: &Counts, stop: &AtomicBool, wake: &(dyn Fn() + Sync)) {
    let go = || !stop.load(Relaxed);
    let tell = |change: &dyn Fn(&mut Seen)| {
        change(&mut lock(seen));
        wake();
    };
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mine = drives::volumes().into_iter();
            let volume = mine.into_iter().find(|v| v.letter.eq_ignore_ascii_case(&system_drive()));
            tell(&|s| s.volume = volume.clone());
            let others = others();
            tell(&|s| s.adds(&others));
        });
        scope.spawn(|| {
            let files = space::large_files(&go);
            tell(&|s| s.files = Some(files.clone()));
        });
        // More at once would only make the drive jump back and forth.
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let n = next.fetch_add(1, Relaxed);
                    let Some(spot) = Spot::ALL.get(n) else { break };
                    let (size, here) = size_of(*spot, &go, &counts[n]);
                    tell(&|s| (s.rows[n].size, s.rows[n].here) = (Some(size), here));
                    if *spot == Spot::Temporary && size.kept {
                        let new = new_temporary(&go);
                        tell(&|s| s.adds(new.as_slice()));
                    }
                }
            });
        }
    });
    tell(&|s| s.done = true);
}

fn size_of(spot: Spot, go: &(dyn Fn() -> bool + Sync), so_far: &AtomicU64) -> (Measured, u64) {
    if spot == Spot::RecycleBin {
        let bytes = space::recycle_bin("");
        let here = space::recycle_bin(&format!("{}\\", system_drive()));
        return (Measured { bytes, ..Measured::default() }, here);
    }
    let parts = spot.parts();
    let size = sweep::measure(&parts, go, so_far);
    let system = PathBuf::from(system_drive() + "\\");
    let here = parts.first().is_some_and(|p| p.folder.starts_with(&system));
    (size, if here { size.bytes } else { 0 })
}

/// Programs may still need what is new among the temporary files, so it stays. It can be most of
/// it, and nobody should have to wonder where all that room went.
fn new_temporary(go: &(dyn Fn() -> bool + Sync)) -> Option<Other> {
    let part = Spot::Temporary.parts().into_iter().next()?;
    let stays = sweep::staying(&part, go).filter(|s| s.bytes >= LARGE)?;
    Some(Other {
        name: "New temporary files",
        bytes: stays.bytes,
        how: format!(
            "Changed within the last week, so they stay. The largest is {} with {}. Delete it \
             yourself if you know that nothing needs it",
            stays.largest.0,
            bytes(stays.largest.1)
        ),
        fix: Fix::show(part.folder.join(&stays.largest.0).to_string_lossy()),
    })
}

/// Anything smaller is no line of its own in `Other`.
const LARGE: u64 = 1 << 30;

/// Worth a line of its own, though only Windows or its program can make it smaller.
fn others() -> Vec<Other> {
    let drive = PathBuf::from(system_drive() + "\\");
    let folder = |path: &Path| space::size_of_folder(path, space::PATIENCE).0;
    let docker = std::env::var_os("LOCALAPPDATA").map(|l| Path::new(&l).join(r"Docker\wsl"));
    let docker = docker.unwrap_or_default();
    let mut out = vec![
        Other {
            name: "The previous version of Windows",
            bytes: folder(&drive.join("Windows.old")),
            how:
                "Without it you can't go back to that version. Windows removes it by itself after \
                  a while, or under Temporary files in Settings"
                    .into(),
            fix: Fix::settings("storagesense"),
        },
        Other {
            name: "Hibernation",
            bytes: space::file_size(&drive.join("hiberfil.sys")),
            how: "Holds what is open while the PC is off. \"powercfg /h off\" as administrator \
                  removes it, and the fast start with it"
                .into(),
            fix: Fix::settings("powersleep"),
        },
        Other {
            name: "Disks of Docker",
            bytes: folder(&docker),
            how: "\"docker system prune\" removes what no container uses".into(),
            fix: Fix::Open(Page::Folder(docker.to_string_lossy().into_owned())),
        },
    ];
    out.retain(|o| o.bytes >= LARGE);
    out
}

/// `Chrome and Edge`, those that have to be closed first.
pub fn open_programs(rows: &[Row]) -> String {
    let busy = rows.iter().filter(|r| r.busy && r.size.is_some_and(|m| m.bytes > 0));
    let names: Vec<String> =
        busy.filter_map(|r| r.spot.program()).map(|(_, name)| name.to_owned()).collect();
    if names.is_empty() { String::new() } else { join(&names) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn file(path: &str) -> Large {
        Large { path: path.into(), ..Large::default() }
    }

    #[test]
    fn administrator_rights_only_for_what_belongs_to_the_pc() {
        let plan = Plan {
            spots: vec![Spot::Temporary, Spot::Updates, Spot::RecycleBin, Spot::WindowsTemporary],
            files: vec![file(r"C:\Users\sam\film.mkv")],
            bytes: 9,
        };
        let (machine, own) = plan.split();
        assert_eq!(machine.spots, [Spot::Updates, Spot::WindowsTemporary]);
        assert_eq!(own.spots, [Spot::Temporary, Spot::RecycleBin]);
        assert!(machine.only_for_everyone() && machine.files.is_empty());
        assert!(!own.only_for_everyone() && own.files.len() == 1);
        assert_eq!((machine.bytes, own.bytes), (9, 9), "both know how much it is in all");
        assert!(!Plan { spots: Vec::new(), ..plan }.only_for_everyone());
    }

    #[test]
    fn odd_plans_are_refused() {
        let plan = |spots: &[Spot], files: &[&str]| Plan {
            spots: spots.into(),
            files: files.iter().map(|f| file(f)).collect(),
            bytes: 0,
        };
        assert!(plan(&[Spot::Temporary], &[]).is_sound());
        assert!(plan(&[], &[r"C:\a.iso"]).is_sound());
        assert!(!plan(&[], &[]).is_sound());
        assert!(!plan(&[Spot::Npm, Spot::Npm], &[]).is_sound());
        assert!(!plan(&[], &["a.iso"]).is_sound() && !plan(&[], &["C:\\a\n.iso"]).is_sound());
        assert!(
            serde_json::from_str::<Plan>(r#"{"spots":["C:\\"],"files":[],"bytes":0}"#).is_err()
        );
    }

    #[test]
    fn what_came_of_it_in_words_and_through_the_line() {
        const GB: u64 = 1 << 30;
        let freed = Freed { bytes: 3 * GB, recycled: 0, left: 1, stopped: false };
        assert_eq!(Freed::from_code(&freed.code()), Some(freed));
        assert_eq!(freed.sentence(), "Freed 3.00 GB. 1 file stays, in use or changed since.");
        let all = freed.plus(Freed { recycled: 2 * GB, stopped: true, ..Freed::default() });
        assert_eq!(Freed::from_code(&all.code()), Some(all));
        assert!(all.sentence().starts_with("Stopped. Until then it freed 3.00 GB. 2.00 GB went"));
        let moved = Freed { recycled: GB, ..Freed::default() };
        assert!(moved.sentence().starts_with("1.00 GB went to the recycle bin."));
        let halfway = Freed { stopped: true, ..moved };
        assert!(halfway.sentence().starts_with("Stopped. 1.00 GB went to the recycle bin."));
        assert_eq!(Freed::default().sentence(), "Nothing was removed.");
        assert_eq!((Freed::from_code("1 2 3"), Freed::from_code("a 0 0 0")), (None, None));
    }

    /// Only looks. Nothing on this PC is removed.
    #[test]
    fn looks_at_this_pc_and_can_be_dropped_any_time() {
        drop(Scan::start(|| {}));
        let scan = Scan::start(|| {});
        let begin = Instant::now();
        // How long all of it takes depends on the PC. The first answers come soon everywhere.
        while scan.seen().known() == 0 || scan.seen().volume.is_none() {
            assert!(begin.elapsed() < Duration::from_secs(60), "{:?}", scan.seen());
            std::thread::sleep(Duration::from_millis(20));
        }
        let seen = scan.seen();
        assert_eq!(seen.rows.len(), Spot::ALL.len());
        assert!(seen.volume.is_some_and(|v| v.free <= v.total));
    }
}
