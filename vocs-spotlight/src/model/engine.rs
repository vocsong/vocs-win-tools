//! Searches beside the window, so typing never waits.

use super::config::{Config, Web};
use super::files::{Files, Status};
use super::index::Index;
use super::query::{Hit, KnownApp, Scope, Target, World, as_path, browse, search};
use super::usage::Usage;
use crate::sys::{self, Com, apps, walk, winlist};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// New apps do not come more often than that.
const APPS_AFTER: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub text: String,
    pub scope: Scope,
}

#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub to: Asked,
    pub serial: u64,
    pub hits: Vec<Hit>,
    pub took: Duration,
}

pub struct Engine {
    shared: Arc<Shared>,
    /// Answers before `ask` returns, for tests.
    at_once: bool,
}

#[derive(Default)]
struct Queue {
    next: Mutex<Option<(u64, Asked)>>,
    called: Condvar,
}

struct Shared {
    /// Directory I/O can stall on a disconnected share. Keep the newest request of each kind.
    search: Queue,
    browse: Queue,
    presence: Presence,
    /// Goes up with every request, which stops the search before it.
    serial: AtomicU64,
    answer: Mutex<Arc<Answer>>,
    apps: RwLock<Vec<KnownApp>>,
    windows: RwLock<Vec<winlist::WindowInfo>>,
    looked: Mutex<Option<Instant>>,
    /// Goes up when other apps or windows are known.
    seen: AtomicU64,
    files: Arc<Files>,
    usage: Mutex<Usage>,
    usage_path: Option<PathBuf>,
    web: AtomicU8,
    home: String,
    wake: Wake,
}

impl Engine {
    pub fn start(config: &Config, keep: bool, wake: Wake) -> Self {
        let index = Config::index_path().filter(|_| keep);
        let usage = Usage::path().filter(|_| keep);
        let changed = wake.clone();
        let files = Files::start(config.skipped(), index, Arc::new(move || changed()));
        let engine = Self::with(files, usage, config.web, wake);
        for (name, paths) in [("search", false), ("browse", true)] {
            let shared = engine.shared.clone();
            let _ =
                std::thread::Builder::new().name(name.into()).spawn(move || shared.serve(paths));
        }
        engine
    }

    /// A made-up PC that answers at once, for tests.
    pub fn still(apps: Vec<KnownApp>, index: Index, usage: Usage, wake: Wake) -> Self {
        let mut engine = Self::with(Arc::new(Files::still(index)), None, Web::Google, wake);
        engine.at_once = true;
        *engine.shared.apps.write().unwrap() = apps;
        *engine.shared.usage.lock().unwrap() = usage;
        engine
    }

