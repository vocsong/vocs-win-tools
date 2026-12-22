//! The names of all files on this PC, packed so that a search reads as little memory as possible.
//!
//! Every folder comes before what is in it. Loading, burying and compacting all rely on that.

use super::text::{Needle, fold, folded};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::hash::{BuildHasherDefault, DefaultHasher, Hash, Hasher};

/// The parent of a drive.
pub const TOP: u32 = u32::MAX;

const DIR: u8 = 1;
const HIDDEN: u8 = 2;
const DEAD: u8 = 4;
/// The name is not plain ASCII, so it takes the slow way.
const WIDE: u8 = 8;

type Quick = BuildHasherDefault<DefaultHasher>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub dir: bool,
    pub hidden: bool,
    /// Leads somewhere else. Following it could go round in circles.
    pub link: bool,
    /// Last change, in seconds since 1970.
    pub time: u32,
}

#[derive(Debug)]
pub struct Index {
    names: Vec<u8>,
    /// Where each name starts, and at the end where the last one stops.
    at: Vec<u32>,
    parent: Vec<u32>,
    time: Vec<u32>,
    flags: Vec<u8>,
    /// For a folder, how much its contents matter. For a file, how much its kind does.
    weight: Vec<i8>,
    /// Which letters occur in the name. Rules out most names without reading them.
    letters: Vec<u64>,
    folders: HashMap<(u32, u64), u32, Quick>,
    dead: usize,
}

