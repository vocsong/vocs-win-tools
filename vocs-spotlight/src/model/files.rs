//! Keeps the index of files complete: from disk at first, then from the drives, then change by change.

use super::config::{Config, staging, write_whole};
use super::index::{Index, Item, TOP};
use crate::sys::{self, walk, watch};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};
use watch::Change;

/// Changes are collected for this long, because they seldom come alone.
const GATHER: Duration = Duration::from_millis(1200);
const SAVE_EVERY: Duration = Duration::from_secs(600);
/// Files that are changed in place are not reported, because that happens all the time. Reading
/// everything again now and then keeps their dates right.
const REFRESH_EVERY: Duration = Duration::from_secs(6 * 3600);
/// A drive that is too busy to follow is not read again and again.
const RESCAN_EVERY: Duration = Duration::from_secs(600);

/// Folders whose contents stay out.
#[derive(Clone, Debug, Default)]
pub struct Skip {
    names: HashSet<String>,
    cache: Option<(String, [String; 2])>,
}

/// Below `AppData` these only ever hold things that programs wrote for themselves.
const CACHES: [&str; 10] = [
    "cache",
    "cache_data",
    "code cache",
    "gpucache",
    "cachestorage",
    "service worker",
    "indexeddb",
    "temp",
    "inetcache",
    "crashdumps",
];

impl Skip {
    pub fn new(names: &[String]) -> Self {
        Self { names: names.iter().map(|n| n.to_lowercase()).collect(), cache: None }
    }

