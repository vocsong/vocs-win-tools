//! Does the work, beside the window.

use super::config::write_whole;
use super::listing::{LARGEST, Listing, Stop, Tool, Version};
use super::place;
use super::state::{Auto, Here, Status, is_ours};
use crate::sys::{hash, http, programs, registry, shortcut};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The name of this program.
pub const OWN: &str = "vocs-win-tools";
/// Stays in the background and tells about updates.
pub const WATCH_FLAG: &str = "--watch";
const REPOSITORY: &str = "https://github.com/vocsong/vocs-win-tools/releases";
const LISTING: &str = "tools.json";

/// Where everything goes.
#[derive(Clone, Debug)]
pub struct Places {
    pub folder: PathBuf,
    pub config: PathBuf,
    menu: PathBuf,
    /// What starts with Windows.
    run: String,
    /// Another place to download from, to try things out.
    source: Option<String>,
}

impl Places {
    /// With `VOCS_WIN_TOOLS_HOME`, everything stays in that folder and the real tools are not
    /// touched. `VOCS_WIN_TOOLS_SOURCE` is the address of another `tools.json`.
    pub fn find() -> Option<Self> {
        let source = std::env::var("VOCS_WIN_TOOLS_SOURCE").ok();
        if let Some(home) = std::env::var_os("VOCS_WIN_TOOLS_HOME") {
            return Some(Self::within(Path::new(&home), source));
        }
        let folder = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let roaming = folder("APPDATA")?;
        Some(Self {
            folder: folder("LOCALAPPDATA")?.join("Programs").join(OWN),
            config: roaming.join(OWN).join("config.json"),
            menu: roaming.join(r"Microsoft\Windows\Start Menu\Programs\vocs"),
            run: r"Software\Microsoft\Windows\CurrentVersion\Run".into(),
            source,
        })
    }

    pub fn within(home: &Path, source: Option<String>) -> Self {
        let name = home.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        Self {
            folder: home.join("programs"),
            config: home.join("config.json"),
            menu: home.join("menu"),
            run: format!(r"Software\vocs-win-tools-trial\{name}"),
            source,
        }
    }

    fn program(&self, tool: &Tool) -> PathBuf {
        self.folder.join(tool.program())
    }

    fn link(&self, tool: &Tool) -> PathBuf {
        self.menu.join(format!("{}.lnk", tool.name.replace('-', " ")))
    }

    fn listing(&self) -> String {
        let latest = || format!("{REPOSITORY}/latest/download/{LISTING}");
        self.source.clone().unwrap_or_else(latest)
    }

    /// Files are taken from the release that the list is about, even if there is a newer one by now.
    fn file(&self, release: &str, name: &str) -> String {
        match self.source.as_ref().and_then(|s| s.rsplit_once('/')) {
            Some((folder, _)) => format!("{folder}/{name}"),
            None => format!("{REPOSITORY}/download/{release}/{name}"),
        }
    }

    pub fn is_home(&self) -> bool {
        let me = std::env::current_exe().ok();
        let folder = me.as_deref().and_then(Path::parent);
        folder.is_some_and(|f| f.as_os_str().eq_ignore_ascii_case(self.folder.as_os_str()))
    }
}

/// Something that takes a while.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    pub what: &'static str,
    pub done: u64,
    pub all: u64,
}

#[derive(Default)]
pub struct State {
    pub listing: Option<Listing>,
    pub here: HashMap<String, Here>,
    pub work: HashMap<String, Work>,
    pub problems: HashMap<String, String>,
    pub checking: bool,
    /// Why the last check did not work.
    pub offline: Option<String>,
    /// This program was replaced, and has to start again.
    pub replaced: bool,
    pub(crate) closing: bool,
    /// Everything on this PC was looked at once.
    pub looked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Check,
    Look,
    Install(String),
    Uninstall(String),
    Open(String),
    Restart(String),
    Auto(String, bool),
    /// Puts the program that runs now into the folder, as when it was just downloaded.
    Settle,
}

