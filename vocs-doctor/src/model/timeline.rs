//! What happened when, for seeing what came before what.

use super::changes::Change;
use super::diagnose::made_here;
use super::facts::Facts;
use super::format::exit_code;
use super::happenings::{Part, Trouble, What};
use super::known;
use super::scan::DAYS;
use crate::sys::{DAY, LocalTime};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Lane {
    /// Blue screens, and the PC going off by itself.
    Crash,
    Program,
    /// Services, drivers and hardware.
    Trouble,
    Installed,
    Restart,
    /// What somebody changed with this app.
    Yours,
}

impl Lane {
    pub const ALL: [Self; 6] =
        [Self::Crash, Self::Program, Self::Trouble, Self::Installed, Self::Restart, Self::Yours];

    pub fn name(self) -> &'static str {
        match self {
            Self::Crash => "Blue screens",
            Self::Program => "Programs crashed",
            Self::Trouble => "Other trouble",
            Self::Installed => "Installed",
            Self::Restart => "Restarts",
            Self::Yours => "Changed here",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    /// FILETIME.
    pub at: i64,
    pub lane: Lane,
    pub title: String,
    pub detail: String,
}

fn mark(at: i64, lane: Lane, title: impl Into<String>, detail: impl Into<String>) -> Mark {
    Mark { at, lane, title: title.into(), detail: detail.into() }
}

/// Everything worth showing, the oldest first.
pub fn marks(f: &Facts, changes: &[Change]) -> Vec<Mark> {
    let oldest = f.now - DAYS as i64 * DAY;
    let mut out: Vec<Mark> = f
        .lately(DAYS as i64)
        .filter(|h| !h.is_routine())
        .filter_map(|h| {
            let (lane, title, detail) = describe(f, &h.what)?;
            Some(mark(h.at, lane, title, detail))
        })
        .collect();
    // Most installers do not write to the event log, but to the list of programs, by day.
    for p in f.programs.iter().filter(|p| p.installed > oldest && p.installed <= f.now + DAY) {
        let known = |m: &Mark| {
            m.lane == Lane::Installed && m.title == p.name && (m.at - p.installed).abs() < 2 * DAY
        };
        if !out.iter().any(known) {
            out.push(mark(p.installed.min(f.now), Lane::Installed, &p.name, &p.publisher));
        }
    }
    for c in changes.iter().filter(|c| c.at > oldest) {
        out.push(mark(c.at, Lane::Yours, c.action.done(), ""));
    }
    out.sort_by_key(|m| m.at);
    out
}

fn describe(f: &Facts, what: &What) -> Option<(Lane, String, String)> {
    let text = |t: &str| t.to_owned();
    Some(match what {
        What::MissingLog { log, .. } => {
            (Lane::Trouble, format!("Could not read {log}"), text("The timeline is incomplete."))
        }
        What::BlueScreen { code, .. } => {
            let meaning = known::stop_code(*code).map_or("", |s| known::stop_meaning(s.kind));
            (Lane::Crash, known::stop_name(*code), text(meaning))
        }
        What::PowerLoss { button: true } => {
            (Lane::Crash, text("Switched off with the power button"), String::new())
        }
        What::PowerLoss { button: false } => {
            (Lane::Crash, text("Went off without a warning"), String::new())
        }
        // Somebody writes these programs here, and they crash as part of the work.
        What::AppCrash { path, .. } if made_here(path) => return None,
        What::AppCrash { program, module, code, .. } => {
            let how = exit_code(*code).unwrap_or("crashed");
            (Lane::Program, program.clone(), format!("{how}, in {module}"))
        }
        What::AppHang { program } => (Lane::Program, program.clone(), text("stopped responding")),
        What::ServiceFailed { service, at_start, .. } => {
            let how = if *at_start { "did not start" } else { "ended by itself" };
            (Lane::Trouble, service.clone(), text(how))
        }
        What::HardwareError { fatal, part, .. } => {
            let part = match part {
                Part::Processor => "The processor",
                Part::Memory => "The memory",
                Part::Bus => "A card or drive",
                Part::Unknown => "The hardware",
            };
            let how =
                if *fatal { "reported an error" } else { "reported an error and corrected it" };
            (Lane::Trouble, text(part), text(how))
        }
        What::GraphicsReset => (Lane::Trouble, text("Graphics card"), text("stopped answering")),
        What::Drive { trouble, .. } => {
            let how = match trouble {
                Trouble::BadBlock => "could not read a place",
                Trouble::Forecast => "expects to fail",
                Trouble::Failed => "reported a fault",
                Trouble::Retried => "had to be asked again",
                Trouble::Vanished => return None,
            };
            (Lane::Trouble, text("A drive"), text(how))
        }
        What::DamagedFiles { volume, .. } => {
            (Lane::Trouble, format!("File system of {volume}"), text("was damaged"))
        }
        What::LowMemory => (Lane::Trouble, text("Memory"), text("ran out")),
        What::Throttled => return None,
        What::TemporaryProfile => {
            (Lane::Trouble, text("Your user profile"), text("could not be loaded"))
        }
        What::PortsUsedUp => (Lane::Trouble, text("Network connections"), text("ran out")),
        What::AddressTaken => {
            (Lane::Trouble, text("Network address"), text("was used by another device too"))
        }
        What::AdapterReset { adapter } => {
            (Lane::Trouble, adapter.clone(), text("had to be started again"))
        }
        What::UpdateInstalled { title } if title.ends_with("(Store app)") => return None,
        What::UpdateInstalled { title } => (Lane::Installed, title.clone(), text("update")),
        What::ProgramInstalled { name } => (Lane::Installed, name.clone(), String::new()),
        What::ProgramRemoved { name } => (Lane::Installed, name.clone(), text("removed")),
        What::DriverInstalled { name, device } => {
            let device = f.devices.iter().flatten().find(|d| d.id.eq_ignore_ascii_case(device));
            let what = device.map_or("driver".into(), |d| format!("driver for {}", d.name));
            (Lane::Installed, name.clone(), what)
        }
        What::DriverAdded { name, .. } => {
            (Lane::Installed, name.clone(), text("driver of a program"))
        }
        What::Started => (Lane::Restart, text("Windows started"), String::new()),
        // These say nothing alone, or come in hundreds.
        What::ShutDown
        | What::BootTook(_)
        | What::NameNotFound
        | What::DriverNotLoaded { .. }
        | What::UpdateFailed { .. } => return None,
    })
}

/// How many days ago something was, by the calendar.
pub fn days_ago(at: i64, now: i64) -> i64 {
    let day = |t| LocalTime::from_filetime(t).map_or(0, |t| t.day_number());
    day(now) - day(at)
}

#[cfg(test)]
mod tests {
    use super::super::facts::testing::*;
    use super::*;
    use crate::model::fix::Action;
    use crate::sys::programs::Program;

