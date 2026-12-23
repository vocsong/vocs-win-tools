//! Keeps the data flowing on threads of its own.
//!
//! The window only ever reads finished pictures. However slow a refresh is, drawing, typing and
//! scrolling never wait for it.

use super::config::Rule;
use super::events::{Event, EventKind, EventLog};
use super::files::{Files, Wake};
use super::history::History;
use super::insights::{self, Facts, Insight};
use super::machine::Machine;
use super::sampler::{Sampler, Slow, Tick};
use super::snapshot::{Snapshot, Status};
use crate::sys::TICKS_PER_SEC;
use crate::sys::disk;
use crate::sys::gpu::GpuSampler;
use crate::sys::netif;
use crate::sys::process::ProcKey;
use crate::sys::services::{self, ServiceConfig, ServiceState};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Two pictures this far apart give the first real rates, just in time for the first frame.
const WARM_UP: Duration = Duration::from_millis(250);
const INSIGHTS_EVERY: Duration = Duration::from_secs(2);
const SENSORS_EVERY: Duration = Duration::from_secs(2);
const SERVICES_EVERY: Duration = Duration::from_secs(3);
const VOLUMES_EVERY: Duration = Duration::from_secs(10);
const RARE_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Settings {
    pub interval: Duration,
    pub paused: bool,
    pub rules: Arc<Vec<Rule>>,
    pub ignored: Arc<HashSet<String>>,
}

struct Control {
    settings: Settings,
    /// Take a picture now, whatever the clock says.
    now: bool,
    /// Read the services now.
    services: bool,
    rules_changed: bool,
    stop: bool,
}

struct Shared {
    control: Mutex<Control>,
    changed: Condvar,
    snapshot: Mutex<Arc<Snapshot>>,
    sample_error: Mutex<Option<String>>,
    history: Mutex<History>,
    events: Mutex<EventLog>,
    insights: Mutex<Arc<Vec<Insight>>>,
    slow: Mutex<Slow>,
    wake: Wake,
}

pub struct Engine {
    shared: Arc<Shared>,
    pub files: Arc<Files>,
    pub machine: Arc<Machine>,
}

impl Engine {
    /// `wake` is called from other threads whenever there is something new to draw.
    pub fn start(settings: Settings, icon_size: i32, wake: Wake) -> Self {
        let machine = Arc::new(Machine::read());
        if machine.elevated {
            crate::sys::enable_debug_privilege();
        }
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                settings,
                now: false,
                services: false,
                rules_changed: false,
                stop: false,
            }),
            changed: Condvar::new(),
            snapshot: Mutex::default(),
            sample_error: Mutex::default(),
            history: Mutex::default(),
            events: Mutex::default(),
            insights: Mutex::default(),
            slow: Mutex::default(),
            wake: wake.clone(),
        });
        let files = Arc::new(Files::new(icon_size, wake));
        let (s, f, m) = (shared.clone(), files.clone(), machine.clone());
        spawn("sampler", move || sample_loop(&s, &f, &m));
        let s = shared.clone();
        spawn("slow facts", move || slow_loop(&s));
        Self { shared, files, machine }
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.shared.snapshot.lock().unwrap().clone()
    }

    pub fn sample_error(&self) -> Option<String> {
        self.shared.sample_error.lock().unwrap().clone()
    }

    pub fn history(&self) -> MutexGuard<'_, History> {
        self.shared.history.lock().unwrap()
    }

    pub fn events(&self) -> MutexGuard<'_, EventLog> {
        self.shared.events.lock().unwrap()
    }

    pub fn insights(&self) -> Arc<Vec<Insight>> {
        self.shared.insights.lock().unwrap().clone()
    }

    pub fn settings(&self) -> Settings {
        self.shared.control.lock().unwrap().settings.clone()
    }

    pub fn change(&self, edit: impl FnOnce(&mut Settings)) {
        let mut c = self.shared.control.lock().unwrap();
        let rules = c.settings.rules.clone();
        edit(&mut c.settings);
        c.rules_changed |= !Arc::ptr_eq(&rules, &c.settings.rules);
        // Explicit refresh may sample while paused. Ordinary settings edits must not.
        c.now |= !c.settings.paused;
        drop(c);
        self.shared.changed.notify_all();
    }

    pub fn refresh(&self) {
        self.shared.control.lock().unwrap().now = true;
        self.shared.changed.notify_all();
    }

    pub fn refresh_services(&self) {
        self.shared.control.lock().unwrap().services = true;
        self.shared.changed.notify_all();
    }
}

