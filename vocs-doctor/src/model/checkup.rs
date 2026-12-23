//! One finished check-up: what is kept of it, and how it differs from the one before.

use super::changes::Change;
use super::checks::{self, Checked};
use super::facts::Facts;
use super::finding::{Area, Finding, Outcome, Severity};
use super::pc::{self, Group};
use super::timeline::{self, Mark};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckUp {
    /// FILETIME of when it began.
    pub at: i64,
    pub took_ms: u64,
    pub elevated: bool,
    pub checked: Vec<Checked>,
    pub pc: Vec<Group>,
    pub marks: Vec<Mark>,
    /// Findings that were not there the time before.
    pub new: Vec<String>,
    /// Titles of findings that are gone since then.
    pub gone: Vec<String>,
    /// FILETIME of the one before, 0 if there was none.
    pub before: i64,
}

/// How an area looks on the whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub problems: usize,
    pub tips: usize,
    pub worst: Option<Severity>,
    /// Checks that could not say anything.
    pub unknown: usize,
}

impl CheckUp {
    pub fn new(facts: &Facts, checked: Vec<Checked>, took: Duration, changes: &[Change]) -> Self {
        Self {
            at: facts.now,
            took_ms: took.as_millis() as u64,
            elevated: facts.machine.elevated,
            checked,
            pc: pc::describe(facts),
            marks: timeline::marks(facts, changes),
            ..Self::default()
        }
    }

    /// Everything that was found, the worst first.
    pub fn findings(&self) -> Vec<Finding> {
        checks::findings(&self.checked)
    }

    /// Checks that would say more to an administrator.
    pub fn need_admin(&self) -> usize {
        self.checked.iter().filter(|c| c.outcome == Outcome::NeedsAdmin).count()
    }

    pub fn tally(&self, area: Area, ignored: impl Fn(&Finding) -> bool) -> Tally {
        let mut out = Tally::default();
        for c in self.checked.iter().filter(|c| c.area == area) {
            match &c.outcome {
                Outcome::Found(found) => {
                    for f in found.iter().filter(|f| !ignored(f)) {
                        *(if f.is_problem() { &mut out.problems } else { &mut out.tips }) += 1;
                        out.worst = out.worst.max(Some(f.severity));
                    }
                }
                Outcome::Fine(_) => {}
                Outcome::NeedsAdmin | Outcome::Unknown(_) => out.unknown += 1,
            }
        }
        out
    }

    /// Notes what is new and what is gone since the one before.
    pub fn compare(&mut self, before: &Self) {
        // These describe a moment. They come and go without anything having changed.
        const PASSING: [&str; 4] = ["processor", "memory", "commit", "restart"];
        let lasting = |f: &Finding| !PASSING.contains(&f.id.as_str());
        let (then, now) = (before.findings(), self.findings());
        self.before = before.at;
        self.new = now
            .iter()
            .filter(|f| lasting(f) && !then.iter().any(|t| t.id == f.id))
            // As administrator more is seen. That is not new, only newly visible.
            .filter(|f| before.had_a_look(self, f))
            .map(|f| f.id.clone())
            .collect();
        self.gone = then
            .iter()
            .filter(|t| lasting(t) && !now.iter().any(|f| f.id == t.id))
            // What cannot be seen this time is not known to be gone.
            .filter(|t| self.had_a_look(before, t))
            .map(|t| t.title.clone())
            .collect();
    }

    /// Whether the check behind this finding could say something.
    fn had_a_look(&self, other: &Self, finding: &Finding) -> bool {
        other.checked.iter().any(|source| {
            matches!(&source.outcome, Outcome::Found(found) if found.iter().any(|f| f.id == finding.id))
                && self.checked.iter().any(|c| c.id == source.id && matches!(c.outcome, Outcome::Found(_) | Outcome::Fine(_)))
        })
    }

    pub fn incomplete(&self) -> bool {
        self.checked.is_empty()
            || self.checked.iter().any(|c| {
                !c.id.starts_with("test:")
                    && matches!(c.outcome, Outcome::NeedsAdmin | Outcome::Unknown(_))
            })
    }

    pub fn load(path: &Path) -> Option<Self> {
        let last: Self = super::config::load(path);
        (last.at > 0).then_some(last)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        super::config::save(self, path)
    }
}

/// Says in one line how the PC is.
pub fn verdict(check: &CheckUp, findings: &[Finding]) -> String {
    if check.incomplete() && !findings.iter().any(Finding::is_problem) {
        return "Some checks are incomplete".into();
    }
    summary(findings)
}