    #[test]
    fn everything_is_in_its_lane_and_in_order() {
        let card = healthy().devices.unwrap()[0].id.to_lowercase();
        let mut f = healthy()
            .happened(3, What::BlueScreen { code: 0xD1, params: [0; 4], dump: String::new() })
            .happened(5, What::DriverInstalled { name: "NVIDIA, version 1".into(), device: card })
            .happened(
                4,
                What::UpdateInstalled { title: "Update for Microsoft Defender Antivirus".into() },
            )
            .happened(4, What::NameNotFound)
            .happened(
                2,
                What::AppCrash {
                    program: "mine.exe".into(),
                    module: String::new(),
                    code: 0xC000_0409,
                    path: r"C:\code\target\debug\mine.exe".into(),
                },
            );
        f.programs.push(Program { name: "Game".into(), installed: ago(6), ..Program::default() });
        let done = Change { at: ago(1), action: Action::Trim(true), undone: false };
        let marks = marks(&f, &[done]);
        let lanes: Vec<Lane> = marks.iter().map(|m| m.lane).collect();
        assert_eq!(
            lanes,
            [Lane::Installed, Lane::Installed, Lane::Crash, Lane::Restart, Lane::Yours]
        );
        assert_eq!(marks[1].detail, "driver for Contoso GPU");
        assert_eq!(marks[2].title, "DRIVER_IRQL_NOT_LESS_OR_EQUAL");
        assert_eq!(marks[4].title, "TRIM is on");
    }

    #[test]
    fn a_program_is_not_listed_twice() {
        let mut f = healthy().happened(6, What::ProgramInstalled { name: "Game".into() });
        f.programs.push(Program { name: "Game".into(), installed: ago(6), ..Program::default() });
        let games = marks(&f, &[]).into_iter().filter(|m| m.title == "Game").count();
        assert_eq!(games, 1);
    }

    #[test]
    fn days_are_those_of_the_calendar() {
        let now = crate::sys::from_local(2026, 12, 23, 0, 10).unwrap();
        let before = crate::sys::from_local(2026, 12, 22, 23, 50).unwrap();
        assert_eq!(days_ago(before, now), 1, "twenty minutes, but another day");
        assert_eq!(days_ago(now, now), 0);
    }
}