pub struct Manager {
    shared: Arc<Shared>,
    slow: Sender<Job>,
    quick: Sender<Job>,
    /// What was asked for, for tests of the window. Nobody works it off then.
    #[cfg(test)]
    pub asked: Mutex<Vec<Job>>,
}

struct Shared {
    places: Places,
    state: Mutex<State>,
    wake: Wake,
}

impl Manager {
    pub fn start(places: Places, wake: Wake) -> Self {
        let known = std::fs::read(places.folder.join(LISTING)).ok();
        let listing = known.and_then(|data| Listing::read(&data).ok());
        let state = Mutex::new(State { listing, ..State::default() });
        let shared = Arc::new(Shared { places, state, wake });
        // Keep UI refreshes responsive while mutations and handoff share one ordered queue.
        let [slow, quick] = ["download", "manage"].map(|name| {
            let (to, jobs): (Sender<Job>, Receiver<Job>) = channel();
            let shared = shared.clone();
            let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
                for job in jobs {
                    // One that goes wrong must not take the others along.
                    let run = std::panic::AssertUnwindSafe(|| shared.run(job.clone()));
                    if std::panic::catch_unwind(run).is_err() {
                        shared.failed(&job);
                    }
                }
            });
            to
        });
        let manager = Self {
            shared,
            slow,
            quick,
            #[cfg(test)]
            asked: Mutex::default(),
        };
        manager.ask(Job::Look);
        manager.ask(Job::Check);
        manager
    }

    /// Fixed contents, for tests of the window.
    #[cfg(test)]
    pub fn still(places: Places, state: State) -> Self {
        let shared = Arc::new(Shared { places, state: Mutex::new(state), wake: Arc::new(|| {}) });
        let nobody = || channel().0;
        Self { shared, slow: nobody(), quick: nobody(), asked: Mutex::default() }
    }

    pub fn ask(&self, job: Job) {
        let mut state = self.state();
        // Once a handoff is queued, the UI is disabled. Also guard requests in the same frame.
        if state.handoff() {
            return;
        }
        #[cfg(test)]
        self.asked.lock().unwrap().push(job.clone());
        match &job {
            Job::Settle => {
                state.problems.remove(OWN);
                state.work.insert(OWN.into(), Work { what: "Installing", done: 0, all: 0 });
            }
            Job::Check if std::mem::replace(&mut state.checking, true) => return,
            Job::Install(name) | Job::Uninstall(name) => {
                state.problems.remove(name);
                let what = if matches!(job, Job::Install(_)) { "Waiting" } else { "Removing" };
                if state.work.contains_key(name) {
                    return;
                }
                state.work.insert(name.clone(), Work { what, done: 0, all: 0 });
            }
            Job::Open(name) | Job::Restart(name) | Job::Auto(name, _) => {
                state.problems.remove(name);
            }
            _ => {}
        }
        // Enqueue under the same lock as handoff admission. Keep changes to disk and startup
        // settings in one FIFO, with the handoff necessarily last.
        let quick = matches!(job, Job::Look);
        let _ = if quick { &self.quick } else { &self.slow }.send(job);
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap()
    }

    pub fn places(&self) -> &Places {
        &self.shared.places
    }

    pub fn show_in_folder(&self, tool: &Tool) {
        programs::show_in_folder(&self.places().program(tool));
    }
}

impl State {
    pub fn handoff(&self) -> bool {
        self.closing || self.work.contains_key(OWN)
    }

    pub fn status(&self, tool: &Tool, places: &Places) -> Status {
        self.here.get(&tool.name).cloned().unwrap_or_default().status(tool, &places.folder)
    }

    /// Those with a new version, this program last, as it closes for that.
    pub fn updates(&self, places: &Places) -> Vec<String> {
        let tools = self.listing.iter().flat_map(|l| &l.tools);
        let new = |t: &&Tool| matches!(self.status(t, places), Status::Update { .. });
        let mut out: Vec<String> = tools.filter(new).map(|t| t.name.clone()).collect();
        out.sort_by_key(|name| name == OWN);
        out
    }
}

