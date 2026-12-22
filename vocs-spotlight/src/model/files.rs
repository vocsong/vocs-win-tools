//! Keeps the index of files complete: from disk at first, then from the drives, then change by change.

use super::config::{Config, write_whole};
use super::index::{Index, Item, TOP};
use crate::sys::{self, walk, watch};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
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
        Self { names: names.iter().map(|n| n.to_lowercase()).collect() }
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

fn list(path: &str, buffer: &mut walk::Buffer) -> Option<Vec<Item>> {
    let items = walk::list(path, buffer)?;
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
        Self { index: RwLock::new(index), count, ..Self::default() }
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
            skip,
            saved,
            changed,
            asks,
            dirty: false,
            watched: HashSet::new(),
            changes,
        };
        let _ = std::thread::Builder::new().name("changes".into()).spawn(move || {
            while let Ok(change) = reported.recv() {
                if to.send(Ask::Change(change)).is_err() {
                    break;
                }
            }
        });
        let _ = std::thread::Builder::new().name("files".into()).spawn(move || keeper.run());
        files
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
        if let Some(index) = old.and_then(|data| Index::from_bytes(&data)) {
            *self.files.index.write().unwrap() = index;
            self.tell();
        }
        self.scan();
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
        self.dirty = write_whole(path, &data).is_err();
    }

    fn follow(&mut self) {
        let mut folders: HashSet<String> = HashSet::new();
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
                Ok(Ask::Change(Change::In(folder))) => {
                    if !self.skip.covers(&folder) {
                        folders.insert(folder);
                        due.get_or_insert_with(|| Instant::now() + GATHER);
                    }
                }
                Ok(Ask::Change(Change::Lost(_))) => lost = true,
                Ok(Ask::Change(Change::Ended(drive))) => {
                    self.watched.remove(&drive);
                }
                Ok(Ask::Rescan(skip)) => {
                    self.skip = skip;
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
                if update(&self.files.index, &std::mem::take(&mut folders), &self.skip) {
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
            if let Some(items) = list(&path, &mut buffer).filter(|items| !items.is_empty()) {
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
fn update(index: &RwLock<Index>, folders: &HashSet<String>, skip: &Skip) -> bool {
    let known: HashMap<u32, &str> = {
        let index = index.read().unwrap();
        // A folder nobody knows is either skipped or comes along with its parent.
        folders.iter().filter_map(|f| Some((index.folder(f)?, f.trim_end_matches('\\')))).collect()
    };
    let mut buffer = walk::buffer();
    let lists: Vec<(u32, &str, Vec<Item>)> = known
        .iter()
        .filter_map(|(&id, &path)| Some((id, path, list(path, &mut buffer)?)))
        .collect();
    if lists.is_empty() {
        return false;
    }
    let mut gone = Vec::new();
    let mut new: Vec<(u32, &str, &Item)> = Vec::new();
    let mut touched = Vec::new();
    {
        let index = index.read().unwrap();
        let children = index.children(&lists.iter().map(|l| l.0).collect());
        for (id, path, items) in &lists {
            let mut before: HashMap<(&str, bool), u32> =
                children[id].iter().map(|&c| ((index.name(c), index.is_dir(c)), c)).collect();
            for item in items {
                match before.remove(&(item.name.as_str(), item.dir)) {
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
    use std::path::Path;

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
            update(&self.index, &HashSet::from([folder]), &self.skip)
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
        assert!(update(&plot.index, &HashSet::from([path("a"), path(r"a\b")]), &plot.skip));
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
}
