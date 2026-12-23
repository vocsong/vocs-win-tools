//! Going through everything below a folder on many threads: searching, and adding up sizes.

use super::entry::{Entry, Kind};
use super::query::Query;
use crate::sys::list;
use rayon::{Scope, ThreadPool, ThreadPoolBuilder};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Tells work that nobody waits for it any more. The work stops when the last owner is dropped.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Relaxed)
    }
}

/// Waiting for the disk needs no processor, so a few more threads than usual help. They have a
/// pool of their own to never hold up sorting or drawing.
pub static POOL: LazyLock<ThreadPool> = LazyLock::new(|| {
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get()).clamp(4, 24);
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("walk {i}"))
        .build()
        .expect("threads can be started")
});

/// Adds up folders. Apart from those that search, or the size of a folder would have to wait until a
/// search is over. It comes with every folder that is selected, asked for or not, so nearly all of
/// the processor is left to others: four threads still get through 200,000 files in well under a second.
pub static MEASURERS: LazyLock<ThreadPool> = LazyLock::new(|| {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get() / 2).clamp(1, 4);
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("measure {i}"))
        .build()
        .expect("threads can be started")
});

/// More would not be read by anyone.
pub const MOST_FOUND: usize = 20_000;
/// Longer files are not searched for text.
const LONGEST: u64 = 64 << 20;

pub enum Found {
    Some(Vec<Entry>),
    /// How many files and folders were looked at, and whether there were too many matches.
    Done {
        seen: usize,
        more: bool,
        partial: bool,
    },
}

struct Search {
    query: Query,
    hidden: bool,
    cancel: Cancel,
    out: Sender<Found>,
    wake: Box<dyn Fn() + Send + Sync>,
    partial: AtomicBool,
    seen: AtomicUsize,
    found: AtomicUsize,
}

/// Looks for matches in all folders below `root`, not in `root` itself, except for text, which is
/// looked for there too. Blocks until it is finished.
pub fn search(
    root: &Path,
    query: Query,
    hidden: bool,
    cancel: Cancel,
    out: Sender<Found>,
    wake: impl Fn() + Send + Sync + 'static,
) {
    let s = Search {
        query,
        hidden,
        cancel,
        out,
        wake: Box::new(wake),
        partial: AtomicBool::new(false),
        seen: AtomicUsize::new(0),
        found: AtomicUsize::new(0),
    };
    POOL.scope(|scope| s.folder(scope, root.to_owned(), None));
    let more = s.found.load(Relaxed) > MOST_FOUND;
    let _ = s.out.send(Found::Done {
        seen: s.seen.load(Relaxed),
        more,
        partial: s.partial.load(Relaxed),
    });
    (s.wake)();
}

impl Search {
    fn stop(&self) -> bool {
        self.cancel.is_cancelled() || self.found.load(Relaxed) > MOST_FOUND
    }

    fn folder<'a>(&'a self, scope: &Scope<'a>, path: PathBuf, below: Option<Arc<str>>) {
        if self.stop() {
            return;
        }
        // No permission is no reason to stop looking elsewhere.
        let Ok(entries) = list::read(&path) else {
            self.partial.store(true, Relaxed);
            return;
        };
        self.seen.fetch_add(entries.len(), Relaxed);
        let mut hits = Vec::new();
        for mut e in entries {
            if e.is_hidden() && !self.hidden {
                continue;
            }
            if e.is_offline() && (e.is_folder() || self.query.text.is_some()) {
                self.partial.store(true, Relaxed);
            }
            if e.is_folder() && !e.link && !e.is_offline() {
                let deeper: Arc<str> = match &below {
                    Some(b) => format!("{b}\\{}", e.name).into(),
                    None => e.name.clone(),
                };
                let path = path.join(&*e.name);
                scope.spawn(move |scope| self.folder(scope, path, Some(deeper)));
            }
            let here = below.is_none() && self.query.text.is_none();
            if here || !self.query.matches(&e) {
                continue;
            }
            e.below.clone_from(&below);
            if self.query.text.is_none() {
                hits.push(e);
            } else if !e.is_folder() && !e.is_offline() && e.size <= LONGEST {
                let path = path.join(&*e.name);
                scope.spawn(move |_| {
                    let text = self.query.text.as_deref().expect("looked for");
                    if !self.stop() && has_text(&path, text) != self.query.without {
                        self.tell(vec![e]);
                    }
                });
            }
        }
        if !hits.is_empty() {
            self.tell(hits);
        }
    }

    fn tell(&self, hits: Vec<Entry>) {
        self.found.fetch_add(hits.len(), Relaxed);
        let _ = self.out.send(Found::Some(hits));
        (self.wake)();
    }
}

