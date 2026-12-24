//! Does check-ups in the background, and remembers what came out: the last one, the tests, and what
//! was changed.

use super::changes::Changes;
use super::checks::Checked;
use super::checkup::CheckUp;
use super::facts::Facts;
use super::finding::{Area, Finding, Outcome};
use super::fix::{Action, Trial};
use super::scan::{self, Progress};
use super::timeline::{Lane, Mark};
use super::trial::Verdict;
use crate::sys::{self, DAY, LocalTime};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Tells the window that there is something new.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// What a test found out, kept until it is run again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tested {
    pub trial: Trial,
    /// FILETIME.
    pub at: i64,
    /// Everything was fine, in a sentence.
    pub good: Option<String>,
    pub findings: Vec<Finding>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Tests(Vec<Tested>);

#[derive(Default)]
struct Shared {
    progress: Option<Progress>,
    last: Option<Arc<CheckUp>>,
    changes: Changes,
    tests: Tests,
    /// Something could not be written.
    problem: Option<String>,
}

pub struct Doctor {
    shared: Arc<Mutex<Shared>>,
    wake: Wake,
    /// Nothing is kept without one.
    home: Option<PathBuf>,
    /// Only counts how often a check-up was asked for.
    #[cfg(test)]
    pub asked: Option<std::cell::Cell<u32>>,
}

const LAST: &str = "last.json";
const CHANGES: &str = "changes.json";
const TESTS: &str = "tests.json";

impl Doctor {
    pub fn new(home: Option<PathBuf>, wake: Wake) -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared::load(home.as_deref()))),
            wake,
            home,
            #[cfg(test)]
            asked: None,
        }
    }

    /// One that has a certain result already.
    #[cfg(test)]
    pub fn still(last: CheckUp, wake: Wake) -> Self {
        let shared = Shared { last: Some(Arc::new(last)), ..Shared::default() };
        let asked = Some(std::cell::Cell::new(0));
        Self { shared: Arc::new(Mutex::new(shared)), wake, home: None, asked }
    }

    #[cfg(test)]
    pub fn set_progress(&self, progress: Option<Progress>) {
        self.lock().progress = progress;
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn last(&self) -> Option<Arc<CheckUp>> {
        self.lock().last.clone()
    }

    pub fn progress(&self) -> Option<Progress> {
        self.lock().progress.clone()
    }

    pub fn changes(&self) -> Changes {
        self.lock().changes.clone()
    }

    pub fn tested(&self, trial: Trial) -> Option<Tested> {
        self.lock().tests.0.iter().find(|t| t.trial == trial).cloned()
    }

    pub fn take_problem(&self) -> Option<String> {
        self.lock().problem.take()
    }

    /// Starts a check-up, unless one is running.
    pub fn check(&self) {
        #[cfg(test)]
        if let Some(asked) = &self.asked {
            asked.set(asked.get() + 1);
            return;
        }
        {
            let mut shared = self.lock();
            if shared.progress.is_some() {
                return;
            }
            shared.progress = Some(Progress::default());
        }
        let (shared, wake, home) = (self.shared.clone(), self.wake.clone(), self.home.clone());
        std::thread::spawn(move || {
            let lock = || shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let begin = Instant::now();
            let work = std::panic::AssertUnwindSafe(|| {
                scan::check(|progress| {
                    lock().progress = Some(progress.clone());
                    wake();
                })
            });
            let result = std::panic::catch_unwind(work);
            let mut shared = lock();
            shared.progress = None;
            match result {
                Ok((facts, checked)) => {
                    if let Some(home) = &home {
                        shared.tests = super::config::load(&home.join(TESTS));
                    }
                    let now = shared.sum_up(&facts, checked, begin.elapsed());
                    shared.keep(home.as_deref(), LAST, &now);
                    shared.last = Some(Arc::new(now));
                }
                Err(_) => shared.problem = Some("The check-up broke off. Please try again.".into()),
            }
            drop(shared);
            wake();
        });
    }

    /// Writes down that something was done, also into the timeline that is shown.
    pub fn changed(&self, action: Action) {
        let mut shared = self.lock();
        let at = sys::now();
        if let Some(last) = &shared.last {
            let mut last = CheckUp::clone(last);
            last.marks.push(Mark {
                at,
                lane: Lane::Yours,
                title: action.done(),
                detail: String::new(),
            });
            shared.last = Some(Arc::new(last));
        }
        shared.changes.add(at, action);
        let changes = shared.changes.clone();
        shared.keep(self.home.as_deref(), CHANGES, &changes);
    }

    /// Keeps what a test found out, and shows it with the rest from now on.
    pub fn finished(&self, trial: Trial, verdict: Verdict) {
        let mut shared = self.lock();
        let (good, findings) = match verdict {
            Verdict::Good(text) => (Some(text), Vec::new()),
            Verdict::Bad(findings) => (None, findings),
            // What is known from the time before is still worth more.
            Verdict::Unknown(_) => return,
        };
        let result = Tested { trial, at: sys::now(), good, findings };
        if let Some(home) = &self.home {
            match Tests::record(home, &result) {
                Ok(tests) => shared.tests = tests,
                Err(e) => {
                    shared.problem = Some(format!("The result could not be saved: {e}"));
                    shared.tests.replace(result);
                }
            }
        } else {
            shared.tests.replace(result);
        }
        shared.show_tests();
    }
}