/// For the background: the titles of what is new, or nothing if that cannot be found out.
pub fn look_for_updates(places: &Places) -> Option<Vec<(String, Version)>> {
    let data = http::get(&places.listing(), 1 << 20, &mut |_| {}).ok()?;
    let listing = Listing::read(&data).ok()?;
    let new =
        |t: &&Tool| programs::version(&places.program(t)).is_some_and(|v| Version(v) < t.version());
    Some(listing.tools.iter().filter(new).map(|t| (t.title.clone(), t.version())).collect())
}

fn points_to(command: &str, program: &Path) -> bool {
    let text = command.trim();
    let path = text.strip_prefix('"').and_then(|s| s.split_once('"')).map_or(text, |s| s.0);
    program.as_os_str().eq_ignore_ascii_case(path)
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn failed(&self, job: &Job) {
        let mut state = self.state.lock().unwrap_or_else(|e| {
            self.state.clear_poison();
            e.into_inner()
        });
        state.checking = false;
        if *job == Job::Settle {
            state.work.remove(OWN);
            state.problems.insert(OWN.into(), "Installation failed. Please retry.".into());
        }
        if let Job::Install(name)
        | Job::Uninstall(name)
        | Job::Open(name)
        | Job::Restart(name)
        | Job::Auto(name, _) = job
        {
            state.work.remove(name);
            state.problems.insert(name.clone(), "Something unexpected went wrong".into());
        }
        drop(state);
        (self.wake)();
    }

    fn run(&self, job: Job) {
        // Nothing is begun any more while this program closes to start again.
        if self.lock().closing {
            return;
        }
        let tool = |name: &str| self.lock().listing.as_ref().and_then(|l| l.tool(name)).cloned();
        let about = match &job {
            Job::Install(n) | Job::Uninstall(n) | Job::Open(n) | Job::Restart(n) => tool(n),
            Job::Auto(n, _) => tool(n),
            _ => None,
        };
        let done = match (&job, &about) {
            (Job::Check, _) => {
                self.check();
                Ok(())
            }
            (Job::Look, _) => Ok(()),
            (Job::Settle, _) => self.settle(),
            (Job::Install(_), Some(t)) => self.install(t),
            (Job::Uninstall(_), Some(t)) => self.uninstall(t),
            (Job::Open(_), Some(t)) => programs::start(&self.places.program(t), &[]),
            (Job::Restart(_), Some(t)) => self.restart(t),
            (Job::Auto(_, on), Some(t)) => self.set_auto(t, *on),
            _ => Err("This tool is not in the list any more".into()),
        };
        self.look();
        let name = match &job {
            Job::Settle => Some(OWN.to_owned()),
            Job::Install(n)
            | Job::Uninstall(n)
            | Job::Open(n)
            | Job::Restart(n)
            | Job::Auto(n, _) => Some(n.clone()),
            _ => None,
        };
        let mut state = self.lock();
        if let Some(name) = name {
            if matches!(job, Job::Install(_) | Job::Uninstall(_) | Job::Settle) {
                state.work.remove(&name);
            }
            if let Err(problem) = done {
                state.problems.insert(name, problem);
            }
        }
        drop(state);
        (self.wake)();
    }

    fn check(&self) {
        let found = http::get(&self.places.listing(), 1 << 20, &mut |_| {})
            .and_then(|data| Listing::read(&data).map(|list| (data, list)));
        let mut state = self.lock();
        state.checking = false;
        match found {
            Ok((data, list)) => {
                // So that there is something to show without a connection.
                let _ = write_whole(&self.places.folder.join(LISTING), &data);
                state.listing = Some(list);
                state.offline = None;
            }
            Err(why) => state.offline = Some(why),
        }
    }

    /// What is on this PC.
    fn look(&self) {
        let Some(listing) = self.lock().listing.clone() else { return };
        let names: Vec<String> = listing.tools.iter().map(|t| t.program().to_lowercase()).collect();
        let running = programs::running(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let me = std::process::id();
        let here = listing.tools.iter().map(|t| {
            // Only ASCII, as other letters may become longer, and then the places are off.
            let start = format!("\\{}", t.program().to_ascii_lowercase());
            let is = |r: &&programs::Running| {
                r.pid != me
                    && r.path.to_ascii_lowercase().rfind(&start).is_some_and(|at| {
                        // Nothing after it but what `place` adds.
                        let rest = &r.path[at + start.len()..];
                        rest.is_empty() || rest.starts_with(".old-")
                    })
            };
            let installed = programs::version(&self.places.program(t)).map(Version);
            // A previous installer may have swapped a companion without updating the GUI.
            let incomplete = match installed {
                Some(v) => t.files.iter().skip(1).any(|f| {
                    programs::version(&self.places.folder.join(&f.name)).map(Version) != Some(v)
                }),
                None => t.files.iter().any(|f| self.places.folder.join(&f.name).exists()),
            };
            let here = Here {
                installed,
                incomplete,
                running: running.iter().filter(is).cloned().collect(),
                auto: self.auto(t),
            };
            (t.name.clone(), here)
        });
        let here: HashMap<String, Here> = here.collect();
        let mut state = self.lock();
        state.looked = true;
        if state.here != here {
            state.here = here;
            drop(state);
            (self.wake)();
        }
    }

    fn here(&self, tool: &Tool) -> Here {
        self.look();
        self.lock().here.get(&tool.name).cloned().unwrap_or_default()
    }

    fn progress(&self, tool: &Tool, what: &'static str, done: u64) {
        let work = Work { what, done, all: tool.size() };
        self.lock().work.insert(tool.name.clone(), work);
        (self.wake)();
    }

    fn install(&self, tool: &Tool) -> Result<(), String> {
        let release = self.lock().listing.as_ref().map(|l| l.release.clone()).unwrap_or_default();
        let mut files = Vec::new();
        let mut before = 0;
        for file in &tool.files {
            let url = self.places.file(&release, &file.name);
            let most = file.size.min(LARGEST);
            let data =
                http::get(&url, most, &mut |n| self.progress(tool, "Downloading", before + n))?;
            let right = data.len() as u64 == file.size
                && hash::sha256(&data).eq_ignore_ascii_case(&file.sha256)
                && data.starts_with(b"MZ");
            if !right {
                return Err(format!("{} arrived damaged, so nothing was changed", file.name));
            }
            before += file.size;
            files.push((file.name.as_str(), data));
        }
        self.progress(tool, "Installing", tool.size());
        self.put(tool, &files)?;
        if tool.stop == Stop::Own {
            self.close();
        }
        Ok(())
    }

    fn close(&self) {
        let mut state = self.lock();
        (state.replaced, state.closing) = (true, true);
    }

    /// Everything after the download.
    fn put(&self, tool: &Tool, files: &[(&str, Vec<u8>)]) -> Result<(), String> {
        let before = self.here(tool);
        let folder = &self.places.folder;
        let placed = place::place(folder, files).map_err(|e| format!("It cannot be saved: {e}"))?;
        if tool.stop == Stop::Own {
            return self.handoff(placed);
        }
        // The folder is part of its path, so this has to be asked for again after the renaming.
        let after = self.here(tool);
        let old = after.to_replace(tool, folder);
        let shown = old.iter().any(|r| programs::has_window(r.pid));
        let elsewhere = old.iter().find(|r| !is_ours(r, folder)).map(|r| PathBuf::from(&r.path));
        let ended = old.iter().filter(|r| programs::end(r)).count();
        if ended > 0 {
            let quiet = tool.quiet.as_deref().filter(|_| !shown);
            let quiet: Vec<&str> = quiet.into_iter().collect();
            if let Err(why) = programs::start_well(&self.places.program(tool), &quiet) {
                // Better an old one than none.
                placed.undo().map_err(|e| format!("{why} Recovery needs a retry: {e}"))?;
                let back = elsewhere.unwrap_or_else(|| self.places.program(tool));
                let _ = programs::start(&back, &quiet);
                return Err(format!("{why} The version from before is back."));
            }
        }
        placed.commit().map_err(|e| e.to_string())?;
        let auto = match before.auto {
            Auto::Elsewhere(_) => self.set_auto(tool, true),
            _ => Ok(()),
        };
        let link = self.places.link(tool);
        auto.and(shortcut::create(&link, &self.places.program(tool), &tool.about))
    }

    fn settle(&self) -> Result<(), String> {
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        let data = std::fs::read(me).map_err(|e| e.to_string())?;
        let name = format!("{OWN}.exe");
        let folder = &self.places.folder;
        let placed = place::place(folder, &[(&name, data)])
            .map_err(|e| format!("It cannot be saved: {e}"))?;
        self.handoff(placed)?;
        self.close();
        Ok(())
    }

    fn handoff(&self, placed: place::Placed) -> Result<(), String> {
        let program = self.places.folder.join(format!("{OWN}.exe"));
        let link = self.places.menu.join(format!("{}.lnk", OWN.replace('-', " ")));
        let mut child = match programs::successor(&program) {
            Ok(child) => child,
            Err(why) => {
                placed.undo().map_err(|e| format!("{why} Recovery needs a retry: {e}"))?;
                return Err(why);
            }
        };
        let link_existed = link.exists();
        let ready =
            shortcut::create(&link, &program, "Installs the vocs tools").and_then(|()| match child
                .try_wait()
            {
                Ok(None) => Ok(()),
                Ok(Some(_)) => Err("The replacement closed during startup.".into()),
                Err(error) => Err(error.to_string()),
            });
        let result = match ready {
            Ok(()) => placed.commit().map_err(|e| e.to_string()),
            Err(why) => placed.undo().map_err(|e| e.to_string()).and(Err(why)),
        };
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            if !link_existed {
                let _ = std::fs::remove_file(link);
            }
        }
        result
    }

    fn uninstall(&self, tool: &Tool) -> Result<(), String> {
        if tool.name == "vocs-taskmgr" {
            let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe";
            let command = registry::checked_string(HKEY_LOCAL_MACHINE, key, "Debugger")
                .map_err(|e| format!("Could not check the system Task Manager replacement: {e}"))?;
            if command.is_some_and(|cmd| points_to(&cmd, &self.places.program(tool))) {
                return Err("Restore Windows Task Manager in vocs Task Manager settings before uninstalling.".into());
            }
        }
        let companions: Vec<_> = tool.files.iter().skip(1).map(|f| f.name.as_str()).collect();
        if programs::running(&companions).iter().any(|r| {
            is_ours(r, &self.places.folder)
                && companions.iter().any(|name| {
                    Path::new(&r.path).file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
        }) {
            return Err("Close the command-line tool before uninstalling.".into());
        }
        let here = self.here(tool);
        let ours: Vec<_> =
            here.running.iter().filter(|r| is_ours(r, &self.places.folder)).collect();
        if tool.stop == Stop::Ask && !ours.is_empty() {
            return Err("Close it first".into());
        }
        if !ours.iter().all(|r| programs::end(r)) {
            return Err("Close the running copy first".into());
        }
        let names: Vec<&str> = tool.files.iter().map(|f| f.name.as_str()).collect();
        let removed = place::remove(&self.places.folder, &names).map_err(|e| e.to_string())?;
        let link = self.places.link(tool);
        let had_link = link.exists();
        let auto = here.auto == Auto::On;
        let change = (|| {
            if had_link {
                std::fs::remove_file(&link).map_err(|e| e.to_string())?;
            }
            if auto {
                self.set_auto(tool, false)?;
            }
            Ok(())
        })();
        let result = match change {
            Ok(()) => removed.commit().map_err(|e| e.to_string()),
            Err(why) => removed.undo().map_err(|e| e.to_string()).and(Err(why)),
        };
        if result.is_err() {
            if had_link && !link.exists() {
                shortcut::create(&link, &self.places.program(tool), &tool.about)?;
            }
            if auto && self.auto(tool) == Auto::Off {
                self.set_auto(tool, true)?;
            }
        }
        result
    }

    /// Closes the old version like a person would, and opens the new one.
    fn restart(&self, tool: &Tool) -> Result<(), String> {
        let here = self.here(tool);
        let old = here.running.iter().filter(|r| is_ours(r, &self.places.folder));
        for program in old {
            programs::ask_to_close(program.pid);
            if !programs::wait(program.pid, 6000) {
                return Err("It did not close. It may be asking you something.".into());
            }
        }
        place::clean(&self.places.folder).map_err(|e| e.to_string())?;
        programs::start(&self.places.program(tool), &[])
    }

    /// What follows the program when it starts with Windows.
    fn quiet<'a>(&self, tool: &'a Tool) -> Option<&'a str> {
        if tool.name == OWN { Some(WATCH_FLAG) } else { tool.quiet.as_deref() }
    }

    fn auto(&self, tool: &Tool) -> Auto {
        let Some(command) = registry::read_string(HKEY_CURRENT_USER, &self.places.run, &tool.name)
        else {
            return Auto::Off;
        };
        let path = match command.strip_prefix('"').and_then(|c| c.split_once('"')) {
            Some((path, _)) => path,
            None => command.split(' ').next().unwrap_or_default(),
        };
        let ours = self.places.program(tool);
        match ours.as_os_str().eq_ignore_ascii_case(path) {
            true => Auto::On,
            false => Auto::Elsewhere(path.to_owned()),
        }
    }

    fn set_auto(&self, tool: &Tool, on: bool) -> Result<(), String> {
        let own = tool.name == OWN;
        if !on {
            if own {
                // The one in the background is the only other copy without a window.
                let here = self.here(tool);
                let ours = here.running.iter().filter(|r| is_ours(r, &self.places.folder));
                for program in ours.filter(|r| !programs::has_window(r.pid)) {
                    programs::end(program);
                }
            }
            return registry::delete_value(HKEY_CURRENT_USER, &self.places.run, &tool.name);
        }
        let quiet = self.quiet(tool).ok_or("It cannot start without a window")?;
        let command = format!("\"{}\" {quiet}", self.places.program(tool).display());
        registry::write_string(HKEY_CURRENT_USER, &self.places.run, &tool.name, &command)?;
        if own { programs::start(&self.places.program(tool), &[quiet]) } else { Ok(()) }
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::listing::File;
    use super::super::listing::tests::tool;
    use super::super::place::tests::Scratch;
    use super::*;
    use crate::sys::http::tests::serve;
    use std::time::{Duration, Instant};

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let begin = Instant::now();
        while !done() {
            assert!(begin.elapsed() < Duration::from_secs(15), "waited for too long: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    struct Trial {
        manager: Manager,
        scratch: Scratch,
        name: String,
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = registry::delete_tree(HKEY_CURRENT_USER, &self.manager.places().run);
            let name = format!("{}.exe", self.name);
            for r in programs::running(&[&name]) {
                programs::end(&r);
            }
        }
    }

    impl Trial {
        /// A release with `ping` as the only tool, which has a version and can run for a while.
        fn new(kind: &str, change: impl FnOnce(&mut Tool, &mut Vec<u8>)) -> Self {
            let scratch = Scratch::new(kind);
            let name = format!("vwt-{kind}-{}", std::process::id());
            let file: &'static str = format!("{name}.exe").leak();
            let mut data = std::fs::read(r"C:\Windows\System32\PING.EXE").unwrap();
            let mut t = tool(&name, "99.0.0");
            t.stop = Stop::End;
            t.quiet = Some("--quiet".into());
            t.files = vec![File {
                name: file.into(),
                size: data.len() as u64,
                sha256: hash::sha256(&data),
            }];
            change(&mut t, &mut data);
            let (name, file): (String, &'static str) =
                (t.name.clone(), t.files[0].name.clone().leak());
            let list = Listing {
                schema: 1,
                release: "r1".into(),
                published: String::new(),
                tools: vec![t],
            };
            let at = serve(vec![(file, data), (LISTING, serde_json::to_vec(&list).unwrap())]);
            let places = Places::within(&scratch.0, Some(format!("{at}/{LISTING}")));
            let manager = Manager::start(places, Arc::new(|| {}));
            wait_for("the list", || manager.state().listing.is_some());
            Self { manager, scratch, name }
        }

        fn run(&self, job: impl Fn(String) -> Job) -> Option<String> {
            self.manager.ask(job(self.name.clone()));
            wait_for("the work", || !self.manager.state().work.contains_key(&self.name));
            self.manager.state().problems.get(&self.name).cloned()
        }

        /// Looks again and again, as the window does. A program that has only just been started may
        /// be missed the first time.
        fn wait_until_it_runs(&self) {
            let mut asked: Option<Instant> = None;
            wait_for("it is seen", || {
                if asked.is_none_or(|at| at.elapsed() > Duration::from_millis(250)) {
                    asked = Some(Instant::now());
                    self.manager.ask(Job::Look);
                }
                self.here().running.len() == 1
            });
        }

        fn here(&self) -> Here {
            self.manager.state().here.get(&self.name).cloned().unwrap_or_default()
        }

        fn program(&self) -> PathBuf {
            self.scratch.0.join("programs").join(format!("{}.exe", self.name))
        }
    }

    #[test]
    fn handoff_is_last_even_for_a_manual_install() {
        for job in [Job::Settle, Job::Install(OWN.into())] {
            let s = Scratch::new("handoff-queue");
            let manager = Manager::still(Places::within(&s.0, None), State::default());
            let first = Job::Install("first".into());
            manager.ask(first.clone());
            manager.ask(job.clone());
            manager.ask(Job::Install("late".into()));
            assert_eq!(*manager.asked.lock().unwrap(), [first, job]);
            assert!(!manager.state().work.contains_key("late"));
        }
    }

    #[test]
    fn only_our_task_manager_blocks_removal() {
        let own = Path::new(r"C:\My Tools\vocs-taskmgr.exe");
        assert!(points_to(r#""c:\my tools\vocs-taskmgr.exe""#, own));
        assert!(!points_to(r#""C:\Other\vocs-taskmgr.exe""#, own));
    }

    #[test]
    fn self_update_restores_the_old_program_on_early_exit() {
        let s = Scratch::new("early-exit");
        let places = Places::within(&s.0, None);
        let folder = &places.folder;
        std::fs::create_dir_all(folder).unwrap();
        let name = "vocs-win-tools.exe";
        let program = folder.join(name);
        std::fs::write(&program, b"original").unwrap();
        let manager = Manager::still(places.clone(), State::default());
        for data in [b"invalid".to_vec(), std::fs::read(r"C:\Windows\System32\whoami.exe").unwrap()]
        {
            let placed = place::place(folder, &[(name, data)]).unwrap();
            assert!(manager.shared.handoff(placed).is_err());
            assert_eq!(std::fs::read(&program).unwrap(), b"original");
            assert!(!manager.state().closing);
        }
    }

    #[test]
    fn a_tool_is_installed_and_removed_again() {
        let t = Trial::new("install", |_, _| {});
        assert_eq!(t.run(Job::Install), None);
        assert!(t.program().exists() && t.here().installed.is_some());
        let link = t.scratch.0.join("menu").join(format!("{}.lnk", t.name.replace('-', " ")));
        assert!(link.exists());
        t.manager.ask(Job::Auto(t.name.clone(), true));
        wait_for("the switch", || t.here().auto == Auto::On);
        assert_eq!(t.run(Job::Uninstall), None);
        assert!(!t.program().exists() && !link.exists());
        assert_eq!((t.here().installed, t.here().auto), (None, Auto::Off));
    }

    #[test]
    fn a_new_version_that_does_not_run_gives_way_to_the_old_one() {
        // It is a program by its first letters only.
        let t = Trial::new("broken", |t, data| {
            *data = [b"MZ".as_slice(), &[7; 4000]].concat();
            t.files[0].size = data.len() as u64;
            t.files[0].sha256 = hash::sha256(data);
        });
        let ping = std::fs::read(r"C:\Windows\System32\PING.EXE").unwrap();
        std::fs::create_dir_all(t.program().parent().unwrap()).unwrap();
        std::fs::write(t.program(), &ping).unwrap();
        let mut child = std::process::Command::new(t.program())
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        t.wait_until_it_runs();
        let problem = t.run(Job::Install).unwrap();
        assert!(problem.contains("from before is back"), "{problem}");
        assert_eq!(std::fs::read(t.program()).unwrap(), ping);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn the_background_copy_comes_and_goes_with_its_switch() {
        // `cmd` without a console to read from would end at once, so this one waits for a while.
        let t = Trial::new("watch", |t, data| {
            t.name = OWN.into();
            t.files[0].name = format!("{OWN}.exe");
            t.stop = Stop::Own;
            *data = std::fs::read(r"C:\Windows\System32\PING.EXE").unwrap();
        });
        std::fs::create_dir_all(t.program().parent().unwrap()).unwrap();
        std::fs::copy(r"C:\Windows\System32\PING.EXE", t.program()).unwrap();
        let mut watcher = std::process::Command::new(t.program())
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        t.manager.ask(Job::Auto(OWN.into(), true));
        wait_for("it is on", || t.here().auto == Auto::On);
        t.manager.ask(Job::Auto(OWN.into(), false));
        wait_for("it is off", || t.here().auto == Auto::Off);
        assert!(watcher.try_wait().unwrap().is_some(), "and nothing stays in the background");
    }

    #[test]
    fn a_damaged_download_changes_nothing() {
        let t = Trial::new("damaged", |_, data| data[5000] ^= 1);
        assert!(t.run(Job::Install).unwrap().contains("damaged"));
        assert!(!t.program().exists());
    }

    #[test]
    fn something_that_is_no_program_is_refused() {
        let t = Trial::new("nonsense", |t, data| {
            *data = b"<html>".to_vec();
            t.files[0].size = 6;
            t.files[0].sha256 = hash::sha256(data);
        });
        assert!(t.run(Job::Install).is_some() && !t.program().exists());
    }

    #[test]
    fn an_update_replaces_what_runs_and_what_starts_with_windows() {
        // Unlike `ping`, this one does not mind an argument it does not know.
        let t = Trial::new("replace", |t, data| {
            *data = std::fs::read(r"C:\Windows\System32\cmd.exe").unwrap();
            t.files[0].size = data.len() as u64;
            t.files[0].sha256 = hash::sha256(data);
        });
        // As if it had been built and started somewhere else.
        let elsewhere = t.scratch.0.join("dev");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let built = elsewhere.join(format!("{}.exe", t.name));
        std::fs::copy(r"C:\Windows\System32\PING.EXE", &built).unwrap();
        let mut child = std::process::Command::new(&built)
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let run = &t.manager.places().run;
        let command = format!("\"{}\" --quiet", built.display());
        registry::write_string(HKEY_CURRENT_USER, run, &t.name, &command).unwrap();
        t.wait_until_it_runs();
        assert_eq!(t.here().auto, Auto::Elsewhere(built.display().to_string()));
        assert_eq!(t.run(Job::Install), None);
        assert!(child.wait().is_ok(), "the old one was ended");
        assert_eq!(t.here().auto, Auto::On, "and the new one starts with Windows");
        assert!(built.exists(), "what was built is left alone");
    }

    #[test]
    fn without_a_connection_the_last_list_is_used() {
        let t = Trial::new("offline", |_, _| {});
        let places = Places::within(&t.scratch.0, Some("http://127.0.0.1:1/tools.json".into()));
        wait_for("it is saved", || places.folder.join(LISTING).exists());
        let manager = Manager::start(places, Arc::new(|| {}));
        wait_for("it gives up", || !manager.state().checking);
        let state = manager.state();
        assert!(state.offline.is_some() && state.listing.is_some());
    }
}