/// `lower` in any capitals. Files that are not text are skipped.
fn has_text(path: &Path, lower: &str) -> bool {
    let Ok(mut bytes) = std::fs::read(path) else { return false };
    if matches!(bytes.get(..2), Some([0xFF, 0xFE] | [0xFE, 0xFF])) {
        return crate::preview::text::decode(&bytes).0.to_lowercase().contains(lower);
    }
    if memchr::memchr(0, &bytes[..bytes.len().min(8192)]).is_some() {
        return false;
    }
    if lower.is_ascii() {
        bytes.make_ascii_lowercase();
        memchr::memmem::find(&bytes, lower.as_bytes()).is_some()
    } else {
        String::from_utf8_lossy(&bytes).to_lowercase().contains(lower)
    }
}

/// Where the contents of files are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Weight {
    /// What they take up on this PC.
    pub disk: u64,
    /// What they would take up on top of that if they were downloaded.
    pub cloud: u64,
}

impl Weight {
    fn of(e: &Entry) -> Self {
        let cloud = if e.is_offline() { e.size.saturating_sub(e.disk) } else { 0 };
        Self { disk: e.disk, cloud }
    }
}

/// A listing, with the truth about files that seem to take up nothing. Either that is so, or
/// Windows has packed them. Few are like that, so there is time to ask about each.
fn weighed(folder: &Path, cancel: &Cancel) -> std::io::Result<Vec<Entry>> {
    let mut entries = list::read(folder)?;
    let unclear = |e: &&mut Entry| !e.is_folder() && !e.is_offline() && e.disk == 0 && e.size > 0;
    for e in entries.iter_mut().filter(unclear) {
        if cancel.is_cancelled() {
            break;
        }
        e.disk = list::on_disk(&e.path(folder)).unwrap_or(0);
    }
    Ok(entries)
}

#[derive(Default)]
struct Scale {
    disk: AtomicU64,
    cloud: AtomicU64,
}

impl Scale {
    fn add(&self, w: Weight) {
        self.disk.fetch_add(w.disk, Relaxed);
        self.cloud.fetch_add(w.cloud, Relaxed);
    }

    fn read(&self) -> Weight {
        Weight { disk: self.disk.load(Relaxed), cloud: self.cloud.load(Relaxed) }
    }
}

/// What a folder holds, added up while someone watches.
#[derive(Clone, Debug, Default)]
pub struct Measured {
    pub weight: Weight,
    pub files: u64,
    /// Logical bytes, independently of allocation, compression and hydration.
    pub logical: u64,
    pub folders: u64,
    pub partial: bool,
    /// The direct children. Those that take up the most on this PC come first.
    pub children: Vec<(Entry, Weight)>,
    /// What each kind takes up on this PC.
    pub kinds: Vec<(Kind, u64)>,
    pub done: bool,
}

#[derive(Default)]
struct Sums {
    weight: Scale,
    files: AtomicU64,
    logical: AtomicU64,
    folders: AtomicU64,
    partial: AtomicBool,
    kinds: Mutex<HashMap<Kind, u64>>,
}

/// Tells `out` about the state of things a few times a second, and once at the end.
pub fn measure(root: &Path, cancel: &Cancel, out: impl Fn(Measured) + Sync) {
    measure_on(&MEASURERS, root, cancel, out);
}