    fn with(files: Arc<Files>, usage_path: Option<PathBuf>, web: Web, wake: Wake) -> Self {
        let usage = usage_path.as_deref().map(Usage::load).unwrap_or_default();
        Self {
            at_once: false,
            shared: Arc::new(Shared {
                search: Queue::default(),
                browse: Queue::default(),
                presence: Presence::new(wake.clone(), |path| Path::new(&walk::long(path)).exists()),
                serial: AtomicU64::new(0),
                answer: Mutex::default(),
                apps: RwLock::default(),
                windows: RwLock::default(),
                looked: Mutex::default(),
                seen: AtomicU64::new(0),
                files,
                usage: Mutex::new(usage),
                usage_path,
                web: AtomicU8::new(web as u8),
                home: std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into()),
                wake,
            }),
        }
    }

    /// The answer comes later, through `answer`.
    pub fn ask(&self, asked: Asked) -> u64 {
        if self.at_once {
            return self.answer_now(asked).serial;
        }
        let serial = self.shared.serial.fetch_add(1, Relaxed) + 1;
        let paths = as_path(asked.text.trim_start(), &self.shared.home).is_some();
        let queue = if paths { &self.shared.browse } else { &self.shared.search };
        *queue.next.lock().unwrap() = Some((serial, asked));
        queue.called.notify_one();
        serial
    }

    /// Searches right here. For the terminal and for tests.
    pub fn answer_now(&self, asked: Asked) -> Arc<Answer> {
        let serial = self.shared.serial.fetch_add(1, Relaxed) + 1;
        let answer = self.shared.find(serial, asked, &|| false).expect("nobody stops it");
        *self.shared.answer.lock().unwrap() = answer.clone();
        answer
    }

    /// The CLI has no next frame in which to remove a stale favourite. Give only the recent
    /// picks in this answer a single shared deadline, after releasing all index and UI locks.
    pub fn terminal_answer(&self, asked: Asked) -> Answer {
        let mut answer = (*self.answer_now(asked)).clone();
        self.shared.presence.confirm(&mut answer.hits, Duration::from_millis(150));
        answer
    }

    /// As if a file had been noticed, for tests.
    #[cfg(test)]
    pub fn plant(&self, change: impl FnOnce(&mut Index)) {
        self.shared.files.change(change);
    }

    pub fn answer(&self) -> Arc<Answer> {
        self.shared.answer.lock().unwrap().clone()
    }

    pub fn wait_ready(&self, full: bool, timeout: Duration) -> Result<(), String> {
        self.shared.files.wait_ready(full, timeout)
    }

    pub fn status(&self) -> Status {
        self.shared.files.status()
    }

    /// Another number whenever the same question may have another answer.
    pub fn revision(&self) -> u64 {
        self.shared.files.revision()
            + self.shared.seen.load(Relaxed)
            + self.shared.presence.revision.load(Relaxed)
    }

    /// The program file with this name that has a window open.
    pub fn running(&self, name: &str) -> Option<String> {
        let is = |path: &&String| {
            path.rsplit('\\').next().is_some_and(|file| file.eq_ignore_ascii_case(name))
        };
        let windows = self.shared.windows.read().unwrap();
        windows.iter().filter_map(|w| w.path.as_ref()).find(is).cloned()
    }

    /// As if these windows were open, for tests.
    #[cfg(test)]
    pub fn open_windows(&self, windows: Vec<winlist::WindowInfo>) {
        *self.shared.windows.write().unwrap() = windows;
        self.shared.seen.fetch_add(1, Relaxed);
    }

    pub fn is_empty_handed(&self) -> bool {
        self.shared.usage.lock().unwrap().is_empty()
    }

    /// Looks at which windows are open, and now and then for new apps. Call when the window opens.
    pub fn refresh(&self) {
        if self.at_once {
            return;
        }
        let shared = self.shared.clone();
        let _ = std::thread::Builder::new().name("look around".into()).spawn(move || {
            let windows = winlist::app_windows();
            let new = *shared.windows.read().unwrap() != windows;
            if new {
                *shared.windows.write().unwrap() = windows;
                shared.seen.fetch_add(1, Relaxed);
                (shared.wake)();
            }
            shared.look_for_apps();
        });
    }

    /// Waits until the apps are known. For the terminal.
    pub fn refresh_now(&self) {
        *self.shared.windows.write().unwrap() = winlist::app_windows();
        self.shared.look_for_apps();
    }

    pub fn picked(&self, id: String, typed: &str) {
        self.change_usage(|u| u.add(id, typed, sys::now()));
    }

    pub fn forget(&self, id: &str) {
        self.change_usage(|u| u.forget(id));
    }

    pub fn forget_all(&self) {
        self.change_usage(Usage::clear);
    }

    fn change_usage(&self, change: impl FnOnce(&mut Usage)) {
        let mut usage = self.shared.usage.lock().unwrap();
        change(&mut usage);
        if let Some(path) = &self.shared.usage_path {
            let _ = usage.save(path);
        }
    }

    pub fn configure(&self, config: &Config) {
        self.shared.web.store(config.web as u8, Relaxed);
    }

    pub fn rescan(&self, config: &Config) {
        self.shared.files.rescan(config.skipped());
    }

    pub fn close(&self) {
        self.shared.files.save();
    }
}