/// One check-up for a program without a window. It knows what the app remembers, and keeps nothing.
pub fn check_once(home: Option<&Path>, tell: impl FnMut(&Progress)) -> CheckUp {
    let begin = Instant::now();
    let (facts, checked) = scan::check(tell);
    Shared::load(home).sum_up(&facts, checked, begin.elapsed())
}

impl Tests {
    fn replace(&mut self, result: Tested) {
        if self.0.iter().any(|t| t.trial == result.trial && t.at > result.at) {
            return;
        }
        self.0.retain(|t| t.trial != result.trial);
        self.0.push(result);
    }

    fn record(home: &Path, result: &Tested) -> std::io::Result<Self> {
        std::fs::create_dir_all(home)?;
        // Lock a stable sibling: save replaces tests.json itself. Closing releases the lock.
        let lock = std::fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(home.join("tests.lock"))?;
        lock.lock()?;
        let path = home.join(TESTS);
        let mut tests: Self = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e),
        };
        tests.replace(result.clone());
        super::config::save(&tests, &path)?;
        Ok(tests)
    }
}

impl Shared {
    fn show_tests(&mut self) {
        if let Some(last) = &mut self.last {
            let last = Arc::make_mut(last);
            last.checked.retain(|c| !c.id.starts_with("test:"));
            last.checked.extend(as_checks(&self.tests.0, sys::now()));
        }
    }

    fn load(home: Option<&Path>) -> Self {
        let Some(home) = home else { return Self::default() };
        let mut shared = Self {
            last: CheckUp::load(&home.join(LAST)).map(Arc::new),
            changes: Changes::load(&home.join(CHANGES)),
            tests: super::config::load(&home.join(TESTS)),
            ..Self::default()
        };
        shared.show_tests();
        shared
    }

    /// Adds what is remembered to what was seen just now.
    fn sum_up(&self, facts: &Facts, mut checked: Vec<Checked>, took: Duration) -> CheckUp {
        checked.extend(as_checks(&self.tests.0, facts.now));
        let mut now = CheckUp::new(facts, checked, took, &self.changes.0);
        if let Some(before) = &self.last {
            now.compare(before);
        }
        now
    }

    fn keep(&mut self, home: Option<&Path>, name: &str, what: &impl Serialize) {
        if let Some(home) = home
            && let Err(e) = super::config::save(what, &home.join(name))
        {
            self.problem = Some(format!("The result could not be saved: {e}"));
        }
    }
}

/// A result is worth something for this long.
const FRESH: i64 = 30 * DAY;