    /// Keep just our own files out. A neighbour named index.bin in another folder is a user file.
    fn with_cache(mut self, saved: Option<&Path>) -> Self {
        self.cache = saved.and_then(|p| {
            let path = std::path::absolute(p).ok()?;
            let folder =
                path.parent()?.to_str()?.trim_start_matches(r"\\?\").trim_end_matches('\\');
            Some((
                folder.to_owned(),
                [
                    path.file_name()?.to_str()?.to_owned(),
                    staging(&path).file_name()?.to_str()?.to_owned(),
                ],
            ))
        });
        self
    }

    fn cache_file(&self, folder: &str, name: &str) -> bool {
        self.cache.as_ref().is_some_and(|(parent, names)| {
            names.iter().any(|n| n.eq_ignore_ascii_case(name))
                && (folder.eq_ignore_ascii_case(parent)
                    || folder.to_lowercase() == parent.to_lowercase())
        })
    }

    /// Whether to stay out of the folder `name` in `parent`.
    fn stays_out(&self, parent: &str, name: &str) -> bool {
        let name = name.to_lowercase();
        self.names.contains(&name)
            || (CACHES.contains(&name.as_str()) && parent.to_lowercase().contains(r"\appdata\"))
    }

    fn covers(&self, path: &str) -> bool {
        let mut end = 0;
        path.split('\\').any(|name| {
            let parent = &path[..end];
            end += name.len() + 1;
            !name.is_empty() && self.stays_out(parent, name)
        })
    }
}

/// What build tools put into folders that can be made again. See <https://bford.info/cachedir>.
const CACHE_TAG: &str = "CACHEDIR.TAG";

fn list(path: &str, buffer: &mut walk::Buffer, skip: &Skip) -> Option<Vec<Item>> {
    let mut items = walk::list(path, buffer)?;
    items.retain(|i| !skip.cache_file(path, &i.name));
    match items.iter().any(|i| i.name == CACHE_TAG) {
        true => Some(Vec::new()),
        false => Some(items),
    }
}

#[derive(Default)]
pub struct Files {
    index: RwLock<Index>,
    /// How many there are, for the window, which must never wait for the index.
    count: AtomicUsize,
    /// Goes up with every change.
    revision: AtomicU64,
    /// Nothing was known before the scan that runs now.
    first: AtomicBool,
    /// Entries found so far by the scan that runs now.
    scanned: AtomicUsize,
    scanning: AtomicBool,
    asks: Mutex<Option<Sender<Ask>>>,
    startup: Startup,
}

/// The first scan may be over before the CLI gets scheduled. Keep its outcome independently
/// of the progress counters, which are reset for each later scan.
#[derive(Default)]
struct Startup {
    state: Mutex<Phase>,
    changed: Condvar,
}

#[derive(Default)]
enum Phase {
    #[default]
    Starting,
    Cached,
    Ready,
    Failed(String),
}

impl Startup {
    fn set(&self, phase: Phase) {
        *self.state.lock().unwrap() = phase;
        self.changed.notify_all();
    }

    fn wait(&self, full: bool, timeout: Duration) -> Result<(), String> {
        let (state, _) = self
            .changed
            .wait_timeout_while(self.state.lock().unwrap(), timeout, |phase| {
                matches!(phase, Phase::Starting) || (full && matches!(phase, Phase::Cached))
            })
            .unwrap();
        match &*state {
            Phase::Failed(error) => Err(error.clone()),
            Phase::Ready => Ok(()),
            Phase::Cached if !full => Ok(()),
            _ => Err("Timed out waiting for the file index. Run vsp --index to try again.".into()),
        }
    }
}

enum Ask {
    Change(Change),
    Rescan(Skip),
    /// Answers when it is done.
    Save(Sender<()>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub count: usize,
    /// How far the current scan got.
    pub scanning: Option<usize>,
    /// It is the first scan ever, so much is still missing.
    pub first: bool,
}

impl Files {
    /// Fixed contents, for tests.
    pub fn still(index: Index) -> Self {
        let count = AtomicUsize::new(index.len());
        let files = Self { index: RwLock::new(index), count, ..Self::default() };
        files.startup.set(Phase::Ready);
        files
    }

    pub fn start(
        skip: Skip,
        saved: Option<PathBuf>,
        changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        let files = Arc::new(Self::default());
        let (to, asks) = channel();
        *files.asks.lock().unwrap() = Some(to.clone());
        let (changes, reported) = channel();
        let mut keeper = Keeper {
            files: files.clone(),
            skip: skip.with_cache(saved.as_deref()),
            saved,
            changed,
            asks,
            dirty: false,
            watched: HashSet::new(),
            changes,
        };
        if let Err(error) = std::thread::Builder::new().name("changes".into()).spawn(move || {
            while let Ok(change) = reported.recv() {
                if to.send(Ask::Change(change)).is_err() {
                    break;
                }
            }
        }) {
            files.startup.set(Phase::Failed(format!("Could not start the file monitor: {error}")));
        } else if let Err(error) =
            std::thread::Builder::new().name("files".into()).spawn(move || keeper.run())
        {
            files.startup.set(Phase::Failed(format!("Could not start the file indexer: {error}")));
        }
        files
    }

    pub fn wait_ready(&self, full: bool, timeout: Duration) -> Result<(), String> {
        self.startup.wait(full, timeout)
    }

    pub fn read<R>(&self, look: impl FnOnce(&Index) -> R) -> R {
        look(&self.index.read().unwrap())
    }

    pub fn status(&self) -> Status {
        let scanning = self.scanning.load(Relaxed).then(|| self.scanned.load(Relaxed));
        Status { count: self.count.load(Relaxed), scanning, first: self.first.load(Relaxed) }
    }

    #[cfg(test)]
    pub fn change(&self, change: impl FnOnce(&mut Index)) {
        change(&mut self.index.write().unwrap());
        self.revision.fetch_add(1, Relaxed);
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Relaxed)
    }

    fn ask(&self, what: Ask) -> bool {
        self.asks.lock().unwrap().as_ref().is_some_and(|to| to.send(what).is_ok())
    }

    pub fn rescan(&self, skip: Skip) {
        self.ask(Ask::Rescan(skip));
    }

    /// Writes the index to disk. Waits for it, but not for ever.
    pub fn save(&self) {
        let (to, done) = channel();
        if self.ask(Ask::Save(to)) {
            let _ = done.recv_timeout(Duration::from_secs(3));
        }
    }
}

struct Keeper {
    files: Arc<Files>,
    skip: Skip,
    saved: Option<PathBuf>,
    changed: Arc<dyn Fn() + Send + Sync>,
    asks: Receiver<Ask>,
    /// Newer than what is on disk.
    dirty: bool,
    /// Drives whose changes are reported.
    watched: HashSet<String>,
    changes: Sender<Change>,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.files.startup.set(Phase::Failed("The file indexer stopped unexpectedly.".into()));
        }
    }
}

impl Keeper {
    /// The index is another one now.
    fn tell(&self) {
        self.files.count.store(self.files.read(Index::len), Relaxed);
        self.files.revision.fetch_add(1, Relaxed);
        (self.changed)();
    }