fn summary(findings: &[Finding]) -> String {
    let count =
        |wanted: fn(Severity) -> bool| findings.iter().filter(|f| wanted(f.severity)).count();
    let problems = count(|s| s > Severity::Tip);
    let urgent = count(|s| s >= Severity::Critical);
    match (urgent, problems, findings.len()) {
        (0, 0, 0) => "This PC is in good shape".into(),
        (0, 0, 1) => "All is well, and there is a tip".into(),
        (0, 0, n) => format!("All is well, and there are {n} tips"),
        (0, 1, _) => "One thing needs attention".into(),
        (0, n, _) => format!("{n} things need attention"),
        (1, 1, _) => "One thing is urgent".into(),
        (1, n, _) => format!("One thing is urgent, {} more need attention", n - 1),
        (u, n, _) if u == n => format!("{u} things are urgent"),
        (u, n, _) => format!("{u} things are urgent, {} more need attention", n - u),
    }
}

#[cfg(test)]
mod tests {
    use super::super::facts::testing::*;
    use super::*;
    use crate::model::happenings::What;

    fn check_up(f: &Facts) -> CheckUp {
        CheckUp::new(f, checks::run(f), Duration::from_millis(1500), &[])
    }

    fn found(severity: Severity) -> Finding {
        Finding::new("x", Area::Windows, severity, "X", "")
    }

    #[test]
    fn incomplete_checks_do_not_certify_good_health() {
        for outcome in [Outcome::NeedsAdmin, Outcome::Unknown("Unreadable".into())] {
            let mut c = check_up(&healthy());
            c.checked[0].outcome = outcome;
            assert_eq!(verdict(&c, &c.findings()), "Some checks are incomplete");
        }
    }

    #[test]
    fn verdicts_in_words() {
        let of = |list: &[Severity]| summary(&list.iter().map(|s| found(*s)).collect::<Vec<_>>());
        assert_eq!(of(&[]), "This PC is in good shape");
        assert_eq!(of(&[Severity::Tip, Severity::Tip]), "All is well, and there are 2 tips");
        assert_eq!(of(&[Severity::Tip, Severity::Warning]), "One thing needs attention");
        assert_eq!(of(&[Severity::Serious, Severity::Warning]), "2 things need attention");
        assert_eq!(of(&[Severity::Critical]), "One thing is urgent");
        let three = [Severity::Critical, Severity::Serious, Severity::Warning];
        assert_eq!(of(&three), "One thing is urgent, 2 more need attention");
    }

    #[test]
    fn what_is_new_and_what_is_gone() {
        let mut sick = healthy();
        sick.doors.old_file_sharing = true;
        sick.load.as_mut().unwrap().cpu = 95.0;
        let before = check_up(&sick);
        let crash = What::BlueScreen { code: 0xD1, params: [0; 4], dump: String::new() };
        let mut now = check_up(&healthy().happened(1, crash));
        now.compare(&before);
        assert_eq!(now.new, ["blue-screens"]);
        assert_eq!(now.gone, ["The old way of sharing files is switched on"], "not the load");
        assert_eq!(now.before, before.at);
    }

    #[test]
    fn what_cannot_be_seen_is_not_gone() {
        let mut sick = healthy();
        sick.exclusions = Ok(vec![r"C:\".into()]);
        let as_admin = check_up(&sick);
        assert_eq!(as_admin.findings().len(), 1);
        let mut f = healthy();
        f.exclusions = Err(crate::sys::Missing::NeedsAdmin);
        let mut without = check_up(&f);
        without.compare(&as_admin);
        assert!(without.gone.is_empty(), "{:?}", without.gone);
        // And the other way round it is only seen for the first time.
        let mut again = check_up(&sick);
        again.compare(&without);
        assert!(again.new.is_empty(), "{:?}", again.new);
    }

    #[test]
    fn areas_are_counted_without_what_is_ignored() {
        let mut f = healthy();
        f.doors.old_file_sharing = true;
        f.tpm = None;
        let c = check_up(&f);
        let tally = c.tally(Area::Security, |_| false);
        assert_eq!((tally.problems, tally.tips, tally.worst), (1, 1, Some(Severity::Serious)));
        let ignored = |f: &Finding| f.id == "file-sharing";
        assert_eq!(c.tally(Area::Security, ignored).worst, Some(Severity::Tip));
        assert_eq!(c.tally(Area::Storage, |_| false), Tally::default());
    }

    #[test]
    fn it_is_kept_for_the_next_time() {
        let path = std::env::temp_dir().join(format!("vdr-last-{}.json", std::process::id()));
        let c = check_up(&healthy().happened(2, What::LowMemory));
        assert!(!c.pc.is_empty() && !c.marks.is_empty());
        c.save(&path).unwrap();
        assert_eq!(CheckUp::load(&path), Some(c));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(CheckUp::load(&path), None);
    }
}
