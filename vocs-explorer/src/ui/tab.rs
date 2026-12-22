//! One open folder: what is in it, what is searched for, and what is selected.

use crate::model::entry::Entry;
use crate::model::query::Query;
use crate::model::sort::{self, Sort};
use crate::model::walk::{self, Cancel, Found};
use crate::sys::git::{self, Status};
use crate::sys::list;
use crate::sys::ops::reason;
use crate::sys::watch::Watch;
use eframe::egui::{Context, Pos2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub type Key = (Option<Arc<str>>, Arc<str>);

struct Listed {
    entries: Result<Vec<Entry>, String>,
    watch: Option<Watch>,
}

struct Seeking {
    cancel: Cancel,
    results: Receiver<Found>,
}

impl Drop for Seeking {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub struct Tab {
    pub id: u64,
    /// `None` is the start page with the drives.
    pub folder: Option<PathBuf>,
    back: Vec<Option<PathBuf>>,
    forward: Vec<Option<PathBuf>>,

    entries: Vec<Entry>,
    /// Matches from the folders below.
    found: Vec<Entry>,
    /// What is shown, from top to bottom. Numbers beyond `entries` are in `found`.
    order: Vec<u32>,
    /// How many of `order` are in the folder itself.
    pub here: usize,
    pub problem: Option<String>,
    listing: Option<Receiver<Listed>>,
    pub sort: Sort,
    pub hidden: bool,

    pub search: String,
    pub query: Query,
    seek_at: Option<Instant>,
    seeking: Option<Seeking>,
    arranged: Instant,
    /// How many were looked at, and whether there were too many matches.
    pub sought: Option<(usize, bool)>,

    pub selected: HashSet<Key>,
    pub focus: Option<Key>,
    anchor: Option<Key>,
    /// Scroll to the focus.
    pub reveal: bool,
    pub offset: f32,
    /// Scroll there in the next frame.
    pub jump: Option<f32>,
    /// Where it was scrolled to when each folder was left.
    left: HashMap<PathBuf, (f32, Option<Key>)>,
    /// Where dragging a frame around files began, from the top of the list, and what was selected.
    pub frame: Option<(Pos2, HashSet<Key>)>,
    /// How many are side by side.
    pub columns: usize,
    pub page: usize,

    watch: Option<Watch>,
    changed: Arc<AtomicBool>,
    pub git: Option<Status>,
    asking_git: Option<Receiver<Option<Status>>>,
    /// To be selected as soon as they are in the list.
    pub wanted: Vec<PathBuf>,
    pub rename_wanted: bool,
}

/// So long nothing is searched below, as most words are not finished yet.
const PATIENCE: Duration = Duration::from_millis(140);

impl Tab {
    pub fn new(ctx: &Context, folder: Option<PathBuf>, sort: Sort, hidden: bool) -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(1);
        let mut tab = Self {
            id: COUNT.fetch_add(1, Relaxed),
            folder,
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            found: Vec::new(),
            order: Vec::new(),
            here: 0,
            problem: None,
            listing: None,
            sort,
            hidden,
            search: String::new(),
            query: Query::default(),
            seek_at: None,
            seeking: None,
            arranged: Instant::now(),
            sought: None,
            selected: HashSet::new(),
            focus: None,
            anchor: None,
            reveal: false,
            offset: 0.0,
            jump: None,
            left: HashMap::new(),
            frame: None,
            columns: 1,
            page: 10,
            watch: None,
            changed: Arc::default(),
            git: None,
            asking_git: None,
            wanted: Vec::new(),
            rename_wanted: false,
        };
        tab.list(ctx, true);
        tab
    }

    pub fn title(&self) -> String {
        match &self.folder {
            Some(path) => folder_name(path),
            None => "Home".into(),
        }
    }

    // ---- Going somewhere ----

    pub fn go(&mut self, ctx: &Context, to: Option<PathBuf>, sort: Sort) {
        if to == self.folder {
            self.set_search(String::new());
            self.arrange();
            return self.refresh(ctx);
        }
        // Going up selects the folder one came from.
        let came_from = self.folder.clone();
        self.back.push(self.folder.clone());
        self.forward.clear();
        self.enter(ctx, to, sort);
        if let (Some(from), Some(now)) = (came_from, &self.folder)
            && let Ok(rest) = from.strip_prefix(now)
            && let Some(child) = rest.components().next()
        {
            self.wanted = vec![now.join(child)];
            self.select_wanted();
        }
    }

    fn enter(&mut self, ctx: &Context, to: Option<PathBuf>, sort: Sort) {
        if let Some(path) = &self.folder {
            self.left.insert(path.clone(), (self.offset, self.focus.clone()));
        }
        self.set_search(String::new());
        self.folder = to;
        self.sort = sort;
        self.entries.clear();
        self.found.clear();
        self.order.clear();
        self.here = 0;
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
        self.git = None;
        self.asking_git = None;
        self.watch = None;
        self.wanted.clear();
        self.frame = None;
        self.jump = Some(0.0);
        if let Some((offset, focus)) = self.folder.as_ref().and_then(|p| self.left.get(p)) {
            self.jump = Some(*offset);
            self.focus.clone_from(focus);
            self.selected.extend(focus.clone());
        }
        self.list(ctx, true);
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn go_back(&mut self, ctx: &Context, sort: impl Fn(&Option<PathBuf>) -> Sort) {
        if let Some(to) = self.back.pop() {
            self.forward.push(self.folder.clone());
            let sort = sort(&to);
            self.enter(ctx, to, sort);
        }
    }

    pub fn go_forward(&mut self, ctx: &Context, sort: impl Fn(&Option<PathBuf>) -> Sort) {
        if let Some(to) = self.forward.pop() {
            self.back.push(self.folder.clone());
            let sort = sort(&to);
            self.enter(ctx, to, sort);
        }
    }

    // ---- What is in it ----

    pub fn refresh(&mut self, ctx: &Context) {
        self.list(ctx, false);
    }

    fn list(&mut self, ctx: &Context, first: bool) {
        let Some(folder) = self.folder.clone() else {
            self.listing = None;
            return;
        };
        self.changed = Arc::default();
        let (out, listed) = channel();
        let (changed, ctx) = (self.changed.clone(), ctx.clone());
        std::thread::spawn(move || {
            let wake = ctx.clone();
            // Before reading, so that nothing that happens in between is missed.
            let watch = Watch::new(&folder, move || {
                changed.store(true, Relaxed);
                wake.request_repaint();
            });
            let entries = list::read(&folder).map_err(|e| reason(&e));
            let _ = out.send(Listed { entries, watch });
            ctx.request_repaint();
        });
        // Most folders are read faster than the screen can show a new picture. Waiting for them
        // means that no empty list ever flashes up.
        if first && let Ok(done) = listed.recv_timeout(Duration::from_millis(25)) {
            self.take(done);
            return;
        }
        self.listing = Some(listed);
    }

    fn take(&mut self, listed: Listed) {
        self.watch = listed.watch;
        match listed.entries {
            Ok(entries) => {
                self.entries = entries;
                self.problem = None;
            }
            Err(why) => {
                self.entries.clear();
                self.problem = Some(why);
            }
        }
        self.arrange();
        let there: HashSet<Key> = self.all().map(Entry::key).collect();
        self.selected.retain(|k| there.contains(k));
        self.focus = self.focus.take().filter(|k| there.contains(k));
        self.select_wanted();
        self.ask_git();
    }

    fn select_wanted(&mut self) {
        let Some(folder) = &self.folder else { return };
        let names: HashSet<String> = self
            .wanted
            .iter()
            .filter(|p| p.parent() == Some(folder))
            .filter_map(|p| Some(p.file_name()?.to_string_lossy().to_lowercase()))
            .collect();
        if names.is_empty() {
            return;
        }
        let found: Vec<Key> = (0..self.here)
            .map(|i| self.item(i))
            .filter(|e| names.contains(&e.name.to_lowercase()))
            .map(Entry::key)
            .collect();
        if let Some(first) = found.first() {
            self.focus = Some(first.clone());
            self.anchor = self.focus.clone();
            self.selected = found.into_iter().collect();
            self.reveal = true;
            self.wanted.clear();
        }
    }

    fn ask_git(&mut self) {
        let Some(folder) = self.folder.clone() else { return };
        let (out, answer) = channel();
        std::thread::spawn(move || {
            let _ = out.send(git::status(&folder));
        });
        self.asking_git = Some(answer);
    }

    pub fn is_loading(&self) -> bool {
        self.listing.is_some()
    }

    /// Takes in what has arrived. Call once per frame.
    pub fn poll(&mut self, ctx: &Context) {
        if let Some(done) = self.listing.as_ref().and_then(|l| l.try_recv().ok()) {
            self.listing = None;
            self.take(done);
        }
        if self.listing.is_none() && self.changed.swap(false, Relaxed) {
            self.refresh(ctx);
        }
        if let Some(answer) = self.asking_git.as_ref().and_then(|a| a.try_recv().ok()) {
            self.git = answer;
            self.asking_git = None;
        } else if self.asking_git.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(at) = self.seek_at {
            let now = Instant::now();
            if now >= at {
                self.seek_at = None;
                self.seek(ctx);
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
        self.collect(ctx);
    }

    // ---- Searching ----

    pub fn set_search(&mut self, text: String) {
        self.query = Query::parse(&text);
        self.search = text;
        self.seeking = None;
        self.sought = None;
        self.seek_at = None;
    }

    /// After typing: this folder is filtered at once, the ones below a moment later.
    pub fn search_changed(&mut self) {
        let text = std::mem::take(&mut self.search);
        self.set_search(text);
        self.found.clear();
        self.arrange();
        if !self.query.is_empty() {
            self.seek_at = Some(Instant::now() + PATIENCE);
        }
        // The best match is ready to be opened.
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
        if !self.query.is_empty() && self.here > 0 {
            self.select_only(0);
        }
        self.jump = Some(0.0);
        // A new name may not have matched what was searched for, but now it is in view again.
        if self.query.is_empty() {
            self.select_wanted();
        }
    }

    fn seek(&mut self, ctx: &Context) {
        let Some(folder) = self.folder.clone() else { return };
        if self.query.text.as_ref().is_some_and(|t| t.chars().count() < 2) {
            return;
        }
        let cancel = Cancel::default();
        let (out, results) = channel();
        let (query, hidden, ctx, stop) =
            (self.query.clone(), self.hidden, ctx.clone(), cancel.clone());
        std::thread::spawn(move || {
            walk::search(&folder, query, hidden, stop, out, move || ctx.request_repaint());
        });
        self.seeking = Some(Seeking { cancel, results });
    }

    pub fn is_searching(&self) -> bool {
        self.seeking.is_some() || self.seek_at.is_some()
    }

    fn collect(&mut self, ctx: &Context) {
        const PAUSE: Duration = Duration::from_millis(90);
        let Some(seeking) = &self.seeking else { return };
        // Sorting again for every single match would be a waste.
        if self.arranged.elapsed() < PAUSE {
            return ctx.request_repaint_after(PAUSE);
        }
        let mut done = None;
        let before = self.found.len();
        for result in seeking.results.try_iter() {
            match result {
                Found::Some(entries) => self.found.extend(entries),
                Found::Done { seen, more } => done = Some((seen, more)),
            }
        }
        if self.found.len() != before {
            self.arrange();
            if self.focus.is_none() {
                self.select_only(0);
            }
        }
        if done.is_some() {
            self.seeking = None;
            self.sought = done;
        }
    }

    // ---- The order of things ----

    pub fn arrange(&mut self) {
        let show = |e: &Entry| self.hidden || !e.is_hidden();
        let text = self.query.text.is_some();
        let which = (0..self.entries.len() as u32)
            // Matches for text inside files all come from the search.
            .filter(|&i| {
                let e = &self.entries[i as usize];
                show(e) && !text && self.query.matches(e)
            })
            .collect();
        self.order = sort::order(&self.entries, which, self.sort);
        self.here = self.order.len();
        let below = sort::order(&self.found, (0..self.found.len() as u32).collect(), self.sort);
        let start = self.entries.len() as u32;
        self.order.extend(below.into_iter().map(|i| start + i));
        self.arranged = Instant::now();
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Everything in the folder, whether it is shown or not.
    pub fn all(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().chain(&self.found)
    }

    pub fn item(&self, row: usize) -> &Entry {
        let i = self.order[row] as usize;
        self.entries.get(i).unwrap_or_else(|| &self.found[i - self.entries.len()])
    }

    pub fn path(&self, e: &Entry) -> PathBuf {
        e.path(self.folder.as_deref().unwrap_or(Path::new("")))
    }

    pub fn row_of(&self, key: &Key) -> Option<usize> {
        (0..self.len()).find(|&i| {
            let e = self.item(i);
            e.name == key.1 && e.below == key.0
        })
    }

    /// Mostly pictures and films, so tiles show more than names.
    pub fn is_visual(&self) -> bool {
        let files = self.entries.iter().filter(|e| !e.is_folder() && !e.is_hidden());
        let (mut all, mut visual) = (0, 0);
        for e in files.take(2000) {
            all += 1;
            visual += usize::from(e.kind.is_visual());
        }
        visual >= 3 && visual * 10 >= all * 7
    }

    #[cfg(test)]
    pub fn pretend(&mut self, entries: Vec<Entry>) {
        self.watch = None;
        self.entries = entries;
        self.arrange();
    }

    // ---- Selecting ----

    pub fn is_selected(&self, e: &Entry) -> bool {
        // Most rows are not, and looking them up needs a copy of the key.
        !self.selected.is_empty() && self.selected.contains(&e.key())
    }

    /// In the order they are shown.
    pub fn chosen(&self) -> Vec<&Entry> {
        if self.selected.is_empty() {
            return Vec::new();
        }
        (0..self.len()).map(|i| self.item(i)).filter(|e| self.is_selected(e)).collect()
    }

    pub fn chosen_paths(&self) -> Vec<PathBuf> {
        self.chosen().into_iter().map(|e| self.path(e)).collect()
    }

    pub fn focused(&self) -> Option<&Entry> {
        let row = self.row_of(self.focus.as_ref()?)?;
        Some(self.item(row))
    }

    pub fn select_only(&mut self, row: usize) {
        if row >= self.len() {
            return;
        }
        let key = self.item(row).key();
        self.selected.clear();
        self.selected.insert(key.clone());
        self.focus = Some(key.clone());
        self.anchor = Some(key);
    }

    pub fn toggle(&mut self, row: usize) {
        let key = self.item(row).key();
        if !self.selected.remove(&key) {
            self.selected.insert(key.clone());
        }
        self.focus = Some(key.clone());
        self.anchor = Some(key);
    }

    /// From where the selection began to this row.
    pub fn select_to(&mut self, row: usize) {
        let from = self.anchor.as_ref().and_then(|a| self.row_of(a)).unwrap_or(row);
        let range = from.min(row)..=from.max(row);
        self.selected = range.map(|i| self.item(i).key()).collect();
        self.focus = Some(self.item(row).key());
    }

    pub fn select_all(&mut self) {
        self.selected = (0..self.len()).map(|i| self.item(i).key()).collect();
    }

    pub fn select_none(&mut self) {
        self.selected.clear();
    }

    /// With the arrow keys. `extend` keeps what was selected before.
    pub fn step(&mut self, by: isize, extend: bool) {
        if self.len() == 0 {
            return;
        }
        let last = self.len() - 1;
        let now = self.focus.as_ref().and_then(|f| self.row_of(f));
        let to = match now {
            Some(now) => now.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        if extend {
            self.select_to(to)
        } else {
            self.select_only(to)
        }
        self.reveal = true;
    }
}

/// `C:\` has no name of its own.
pub fn folder_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.to_string_lossy().trim_end_matches('\\').to_owned(),
    }
}
