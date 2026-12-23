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
    request: u64,
    folder: PathBuf,
    entries: Result<Vec<Entry>, String>,
    watch: Option<Watch>,
}

struct Seeking {
    cancel: Cancel,
    results: Receiver<Found>,
    /// What is found when looking again. What is shown stays until that has finished.
    again: Option<Vec<Entry>>,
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
    request: u64,
    pub sort: Sort,
    pub hidden: bool,

    pub search: String,
    pub query: Query,
    seek_at: Option<Instant>,
    seeking: Option<Seeking>,
    /// Look below once more, after what is under way has finished.
    again: bool,
    /// What has left since the search under way began. It may have seen that before.
    gone: HashSet<PathBuf>,
    /// The first match is still to be selected, as there was none yet.
    best: bool,
    arranged: Instant,
    /// How many were looked at, and whether there were too many matches.
    pub sought: Option<(usize, bool, bool)>,
    pub revision: u64,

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
            request: 0,
            sort,
            hidden,
            search: String::new(),
            query: Query::default(),
            seek_at: None,
            seeking: None,
            again: false,
            gone: HashSet::new(),
            best: false,
            arranged: Instant::now(),
            sought: None,
            revision: 0,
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
        self.folder = to;
        self.sort = sort;
        self.entries.clear();
        self.set_search(String::new());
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
        self.look_again();
        self.list(ctx, false);
    }

    fn list(&mut self, ctx: &Context, first: bool) {
        // Invalidate the previous worker even when the next one finishes synchronously.
        self.listing = None;
        self.request = self.request.wrapping_add(1);
        let request = self.request;
        let Some(folder) = self.folder.clone() else { return };
        self.changed = Arc::default();
        let (out, listed) = channel();
        let (changed, done) = (self.changed.clone(), ctx.clone());
        std::thread::spawn(move || {
            let wake = done.clone();
            // Before reading, so that nothing that happens in between is missed.
            let watch = Watch::new(&folder, move || {
                changed.store(true, Relaxed);
                wake.request_repaint();
            });
            let entries = list::read(&folder).map_err(|e| reason(&e));
            let _ = out.send(Listed { request, folder, entries, watch });
            done.request_repaint();
        });
        // Most folders are read faster than the screen can show a new picture. Waiting for them
        // means that no empty list ever flashes up.
        if first && let Ok(done) = listed.recv_timeout(Duration::from_millis(25)) {
            self.take(ctx, done);
            return;
        }
        self.listing = Some(listed);
    }

    fn take(&mut self, ctx: &Context, listed: Listed) {
        if listed.request != self.request || self.folder.as_ref() != Some(&listed.folder) {
            return;
        }
        self.revision = listed.request;
        self.watch = listed.watch;
        match listed.entries {
            Ok(entries) => {
                self.compare(&entries);
                self.entries = entries;
                self.problem = None;
            }
            Err(why) => {
                self.entries.clear();
                self.restart_search();
                self.problem = Some(why);
            }
        }
        self.arrange();
        self.keep_visible();
        self.select_wanted();
        self.select_best();
        self.ask_git(ctx);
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

    fn ask_git(&mut self, ctx: &Context) {
        let Some(folder) = self.folder.clone() else { return };
        let (out, answer) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = out.send(git::status(&folder));
            ctx.request_repaint();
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
            self.take(ctx, done);
        }
        if self.listing.is_none() && self.changed.swap(false, Relaxed) {
            // Only this folder is watched, so there is no reason to look below again. Where a
            // program keeps writing, that would never end.
            self.list(ctx, false);
        }
        if let Some(answer) = self.asking_git.as_ref().and_then(|a| a.try_recv().ok()) {
            self.git = answer;
            self.asking_git = None;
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
        if self.again && self.seeking.is_none() {
            self.again = false;
            self.seek(ctx);
        }
    }

    // ---- Searching ----

    pub fn set_search(&mut self, text: String) {
        self.query = Query::parse(&text);
        self.search = text;
        self.restart_search();
    }

    // Each search owns a fresh channel. Dropping the receiver discards even queued results.
    pub fn restart_search(&mut self) {
        self.seeking = None;
        self.again = false;
        self.best = false;
        self.sought = None;
        self.seek_at = (!self.query.is_empty()).then(|| Instant::now() + PATIENCE);
        self.found.clear();
        self.arrange();
        self.keep_visible();
    }

    /// What was found stays in view, and selected, until that has finished.
    fn look_again(&mut self) {
        // What is not in view yet begins anew, or it would miss what has just been made.
        self.seeking = self.seeking.take().filter(|s| s.again.is_none());
        self.again = self.seeking.is_some() || self.sought.is_some();
    }

    pub fn show_hidden(&mut self, on: bool) {
        self.hidden = on;
        self.arrange();
        self.keep_visible();
        self.look_again();
    }

    /// Takes these out of what was found, and everything that was in them.
    pub fn forget(&mut self, gone: &[PathBuf]) {
        if gone.is_empty() || self.query.is_empty() {
            return;
        }
        self.gone.extend(gone.iter().map(|p| small(p)));
        self.drop_gone();
        if self.seeking.is_none() {
            self.gone.clear();
        }
        self.arrange();
        self.keep_visible();
    }

    fn drop_gone(&mut self) {
        if !self.gone.is_empty() {
            let folder = self.folder.as_deref().unwrap_or(Path::new(""));
            let left =
                |e: &Entry| small(&e.path(folder)).ancestors().any(|p| self.gone.contains(p));
            self.found.retain(|e| !left(e));
        }
    }

    /// Nothing below is watched, but what was in a folder that is gone is gone as well.
    fn compare(&mut self, entries: &[Entry]) {
        let Some(folder) = self.folder.clone().filter(|_| !self.query.is_empty()) else { return };
        // Matches for text can also be files in this folder.
        let text = self.query.text.is_some();
        let names = |list: &[Entry]| -> HashSet<String> {
            let hold = list.iter().filter(|e| text || e.is_folder());
            hold.map(|e| e.name.to_lowercase()).collect()
        };
        let (before, now) = (names(&self.entries), names(entries));
        if !self.gone.is_empty() {
            // Not those that are there again.
            for name in &now {
                self.gone.remove(&small(&folder.join(name)));
            }
        }
        let gone: Vec<PathBuf> = before.difference(&now).map(|n| folder.join(n)).collect();
        self.forget(&gone);
    }

    fn keep_visible(&mut self) {
        if !self.selected.is_empty() {
            let there: HashSet<Key> = (0..self.len()).map(|i| self.item(i).key()).collect();
            self.selected.retain(|key| there.contains(key));
        }
        self.reconcile_focus();
    }

    /// After typing: this folder is filtered at once, the ones below a moment later.
    pub fn search_changed(&mut self) {
        let text = std::mem::take(&mut self.search);
        self.set_search(text);
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
        self.best = !self.query.is_empty();
        self.select_best();
        self.jump = Some(0.0);
        // A new name may not have matched what was searched for, but now it is in view again.
        if self.query.is_empty() {
            self.select_wanted();
        }
    }

    /// The best match is ready to be opened, as soon as there is one. Later on, nothing gets
    /// selected by itself.
    fn select_best(&mut self) {
        if self.best && self.len() > 0 {
            self.best = false;
            if self.focus.is_none() {
                self.select_only(0);
            }
        }
    }

    fn seek(&mut self, ctx: &Context) {
        self.gone.clear();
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
        let again = self.sought.is_some().then(Vec::new);
        self.seeking = Some(Seeking { cancel, results, again });
    }

    pub fn is_searching(&self) -> bool {
        self.seeking.is_some() || self.seek_at.is_some() || self.again
    }

    fn collect(&mut self, ctx: &Context) {
        const PAUSE: Duration = Duration::from_millis(90);
        let Some(seeking) = &mut self.seeking else { return };
        // Sorting again for every single match would be a waste.
        if self.arranged.elapsed() < PAUSE {
            return ctx.request_repaint_after(PAUSE);
        }
        let mut done = None;
        let before = self.found.len();
        let found = seeking.again.as_mut().unwrap_or(&mut self.found);
        for result in seeking.results.try_iter() {
            match result {
                Found::Some(entries) => found.extend(entries),
                Found::Done { seen, more, partial } => done = Some((seen, more, partial)),
            }
        }
        let mut again = None;
        if done.is_some() {
            self.sought = done;
            again = self.seeking.take().and_then(|mut s| s.again.take());
        }
        if let Some(found) = again {
            self.found = found;
            self.drop_gone();
            self.arrange();
            self.keep_visible();
        } else if self.found.len() != before {
            self.drop_gone();
            self.arrange();
        }
        self.select_best();
        // What comes after the search is not what was typed for.
        self.best &= self.sought.is_none();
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
        let key = self.focus.as_ref()?;
        if !self.selected.contains(key) {
            return None;
        }
        Some(self.item(self.row_of(key)?))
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
        if self.selected.remove(&key) {
            self.reconcile_focus();
        } else {
            self.selected.insert(key.clone());
            self.focus = Some(key.clone());
            self.anchor = Some(key);
        }
    }

    pub fn reconcile_focus(&mut self) {
        if self.focus.as_ref().is_none_or(|key| !self.selected.contains(key)) {
            self.focus = self.selected.iter().next().cloned();
            self.anchor.clone_from(&self.focus);
        }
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
        self.reconcile_focus();
    }

    pub fn select_none(&mut self) {
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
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

/// For Windows, capitals make no difference.
fn small(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::entry::FOLDER;

    #[test]
    fn late_listing_cannot_replace_a_newer_folder_or_refresh() {
        let ctx = Context::default();
        let mut tab = Tab::new(&ctx, None, Sort::default(), false);
        tab.folder = Some("fast".into());
        tab.pretend(vec![Entry::new("current", 0)]);
        tab.select_only(0);
        for (request, folder) in [(tab.request, "slow"), (tab.request.wrapping_sub(1), "fast")] {
            tab.take(
                &ctx,
                Listed {
                    request,
                    folder: folder.into(),
                    entries: Ok(vec![Entry::new("late", 0)]),
                    watch: None,
                },
            );
            assert_eq!(tab.chosen_paths(), [Path::new("fast").join("current")]);
        }
    }

    #[test]
    fn focus_tracks_selection_and_stale_hits_are_removed() {
        let mut tab = Tab::new(&Context::default(), None, Sort::default(), false);
        tab.pretend(vec![Entry::new("a", 0), Entry::new("b", 0)]);
        tab.select_only(0);
        tab.toggle(1);
        tab.toggle(1);
        assert_eq!(tab.focused(), Some(tab.chosen()[0]));
        tab.select_none();
        assert!(tab.focused().is_none());
        tab.set_search("text:hello".into());
        tab.found.push(Entry::new("hit", 0));
        tab.arrange();
        tab.select_only(0);
        tab.restart_search();
        assert!(tab.is_searching() && tab.len() == 0 && tab.selected.is_empty());
        tab.found.push(Entry::new("hit", 0));
        tab.set_search(String::new());
        assert_eq!(tab.len(), 2);
        assert!(!tab.is_searching());
    }

    /// A tab in the folder `top` with these in it, where something was typed.
    fn searched(text: &str, entries: Vec<Entry>) -> Tab {
        let mut tab = Tab::new(&Context::default(), None, Sort::default(), false);
        tab.folder = Some("top".into());
        tab.pretend(entries);
        tab.search = text.into();
        tab.search_changed();
        tab
    }

    fn folders(names: &[&str]) -> Vec<Entry> {
        names.iter().map(|n| Entry::new(n, FOLDER)).collect()
    }

    fn hits(below: &[&str]) -> Vec<Entry> {
        below.iter().map(|b| Entry { below: Some((*b).into()), ..Entry::new("hit", 0) }).collect()
    }

    /// The search that is under way finds these. If there is none, one is.
    fn find(tab: &mut Tab, found: &[Entry], done: bool) {
        let (tell, results) = channel();
        tell.send(Found::Some(found.to_vec())).unwrap();
        if done {
            tell.send(Found::Done { seen: 9, more: false, partial: false }).unwrap();
        }
        let again = tab.sought.is_some().then(Vec::new);
        tab.seeking = Some(Seeking { cancel: Cancel::default(), results, again });
        tab.arranged = Instant::now().checked_sub(Duration::from_secs(1)).unwrap();
        tab.collect(&Context::default());
    }

    fn list(tab: &mut Tab, entries: Vec<Entry>) {
        let (request, folder, entries) = (tab.request, "top".into(), Ok(entries));
        tab.take(&Context::default(), Listed { request, folder, entries, watch: None });
    }

    fn below(tab: &Tab) -> Vec<&str> {
        (0..tab.len()).map(|i| tab.item(i).below.as_deref().unwrap_or_default()).collect()
    }

    #[test]
    fn what_was_found_in_a_folder_leaves_together_with_it() {
        let note = || Entry::new("note", 0);
        let mut tab = searched("text:hello", folders(&["stays", "goes"]));
        tab.entries.push(note());
        // Matches for text can also be in the folder itself.
        let all = [hits(&["stays", "goes", r"goes\deeper"]), vec![note()]].concat();
        find(&mut tab, &all, false);
        tab.select_all();
        assert_eq!(tab.selected.len(), 4);
        // Another way to write it is no other folder.
        list(&mut tab, folders(&["Stays"]));
        assert_eq!(tab.chosen_paths(), [Path::new(r"top\stays\hit")]);
        // One that is made again is empty, until something is found in it.
        list(&mut tab, folders(&["Stays", "goes"]));
        assert_eq!(below(&tab), ["stays"]);
        find(&mut tab, &hits(&["goes"]), false);
        assert_eq!(below(&tab), ["goes", "stays"]);
    }

    #[test]
    fn what_is_deleted_leaves_at_once_and_does_not_come_back() {
        let mut tab = searched("hit", folders(&["dir"]));
        let all = hits(&["dir", r"dir\old", r"dir\old\deeper"]);
        find(&mut tab, &all, false);
        tab.select_all();
        assert_eq!(tab.selected.len(), 3);
        // Another tab may write it in another way.
        tab.forget(&[r"TOP\dir\Old".into()]);
        assert_eq!(tab.chosen_paths(), [Path::new(r"top\dir\hit")]);
        // The search may have seen it before.
        find(&mut tab, &all[1..], true);
        assert_eq!(below(&tab), ["dir"]);
        // So may one that looks again.
        find(&mut tab, &all, false);
        assert_eq!(below(&tab), ["dir"], "nothing is shown before the end");
        find(&mut tab, &all, true);
        assert_eq!(below(&tab), ["dir"]);
        assert_eq!(tab.selected.len(), 1);
    }

    #[test]
    fn what_is_in_view_already_is_finished_before_looking_again() {
        let mut tab = searched("hit", folders(&["dir"]));
        find(&mut tab, &hits(&["dir"]), false);
        tab.look_again();
        assert!(tab.seeking.is_some() && tab.again);
        find(&mut tab, &[], true);
        find(&mut tab, &hits(&["dir"]), false);
        tab.look_again();
        assert!(tab.seeking.is_none() && tab.again, "nobody has seen this one, so it begins anew");
        // What is not found any more is not selected any more.
        assert_eq!(tab.selected.len(), 1);
        find(&mut tab, &[], true);
        assert!(tab.selected.is_empty() && tab.focus.is_none());
    }

    #[test]
    fn only_the_first_match_is_selected_by_itself() {
        // The folder is slow to answer, and something was typed already.
        let mut tab = searched("hit", Vec::new());
        assert!(tab.selected.is_empty());
        list(&mut tab, [folders(&["dir"]), vec![Entry::new("hit", 0)]].concat());
        assert_eq!(tab.chosen_paths(), [Path::new(r"top\hit")]);
        // Nobody wants it back after a click beside the files.
        tab.select_none();
        find(&mut tab, &hits(&["dir"]), true);
        assert_eq!((tab.len(), tab.selected.len()), (2, 0));
        find(&mut tab, &hits(&["dir", r"dir\more"]), true);
        assert_eq!((tab.len(), tab.selected.len()), (3, 0));
        // Neither does one that turns up long after nothing was found.
        let mut tab = searched("hit", Vec::new());
        find(&mut tab, &[], true);
        list(&mut tab, vec![Entry::new("hit", 0)]);
        assert_eq!((tab.len(), tab.selected.len()), (1, 0));
    }
}
