//! The names of all folders on the drives of this PC, so that a name is enough to get to one.
//!
//! They are read in the background and kept on disk for the next time. Files are not in here.

use super::visits::{self, Visit};
use crate::sys::{list, places, stay_behind};
use rayon::prelude::*;
use rayon::{Scope, ThreadPoolBuilder};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// The parent of a drive.
const TOP: u32 = u32::MAX;

/// Folders that are in the list, but not what is in them. Programs fill them, and nobody remembers
/// a name from in there.
const SKIP: [&str; 18] = [
    "node_modules",
    ".git",
    ".pnpm-store",
    "__pycache__",
    ".venv",
    "site-packages",
    ".mypy_cache",
    ".gradle",
    ".nuget",
    "$recycle.bin",
    "system volume information",
    "winsxs",
    "servicing",
    "driverstore",
    "assembly",
    "package cache",
    "$winreagent",
    "windows.old",
];

/// The same, but only below `AppData`.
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

/// Being deep down costs no more than this.
const DEEPEST: i8 = -75;
/// For those of nobody.
const NOBODY: i8 = -60;

/// Every folder comes after the one it is in.
#[derive(Debug, Default)]
struct Index {
    names: String,
    /// The same in small letters, which can have another length.
    small: String,
    /// Where each name ends, in both.
    ends: Vec<(u32, u32)>,
    parents: Vec<u32>,
    /// How likely somebody means this one and not another one with the same name.
    weights: Vec<i8>,
}

impl Index {
    fn len(&self) -> usize {
        self.parents.len()
    }