impl Shared {
    fn serve(&self, paths: bool) {
        let queue = if paths { &self.browse } else { &self.search };
        loop {
            let (serial, asked) = {
                let mut next = queue.next.lock().unwrap();
                loop {
                    match next.take() {
                        Some(asked) => break asked,
                        None => next = queue.called.wait(next).unwrap(),
                    }
                }
            };
            let stopped = || self.serial.load(Relaxed) != serial;
            if !stopped()
                && let Some(answer) = self.find(serial, asked, &stopped)
            {
                let mut latest = self.answer.lock().unwrap();
                if !stopped() {
                    *latest = answer;
                    drop(latest);
                    (self.wake)();
                }
            }
        }
    }

    fn find(
        &self,
        serial: u64,
        asked: Asked,
        stopped: &(dyn Fn() -> bool + Sync),
    ) -> Option<Arc<Answer>> {
        let begin = Instant::now();
        if let Some(path) = as_path(asked.text.trim_start(), &self.home) {
            // Never hold the index, app or window locks during filesystem calls.
            let hits = browse(
                &path,
                asked.scope,
                &|folder| walk::list(folder, &mut walk::buffer()),
                &|folder| Path::new(&walk::long(folder)).exists(),
            );
            return Some(Arc::new(Answer { serial, to: asked, hits, took: begin.elapsed() }));
        }
        let apps = self.apps.read().unwrap();
        let windows = self.windows.read().unwrap();
        let usage = self.usage.lock().unwrap().clone();
        let hits = self.files.read(|index| {
            let world = World {
                apps: &apps,
                windows: &windows,
                index,
                usage: &usage,
                web: match self.web.load(Relaxed) {
                    1 => Web::Bing,
                    2 => Web::DuckDuckGo,
                    _ => Web::Google,
                },
                now: sys::now(),
                home: &self.home,
                list: &|_| None,
                exists: &|path| self.presence.cached(path),
            };
            search(&world, &asked.text, asked.scope, stopped)
        })?;
        Some(Arc::new(Answer { serial, to: asked, hits, took: begin.elapsed() }))
    }

    fn look_for_apps(&self) {
        let mut looked = self.looked.lock().unwrap();
        if looked.is_some_and(|at| at.elapsed() < APPS_AFTER) {
            return;
        }
        let _com = Com::new();
        let found = apps::list();
        // The shell sometimes has nothing to say right after signing in.
        if found.is_empty() {
            return;
        }
        *looked = Some(Instant::now());
        *self.apps.write().unwrap() = found.into_iter().map(KnownApp::from).collect();
        self.seen.fetch_add(1, Relaxed);
        (self.wake)();
    }
}

/// A previously picked path is presumed available until a background check says otherwise.
/// Even a drive letter may lead to a disconnected share, so all picks use this bounded queue.
struct Presence {
    paths: Arc<Mutex<HashMap<String, Check>>>,
    queue: SyncSender<String>,
    checked: Arc<Condvar>,
    revision: Arc<AtomicU64>,
}

struct Check {
    present: bool,
    /// None while the check is queued or running.
    checked: Option<Instant>,
}

impl Presence {
    fn new(wake: Wake, exists: impl Fn(&str) -> bool + Send + 'static) -> Self {
        let (queue, work) = sync_channel::<String>(600);
        let this = Self {
            paths: Arc::default(),
            queue,
            checked: Arc::default(),
            revision: Arc::default(),
        };
        let checked = this.checked.clone();
        let paths = this.paths.clone();
        let revision = this.revision.clone();
        let _ = std::thread::Builder::new().name("recent paths".into()).spawn(move || {
            while let Ok(path) = work.recv() {
                let present = exists(&path);
                let previous = paths
                    .lock()
                    .unwrap()
                    .insert(path, Check { present, checked: Some(Instant::now()) });
                checked.notify_all();
                if previous.is_some_and(|p| p.present != present) {
                    revision.fetch_add(1, Relaxed);
                    wake();
                }
            }
        });
        this
    }