/// The tests in the list of checks, also those that nobody has run.
fn as_checks(tests: &[Tested], now: i64) -> Vec<Checked> {
    let kinds = [
        (Trial::Memory, Area::Stability, "Test of the memory"),
        (Trial::Processor, Area::Stability, "Test of the processor"),
        (Trial::Drive, Area::Storage, "Test of a drive"),
        (Trial::Connection, Area::Network, "Test of the connection"),
    ];
    kinds
        .into_iter()
        .map(|(trial, area, name)| {
            let last = tests.iter().find(|t| t.trial == trial && t.at > now - FRESH);
            let outcome = match last {
                None => Outcome::Unknown("Not run lately. Start it on the page Tests".into()),
                Some(t) => match &t.good {
                    Some(text) => {
                        let day = LocalTime::from_filetime(t.at).map(|t| t.day());
                        Outcome::Fine(format!("{}: {text}", day.unwrap_or_default()))
                    }
                    None => Outcome::Found(t.findings.clone()),
                },
            };
            Checked {
                id: format!("test:{}", format!("{trial:?}").to_lowercase()),
                area,
                name: name.into(),
                outcome,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::checks;
    use super::super::facts::testing::healthy;
    use super::super::finding::Severity;
    use super::*;

    fn home(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vdr-doctor-{name}-{}", std::process::id()))
    }

    fn healthy_check_up() -> CheckUp {
        let f = healthy();
        CheckUp::new(&f, checks::run(&f), Duration::from_secs(1), &[])
    }

    #[test]
    fn open_window_merges_tests_saved_by_the_cli() {
        let home = home("merge");
        let mut window = Doctor::still(healthy_check_up(), Arc::new(|| {}));
        window.home = Some(home.clone());
        let cli = Doctor::new(Some(home.clone()), Arc::new(|| {}));
        let bad = Finding::new("memory-test", Area::Stability, Severity::Critical, "Bad", "");
        cli.finished(Trial::Memory, Verdict::Bad(vec![bad.clone()]));
        window.finished(Trial::Processor, Verdict::Good("Clean".into()));
        let again = Doctor::new(Some(home.clone()), Arc::new(|| {}));
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(again.tested(Trial::Memory).unwrap().findings, std::slice::from_ref(&bad));
        assert!(again.tested(Trial::Processor).is_some());
        assert_eq!(window.last().unwrap().findings(), [bad]);
    }

    #[test]
    fn optional_tests_do_not_hide_new_or_resolved_crashes() {
        use super::super::happenings::What;
        let mut shared = Shared::default();
        let scan = |s: &Shared, f: Facts| s.sum_up(&f, checks::run(&f), Duration::ZERO);
        shared.last = Some(Arc::new(scan(&shared, healthy())));
        let crash = What::BlueScreen { code: 0xD1, params: [0; 4], dump: String::new() };
        let sick = scan(&shared, healthy().happened(1, crash));
        assert_eq!(sick.new, ["blue-screens"]);
        let title = sick.findings()[0].title.clone();
        shared.last = Some(Arc::new(sick));
        assert_eq!(scan(&shared, healthy()).gone, [title]);
    }

    #[test]
    fn a_check_up_of_this_pc_is_kept() {
        let home = home("kept");
        let doctor = Doctor::new(Some(home.clone()), Arc::new(|| {}));
        assert!(doctor.last().is_none() && doctor.progress().is_none());
        doctor.check();
        doctor.check();
        let begin = Instant::now();
        while doctor.progress().is_some() {
            // A server that has just started may need more than a minute to look at all signatures.
            assert!(begin.elapsed() < Duration::from_secs(300), "{:?}", doctor.progress());
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(doctor.take_problem(), None);
        let last = doctor.last().expect("there is a result");
        assert!(last.checked.len() > 60 && last.took_ms > 100);
        assert!(last.checked.iter().any(|c| c.id == "test:memory"), "tests are listed too");
        let again = Doctor::new(Some(home.clone()), Arc::new(|| {}));
        assert_eq!(again.last().as_deref(), Some(&*last), "it is there the next time");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn tests_and_changes_show_at_once_and_stay() {
        let home = home("tests");
        let mut doctor = Doctor::still(healthy_check_up(), Arc::new(|| {}));
        doctor.home = Some(home.clone());
        assert!(doctor.last().unwrap().findings().is_empty());
        let bad = Finding::new("memory-test", Area::Stability, Severity::Critical, "Bad", "");
        doctor.finished(Trial::Memory, Verdict::Bad(vec![bad]));
        assert_eq!(doctor.last().unwrap().findings()[0].id, "memory-test");
        doctor.finished(Trial::Memory, Verdict::Good("Clean".into()));
        assert!(doctor.last().unwrap().findings().is_empty(), "a new result replaces the old one");
        doctor.finished(Trial::Memory, Verdict::Unknown("Stopped".into()));
        assert_eq!(doctor.tested(Trial::Memory).unwrap().good.as_deref(), Some("Clean"));
        let marks = doctor.last().unwrap().marks.len();
        doctor.changed(Action::Trim(true));
        assert_eq!(doctor.last().unwrap().marks.len(), marks + 1);
        let again = Doctor::new(Some(home.clone()), Arc::new(|| {}));
        assert_eq!(again.changes().undoable().count(), 1);
        assert_eq!(again.tested(Trial::Memory).unwrap().good.as_deref(), Some("Clean"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn old_results_no_longer_count() {
        let now = sys::now();
        let old = Tested {
            trial: Trial::Drive,
            at: now - 40 * DAY,
            good: Some("Fast".into()),
            findings: Vec::new(),
        };
        let checks = as_checks(std::slice::from_ref(&old), now);
        assert!(checks.iter().all(|c| matches!(c.outcome, Outcome::Unknown(_))));
        let checks = as_checks(&[Tested { at: now, ..old }], now);
        assert!(matches!(&checks[2].outcome, Outcome::Fine(t) if t.ends_with(": Fast")));
    }
}