    fn name(&self, id: u32) -> &str {
        let i = id as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1].0 };
        &self.names[start as usize..self.ends[i].0 as usize]
    }

    fn small(&self, id: u32) -> &str {
        let i = id as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1].1 };
        &self.small[start as usize..self.ends[i].1 as usize]
    }

    fn add(&mut self, parent: u32, name: &str) -> Option<u32> {
        // Windows allows no such names. In the file, a line is a name.
        if name.is_empty() || name.contains(|c| c < ' ') {
            return None;
        }
        let id = u32::try_from(self.len()).ok().filter(|&id| id != TOP)?;
        let small = name.to_lowercase();
        let end = u32::try_from(self.names.len() + name.len()).ok()?;
        let small_end = u32::try_from(self.small.len() + small.len()).ok()?;
        self.weights.push(self.weight(parent, &small));
        self.names.push_str(name);
        self.small.push_str(&small);
        self.ends.push((end, small_end));
        self.parents.push(parent);
        Some(id)
    }

    fn weight(&self, parent: u32, small: &str) -> i8 {
        if parent == TOP {
            return 12;
        }
        // Deeper is less likely.
        // But not without end, or the only one with this very name would lose to a similar one.
        let above = self.weights[parent as usize];
        let deeper = above.min((above - 15).max(DEEPEST));
        if self.parents[parent as usize] == TOP {
            return match small {
                "windows" => -110,
                "program files" | "program files (x86)" => -50,
                "programdata" | "recovery" | "perflogs" => -90,
                _ if small.starts_with(['.', '$']) => -70,
                _ => deeper,
            };
        }
        match small {
            "desktop" | "documents" | "downloads" | "pictures" | "videos" | "music"
                if self.is_home(parent) =>
            {
                40
            }
            // Every Windows has them.
            "public" | "default" | "all users" if self.small(parent) == "users" => NOBODY,
            "appdata" => -90,
            "node_modules" | "site-packages" | "vendor" => deeper.min(-80),
            _ if small.starts_with('.') => deeper.min(-60),
            _ => deeper,
        }
    }

    /// `C:\Users\someone`.
    fn is_home(&self, id: u32) -> bool {
        let users = self.parents[id as usize];
        users != TOP
            && self.small(users) == "users"
            && self.parents[users as usize] != TOP
            && self.parents[self.parents[users as usize] as usize] == TOP
            && self.weights[id as usize] > NOBODY
    }

    fn path(&self, id: u32) -> PathBuf {
        let mut names = Vec::with_capacity(12);
        let mut at = id;
        while at != TOP {
            names.push(self.name(at));
            at = self.parents[at as usize];
        }
        names.reverse();
        match names[..] {
            [drive] => format!("{drive}\\").into(),
            _ => names.join("\\").into(),
        }
    }

    fn above(&self, id: u32) -> impl Iterator<Item = u32> {
        let up = |id: u32| Some(self.parents[id as usize]).filter(|&p| p != TOP);
        std::iter::successors(up(id), move |&id| up(id))
    }

    /// The best first.
    fn find(&self, words: &[String], most: usize) -> Vec<(i32, PathBuf)> {
        let mut hits: Vec<(i32, u32)> = (0..self.len() as u32)
            .into_par_iter()
            .with_min_len(10_000)
            .filter_map(|id| {
                let above = |word: &str| self.above(id).any(|a| self.small(a).contains(word));
                // `g` is as good as `g:`.
                let is_drive = self.parents[id as usize] == TOP;
                let name = self.small(id);
                let name = if is_drive { name.trim_end_matches(':') } else { name };
                let fit = fit(name, above, words)?;
                // Nothing makes the very name worth less than a similar one.
                let least = if fit == EXACT { NOBODY } else { i8::MIN };
                Some((fit + i32::from(self.weights[id as usize].max(least)), id))
            })
            .collect();
        // Among equals the one that was found first, which is seldom the deeper one.
        let order = |a: &(i32, u32), b: &(i32, u32)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
        if hits.len() > most {
            hits.select_nth_unstable_by(most, order);
            hits.truncate(most);
        }
        hits.sort_unstable_by(order);
        hits.into_iter().map(|(score, id)| (score, self.path(id))).collect()
    }

    const MAGIC: &[u8; 8] = b"VXFOLD01";

    fn to_bytes(&self) -> Vec<u8> {
        let n = self.len();
        let mut out = Vec::with_capacity(12 + 5 * n + self.names.len());
        out.extend(Self::MAGIC);
        out.extend((n as u32).to_le_bytes());
        out.extend(self.parents.iter().flat_map(|p| p.to_le_bytes()));
        for id in 0..n as u32 {
            out.extend(self.name(id).as_bytes());
            out.push(b'\n');
        }
        out
    }

    /// `None` if the file is damaged or from another version. It is made again then.
    fn from_bytes(data: &[u8]) -> Option<Self> {
        let (n, rest) = data.strip_prefix(Self::MAGIC)?.split_first_chunk::<4>()?;
        let n = u32::from_le_bytes(*n) as usize;
        let (parents, names) = rest.split_at_checked(n.checked_mul(4)?)?;
        let parents = parents.as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p));
        // Without its last end of a line, something is missing.
        if n > 0 && !names.ends_with(b"\n") {
            return None;
        }
        let mut names = std::str::from_utf8(names).ok()?.split_terminator('\n');
        let mut out = Self::default();
        let mut depths: Vec<u16> = Vec::with_capacity(n);
        for (id, parent) in parents.enumerate() {
            let depth = if parent == TOP { 0 } else { depths.get(parent as usize)? + 1 };
            depths.push(depth);
            // A path has no room for more than that.
            let known = (parent == TOP || (parent as usize) < id) && depth < 16_384;
            out.add(parent, names.next().filter(|_| known)?)?;
        }
        names.next().is_none().then_some(out)
    }
}

/// How many with the same name are offered, if there are others too.
const SAME: usize = 4;

const EXACT: i32 = 860;
const START: i32 = 760;
const WORD: i32 = 720;
const INSIDE: i32 = 500;
/// Little, as the name of the user is above very many.
const ABOVE: i32 = 150;