fn measure_on(pool: &ThreadPool, root: &Path, cancel: &Cancel, out: impl Fn(Measured) + Sync) {
    let Ok(entries) = weighed(root, cancel) else {
        out(Measured { done: true, partial: true, ..Measured::default() });
        return;
    };
    let sums = Sums::default();
    let children: Vec<(Entry, Scale)> =
        entries.into_iter().map(|e| (e, Scale::default())).collect();
    let told = Mutex::new(Instant::now());
    let report = |done: bool| {
        let mut list: Vec<(Entry, Weight)> =
            children.iter().map(|(e, w)| (e.clone(), w.read())).collect();
        list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
        list.truncate(200);
        let mut kinds: Vec<(Kind, u64)> =
            sums.kinds.lock().unwrap().iter().map(|(k, n)| (*k, *n)).collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        out(Measured {
            weight: sums.weight.read(),
            files: sums.files.load(Relaxed),
            logical: sums.logical.load(Relaxed),
            folders: sums.folders.load(Relaxed),
            partial: sums.partial.load(Relaxed),
            children: list,
            kinds,
            done,
        });
    };
    let tick = || {
        // Whoever finds it taken knows that someone else is telling already.
        if let Ok(mut last) = told.try_lock()
            && last.elapsed() > Duration::from_millis(150)
        {
            report(false);
            *last = Instant::now();
        }
    };
    let add = |list: &[Entry], own: Option<&Scale>| {
        if list.iter().any(|e| e.is_folder() && e.is_offline()) {
            sums.partial.store(true, Relaxed);
        }
        let mut kinds: HashMap<Kind, u64> = HashMap::new();
        let (mut sum, mut files, mut logical) = (Weight::default(), 0, 0);
        for e in list.iter().filter(|e| !e.is_folder()) {
            let w = Weight::of(e);
            sum.disk += w.disk;
            sum.cloud += w.cloud;
            files += 1;
            logical += e.size;
            *kinds.entry(e.kind).or_default() += w.disk;
        }
        sums.weight.add(sum);
        sums.files.fetch_add(files, Relaxed);
        sums.logical.fetch_add(logical, Relaxed);
        sums.folders.fetch_add(list.len() as u64 - files, Relaxed);
        if let Some(own) = own {
            own.add(sum);
        }
        let mut all = sums.kinds.lock().unwrap();
        for (kind, n) in kinds {
            *all.entry(kind).or_default() += n;
        }
    };
    let here: Vec<Entry> = children.iter().map(|(e, _)| e.clone()).collect();
    add(&here, None);
    let work = Below { cancel, add: &add, tick: &tick, partial: &sums.partial };
    pool.scope(|scope| {
        for (e, own) in &children {
            if e.is_folder() && !e.link && !e.is_offline() {
                let path = root.join(&*e.name);
                let work = &work;
                scope.spawn(move |scope| work.folder(scope, path, own));
            } else if !e.is_folder() {
                own.add(Weight::of(e));
            }
        }
    });
    if !cancel.is_cancelled() {
        report(true);
    }
}

struct Below<'a> {
    cancel: &'a Cancel,
    add: &'a (dyn Fn(&[Entry], Option<&Scale>) + Sync),
    tick: &'a (dyn Fn() + Sync),
    partial: &'a AtomicBool,
}

impl Below<'_> {
    fn folder<'s>(&'s self, scope: &Scope<'s>, path: PathBuf, own: &'s Scale) {
        if self.cancel.is_cancelled() {
            return;
        }
        let Ok(entries) = weighed(&path, self.cancel) else {
            self.partial.store(true, Relaxed);
            return;
        };
        (self.add)(&entries, Some(own));
        (self.tick)();
        for e in entries.iter().filter(|e| e.is_folder() && !e.link && !e.is_offline()) {
            let path = path.join(&*e.name);
            scope.spawn(move |scope| self.folder(scope, path, own));
        }
    }
}