impl Default for Index {
    fn default() -> Self {
        Self {
            names: Vec::new(),
            at: vec![0],
            parent: Vec::new(),
            time: Vec::new(),
            flags: Vec::new(),
            weight: Vec::new(),
            letters: Vec::new(),
            folders: HashMap::default(),
            dead: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Only {
    #[default]
    All,
    Files,
    Folders,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: u32,
    pub score: i32,
}

fn bit(c: char) -> u64 {
    1 << match c {
        'a'..='z' => c as u32 - 'a' as u32,
        '0'..='9' => 26 + c as u32 - '0' as u32,
        '.' => 36,
        '-' => 37,
        '_' => 38,
        ' ' => 39,
        c => 40 + c as u32 % 24,
    }
}

fn letters(name: &str) -> u64 {
    name.chars().fold(0, |all, c| all | bit(fold(c)))
}

/// Letter by letter, and only where it leads back to the same letter. Windows does not take `ı` for
/// `i` either, and mistaking two folders for one is worse than the other way round.
fn capital(c: char) -> char {
    let only = |mut all: std::char::ToUppercase| all.next().filter(|_| all.next().is_none());
    let back = |u: &char| u.to_lowercase().eq([c]);
    only(c.to_uppercase()).filter(back).unwrap_or(c)
}

/// To Windows, `A` and `a` are the same folder, but `a` and `ä` are not.
fn key(parent: u32, name: &str) -> (u32, u64) {
    let mut hasher = DefaultHasher::new();
    name.chars().for_each(|c| capital(c).hash(&mut hasher));
    (parent, hasher.finish())
}

impl Index {
    /// Everything that was ever added, also what is gone by now.
    fn slots(&self) -> usize {
        self.parent.len()
    }

    pub fn len(&self) -> usize {
        self.slots() - self.dead
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Worth packing again, because much of it is gone.
    pub fn is_sparse(&self) -> bool {
        self.dead > 50_000 && self.dead > self.slots() / 4
    }

    pub fn name(&self, id: u32) -> &str {
        let i = id as usize;
        let bytes = &self.names[self.at[i] as usize..self.at[i + 1] as usize];
        // Only whole names from a `&str` ever go in, and loading checks them.
        std::str::from_utf8(bytes).unwrap_or_default()
    }

    pub fn is_gone(&self, id: u32) -> bool {
        self.flags[id as usize] & DEAD != 0
    }

    pub fn is_dir(&self, id: u32) -> bool {
        self.flags[id as usize] & DIR != 0
    }

    pub fn time(&self, id: u32) -> u32 {
        self.time[id as usize]
    }

    pub fn path(&self, id: u32) -> String {
        let mut names = Vec::with_capacity(12);
        let mut at = id;
        while at != TOP {
            names.push(self.name(at));
            at = self.parent[at as usize];
        }
        names.reverse();
        match names[..] {
            [drive] => format!("{drive}\\"),
            _ => names.join("\\"),
        }
    }

    /// The folder at this path, if it is known.
    pub fn folder(&self, path: &str) -> Option<u32> {
        let mut at = TOP;
        for name in path.split('\\').filter(|n| !n.is_empty()) {
            at = *self.folders.get(&key(at, name))?;
        }
        (at != TOP).then_some(at)
    }

    /// `None` once it is full, which takes four gigabytes of names.
    pub fn add(&mut self, parent: u32, item: &Item) -> Option<u32> {
        let id = u32::try_from(self.slots()).ok().filter(|&id| id != TOP)?;
        let end = u32::try_from(self.names.len() + item.name.len()).ok()?;
        self.names.extend(item.name.as_bytes());
        self.at.push(end);
        self.parent.push(parent);
        self.time.push(item.time);
        self.letters.push(letters(&item.name));
        self.weight.push(match item.dir {
            true => self.place(parent, &item.name),
            false => kind(&item.name),
        });
        let mut flags = 0;
        for (on, flag) in [(item.dir, DIR), (item.hidden, HIDDEN), (!item.name.is_ascii(), WIDE)] {
            flags |= if on { flag } else { 0 };
        }
        self.flags.push(flags);
        if item.dir {
            self.folders.insert(key(parent, &item.name), id);
        }
        Some(id)
    }

    /// How likely it is that people look for something in this folder.
    fn place(&self, parent: u32, name: &str) -> i8 {
        if parent == TOP {
            return 12;
        }
        let name = folded(name);
        let above = self.weight[parent as usize];
        let grandparent = self.parent[parent as usize];
        // Deeper is less likely.
        let deeper = (above - 2).max(-120);
        if grandparent == TOP {
            return match name.as_str() {
                "windows" => -110,
                "program files" | "program files (x86)" => -60,
                "programdata" | "recovery" | "perflogs" => -90,
                _ if name.starts_with(['.', '$']) => -70,
                _ => deeper,
            };
        }
        match name.as_str() {
            "desktop" | "documents" | "downloads" | "pictures" | "videos" | "music"
                if self.is_home(parent) =>
            {
                40
            }
            _ if name.starts_with("onedrive") && self.is_home(parent) => 34,
            "appdata" => -90,
            "node_modules" | "site-packages" | "vendor" => deeper.min(-80),
            _ if name.starts_with('.') => deeper.min(-60),
            _ => deeper,
        }
    }

    /// `C:\Users\someone`.
    fn is_home(&self, id: u32) -> bool {
        let users = self.parent[id as usize];
        users != TOP
            && self.name(users).eq_ignore_ascii_case("users")
            && self.parent[users as usize] != TOP
            && self.parent[self.parent[users as usize] as usize] == TOP
    }

    pub fn set_time(&mut self, id: u32, time: u32) {
        self.time[id as usize] = time;
    }

    /// What is in each of these folders, in one pass over everything.
    pub fn children(&self, of: &HashSet<u32>) -> HashMap<u32, Vec<u32>> {
        let mut out: HashMap<u32, Vec<u32>> = of.iter().map(|&id| (id, Vec::new())).collect();
        let mut asked = vec![0u64; self.slots() / 64 + 1];
        for &id in of {
            asked[id as usize / 64] |= 1 << (id % 64);
        }
        for (i, &parent) in self.parent.iter().enumerate() {
            if parent != TOP
                && asked[parent as usize / 64] >> (parent % 64) & 1 != 0
                && self.flags[i] & DEAD == 0
            {
                out.entry(parent).or_default().push(i as u32);
            }
        }
        out
    }

    /// Takes these out, and everything below them.
    pub fn remove(&mut self, ids: &[u32]) {
        let mut folders = false;
        for &id in ids {
            folders |= self.is_dir(id);
            self.bury(id as usize);
        }
        if folders {
            // Folders come first, so one pass reaches every depth.
            for i in 0..self.slots() {
                let parent = self.parent[i];
                if parent != TOP && self.flags[parent as usize] & DEAD != 0 {
                    self.bury(i);
                }
            }
        }
    }

    fn bury(&mut self, i: usize) {
        if self.flags[i] & DEAD != 0 {
            return;
        }
        self.flags[i] |= DEAD;
        self.dead += 1;
        if self.flags[i] & DIR != 0 {
            let key = key(self.parent[i], self.name(i as u32));
            // Another one with this name may have come in the meantime.
            if self.folders.get(&key) == Some(&(i as u32)) {
                self.folders.remove(&key);
            }
        }
    }

    /// The same without what is gone.
    pub fn packed(&self) -> Self {
        let mut out = Self::default();
        let mut moved = vec![TOP; self.slots()];
        for i in 0..self.slots() {
            if self.flags[i] & DEAD != 0 {
                continue;
            }
            let id = i as u32;
            let item = Item {
                name: self.name(id).to_owned(),
                dir: self.is_dir(id),
                hidden: self.flags[i] & HIDDEN != 0,
                link: false,
                time: self.time[i],
            };
            let parent = match self.parent[i] {
                TOP => TOP,
                parent => moved[parent as usize],
            };
            match out.add(parent, &item) {
                Some(new) => moved[i] = new,
                None => break,
            }
        }
        out
    }

    /// The best of what fits, best first. `None` if `stopped` said so.
    pub fn find(
        &self,
        needle: &Needle,
        only: Only,
        now: u32,
        limit: usize,
        stopped: &(dyn Fn() -> bool + Sync),
    ) -> Option<Vec<Found>> {
        if needle.is_empty() || limit == 0 {
            return Some(Vec::new());
        }
        let words: Vec<Word> = needle.words.iter().map(|w| Word::new(w)).collect();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
        let part = self.slots().div_ceil(threads).max(20_000);
        let look = |from: usize| {
            let mut best = BinaryHeap::with_capacity(limit + 1);
            for start in (from..(from + part).min(self.slots())).step_by(20_000) {
                if stopped() {
                    return None;
                }
                let end = (start + 20_000).min(from + part).min(self.slots());
                self.look(start..end, &words, only, now, limit, &mut best);
            }
            Some(best)
        };
        let parts: Vec<_> = std::thread::scope(|s| {
            let look = &look;
            let others: Vec<_> = (part..self.slots())
                .step_by(part)
                .map(|from| s.spawn(move || look(from)))
                .collect();
            let first = look(0);
            std::iter::once(first).chain(others.into_iter().map(|t| t.join().ok()?)).collect()
        });
        let mut all: Vec<(i32, Reverse<u32>)> = Vec::new();
        for part in parts {
            all.extend(part?.into_iter().map(|Reverse(found)| found));
        }
        all.sort_unstable_by(|a, b| b.cmp(a));
        all.truncate(limit);
        Some(all.into_iter().map(|(score, Reverse(id))| Found { id, score }).collect())
    }

    fn look(
        &self,
        range: std::ops::Range<usize>,
        words: &[Word],
        only: Only,
        now: u32,
        limit: usize,
        best: &mut BinaryHeap<Reverse<(i32, Reverse<u32>)>>,
    ) {
        for i in range {
            let has = self.letters[i];
            if !words.iter().any(|w| w.letters & !has == 0) {
                continue;
            }
            let flags = self.flags[i];
            let wrong = match only {
                Only::All => false,
                Only::Files => flags & DIR != 0,
                Only::Folders => flags & DIR == 0,
            };
            if flags & DEAD != 0 || wrong {
                continue;
            }
            let Some(fit) = self.fit(i, words) else { continue };
            let parent = self.parent[i];
            let mut score = fit;
            score += if flags & DIR != 0 { 22 } else { self.weight[i] as i32 };
            score += if parent == TOP { 0 } else { self.weight[parent as usize] as i32 };
            score -= if flags & HIDDEN != 0 { 60 } else { 0 };
            score += match now.saturating_sub(self.time[i]) / 86_400 {
                0 => 60,
                1..7 => 45,
                7..30 => 28,
                30..365 => 12,
                _ => 0,
            };
            if best.len() < limit {
                best.push(Reverse((score, Reverse(i as u32))));
            } else if best.peek().is_some_and(|worst| (score, Reverse(i as u32)) > worst.0) {
                best.pop();
                best.push(Reverse((score, Reverse(i as u32))));
            }
        }
    }

    /// Every word has to be in the name or in the path, and at least one in the name.
    fn fit(&self, i: usize, words: &[Word]) -> Option<i32> {
        let bytes = &self.names[self.at[i] as usize..self.at[i + 1] as usize];
        let slow;
        let name = if self.flags[i] & WIDE != 0 {
            slow = folded(self.name(i as u32));
            slow.as_bytes()
        } else {
            bytes
        };
        let has = self.letters[i];
        let mut sum = 0;
        let mut hits = 0;
        for word in words {
            let in_name = if word.letters & !has == 0 { word.fit(name) } else { None };
            hits += usize::from(in_name.is_some());
            sum += in_name.unwrap_or(IN_PATH);
        }
        if hits == 0 {
            return None;
        }
        if hits < words.len() {
            let missing = |w: &&Word| w.letters & !has != 0 || w.fit(name).is_none();
            if !words.iter().filter(missing).all(|w| self.is_below(i, w)) {
                return None;
            }
        }
        Some(sum / words.len() as i32)
    }

    fn is_below(&self, i: usize, word: &Word) -> bool {
        let mut at = self.parent[i];
        while at != TOP {
            let a = at as usize;
            if word.letters & !self.letters[a] == 0 {
                let bytes = &self.names[self.at[a] as usize..self.at[a + 1] as usize];
                let there = match self.flags[a] & WIDE != 0 {
                    true => word.fit(folded(self.name(at)).as_bytes()).is_some(),
                    false => word.fit(bytes).is_some(),
                };
                if there {
                    return true;
                }
            }
            at = self.parent[a];
        }
        false
    }

    const MAGIC: &[u8; 8] = b"VSPIDX02";

    pub fn to_bytes(&self) -> Vec<u8> {
        let n = self.slots();
        let mut out = Vec::with_capacity(32 + self.names.len() + n * 14);
        out.extend(Self::MAGIC);
        out.extend((n as u64).to_le_bytes());
        out.extend((self.names.len() as u64).to_le_bytes());
        for column in [&self.at[1..], &self.parent, &self.time] {
            out.extend(column.iter().flat_map(|v| v.to_le_bytes()));
        }
        out.extend(&self.flags);
        out.extend(self.weight.iter().map(|&w| w as u8));
        out.extend(&self.names);
        let sum = checksum(&out);
        out.extend(sum.to_le_bytes());
        out
    }

    /// `None` if the file is damaged or from another version. It is made again then.
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let (body, sum) = data.split_last_chunk::<8>()?;
        if checksum(body) != u64::from_le_bytes(*sum) {
            return None;
        }
        let mut rest = body.strip_prefix(Self::MAGIC)?;
        let mut take = |n: usize| {
            let (part, after) = rest.split_at_checked(n)?;
            rest = after;
            Some(part)
        };
        let size = |part: &[u8]| Some(u64::from_le_bytes(part.try_into().ok()?) as usize);
        let n = size(take(8)?)?;
        let names_len = size(take(8)?)?;
        let mut column = || {
            let part = take(n.checked_mul(4)?)?;
            Some(part.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect::<Vec<_>>())
        };
        let mut at = vec![0];
        at.extend(column()?);
        let (parent, time) = (column()?, column()?);
        let flags = take(n)?.to_vec();
        let weight = take(n)?.iter().map(|&b| b as i8).collect();
        let names = take(names_len)?.to_vec();
        let text = std::str::from_utf8(&names).ok()?;
        let sound = rest.is_empty()
            && at.is_sorted()
            && at.last().is_some_and(|&end| end as usize == names.len())
            && at.iter().all(|&a| text.is_char_boundary(a as usize))
            && parent
                .iter()
                .enumerate()
                .all(|(i, &p)| p == TOP || ((p as usize) < i && flags[p as usize] & DIR != 0));
        if !sound {
            return None;
        }
        let letters = at.windows(2).map(|w| letters(&text[w[0] as usize..w[1] as usize])).collect();
        let dead = flags.iter().filter(|&&f| f & DEAD != 0).count();
        let folders = HashMap::default();
        let mut out = Self { names, at, parent, time, flags, weight, letters, folders, dead };
        for i in 0..n {
            if out.flags[i] & (DIR | DEAD) == DIR {
                out.folders.insert(key(out.parent[i], out.name(i as u32)), i as u32);
            }
        }
        Some(out)
    }
}

/// Finds damage, not attacks.
fn checksum(data: &[u8]) -> u64 {
    const MIX: u64 = 0x9E37_79B9_7F4A_7C15;
    let (words, rest) = data.as_chunks::<8>();
    let sum = words.iter().fold(data.len() as u64, |sum, w| {
        (sum ^ u64::from_le_bytes(*w)).wrapping_mul(MIX).rotate_left(29)
    });
    rest.iter().fold(sum, |sum, &b| (sum ^ b as u64).wrapping_mul(MIX).rotate_left(29))
}

const EXACT: i32 = 860;
const STEM: i32 = 840;
const START: i32 = 700;
const WORD: i32 = 610;
const INSIDE: i32 = 450;
const IN_PATH: i32 = 420;

struct Word {
    text: Vec<u8>,
    letters: u64,
}

impl Word {
    fn new(chars: &[char]) -> Self {
        let text: String = chars.iter().collect();
        Self { letters: letters(&text), text: text.into_bytes() }
    }

    /// How well it fits this name, which is ASCII or folded already.
    fn fit(&self, name: &[u8]) -> Option<i32> {
        let word = &self.text[..];
        let last = name.len().checked_sub(word.len())?;
        let (first, rest) = word.split_first()?;
        let mut best = None;
        for at in 0..=last {
            if name[at].to_ascii_lowercase() != *first
                || !name[at + 1..at + word.len()].eq_ignore_ascii_case(rest)
            {
                continue;
            }
            if at == 0 {
                let after = &name[word.len()..];
                if after.is_empty() {
                    return Some(EXACT);
                }
                if after[0] == b'.' && !after[1..].contains(&b'.') {
                    return Some(STEM);
                }
                return Some(START + share(word, name));
            }
            if starts_word(name, at) {
                return Some(WORD + share(word, name));
            }
            best = Some(INSIDE + share(word, name));
        }
        best
    }
}

/// The more of the name was typed, the better.
fn share(word: &[u8], name: &[u8]) -> i32 {
    (word.len() * 80 / name.len()) as i32
}

fn starts_word(name: &[u8], at: usize) -> bool {
    let (before, c) = (name[at - 1], name[at]);
    // Bytes from 128 on are parts of other letters.
    let part = |b: u8| b.is_ascii_alphanumeric() || b >= 128;
    !part(before)
        || (before.is_ascii_lowercase() && c.is_ascii_uppercase())
        || (before.is_ascii_alphabetic() && c.is_ascii_digit())
}

fn kind(name: &str) -> i8 {
    let Some((_, extension)) = name.rsplit_once('.') else { return -10 };
    match extension.to_ascii_lowercase().as_str() {
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "xlsm" | "ppt" | "pptx" | "odt" | "ods"
        | "odp" | "pages" | "numbers" | "key" | "epub" => 34,
        "txt" | "md" | "csv" | "rtf" | "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "svg"
        | "psd" | "ai" | "mp4" | "mov" | "mkv" | "avi" | "webm" | "mp3" | "wav" | "flac"
        | "m4a" | "zip" | "7z" | "rar" | "blend" | "stl" | "3mf" => 24,
        "lnk" | "url" => -30,
        "dll" | "sys" | "pdb" | "obj" | "o" | "lib" | "a" | "mui" | "cat" | "mum" | "manifest"
        | "tmp" | "temp" | "log" | "etl" | "pf" | "bin" | "dat" | "cache" | "lock" | "pyc"
        | "map" | "rlib" | "rmeta" | "d" | "inf" | "pri" | "evtx" | "bak" | "old" | "ldb"
        | "nls" => -90,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "rs" | "c" | "h" | "cpp" | "hpp"
        | "cs" | "go" | "java" | "json" | "yml" | "yaml" | "toml" | "xml" | "html" | "css" => -14,
        _ => 0,
    }
}

/// Which characters of a file name were typed. For showing only.
pub fn marks(needle: &Needle, name: &str) -> Vec<u32> {
    let chars: Vec<char> = name.chars().map(fold).collect();
    let mut out: Vec<u32> = Vec::new();
    for word in &needle.words {
        let places = || 0..=chars.len().saturating_sub(word.len());
        let here = |&at: &usize| chars[at..].starts_with(word);
        let begins = |&at: &usize| at == 0 || !chars[at - 1].is_alphanumeric();
        let best = places().filter(here).find(begins).or_else(|| places().find(here));
        out.extend(best.into_iter().flat_map(|at| at as u32..(at + word.len()) as u32));
    }
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const NOW: u32 = 1_790_000_000;

    /// Adds a file, and the folders it is in. Paths that end in a backslash are folders.
    pub fn plant(index: &mut Index, path: &str, days_old: u32) -> u32 {
        let time = NOW - days_old * 86_400;
        let (folders, file) = path.rsplit_once('\\').unwrap();
        let mut at = TOP;
        let mut so_far = String::new();
        for name in folders.split('\\') {
            so_far.push_str(name);
            at = index.folder(&so_far).unwrap_or_else(|| {
                let (dir, name) = (true, name.to_owned());
                index.add(at, &Item { name, dir, hidden: false, link: false, time }).unwrap()
            });
            so_far.push('\\');
        }
        if file.is_empty() {
            return at;
        }
        let item = Item { name: file.into(), dir: false, hidden: false, link: false, time };
        index.add(at, &item).unwrap()
    }

    pub fn garden(paths: &[&str]) -> Index {
        let mut index = Index::default();
        for path in paths {
            plant(&mut index, path, 400);
        }
        index
    }

    fn found(index: &Index, typed: &str) -> Vec<String> {
        let found = index.find(&Needle::new(typed), Only::All, NOW, 20, &|| false).unwrap();
        found.into_iter().map(|f| index.path(f.id)).collect()
    }

    #[test]
    fn likely_files_come_first() {
        let index = garden(&[
            r"C:\Windows\System32\report.dll",
            r"C:\Users\me\AppData\Local\App\report.pdf",
            r"D:\work\my report 2.txt",
            r"D:\work\misreported.txt",
            r"C:\Users\me\Documents\Report.pdf",
        ]);
        assert_eq!(
            found(&index, "REPORT"),
            [
                r"C:\Users\me\Documents\Report.pdf",
                r"C:\Users\me\AppData\Local\App\report.pdf",
                r"D:\work\my report 2.txt",
                r"C:\Windows\System32\report.dll",
                r"D:\work\misreported.txt",
            ]
        );
    }

    #[test]
    fn words_may_be_in_the_path() {
        let index = garden(&[r"D:\taxes\2025\form.pdf", r"D:\taxes\2026\form.pdf", r"D:\form.pdf"]);
        assert_eq!(found(&index, "form 2026"), [r"D:\taxes\2026\form.pdf"]);
        assert_eq!(found(&index, "taxes form 2025"), [r"D:\taxes\2025\form.pdf"]);
        assert_eq!(found(&index, "form nowhere"), [""; 0]);
    }

    #[test]
    fn newer_files_come_first() {
        let mut index = garden(&[r"D:\a\notes.txt"]);
        plant(&mut index, r"D:\b\notes.txt", 0);
        assert_eq!(found(&index, "notes")[0], r"D:\b\notes.txt");
    }

    #[test]
    fn other_alphabets_are_found_whatever_the_case() {
        let index = garden(&[r"D:\x\RÉSUMÉ.pdf", r"D:\x\Отчёт.docx", r"D:\x\报告.txt"]);
        assert_eq!(found(&index, "resume"), [r"D:\x\RÉSUMÉ.pdf"]);
        assert_eq!(found(&index, "ОТЧ"), [r"D:\x\Отчёт.docx"]);
        assert_eq!(found(&index, "报"), [r"D:\x\报告.txt"]);
    }

    #[test]
    fn only_folders_or_only_files() {
        let index = garden(&[r"D:\music\music.mp3"]);
        let find = |only| {
            let found = index.find(&Needle::new("music"), only, NOW, 9, &|| false).unwrap();
            found.iter().map(|f| index.path(f.id)).collect::<Vec<_>>()
        };
        assert_eq!(find(Only::Folders), [r"D:\music"]);
        assert_eq!(find(Only::Files), [r"D:\music\music.mp3"]);
        assert_eq!(find(Only::All).len(), 2);
    }

    #[test]
    fn a_removed_folder_takes_everything_along() {
        let mut index = garden(&[r"D:\a\b\c\deep.txt", r"D:\a\top.txt"]);
        let b = index.folder(r"D:\a\b").unwrap();
        index.remove(&[b]);
        assert_eq!(found(&index, "deep"), [""; 0]);
        assert_eq!(found(&index, "top"), [r"D:\a\top.txt"]);
        assert_eq!((index.folder(r"d:\A\b"), index.len()), (None, 3));
        // The same name can come back.
        plant(&mut index, r"D:\a\b\new.txt", 1);
        assert_eq!(found(&index, "new"), [r"D:\a\b\new.txt"]);
        let packed = index.packed();
        assert_eq!((packed.slots(), packed.len()), (5, 5));
        assert_eq!(found(&packed, "new"), [r"D:\a\b\new.txt"]);
    }

    #[test]
    fn folders_that_differ_in_an_accent_are_two() {
        let index = garden(&[r"D:\resume\a.txt", r"D:\résumé\b.txt"]);
        let (plain, accented) = (index.folder(r"D:\Resume"), index.folder(r"D:\RÉSUMÉ"));
        assert!(plain.is_some() && accented.is_some() && plain != accented);
        let turkish = garden(&["D:\\\u{130}\\a.txt", "D:\\i\u{307}\\b.txt", "D:\\ı\\c.txt"]);
        let ids = ["D:\\\u{130}", "D:\\i\u{307}", "D:\\ı"].map(|p| turkish.folder(p).unwrap());
        assert!(ids[0] != ids[1] && ids[1] != ids[2] && ids[0] != ids[2]);
        assert_eq!(turkish.folder("D:\\i"), None);
    }

    #[test]
    fn children_are_only_the_direct_ones() {
        let index = garden(&[r"D:\a\b\c.txt", r"D:\a\d.txt"]);
        let a = index.folder(r"D:\a").unwrap();
        let names: Vec<_> =
            index.children(&HashSet::from([a]))[&a].iter().map(|&i| index.name(i)).collect();
        assert_eq!(names, ["b", "d.txt"]);
    }

    #[test]
    fn comes_back_the_same_from_disk() {
        let mut index = garden(&[r"C:\Users\me\Documents\Résumé.pdf", r"D:\x\y.txt"]);
        let x = index.folder(r"D:\x").unwrap();
        index.remove(&[x]);
        let data = index.to_bytes();
        let back = Index::from_bytes(&data).unwrap();
        assert_eq!(back.to_bytes(), data);
        assert_eq!(found(&back, "resume"), found(&index, "resume"));
        assert_eq!(back.folder(r"C:\users\ME\documents"), index.folder(r"C:\Users\me\Documents"));
        assert_eq!(back.len(), index.len());
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let data = garden(&[r"C:\a\b.txt"]).to_bytes();
        assert!(Index::from_bytes(&data).is_some());
        assert!(Index::from_bytes(&data[..data.len() - 1]).is_none());
        assert!(Index::from_bytes(b"").is_none());
        for i in 0..data.len() {
            let mut bad = data.clone();
            bad[i] ^= 0x10;
            assert!(Index::from_bytes(&bad).is_none(), "byte {i}");
        }
    }

    #[test]
    fn a_search_can_be_stopped() {
        let index = garden(&[r"C:\a\b.txt"]);
        assert_eq!(index.find(&Needle::new("b"), Only::All, NOW, 5, &|| true), None);
    }

    #[test]
    fn marks_prefer_the_start_of_a_word() {
        assert_eq!(marks(&Needle::new("port re"), "airport port re.txt"), [8, 9, 10, 11, 13, 14]);
        assert_eq!(marks(&Needle::new("x"), ""), [0; 0]);
    }
}