    fn run(&mut self) {
        sys::stay_behind();
        let old = self.saved.as_ref().and_then(|p| std::fs::read(p).ok());
        if let Some(mut index) = old.and_then(|data| Index::from_bytes(&data)) {
            // Earlier versions could persist the cache's own directory entries.
            if let Some((folder, _)) = &self.skip.cache
                && let Some(id) = index.folder(folder)
            {
                let children = index.children(&HashSet::from([id]));
                let cache: Vec<_> = children[&id]
                    .iter()
                    .copied()
                    .filter(|&child| self.skip.cache_file(folder, index.name(child)))
                    .collect();
                index.remove(&cache);
            }
            if !index.is_empty() {
                *self.files.index.write().unwrap() = index;
                self.tell();
                self.files.startup.set(Phase::Cached);
            }
        }
        self.scan();
        self.files.startup.set(Phase::Ready);
        self.save();
        self.follow();
    }

    fn watch_new_drives(&mut self) {
        for drive in walk::drives() {
            if self.watched.insert(drive.clone()) {
                watch::watch(drive, self.changes.clone());
            }
        }
    }

    /// Reads all drives. What was known before stays in use until that is done.
    fn scan(&mut self) {
        // Before reading them, so nothing that happens meanwhile is missed.
        self.watch_new_drives();
        let files = &self.files;
        files.scanned.store(0, Relaxed);
        let first = files.read(Index::is_empty);
        files.first.store(first, Relaxed);
        files.scanning.store(true, Relaxed);
        (self.changed)();
        let fresh = RwLock::new(Index::default());
        let into = if first { &files.index } else { &fresh };
        let mut starts = Vec::new();
        for drive in walk::drives() {
            let item = Item { name: drive.clone(), dir: true, hidden: false, link: false, time: 0 };
            let id = into.write().unwrap().add(TOP, &item);
            starts.extend(id.map(|id| (id, drive)));
        }
        spread(into, starts, &self.skip, &files.scanned);
        if !first {
            let fresh = std::mem::take(&mut *fresh.write().unwrap());
            let old = std::mem::replace(&mut *files.index.write().unwrap(), fresh);
            drop(old);
        }
        files.scanning.store(false, Relaxed);
        self.dirty = true;
        self.tell();
    }

    fn save(&mut self) {
        let Some(path) = &self.saved else { return };
        if !self.dirty {
            return;
        }
        let data = self.files.read(Index::to_bytes);
        self.dirty = !unchanged(path, &data) && write_whole(path, &data).is_err();
    }

    fn follow(&mut self) {
        let mut batch = Changes::default();
        let mut due: Option<Instant> = None;
        let mut saved = Instant::now();
        let mut scanned = Instant::now();
        let mut lost = false;
        loop {
            let mut until = saved + SAVE_EVERY;
            if let Some(due) = due {
                until = until.min(due);
            }
            if lost {
                until = until.min(scanned + RESCAN_EVERY);
            }
            match self.asks.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Ask::Change(Change::Name(path))) => {
                    if batch.note(&path, &self.skip) {
                        due.get_or_insert_with(|| Instant::now() + GATHER);
                    }
                }
                Ok(Ask::Change(Change::Lost(_))) => lost = true,
                Ok(Ask::Change(Change::Ended(drive))) => {
                    self.watched.remove(&drive);
                }
                Ok(Ask::Rescan(skip)) => {
                    self.skip = skip.with_cache(self.saved.as_deref());
                    lost = true;
                    scanned = Instant::now().checked_sub(RESCAN_EVERY).unwrap_or(scanned);
                }
                Ok(Ask::Save(done)) => {
                    self.save();
                    let _ = done.send(());
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let now = Instant::now();
            if lost && now >= scanned + RESCAN_EVERY {
                self.scan();
                (scanned, lost) = (Instant::now(), false);
            }
            if due.is_some_and(|due| now >= due) {
                due = None;
                if update(&self.files.index, &std::mem::take(&mut batch), &self.skip) {
                    self.dirty = true;
                    self.tell();
                }
                if self.files.read(Index::is_sparse) {
                    let packed = self.files.read(Index::packed);
                    *self.files.index.write().unwrap() = packed;
                }
            }
            if now >= saved + SAVE_EVERY {
                self.save();
                saved = now;
                let new = walk::drives().iter().any(|d| !self.watched.contains(d));
                lost |= new || now >= scanned + REFRESH_EVERY;
            }
        }
    }
}

/// A scan can rebuild exactly the previous snapshot. Compare in chunks outside the index lock.
fn unchanged(path: &Path, data: &[u8]) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    if file.metadata().map(|m| m.len()).ok() != Some(data.len() as u64) {
        return false;
    }
    let mut buffer = [0u8; 16 * 1024];
    data.chunks(buffer.len()).all(|chunk| {
        let block = &mut buffer[..chunk.len()];
        file.read_exact(block).is_ok() && block == chunk
    })
}