/// How well a name fits what was typed, all in small letters. Every word has to be in the name or
/// in that of a folder above, and one at least in the name itself.
fn fit(name: &str, above: impl Fn(&str) -> bool, words: &[String]) -> Option<i32> {
    // Said with all its words, it is as good as said exactly.
    if let [_, _, ..] = words
        && name.split_whitespace().eq(words.iter().map(String::as_str))
    {
        return Some(EXACT);
    }
    let (mut sum, mut here) = (0, false);
    for word in words {
        let worth = match name.find(word.as_str()) {
            Some(_) if name.len() == word.len() => EXACT,
            Some(0) => START,
            Some(_) if begins_a_word(name, word) => WORD,
            Some(_) => INSIDE,
            None => 0,
        };
        here |= worth > 0;
        sum += if worth > 0 { worth } else { ABOVE };
    }
    // The way up is only looked at if it can still matter.
    if !here || !words.iter().all(|w| name.contains(w.as_str()) || above(w)) {
        return None;
    }
    // The less there is around it, the better it fits.
    let typed: usize = words.iter().map(String::len).sum();
    let around = name.len().saturating_sub(typed).min(40) as i32;
    Some(sum / words.len() as i32 - around)
}

fn begins_a_word(name: &str, word: &str) -> bool {
    name.match_indices(word)
        .any(|(at, _)| name[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric()))
}

fn words(typed: &str) -> Vec<String> {
    typed.to_lowercase().split_whitespace().map(str::to_owned).collect()
}

/// Reads folders on several threads.
struct Reading<'a> {
    into: &'a RwLock<Index>,
    seen: &'a AtomicUsize,
}

impl Reading<'_> {
    fn folder<'s>(&'s self, scope: &Scope<'s>, path: PathBuf, id: u32, in_data: bool) {
        // No permission is no reason to stop looking elsewhere.
        let Ok(mut entries) = list::read(&path) else { return };
        entries.retain(|e| e.is_folder());
        if entries.is_empty() {
            return;
        }
        let mut inner = Vec::new();
        let mut index = self.into.write().unwrap_or_else(PoisonError::into_inner);
        for e in &entries {
            let Some(child) = index.add(id, &e.name) else { continue };
            let name = index.small(child);
            let stays_out = SKIP.contains(&name) || in_data && CACHES.contains(&name);
            // Links lead elsewhere. To look into a folder in the cloud can ask its provider.
            if !e.link && !e.is_offline() && !stays_out {
                inner.push((path.join(&*e.name), child, in_data || name == "appdata"));
            }
        }
        drop(index);
        self.seen.fetch_add(entries.len(), Relaxed);
        for (path, id, in_data) in inner {
            scope.spawn(move |scope| self.folder(scope, path, id, in_data));
        }
    }
}

/// Reads everything below these, such as `C:`.
fn read(roots: &[String], into: &RwLock<Index>, seen: &AtomicUsize) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(1, 6);
    let pool = ThreadPoolBuilder::new()
        .num_threads(threads)
        .thread_name(|i| format!("folders {i}"))
        .start_handler(|_| stay_behind())
        .build();
    let Ok(pool) = pool else { return };
    let reading = Reading { into, seen };
    pool.scope(|scope| {
        for root in roots {
            let id = into.write().unwrap_or_else(PoisonError::into_inner).add(TOP, root);
            if let Some(id) = id {
                let reading = &reading;
                let path = PathBuf::from(format!("{root}\\"));
                scope.spawn(move |scope| reading.folder(scope, path, id, false));
            }
        }
    });
}

/// Not read again before that, or much typing would keep the drives busy.
const FRESH: Duration = Duration::from_secs(600);
/// Unless a name is not found. It may be new.
const JUST_NOW: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub struct Folders {
    index: RwLock<Index>,
    saved: Option<PathBuf>,
    /// Which ones to read. None in tests, which must not go through this PC.
    roots: Option<fn() -> Vec<String>>,
    busy: AtomicBool,
    first: AtomicBool,
    /// How many the reading that goes on has found.
    seen: AtomicUsize,
    /// Goes up when there is something new to find.
    revision: AtomicU64,
    read_at: Mutex<Option<Instant>>,
    /// In small letters. They are in the list, but not on the drive any more.
    gone: Mutex<HashMap<String, Instant>>,
    /// Whether somebody checks, and which ones are next.
    to_check: Mutex<(bool, Option<Vec<PathBuf>>)>,
}

