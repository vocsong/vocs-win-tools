//! Every check there is. Each one looks at the facts and nothing else.

mod drivers;
mod network;
mod performance;
pub mod security;
mod stability;
mod storage;
mod windows;

use super::facts::Facts;
use super::finding::{Area, Finding, Outcome};
use crate::sys::{Got, Missing};
use serde::{Deserialize, Serialize};

/// Both halves are an outcome. The second is for leaving early with `?`.
type Judged = Result<Outcome, Outcome>;

pub struct Check {
    pub id: &'static str,
    pub area: Area,
    /// What is looked at.
    pub name: &'static str,
    judge: fn(&Facts) -> Judged,
}

const fn check(
    id: &'static str,
    area: Area,
    name: &'static str,
    judge: fn(&Facts) -> Judged,
) -> Check {
    Check { id, area, name, judge }
}

pub fn all() -> impl Iterator<Item = &'static Check> {
    let lists = [
        stability::CHECKS,
        drivers::CHECKS,
        security::CHECKS,
        performance::CHECKS,
        storage::CHECKS,
        network::CHECKS,
        windows::CHECKS,
    ];
    lists.into_iter().flatten()
}

/// What came out of one check.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    pub id: String,
    pub area: Area,
    pub name: String,
    pub outcome: Outcome,
}

pub fn run(facts: &Facts) -> Vec<Checked> {
    all()
        .map(|c| Checked {
            id: c.id.into(),
            area: c.area,
            name: c.name.into(),
            outcome: match (c.judge)(facts) {
                Ok(outcome) | Err(outcome) => outcome,
            },
        })
        .collect()
}

/// Everything that was found, the worst first.
pub fn findings(checked: &[Checked]) -> Vec<Finding> {
    let mut out: Vec<Finding> = checked
        .iter()
        .filter_map(|c| match &c.outcome {
            Outcome::Found(found) => Some(found),
            _ => None,
        })
        .flatten()
        .cloned()
        .collect();
    // Within the same severity they stay in the order of the areas.
    out.sort_by_key(|f| std::cmp::Reverse(f.severity));
    out
}

/// What was read, or the reason why this check cannot say anything.
fn known<T>(got: &Got<T>) -> Result<&T, Outcome> {
    got.as_ref().map_err(unavailable)
}

fn unavailable(missing: &Missing) -> Outcome {
    match missing {
        Missing::NeedsAdmin => Outcome::NeedsAdmin,
        Missing::NotRead => Outcome::Unknown("Could not be read".into()),
        Missing::Failed(why) => Outcome::Unknown(format!("Could not be read: {why}")),
    }
}

fn application_log(f: &Facts) -> Result<(), Outcome> {
    for h in known(&f.happenings)? {
        if let crate::model::happenings::What::MissingLog { log: "Application", reason } = &h.what {
            return Err(unavailable(reason));
        }
    }
    Ok(())
}

fn fine(text: impl Into<String>) -> Judged {
    Ok(Outcome::Fine(text.into()))
}

fn found(finding: Finding) -> Judged {
    Ok(Outcome::Found(vec![finding]))
}

/// The label for where a setting stands, so that somebody can see it for themselves.
const READ_FROM: &str = "Read from";

/// `never`, `once`, `twice`, `5 times`
fn times(n: usize) -> String {
    match n {
        0 => "never".into(),
        1 => "once".into(),
        2 => "twice".into(),
        n => format!("{n} times"),
    }
}

fn day(at: i64) -> String {
    crate::sys::LocalTime::from_filetime(at).map(|t| t.day()).unwrap_or_default()
}

fn moment(at: i64) -> String {
    crate::sys::LocalTime::from_filetime(at).map(|t| t.short()).unwrap_or_default()
}

#[cfg(test)]
mod testing {
    use super::*;

    /// The outcome of one check for a made-up PC.
    #[track_caller]
    pub fn outcome(facts: &Facts, id: &str) -> Outcome {
        let check = all().find(|c| c.id == id).unwrap_or_else(|| panic!("no check is called {id}"));
        let (Ok(outcome) | Err(outcome)) = (check.judge)(facts);
        if let Outcome::Found(found) = &outcome {
            found.iter().for_each(Finding::assert_complete);
        }
        outcome
    }

    /// The only finding of a check.
    #[track_caller]
    pub fn one(facts: &Facts, id: &str) -> Finding {
        match outcome(facts, id) {
            Outcome::Found(mut found) if found.len() == 1 => found.remove(0),
            other => panic!("{id}: {other:#?}"),
        }
    }

    /// What a check says when nothing is wrong.
    #[track_caller]
    pub fn nothing(facts: &Facts, id: &str) -> String {
        match outcome(facts, id) {
            Outcome::Fine(text) => text,
            other => panic!("{id}: {other:#?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::facts::testing::healthy;
    use super::super::finding::Severity;
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_healthy_pc_has_no_findings_and_no_secrets() {
        for c in run(&healthy()) {
            match c.outcome {
                Outcome::Fine(text) => assert!(!text.is_empty(), "{} says nothing", c.id),
                other => panic!("{}: {other:#?}", c.id),
            }
        }
    }

    #[test]
    fn what_was_not_read_is_never_fine() {
        // These judge plain settings of the registry, which are always there to be read.
        let checked = run(&Facts::nothing(1));
        let unknown = checked.iter().filter(|c| matches!(c.outcome, Outcome::Unknown(_))).count();
        assert!(unknown > 25, "only {unknown} of {} say that they do not know", checked.len());
        for id in
            ["blue-screens", "antivirus", "firewall", "missing-drivers", "autostart", "updates"]
        {
            let c = checked.iter().find(|c| c.id == id).unwrap();
            assert!(matches!(c.outcome, Outcome::Unknown(_)), "{id}: {:?}", c.outcome);
        }
    }

    #[test]
    fn checks_have_their_own_names_and_come_by_area() {
        let (mut ids, mut names) = (HashSet::new(), HashSet::new());
        let mut areas = Vec::new();
        for c in all() {
            assert!(ids.insert(c.id) && names.insert(c.name), "{} is there twice", c.id);
            if areas.last() != Some(&c.area) {
                areas.push(c.area);
            }
        }
        assert_eq!(areas, Area::ALL);
        assert!(ids.len() >= 55, "{}", ids.len());
    }

    #[test]
    fn the_worst_comes_first() {
        let with = |severity| Checked {
            id: String::new(),
            area: Area::Windows,
            name: String::new(),
            outcome: Outcome::Found(vec![Finding::new("x", Area::Windows, severity, "", "")]),
        };
        let all = [with(Severity::Tip), with(Severity::Critical), with(Severity::Warning)];
        let order: Vec<Severity> = findings(&all).iter().map(|f| f.severity).collect();
        assert_eq!(order, [Severity::Critical, Severity::Warning, Severity::Tip]);
    }

    #[test]
    fn counting_in_words() {
        assert_eq!([0, 1, 2, 7].map(times), ["never", "once", "twice", "7 times"]);
    }
}