#[derive(Default)]
struct Changes {
    folders: HashSet<String>,
    /// A name can disappear and reappear in the same collection window. Even if the final
    /// directory entry is identical, its old descendants cannot be reused.
    names: HashSet<String>,
}

impl Changes {
    fn note(&mut self, path: &str, skip: &Skip) -> bool {
        let Some((parent, name)) = path.rsplit_once('\\') else { return false };
        if skip.cache_file(parent, name) || skip.covers(parent) {
            return false;
        }
        self.folders.insert(parent.to_owned());
        self.names.insert(path.to_owned());
        true
    }
}

/// Reads these folders and everything below them.
fn spread(into: &RwLock<Index>, starts: Vec<(u32, String)>, skip: &Skip, count: &AtomicUsize) {
    struct Work {
        open: Vec<(u32, String)>,
        /// Folders being read, which may still bring more work.
        busy: usize,
    }
    if starts.is_empty() {
        return;
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 6);
    let threads = if starts.len() == 1 && starts[0].1.len() > 2 { 2 } else { threads };
    let work = Mutex::new(Work { open: starts, busy: 0 });
    let more = Condvar::new();
    let read = || {
        sys::stay_behind();
        let mut buffer = walk::buffer();
        let mut held = work.lock().unwrap();
        loop {
            let Some((id, path)) = held.open.pop() else {
                if held.busy == 0 {
                    more.notify_all();
                    return;
                }
                held = more.wait(held).unwrap();
                continue;
            };
            held.busy += 1;
            drop(held);
            let mut inner = Vec::new();
            if let Some(items) = list(&path, &mut buffer, skip).filter(|items| !items.is_empty()) {
                let mut index = into.write().unwrap();
                for item in &items {
                    let Some(child) = index.add(id, item) else { break };
                    if item.dir && !item.link && !skip.stays_out(&path, &item.name) {
                        inner.push((child, format!("{path}\\{}", item.name)));
                    }
                }
                drop(index);
                count.fetch_add(items.len(), Relaxed);
            }
            held = work.lock().unwrap();
            held.busy -= 1;
            if !inner.is_empty() {
                held.open.append(&mut inner);
                more.notify_all();
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(read);
        }
    });
}

/// Reads these folders again and takes over what is different. Whether anything was.
fn update(index: &RwLock<Index>, batch: &Changes, skip: &Skip) -> bool {
    let known: HashMap<u32, &str> = {
        let index = index.read().unwrap();
        // A folder nobody knows is either skipped or comes along with its parent.
        batch
            .folders
            .iter()
            .filter_map(|f| Some((index.folder(f)?, f.trim_end_matches('\\'))))
            .collect()
    };
    let mut buffer = walk::buffer();
    let lists: Vec<(u32, &str, Vec<Item>)> = known
        .iter()
        .filter_map(|(&id, &path)| Some((id, path, list(path, &mut buffer, skip)?)))
        .collect();
    if lists.is_empty() {
        return false;
    }
    let mut gone = Vec::new();
    let mut new: Vec<(u32, &str, &Item)> = Vec::new();
    let mut touched = Vec::new();
    {
        let index = index.read().unwrap();
        let replaced: HashSet<u32> = batch.names.iter().filter_map(|p| index.folder(p)).collect();
        let children = index.children(&lists.iter().map(|l| l.0).collect());
        for (id, path, items) in &lists {
            let mut before: HashMap<(&str, bool), u32> =
                children[id].iter().map(|&c| ((index.name(c), index.is_dir(c)), c)).collect();
            for item in items {
                match before.remove(&(item.name.as_str(), item.dir)) {
                    Some(child) if item.dir && replaced.contains(&child) => {
                        gone.push(child);
                        new.push((*id, path, item));
                    }
                    Some(child) if index.time(child) != item.time => {
                        touched.push((child, item.time));
                    }
                    Some(_) => {}
                    None => new.push((*id, path, item)),
                }
            }
            gone.extend(before.into_values());
        }
    }
    if gone.is_empty() && new.is_empty() && touched.is_empty() {
        return false;
    }
    let mut inner = Vec::new();
    {
        let mut index = index.write().unwrap();
        index.remove(&gone);
        for (id, time) in touched {
            index.set_time(id, time);
        }
        for (parent, path, item) in new {
            // Its folder may have gone in the same moment.
            if index.is_gone(parent) {
                continue;
            }
            let Some(id) = index.add(parent, item) else { break };
            if item.dir && !item.link && !skip.stays_out(path, &item.name) {
                inner.push((id, format!("{path}\\{}", item.name)));
            }
        }
    }
    spread(index, inner, skip, &AtomicUsize::new(0));
    true
}