    fn confirm(&self, hits: &mut Vec<Hit>, timeout: Duration) {
        let (paths, _) = self
            .checked
            .wait_timeout_while(self.paths.lock().unwrap(), timeout, |paths| {
                hits.iter().any(|hit| match &hit.target {
                    Target::File { path, .. } => {
                        paths.get(path).is_some_and(|p| p.checked.is_none())
                    }
                    _ => false,
                })
            })
            .unwrap();
        hits.retain(|hit| match &hit.target {
            Target::File { path, .. } => {
                paths.get(path).is_none_or(|p| p.present && p.checked.is_some())
            }
            _ => true,
        });
    }

    fn cached(&self, path: &str) -> bool {
        const TTL: Duration = Duration::from_secs(30);
        let mut paths = self.paths.lock().unwrap();
        let present = paths.get(path).is_none_or(|p| p.present);
        if paths.get(path).is_some_and(|p| p.checked.is_none_or(|at| at.elapsed() < TTL)) {
            return present;
        }
        if paths.len() >= 1200 {
            paths.retain(|_, p| p.checked.is_none_or(|at| at.elapsed() < TTL));
        }
        if paths.len() < 1200 && self.queue.try_send(path.to_owned()).is_ok() {
            paths.insert(path.to_owned(), Check { present, checked: None });
        }
        present
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::query::tests::pc;
    use std::sync::mpsc::channel;

    #[test]
    fn terminal_omits_stale_favourites() {
        let pc = pc();
        let mut engine = Engine::still(pc.apps, pc.index, pc.usage, Arc::new(|| {}));
        Arc::get_mut(&mut engine.shared).unwrap().presence =
            Presence::new(Arc::new(|| {}), |_| false);
        engine.picked(r"file:C:\gone\lost-note.txt".into(), "lost-note");
        let answer =
            engine.terminal_answer(Asked { text: "lost-note".into(), scope: Scope::Files });
        assert!(answer.hits.is_empty());
    }

    #[test]
    fn a_blocked_recent_path_cannot_block_local_search_or_the_index_writer() {
        let pc = pc();
        let mut engine = Engine::still(pc.apps, pc.index, pc.usage, Arc::new(|| {}));
        let (started, check) = channel();
        let (release, wait) = channel();
        let (changed, updated) = channel();
        let limit = Duration::from_secs(5);
        Arc::get_mut(&mut engine.shared).unwrap().presence = Presence::new(
            Arc::new(move || {
                let _ = changed.send(());
            }),
            move |path| {
                assert_eq!(path, r"\\offline\share\notes.txt");
                started.send(()).unwrap();
                wait.recv_timeout(limit).unwrap();
                false
            },
        );
        engine.picked(r"file:\\offline\share\notes.txt".into(), "notes");
        let (done, result) = channel();
        std::thread::scope(|s| {
            s.spawn(|| {
                engine.answer_now(Asked::default());
                engine.plant(|_| {});
                let local = engine.answer_now(Asked { text: "notep".into(), scope: Scope::Apps });
                done.send(local.hits[0].title.clone()).unwrap();
            });
            check.recv_timeout(limit).unwrap();
            assert_eq!(result.recv_timeout(limit).unwrap(), "Notepad");
            // There is no second frame in the CLI. It must omit the unresolved favourite.
            assert!(engine.terminal_answer(Asked::default()).hits.is_empty());
            release.send(()).unwrap();
        });
        updated.recv_timeout(limit).unwrap();
        assert!(engine.answer_now(Asked::default()).hits.is_empty());
    }
}