#[cfg(test)]
impl Engine {
    /// Sees only what it is shown, so tests and pictures do not depend on this PC.
    pub fn still(settings: Settings, machine: Machine, wake: Wake) -> Self {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                settings,
                now: false,
                services: false,
                rules_changed: false,
                stop: false,
            }),
            changed: Condvar::new(),
            snapshot: Mutex::default(),
            sample_error: Mutex::default(),
            history: Mutex::default(),
            events: Mutex::default(),
            insights: Mutex::default(),
            slow: Mutex::default(),
            wake: wake.clone(),
        });
        Self { shared, files: Arc::new(Files::new(16, wake)), machine: Arc::new(machine) }
    }

    pub fn show(&self, snapshot: Snapshot, when: Instant) {
        let found = {
            let mut history = self.history();
            history.push(&snapshot, when);
            insights::find(&Facts {
                now: &snapshot,
                history: &history,
                events: &self.events(),
                logical: self.machine.logical(),
                efficient: self.machine.cpu.logical.iter().filter(|c| c.efficient).count(),
            })
        };
        let found = insights::without(found, &self.settings().ignored);
        *self.shared.insights.lock().unwrap() = Arc::new(found);
        *self.shared.snapshot.lock().unwrap() = Arc::new(snapshot);
        (self.shared.wake)();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.control.lock().unwrap().stop = true;
        self.shared.changed.notify_all();
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(work)
        .expect("Windows can start a thread");
}

fn sample_loop(shared: &Shared, files: &Files, machine: &Machine) {
    let mut sampler = Sampler::new(&machine.cpu);
    let mut previous: Option<Arc<Snapshot>> = None;
    let mut frozen: HashMap<ProcKey, i64> = HashMap::new();
    let mut last_insights: Option<Instant> = None;
    loop {
        let begin = Instant::now();
        let slow = shared.slow.lock().unwrap().clone();
        let Tick { snapshot, started, ended } =
            match sampler.tick(previous.as_deref(), &slow, Some(&files.versions)) {
                Ok(tick) => tick,
                Err(error) => {
                    *shared.sample_error.lock().unwrap() = Some(error);
                    (shared.wake)();
                    let interval = shared.control.lock().unwrap().settings.interval;
                    if !wait_for_next(shared, begin, interval) {
                        return;
                    }
                    continue;
                }
            };
        let snapshot = Arc::new(snapshot);

        // The first picture has no rates yet, so it would draw a false dip to zero.
        if snapshot.seq > 1 {
            shared.history.lock().unwrap().push(&snapshot, Instant::now());
        }
        {
            let mut log = shared.events.lock().unwrap();
            for e in ended {
                log.push(Event {
                    seq: 0,
                    at: e.at,
                    kind: EventKind::Exited {
                        code: e.code,
                        seconds: (e.at - e.key.start).max(0) as f64 / TICKS_PER_SEC,
                    },
                    key: e.key,
                    name: e.name,
                    parent: e.parent,
                    command: e.command,
                });
            }
            for key in &started {
                if let Some(p) = snapshot.get(*key) {
                    log.push(event_of(&snapshot, p.key, p.key.start, EventKind::Started));
                }
            }
            note_frozen(&snapshot, &mut frozen, &mut log);
        }
        *shared.snapshot.lock().unwrap() = snapshot.clone();
        *shared.sample_error.lock().unwrap() = None;

        let (settings, rules_changed) = {
            let mut c = shared.control.lock().unwrap();
            (c.settings.clone(), std::mem::take(&mut c.rules_changed))
        };
        if snapshot.seq == 1 || rules_changed {
            let all: Vec<ProcKey> = snapshot.alive().map(|p| p.key).collect();
            apply_rules(&settings.rules, &snapshot, &all);
        } else {
            apply_rules(&settings.rules, &snapshot, &started);
        }
        if last_insights.is_none_or(|t| t.elapsed() >= INSIGHTS_EVERY) {
            last_insights = Some(Instant::now());
            let found = insights::find(&Facts {
                now: &snapshot,
                history: &shared.history.lock().unwrap(),
                events: &shared.events.lock().unwrap(),
                logical: machine.logical(),
                efficient: machine.cpu.logical.iter().filter(|c| c.efficient).count(),
            });
            let found = insights::without(found, &settings.ignored);
            *shared.insights.lock().unwrap() = Arc::new(found);
        }
        let warming_up = snapshot.seq == 1;
        previous = Some(snapshot);
        (shared.wake)();

        let interval = if warming_up { WARM_UP } else { settings.interval };
        if !wait_for_next(shared, begin, interval) {
            return;
        }
    }
}

