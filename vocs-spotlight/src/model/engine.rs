//! Searches beside the window, so typing never waits.

use super::config::{Config, Web};
use super::files::{Files, Status};
use super::index::Index;
use super::query::{Hit, KnownApp, Scope, World, search};
use super::usage::Usage;
use crate::sys::{self, Com, apps, walk, winlist};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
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
    pub hits: Vec<Hit>,
    pub took: Duration,
}

pub struct Engine {
    shared: Arc<Shared>,
    /// Answers before `ask` returns, for tests.
    at_once: bool,
}

struct Shared {
    /// What to look for next. Only the latest matters.
    next: Mutex<Option<Asked>>,
    called: Condvar,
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
        let shared = engine.shared.clone();
        let _ = std::thread::Builder::new().name("search".into()).spawn(move || shared.serve());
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
                next: Mutex::default(),
                called: Condvar::new(),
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
    pub fn ask(&self, asked: Asked) {
        if self.at_once {
            self.answer_now(asked);
            return;
        }
        self.shared.serial.fetch_add(1, Relaxed);
        *self.shared.next.lock().unwrap() = Some(asked);
        self.shared.called.notify_one();
    }

    /// Searches right here. For the terminal and for tests.
    pub fn answer_now(&self, asked: Asked) -> Arc<Answer> {
        let answer = self.shared.find(asked, &|| false).expect("nobody stops it");
        *self.shared.answer.lock().unwrap() = answer.clone();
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

    pub fn status(&self) -> Status {
        self.shared.files.status()
    }

    /// Another number whenever the same question may have another answer.
    pub fn revision(&self) -> u64 {
        self.shared.files.revision() + self.shared.seen.load(Relaxed)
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
    fn serve(&self) {
        loop {
            let asked = {
                let mut next = self.next.lock().unwrap();
                loop {
                    match next.take() {
                        Some(asked) => break asked,
                        None => next = self.called.wait(next).unwrap(),
                    }
                }
            };
            let serial = self.serial.load(Relaxed);
            let stopped = || self.serial.load(Relaxed) != serial;
            if let Some(answer) = self.find(asked, &stopped) {
                *self.answer.lock().unwrap() = answer;
                (self.wake)();
            }
        }
    }

    fn find(&self, asked: Asked, stopped: &(dyn Fn() -> bool + Sync)) -> Option<Arc<Answer>> {
        let begin = Instant::now();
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
                list: &|path| walk::list(path, &mut walk::buffer()),
                exists: &|path| Path::new(&walk::long(path)).exists(),
            };
            search(&world, &asked.text, asked.scope, stopped)
        })?;
        Some(Arc::new(Answer { to: asked, hits, took: begin.elapsed() }))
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