impl Config {
    pub fn skipped(&self) -> Skip {
        Skip::new(&self.skip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::index::Only;
    use crate::model::text::Needle;

    /// A real folder, and an index that starts there as if it were a drive.
    struct Plot {
        root: PathBuf,
        index: RwLock<Index>,
        skip: Skip,
    }

    impl Plot {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("vsp-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            let skip = Skip::new(&["node_modules".into()]);
            Self { root, index: RwLock::default(), skip }
        }

        fn write(&self, path: &str) {
            let path = self.root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }

        fn scan(&self) {
            let mut at = TOP;
            let root = self.root.to_string_lossy().into_owned();
            for name in root.split('\\') {
                let item =
                    Item { name: name.into(), dir: true, hidden: false, link: false, time: 0 };
                at = self.index.write().unwrap().add(at, &item).unwrap();
            }
            spread(&self.index, vec![(at, root)], &self.skip, &AtomicUsize::new(0));
        }

        fn update(&self, folder: &str) -> bool {
            let folder = self.root.join(folder).to_string_lossy().into_owned();
            update(
                &self.index,
                &Changes { folders: HashSet::from([folder]), ..Default::default() },
                &self.skip,
            )
        }

        fn has(&self, name: &str) -> bool {
            let index = self.index.read().unwrap();
            let found = index.find(&Needle::new(name), Only::All, 0, 50, &|| false).unwrap();
            let there = found.iter().any(|f| index.name(f.id) == name);
            for f in &found {
                assert!(Path::new(&index.path(f.id)).exists(), "{} is gone", index.path(f.id));
            }
            there
        }
    }

    impl Drop for Plot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_scan_finds_everything_that_is_not_skipped() {
        let plot = Plot::new("scan");
        for i in 0..40 {
            plot.write(&format!(r"d{i}\inner\file{i}.txt"));
        }
        plot.write(r"node_modules\left-pad.js");
        plot.write(r"target\CACHEDIR.TAG");
        plot.write(r"target\debug\thing.o");
        plot.scan();
        assert!((0..40).all(|i| plot.has(&format!("file{i}.txt"))));
        assert!(plot.has("node_modules") && plot.has("target"));
        assert!(!plot.has("left-pad.js") && !plot.has("thing.o"));
    }

    #[test]
    fn changes_are_taken_over() {
        let plot = Plot::new("change");
        plot.write(r"a\old.txt");
        plot.write(r"a\sub\deep.txt");
        plot.scan();
        assert!(!plot.update("a"), "nothing happened yet");

        plot.write(r"a\new.txt");
        std::fs::remove_file(plot.root.join(r"a\old.txt")).unwrap();
        assert!(plot.update("a"));
        assert!(plot.has("new.txt") && !plot.has("old.txt"));

        // A folder that moves brings everything in it along, though Windows only reports itself.
        std::fs::rename(plot.root.join(r"a\sub"), plot.root.join("moved")).unwrap();
        assert!(plot.update("a") && plot.update(""));
        assert!(plot.has("deep.txt") && plot.has("moved") && !plot.has("sub"));

        std::fs::remove_dir_all(plot.root.join("a")).unwrap();
        assert!(!plot.update("a"), "cannot be read any more");
        assert!(plot.update(""));
        assert!(!plot.has("new.txt"));
    }

    #[test]
    fn nothing_is_added_to_a_folder_that_goes_at_the_same_time() {
        let plot = Plot::new("both");
        plot.write(r"a\b\old.txt");
        plot.scan();
        plot.write(r"a\b\new.txt");
        plot.write(r"a\CACHEDIR.TAG");
        let path = |folder: &str| plot.root.join(folder).to_string_lossy().into_owned();
        assert!(update(
            &plot.index,
            &Changes { folders: HashSet::from([path("a"), path(r"a\b")]), ..Default::default() },
            &plot.skip
        ));
        assert!(plot.has("a") && !plot.has("old.txt") && !plot.has("new.txt"));
        let packed = plot.index.read().unwrap().packed();
        *plot.index.write().unwrap() = packed;
        assert!(plot.has("a") && !plot.has("new.txt"));
    }

    #[test]
    fn a_change_of_case_is_a_change() {
        let plot = Plot::new("case");
        plot.write("readme.md");
        plot.scan();
        std::fs::rename(plot.root.join("readme.md"), plot.root.join("README.md")).unwrap();
        assert!(plot.update(""));
        assert!(plot.has("README.md") && !plot.has("readme.md"));
    }

    #[test]
    fn nothing_from_skipped_folders_comes_in_later() {
        let skip = Skip::new(&["Node_Modules".into()]);
        assert!(skip.covers(r"C:\x\node_modules"));
        assert!(skip.covers(r"C:\x\node_modules\left-pad\lib"));
        assert!(skip.covers(r"C:\Users\me\AppData\Local\Temp\x"));
        assert!(!skip.covers(r"C:\work\Temp"));
        assert!(!skip.covers(r"C:\x\my node_modules notes"));
    }

    #[test]
    fn startup_outcome_survives_the_first_scan_and_cold_scans_time_out() {
        let start = Startup::default();
        assert!(start.wait(false, Duration::ZERO).unwrap_err().contains("Timed out"));
        start.set(Phase::Cached);
        assert!(start.wait(false, Duration::ZERO).is_ok());
        assert!(start.wait(true, Duration::ZERO).is_err());
        start.set(Phase::Ready);
        for full in [true, false] {
            assert!(start.wait(full, Duration::ZERO).is_ok());
        }
        start.set(Phase::Failed("no worker".into()));
        for full in [true, false] {
            assert_eq!(start.wait(full, Duration::ZERO).unwrap_err(), "no worker");
        }
    }

    #[test]
    fn renames_can_replace_a_folder_before_notifications_are_applied() {
        let plot = Plot::new("replace");
        plot.write(r"live\inner\old.txt");
        plot.write(r"staged\inner\replacement.txt");
        plot.scan();
        std::fs::rename(plot.root.join("live"), plot.root.join("old")).unwrap();
        std::fs::rename(plot.root.join("staged"), plot.root.join("live")).unwrap();
        // Temp may be excluded on this PC. Simulate the retained names from one watcher batch.
        let batch = Changes {
            folders: HashSet::from([plot.root.to_string_lossy().into_owned()]),
            names: ["live", "old", "staged"]
                .map(|name| plot.root.join(name).to_string_lossy().into_owned())
                .into(),
        };
        assert!(update(&plot.index, &batch, &plot.skip));
        assert!(plot.has("old.txt") && plot.has("replacement.txt"));
        let index = plot.index.read().unwrap();
        assert!(index.folder(&plot.root.join("staged").to_string_lossy()).is_none());
        for (name, parent) in [("old.txt", "old"), ("replacement.txt", "live")] {
            let hits = index.find(&Needle::new(name), Only::Files, 0, 50, &|| false).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(
                PathBuf::from(index.path(hits[0].id)),
                plot.root.join(parent).join("inner").join(name)
            );
        }
    }

    #[test]
    fn our_own_index_writes_cannot_schedule_another_save() {
        let mut plot = Plot::new("feedback");
        let path = plot.root.join("index.bin");
        plot.skip = plot.skip.clone().with_cache(Some(&path));
        plot.write("index.bin");
        plot.write("index.bin.new");
        plot.scan();
        assert!(!plot.has("index.bin") && !plot.has("index.bin.new"));
        for bytes in [&b"first"[..], b"again", b"third"] {
            assert!(!unchanged(&path, bytes));
            write_whole(&path, bytes).unwrap();
            assert!(unchanged(&path, bytes));
            assert!(!plot.update(""));
        }
        plot.write(r"neighbour\index.bin");
        assert!(plot.update("") && plot.has("index.bin"));
        let skip = Skip::default().with_cache(Some(Path::new(r"C:\portable\index.bin")));
        let mut changes = Changes::default();
        assert!(!changes.note(r"C:\portable\index.bin", &skip));
        assert!(!changes.note(r"C:\PORTABLE\INDEX.BIN.NEW", &skip));
        assert!(changes.folders.is_empty());
        assert!(changes.note(r"C:\portable\notes.txt", &skip));
        assert!(changes.note(r"C:\other\index.bin", &skip));
    }
}