/// Keeps all threads of a pool busy until it is dropped, so that whatever is given to the pool
/// meanwhile stays unfinished for as long as a test needs.
#[cfg(test)]
pub struct Held {
    release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    _alone: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Held {
    pub fn new(pool: &'static ThreadPool) -> Self {
        // Two that each hold half of the threads would wait for each other forever.
        static ALONE: Mutex<()> = Mutex::new(());
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let (started, all) = std::sync::mpsc::channel();
        for _ in 0..pool.current_num_threads() {
            let (release, started) = (release.clone(), started.clone());
            pool.spawn(move || {
                let _ = started.send(());
                let free = release.0.lock().unwrap();
                drop(release.1.wait_while(free, |free| !*free).unwrap());
            });
        }
        (0..pool.current_num_threads()).for_each(|_| all.recv().unwrap());
        Self { release, _alone: alone }
    }
}

#[cfg(test)]
impl Drop for Held {
    fn drop(&mut self) {
        *self.release.0.lock().unwrap() = true;
        self.release.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;
    use std::sync::mpsc::channel;

    fn found(root: &Path, query: &str) -> Vec<String> {
        let (out, results) = channel();
        search(root, Query::parse(query), false, Cancel::default(), out, || {});
        let mut names: Vec<String> = results
            .into_iter()
            .filter_map(|f| match f {
                Found::Some(list) => Some(list),
                Found::Done { .. } => None,
            })
            .flatten()
            .map(|e| e.path(root).strip_prefix(root).unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn tree() -> Scratch {
        let s = Scratch::new("walk");
        s.file("top.txt", b"needle on top");
        s.file(r"a\one.txt", b"nothing");
        s.file(r"a\b\two.txt", b"a NEEDLE in here");
        s.file(r"a\b\bin.dat", b"\0needle");
        let wide: Vec<u8> = "\u{FEFF}needle".encode_utf16().flat_map(u16::to_le_bytes).collect();
        s.file(r"c\wide.txt", &wide);
        s
    }

    #[test]
    fn searches_below_but_not_in_the_folder_itself() {
        let s = tree();
        assert_eq!(found(s.path(), ".txt"), [r"a\b\two.txt", r"a\one.txt", r"c\wide.txt"]);
        assert_eq!(found(s.path(), "is:folder"), [r"a\b"]);
    }

    #[test]
    fn finds_text_inside_files() {
        let s = tree();
        assert_eq!(found(s.path(), "text:needle"), [r"a\b\two.txt", r"c\wide.txt", "top.txt"]);
        assert_eq!(found(s.path(), "text:needle two"), [r"a\b\two.txt"]);
        assert_eq!(found(s.path(), "-text:needle ext:txt"), [r"a\one.txt"]);
    }

    #[test]
    fn adds_up_every_folder() {
        // In whole blocks of the disk, so that what they take up is their size.
        const K: u64 = 1024;
        let s = Scratch::new("sizes");
        s.file("small.txt", &[7; 64 << 10]);
        s.file(r"big\x.png", &[7; 256 << 10]);
        s.file(r"big\deep\y.png", &[7; 128 << 10]);
        let m = measured(s.path());
        assert_eq!((m.weight.disk, m.weight.cloud), (448 * K, 0));
        assert_eq!((m.files, m.folders, m.done), (3, 2, true));
        let children: Vec<_> = m.children.iter().map(|(e, w)| (&*e.name, w.disk)).collect();
        assert_eq!(children, [("big", 384 * K), ("small.txt", 64 * K)]);
        assert_eq!(m.kinds, [(Kind::Picture, 384 * K), (Kind::Text, 64 * K)]);
    }

    fn measured(root: &Path) -> Measured {
        let last = Mutex::new(Measured::default());
        measure(root, &Cancel::default(), |m| *last.lock().unwrap() = m);
        last.into_inner().unwrap()
    }

    #[test]
    #[ignore = "measures how fast this PC is"]
    fn how_many_threads_are_worth_it() {
        use crate::sys::testing::processor_times;
        let _ = measured(Path::new(r"C:\Program Files")); // Warms up the disk cache.
        for round in 0..2 {
            for n in [2, 4, 6, 8, 12, 24] {
                let pool = ThreadPoolBuilder::new().num_threads(n).build().unwrap();
                let last = Mutex::new(0);
                let (begin, before) = (Instant::now(), processor_times());
                measure_on(&pool, Path::new(r"C:\Program Files"), &Cancel::default(), |m| {
                    *last.lock().unwrap() = m.files;
                });
                let (took, after) = (begin.elapsed(), processor_times());
                println!(
                    "round {round}, {n} threads: {took:.0?}, kernel {:.0?}, own {:.0?}, {} files",
                    after.0 - before.0,
                    after.1 - before.1,
                    last.lock().unwrap(),
                );
            }
        }
    }

    #[test]
    fn adding_up_does_not_wait_for_a_search() {
        let s = tree();
        let root = s.path().to_owned();
        let searching = Held::new(&POOL);
        let (out, result) = channel();
        std::thread::spawn(move || out.send(measured(&root)));
        let m = result.recv_timeout(Duration::from_secs(10));
        drop(searching);
        assert_eq!(m.expect("added up while the search goes on").files, 5);
    }

    #[test]
    fn the_cloud_is_added_up_by_itself() {
        let s = Scratch::new("clouds");
        s.file(r"mixed\here.png", &[7; 64 << 10]);
        s.in_the_cloud(r"mixed\deep\away.mov", 9 << 20);
        s.in_the_cloud("top.mov", 5 << 20);
        let m = measured(s.path());
        assert_eq!(m.weight, Weight { disk: 64 << 10, cloud: 14 << 20 });
        let children: Vec<_> = m.children.iter().map(|(e, w)| (&*e.name, *w)).collect();
        let mixed = Weight { disk: 64 << 10, cloud: 9 << 20 };
        assert_eq!(children, [("mixed", mixed), ("top.mov", Weight { disk: 0, cloud: 5 << 20 })]);
        assert_eq!(m.kinds[0], (Kind::Picture, 64 << 10), "{:?}", m.kinds);
    }

    #[test]
    fn packed_files_still_take_up_something() {
        let s = Scratch::new("packed");
        let path = s.file("packed.txt", &b"hello world ".repeat(100_000));
        let packed = std::process::Command::new("compact")
            .args(["/c", "/exe:xpress4k"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(packed.status.success());
        let w = measured(s.path()).weight;
        assert!(w.disk > 0 && w.disk < 600_000 && w.cloud == 0, "{w:?}");
    }

    #[test]
    fn stops_when_nobody_waits() {
        let s = tree();
        let cancel = Cancel::default();
        cancel.cancel();
        let (out, results) = channel();
        search(s.path(), Query::parse("txt"), false, cancel, out, || {});
        assert!(matches!(results.try_iter().collect::<Vec<_>>()[..], [Found::Done { .. }]));
    }
}