/// Sleeps until the next picture is due. Returns false when it is time to stop.
fn wait_for_next(shared: &Shared, begin: Instant, interval: Duration) -> bool {
    let mut c = shared.control.lock().unwrap();
    loop {
        if c.stop {
            return false;
        }
        if std::mem::take(&mut c.now) {
            return true;
        }
        if c.settings.paused {
            c = shared.changed.wait(c).unwrap();
            continue;
        }
        let left = interval.saturating_sub(begin.elapsed());
        if left.is_zero() {
            return true;
        }
        c = shared.changed.wait_timeout(c, left).unwrap().0;
    }
}

fn event_of(s: &Snapshot, key: ProcKey, at: i64, kind: EventKind) -> Event {
    let p = s.get(key);
    Event {
        seq: 0,
        at,
        kind,
        key,
        name: p.map(|p| p.name.clone()).unwrap_or_default(),
        parent: p.and_then(|p| s.get(p.parent?)).map(|p| p.name.clone()),
        command: p.and_then(|p| p.info.cmdline.clone()),
    }
}

fn note_frozen(s: &Snapshot, frozen: &mut HashMap<ProcKey, i64>, log: &mut EventLog) {
    for p in s.alive().filter(|p| p.status == Status::NotResponding) {
        if let std::collections::hash_map::Entry::Vacant(e) = frozen.entry(p.key) {
            e.insert(s.at);
            log.push(event_of(s, p.key, s.at, EventKind::Froze));
        }
    }
    frozen.retain(|key, since| match s.get(*key) {
        Some(p) if p.status == Status::NotResponding => true,
        Some(p) if p.status != Status::Exited => {
            let seconds = (s.at - *since) as f64 / TICKS_PER_SEC;
            log.push(event_of(s, *key, s.at, EventKind::Recovered { seconds }));
            false
        }
        _ => false,
    });
}

fn apply_rules(rules: &[Rule], s: &Snapshot, keys: &[ProcKey]) {
    if rules.is_empty() {
        return;
    }
    for p in keys.iter().filter_map(|k| s.get(*k)) {
        let matching = rules.iter().filter(|r| r.matches(&p.name, p.info.path.as_deref()));
        for action in matching.flat_map(|r| r.actions(p.key)) {
            // A process that needs admin rights or has just ended is simply left as it is.
            let _ = action.run();
        }
    }
}

/// Runs `work` when it is due and says how long until it is due again.
struct Due {
    every: Duration,
    last: Option<Instant>,
}

impl Due {
    fn new(every: Duration) -> Self {
        Self { every, last: None }
    }

    fn take(&mut self) -> bool {
        let due = self.last.is_none_or(|t| t.elapsed() >= self.every);
        if due {
            self.last = Some(Instant::now());
        }
        due
    }

    fn left(&self) -> Duration {
        self.last.map_or(Duration::ZERO, |t| self.every.saturating_sub(t.elapsed()))
    }
}