fn small(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl Folders {
    /// Those of this PC. The very first time, reading them begins by itself, as it takes a while.
    pub fn of_this_pc(saved: Option<PathBuf>, wake: impl Fn() + Send + 'static) -> Arc<Self> {
        let first = saved.as_ref().is_some_and(|p| !p.exists());
        let folders =
            Arc::new(Self { saved, roots: Some(places::fixed_drives), ..Self::default() });
        if first {
            folders.clone().start(Duration::ZERO, wake);
        }
        folders
    }

    /// Where the list is kept: with the settings if those are kept elsewhere.
    pub fn path() -> Option<PathBuf> {
        if let Some(config) = std::env::var_os("VOCS_EXPLORER_CONFIG") {
            // Added to the whole name, so that it is never the settings themselves.
            let mut path = config;
            path.push(".folders");
            return Some(path.into());
        }
        let folder = std::env::var_os("LOCALAPPDATA")?;
        Some(Path::new(&folder).join("vocs-explorer").join("folders.bin"))
    }

    /// Somebody begins to type. Makes sure that there is something to find.
    pub fn look(self: &Arc<Self>, wake: impl Fn() + Send + 'static) {
        self.clone().start(FRESH, wake);
    }

    /// Nothing fits. Perhaps it has only just been made.
    pub fn look_again(self: &Arc<Self>, wake: impl Fn() + Send + 'static) {
        self.clone().start(JUST_NOW, wake);
    }

    fn start(self: Arc<Self>, fresh: Duration, wake: impl Fn() + Send + 'static) {
        let Some(roots) = self.roots else { return };
        let read_at = *self.read_at.lock().unwrap_or_else(PoisonError::into_inner);
        if read_at.is_some_and(|at| at.elapsed() < fresh) || self.busy.swap(true, Relaxed) {
            return;
        }
        std::thread::spawn(move || {
            stay_behind();
            let empty = |s: &Self| s.count() == 0;
            if empty(&self)
                && let Some(old) = self.saved.as_ref().and_then(|p| std::fs::read(p).ok())
                && let Some(index) = Index::from_bytes(&old)
            {
                self.replace(index);
                wake();
            }
            self.seen.store(0, Relaxed);
            if empty(&self) {
                // Those that were found already can be used while it goes on.
                self.first.store(true, Relaxed);
                read(&roots(), &self.index, &self.seen);
                self.first.store(false, Relaxed);
                self.revision.fetch_add(1, Relaxed);
            } else {
                let new = RwLock::default();
                read(&roots(), &new, &self.seen);
                self.replace(new.into_inner().unwrap_or_else(PoisonError::into_inner));
            }
            *self.read_at.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
            self.save();
            self.busy.store(false, Relaxed);
            wake();
        });
    }

    fn replace(&self, index: Index) {
        let old = std::mem::replace(
            &mut *self.index.write().unwrap_or_else(PoisonError::into_inner),
            index,
        );
        // Those are not in the new one. What was opened once is asked again.
        self.gone.lock().unwrap_or_else(PoisonError::into_inner).clear();
        self.revision.fetch_add(1, Relaxed);
        drop(old);
    }

    /// Without it, all of them are only read again the next time.
    fn save(&self) {
        let Some(path) = &self.saved else { return };
        let data = self.index.read().unwrap_or_else(PoisonError::into_inner).to_bytes();
        // Beside it at first, or a crash would leave half a file. Another window may do the same.
        let beside = path.with_extension(format!("{}.new", std::process::id()));
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&beside, data))
            .and_then(|()| std::fs::rename(&beside, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&beside);
        }
    }

    fn count(&self) -> usize {
        self.index.read().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Takes those out that are not there any more. In the background, as a drive may have to wake up
    /// for that. One after the other, and those that nobody waits for any more not at all.
    pub fn check(self: &Arc<Self>, paths: Vec<PathBuf>, wake: impl Fn() + Send + 'static) {
        {
            let mut next = self.to_check.lock().unwrap_or_else(PoisonError::into_inner);
            next.1 = Some(paths);
            if std::mem::replace(&mut next.0, true) {
                return;
            }
        }
        // It stops under the same lock, so that nothing is asked for in between and forgotten.
        let next = |f: &Self| {
            let mut next = f.to_check.lock().unwrap_or_else(PoisonError::into_inner);
            next.0 = next.1.is_some();
            next.1.take()
        };
        let folders = self.clone();
        std::thread::spawn(move || {
            // Without its drive or server, nobody knows.
            let is_gone = |p: &&PathBuf| {
                !p.is_dir() && p.ancestors().last().is_some_and(|root| root != *p && root.is_dir())
            };
            while let Some(paths) = next(&folders) {
                let mut new = false;
                for path in paths.iter().filter(is_gone) {
                    new |= !folders.is_gone(path);
                    let mut gone = folders.gone.lock().unwrap_or_else(PoisonError::into_inner);
                    gone.insert(small(path), Instant::now());
                }
                if new {
                    folders.revision.fetch_add(1, Relaxed);
                    wake();
                }
            }
        });
    }

    /// Only for a while, as it may come back.
    pub fn is_gone(&self, path: &Path) -> bool {
        let gone = self.gone.lock().unwrap_or_else(PoisonError::into_inner);
        gone.get(&small(path)).is_some_and(|at| at.elapsed() < JUST_NOW)
    }

    /// They are read for the very first time, so many are still missing.
    pub fn is_new(&self) -> bool {
        self.first.load(Relaxed)
    }

    /// How many were found so far, while they are being read.
    pub fn reading(&self) -> Option<usize> {
        self.busy.load(Relaxed).then(|| self.seen.load(Relaxed))
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Relaxed)
    }

    /// The folders that somebody most likely means, the best first: those with such a name, and
    /// among them those that were opened often and lately.
    pub fn find(&self, typed: &str, visits: &[Visit], now: i64, most: usize) -> Vec<PathBuf> {
        let words = words(typed);
        if words.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<(i32, PathBuf)> = visits
            .iter()
            .filter_map(|v| {
                let name = v.path.file_name().unwrap_or(v.path.as_os_str());
                let above = v.path.parent().map(|p| p.to_string_lossy().to_lowercase());
                let above = |word: &str| above.as_ref().is_some_and(|a| a.contains(word));
                let fit = fit(&name.to_string_lossy().to_lowercase(), above, &words)?;
                let used = visits::score(v, now).min(5.0) / 5.0;
                Some((fit + 120 + (used * 100.0) as i32, v.path.clone()))
            })
            .collect();
        // More than asked for, as many of them may have the same name.
        let index = self.index.read().unwrap_or_else(PoisonError::into_inner);
        hits.extend(index.find(&words, 40 * most));
        drop(index);
        hits.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        // With letters left out, only among those that were opened before.
        let loose = visits::find(visits, typed, now).into_iter().map(Path::to_owned);
        let mut known = HashSet::new();
        let mut all = hits.into_iter().map(|(_, path)| path).chain(loose);
        let mut new = || all.find(|path| !self.is_gone(path) && known.insert(small(path)));
        // Copies of a project have the same folders in them. A few of those are enough, or there is
        // no room for others.
        let (mut out, mut rest) = (Vec::new(), Vec::new());
        let mut names: HashMap<String, usize> = HashMap::new();
        while out.len() < most
            && let Some(path) = new()
        {
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            let same = names.entry(name).or_default();
            *same += 1;
            if *same <= SAME { out.push(path) } else { rest.push(path) }
        }
        out.extend(rest);
        out.truncate(most);
        out
    }

    /// With these in it, and nothing that reads more.
    #[cfg(test)]
    pub fn still(paths: &[&Path]) -> Arc<Self> {
        let mut index = Index::default();
        let mut ids = HashMap::new();
        for path in paths {
            let mut parent = TOP;
            let mut so_far = String::new();
            for name in path.to_string_lossy().split('\\').filter(|n| !n.is_empty()) {
                so_far += &format!("{name}\\");
                parent = *ids
                    .entry(so_far.clone())
                    .or_insert_with(|| index.add(parent, name).expect("a good name"));
            }
        }
        Arc::new(Self { index: RwLock::new(index), ..Self::default() })
    }

    /// As if the drives were being read, and this many had been found.
    #[cfg(test)]
    pub fn pretend_to_read(&self, seen: Option<usize>) {
        self.busy.store(seen.is_some(), Relaxed);
        self.seen.store(seen.unwrap_or(0), Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;
    use crate::sys::time::DAY;

    fn of(paths: &[&str]) -> Arc<Folders> {
        Folders::still(&paths.iter().map(Path::new).collect::<Vec<_>>())
    }

    fn first(folders: &Folders, typed: &str) -> String {
        let found = folders.find(typed, &[], 0, 8);
        found.first().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
    }

    #[test]
    fn a_name_is_enough() {
        let f = of(&[
            r"C:\Users\sam\Music",
            r"C:\Users\sam\AppData\Local\Music App",
            r"C:\Windows\Music",
            r"G:\Vocs Game Dev\assets\music old",
            r"G:\Ärger\Über uns",
            r"G:\vocs-win-tools",
        ]);
        assert_eq!(first(&f, "music"), r"C:\Users\sam\Music", "exact, and where people look");
        assert_eq!(first(&f, "game"), r"G:\Vocs Game Dev");
        assert_eq!(first(&f, "GAME dev"), r"G:\Vocs Game Dev", "in any case");
        assert_eq!(first(&f, "dev vocs"), r"G:\Vocs Game Dev", "in any order");
        assert_eq!(first(&f, "assets game"), r"G:\Vocs Game Dev\assets", "also by what is above");
        assert_eq!(first(&f, "über"), r"G:\Ärger\Über uns");
        assert_eq!(first(&f, "win-t"), r"G:\vocs-win-tools");
        assert_eq!(first(&f, "g"), r"G:\", "one letter is a drive");
        assert!(f.find("nothing like it", &[], 0, 8).is_empty());
        assert!(f.find("  ", &[], 0, 8).is_empty());
    }

    /// All of these went wrong on a real PC.
    #[test]
    fn many_similar_names_do_not_hide_the_one_that_is_meant() {
        let copy = |i| format!(r"C:\Users\vocs\Documents\work\2026\copy {i}\game");
        let copies: Vec<String> = (0..30).map(copy).collect();
        let mut paths = vec![
            r"E:\Users\Public\Downloads",
            r"E:\Users\Default\Downloads",
            r"C:\Users\vocs\Downloads",
            r"G:\Vocs Game Dev",
            r"G:\code\explore-waxwing\vocs\tools",
            r"G:\vocs-win-tools",
            r"G:\wt\x\w4\e",
        ];
        paths.extend(copies.iter().map(String::as_str));
        let f = of(&paths);
        assert_eq!(first(&f, "vocs game"), r"G:\Vocs Game Dev", "`vocs` is above much of `C:`");
        assert_eq!(first(&f, "downloads"), r"C:\Users\vocs\Downloads");
        assert_eq!(first(&f, "win tools"), r"G:\vocs-win-tools");
        assert_eq!(first(&f, "e"), r"E:\");
        let deep = of(&[r"C:\a\b\c\d\e\f\g\h\Target", r"D:\Target2"]);
        assert!(first(&deep, "target").ends_with(r"h\Target"), "however deep it is");
        let odd = of(&[r"C:\Windows\Temp\Target", r"D:\Target2"]);
        assert!(first(&odd, "target").ends_with(r"Temp\Target"), "wherever it is");
        let offered = |visits: &[Visit]| f.find("game", visits, 0, 8);
        let game = PathBuf::from(r"G:\Vocs Game Dev");
        assert_eq!(offered(&[]).iter().position(|p| *p == game), Some(SAME));
        assert_eq!(offered(&[]).len(), 8, "copies fill the rest");
        let mut visits = Vec::new();
        visits::add(&mut visits, &game, 0);
        assert_eq!(offered(&visits)[0], game, "having been there once is enough");
    }

    #[test]
    fn the_one_that_is_used_comes_first_and_only_once() {
        let f = of(&[r"C:\src", r"D:\work\deep\src", r"D:\srcs"]);
        assert_eq!(first(&f, "src"), r"C:\src");
        let mut visits = Vec::new();
        let now = 1000 * DAY;
        for path in [r"D:\WORK\deep\src", r"D:\srcs", r"\\nas\share\src old"] {
            visits::add(&mut visits, Path::new(path), now);
        }
        let found = f.find("src", &visits, now, 8);
        let found: Vec<_> = found.iter().map(|p| p.to_string_lossy()).collect();
        assert_eq!(found[0], r"D:\WORK\deep\src");
        assert_eq!(found[1], r"D:\srcs", "having been there counts more than the exact name");
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found.iter().any(|p| p.starts_with(r"\\nas")), "drives of others count too");
    }

    #[test]
    fn reads_what_is_there_and_stays_out_of_what_programs_fill() {
        let s = Scratch::new("folders");
        for folder in [r"a\b\c", r"a\node_modules\left-pad", r"AppData\Temp\junk", r"x\temp\y"] {
            std::fs::create_dir_all(s.path().join(folder)).unwrap();
        }
        s.file(r"a\file.txt", b"");
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J", "round", "."])
            .current_dir(s.path())
            .output()
            .unwrap();
        assert!(made.status.success());
        let (into, seen) = (RwLock::default(), AtomicUsize::new(0));
        read(&[s.path().to_string_lossy().into_owned()], &into, &seen);
        let index = into.into_inner().unwrap();
        let mut names: Vec<_> = (1..index.len() as u32).map(|i| index.name(i)).collect();
        names.sort();
        let expected =
            ["AppData", "Temp", "a", "b", "c", "node_modules", "round", "temp", "x", "y"];
        assert_eq!(names, expected);
        assert_eq!(seen.into_inner(), expected.len());
        let c = (0..index.len() as u32).find(|&i| index.name(i) == "c").unwrap();
        assert_eq!(index.path(c), s.path().join(r"a\b\c"));
    }

    #[test]
    fn the_list_survives_on_disk_and_a_broken_one_does_no_harm() {
        let f = of(&[r"C:\Users\sam\Music", r"D:\漢字\ü"]);
        let index = f.index.read().unwrap();
        let data = index.to_bytes();
        let again = Index::from_bytes(&data).unwrap();
        assert_eq!((again.len(), &again.weights), (index.len(), &index.weights));
        let paths = |i: &Index| (0..i.len() as u32).map(|id| i.path(id)).collect::<Vec<_>>();
        assert_eq!(paths(&again), paths(&index));
        for end in 0..data.len() {
            assert!(Index::from_bytes(&data[..end]).is_none(), "{end} bytes of it");
        }
        let mut wrong = data.clone();
        wrong[12..16].copy_from_slice(&7u32.to_le_bytes());
        assert!(Index::from_bytes(&wrong).is_none(), "a folder in one that comes later");
        assert!(Index::from_bytes(b"something else").is_none());
    }

    #[test]
    fn what_is_gone_is_left_out_until_it_is_back() {
        let s = Scratch::new("gone and back");
        let folder = s.path().join("project");
        let f = Folders::still(&[&folder]);
        let wait = |f: &Folders| {
            while f.to_check.lock().unwrap().0 {
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let found = || !f.find("project", &[], 0, 8).is_empty();
        let before = f.revision();
        for _ in 0..3 {
            f.check(vec![folder.clone()], || {});
            wait(&f);
        }
        assert!(!found());
        assert_eq!(f.revision(), before + 1, "said once, or the window would never rest");
        std::fs::create_dir(&folder).unwrap();
        // As if half a minute had gone by.
        let long_ago = Instant::now().checked_sub(JUST_NOW).unwrap();
        f.gone.lock().unwrap().values_mut().for_each(|at| *at = long_ago);
        assert!(found());
        f.check(vec![folder, r"Q:\no such drive\x".into()], || {});
        wait(&f);
        assert!(found() && !f.is_gone(Path::new(r"Q:\no such drive\x")));
    }

    #[test]
    fn is_read_once_kept_and_read_again_when_something_is_missing() {
        let s = Scratch::new("kept folders");
        std::fs::create_dir_all(s.path().join(r"tree\here")).unwrap();
        // A function cannot hold a path, so this is where it is.
        static ROOT: Mutex<String> = Mutex::new(String::new());
        static HOLD: AtomicBool = AtomicBool::new(false);
        *ROOT.lock().unwrap() = s.path().join("tree").to_string_lossy().into_owned();
        let saved = s.path().join(r"new\folders.bin");
        let make = || {
            let roots: Option<fn() -> Vec<String>> = Some(|| {
                while HOLD.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                vec![ROOT.lock().unwrap().clone()]
            });
            Arc::new(Folders { saved: Some(saved.clone()), roots, ..Folders::default() })
        };
        let wait = |f: &Folders| {
            let begin = Instant::now();
            while f.reading().is_some() {
                assert!(begin.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let f = make();
        f.look(|| {});
        wait(&f);
        assert_eq!(f.find("here", &[], 0, 8).len(), 1);
        assert!(saved.exists());
        std::fs::create_dir(s.path().join(r"tree\later")).unwrap();
        f.look(|| {});
        assert!(f.reading().is_none(), "it was read a moment ago");
        // As if half a minute had gone by.
        *f.read_at.lock().unwrap() = Instant::now().checked_sub(JUST_NOW);
        f.look_again(|| {});
        wait(&f);
        assert_eq!(f.find("later", &[], 0, 8).len(), 1);
        // The next time it is there at once, before the drives have been read.
        HOLD.store(true, Relaxed);
        let next = make();
        next.look(|| {});
        let begin = Instant::now();
        while next.find("later", &[], 0, 8).is_empty() {
            assert!(begin.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(next.reading().is_some());
        HOLD.store(false, Relaxed);
        wait(&next);
        assert_eq!(next.find("later", &[], 0, 8).len(), 1);
        assert_eq!(std::fs::read_dir(saved.parent().unwrap()).unwrap().count(), 1);
    }

    /// Only reads. Says how long it takes on this PC and how much memory the list needs.
    #[test]
    #[ignore = "goes through all drives"]
    fn all_of_this_pc() {
        let begin = Instant::now();
        let (into, seen) = (RwLock::default(), AtomicUsize::new(0));
        read(&places::fixed_drives(), &into, &seen);
        let index = into.into_inner().unwrap();
        println!("read {} folders in {:.1?}", index.len(), begin.elapsed());
        let memory = index.names.capacity()
            + index.small.capacity()
            + index.ends.capacity() * 8
            + index.parents.capacity() * 4
            + index.weights.capacity();
        let begin = Instant::now();
        let data = index.to_bytes();
        let again = Index::from_bytes(&data).unwrap();
        let took = begin.elapsed();
        println!("{} MB in memory, {} MB on disk", memory >> 20, data.len() >> 20);
        println!("written and read again in {took:.0?}");
        assert_eq!(again.len(), index.len());
        for typed in std::env::var("VX_FIND").unwrap_or("game,win tools,e".into()).split(',') {
            let begin = Instant::now();
            let found = index.find(&words(typed), 5);
            println!("{typed:?} in {:.1?}: {found:#?}", begin.elapsed());
        }
    }
}