fn slow_loop(shared: &Shared) {
    let mut configs: HashMap<String, Arc<ServiceConfig>> = HashMap::new();
    let mut states: HashMap<Arc<str>, ServiceState> = HashMap::new();
    let gpus = GpuSampler::open();
    let mut sensors_due = Due::new(SENSORS_EVERY);
    let mut services_due = Due::new(SERVICES_EVERY);
    let mut volumes_due = Due::new(VOLUMES_EVERY);
    let mut rare_due = Due::new(RARE_EVERY);
    let mut forced = false;
    loop {
        if sensors_due.take() {
            let sensors = Arc::new(gpus.sensors());
            shared.slow.lock().unwrap().sensors = sensors;
        }
        if services_due.take() || forced {
            if forced {
                // Something was changed on purpose, so the start types may differ too.
                configs.clear();
            }
            let list = {
                let cache = std::cell::RefCell::new(&mut configs);
                services::list(|name| {
                    cache
                        .borrow_mut()
                        .entry(name.to_owned())
                        .or_insert_with(|| Arc::new(services::config_of(name)))
                        .clone()
                })
            };
            let mut log = shared.events.lock().unwrap();
            for s in &list {
                let before = states.insert(s.name.clone(), s.state);
                if before.is_some_and(|b| b != s.state) {
                    log.push(Event {
                        seq: 0,
                        at: crate::sys::now_filetime(),
                        kind: EventKind::Service(s.state),
                        key: ProcKey { pid: s.pid, start: 0 },
                        name: s.display.clone(),
                        parent: None,
                        command: Some(s.name.clone()),
                    });
                }
            }
            drop(log);
            shared.slow.lock().unwrap().services = Arc::new(list);
            (shared.wake)();
        }
        if volumes_due.take() {
            let volumes = Arc::new(disk::volumes());
            shared.slow.lock().unwrap().volumes = volumes;
        }
        if rare_due.take() {
            let addresses = Arc::new(netif::addresses());
            shared.slow.lock().unwrap().addresses = addresses;
            // Opened again each time, so newly plugged drives are included.
            let health = disk::open_all().iter().map(|d| (d.info.index, d.health())).collect();
            shared.slow.lock().unwrap().health = Arc::new(health);
        }

        let mut c = shared.control.lock().unwrap();
        loop {
            if c.stop {
                return;
            }
            forced = std::mem::take(&mut c.services);
            let left = [&sensors_due, &services_due, &volumes_due, &rare_due]
                .map(Due::left)
                .into_iter()
                .min()
                .unwrap_or_default();
            if forced || left.is_zero() {
                break;
            }
            c = shared.changed.wait_timeout(c, left).unwrap().0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn settings(ms: u64) -> Settings {
        Settings {
            interval: Duration::from_millis(ms),
            paused: false,
            rules: Arc::default(),
            ignored: Arc::default(),
        }
    }

    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let begin = Instant::now();
        while !done() {
            assert!(begin.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn runs_pauses_and_refreshes_on_demand() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let engine = Engine::start(
            settings(100),
            16,
            Arc::new(move || {
                w.fetch_add(1, Ordering::SeqCst);
            }),
        );
        wait("three pictures", || engine.snapshot().seq >= 3);
        wait("services", || !engine.snapshot().services.is_empty());
        wait("volumes", || !engine.snapshot().volumes.is_empty());
        wait("versions", || {
            engine.snapshot().procs.iter().any(|p| p.company().contains("Microsoft"))
        });
        assert!(wakes.load(Ordering::SeqCst) >= 3);
        assert!(!engine.history().points.is_empty());
        // Service names reach the process that hosts them.
        wait("hosted services", || engine.snapshot().procs.iter().any(|p| !p.services.is_empty()));

        engine.change(|s| s.paused = true);
        std::thread::sleep(Duration::from_millis(400));
        let held = engine.snapshot().seq;
        engine.change(|s| s.ignored = Arc::new(HashSet::from(["hung".into()])));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(engine.snapshot().seq, held, "paused means still");
        engine.refresh();
        wait("one more picture", || engine.snapshot().seq == held + 1);
    }

    #[test]
    fn rules_reach_programs_that_start_later() {
        use crate::sys::actions::{Priority, tuning};
        use std::os::windows::process::CommandExt;
        let folder = std::env::temp_dir().join(format!("vtm-rule-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // A copy with its own path, so the rule cannot touch anything else on this PC.
        let exe = folder.join("vtm-rule-test.exe");
        std::fs::copy(r"C:\Windows\System32\cmd.exe", &exe).unwrap();
        let mut s = settings(100);
        s.rules = Arc::new(vec![Rule {
            program: exe.to_string_lossy().into_owned(),
            priority: Some(Priority::BelowNormal),
            ..Default::default()
        }]);
        let engine = Engine::start(s, 16, Arc::new(|| {}));
        wait("a picture", || engine.snapshot().seq >= 2);
        let mut child = std::process::Command::new(&exe)
            .args(["/d", "/k", "rem"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .spawn()
            .unwrap();
        wait("the rule", || {
            let s = engine.snapshot();
            s.by_pid(child.id())
                .and_then(|p| tuning(p.key))
                .is_some_and(|t| t.priority == Some(Priority::BelowNormal))
        });
        drop(child.stdin.take());
        child.wait().unwrap();
        wait("the exit event", || {
            engine.events().items.iter().any(|e| {
                e.key.pid == child.id() && matches!(e.kind, EventKind::Exited { code: Some(0), .. })
            })
        });
        drop(engine);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
