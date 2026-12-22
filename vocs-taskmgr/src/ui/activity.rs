//! What started, ended, crashed or froze while the app was running.

use super::list::{Item, List, Look, MenuAt};
use super::table::{Cell, Col};
use super::theme::{Palette, glyph};
use super::widgets::{self, search_box, segmented};
use super::{Go, Shell, dialogs::entry};
use crate::model::events::{Event, EventKind, is_crash};
use crate::model::format::{count, duration, exit_code};
use crate::sys::LocalTime;
use crate::sys::actions;
use crate::sys::services::ServiceState;
use eframe::egui::{Id, RichText, Ui};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Show {
    All,
    Problems,
    Started,
    Ended,
    Services,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum EventCol {
    Time,
    What,
    Name,
    Pid,
    Lasted,
    Result,
    Parent,
    Command,
}

fn what(kind: &EventKind) -> &'static str {
    match kind {
        EventKind::Started => "Started",
        EventKind::Exited { code: Some(c), .. } if is_crash(*c) => "Crashed",
        EventKind::Exited { .. } => "Ended",
        EventKind::Froze => "Stopped responding",
        EventKind::Recovered { .. } => "Responds again",
        EventKind::Service(s) => match s {
            ServiceState::Running => "Service started",
            ServiceState::Stopped => "Service stopped",
            ServiceState::Paused => "Service paused",
            ServiceState::Starting => "Service starting",
            ServiceState::Stopping => "Service stopping",
        },
    }
}

/// What the exit code means.
fn result(kind: &EventKind) -> Cow<'static, str> {
    match kind {
        EventKind::Exited { code: None, .. } => "Not known (needs administrator)".into(),
        EventKind::Exited { code: Some(0), .. } => "OK".into(),
        EventKind::Exited { code: Some(c), .. } => match exit_code(*c) {
            Some(text) => {
                let mut letters = text.chars();
                let first = letters.next().map(|f| f.to_ascii_uppercase());
                first.into_iter().chain(letters).collect::<String>().into()
            }
            None if *c < 10_000 => format!("Code {c}").into(),
            None => format!("Code {c} (0x{c:08X})").into(),
        },
        _ => "".into(),
    }
}

impl Item<EventCol> for Event {
    fn key(&self) -> u64 {
        self.seq
    }

    fn text(&self, c: EventCol) -> Cow<'_, str> {
        let service = matches!(self.kind, EventKind::Service(_));
        match c {
            EventCol::Time => {
                LocalTime::from_filetime(self.at).map(|t| t.clock()).unwrap_or_default().into()
            }
            EventCol::What => what(&self.kind).into(),
            EventCol::Name => (&*self.name).into(),
            EventCol::Pid if self.key.pid == 0 => "".into(),
            EventCol::Pid => self.key.pid.to_string().into(),
            EventCol::Lasted => match self.kind {
                EventKind::Exited { seconds, .. } | EventKind::Recovered { seconds }
                    if seconds < 1.0 =>
                {
                    format!("{:.0} ms", seconds * 1000.0).into()
                }
                EventKind::Exited { seconds, .. } | EventKind::Recovered { seconds } => {
                    duration(seconds).into()
                }
                _ => "".into(),
            },
            EventCol::Result => result(&self.kind),
            EventCol::Parent => self.parent.as_deref().unwrap_or("").into(),
            EventCol::Command if service => "".into(),
            EventCol::Command => self.command.as_deref().unwrap_or("").into(),
        }
    }

    fn number(&self, c: EventCol) -> Option<f64> {
        match c {
            EventCol::Time => Some(self.seq as f64),
            EventCol::Pid => Some(self.key.pid as f64),
            EventCol::Lasted => Some(match self.kind {
                EventKind::Exited { seconds, .. } | EventKind::Recovered { seconds } => seconds,
                _ => -1.0,
            }),
            _ => None,
        }
    }

    fn paint(&self, cell: &Cell<'_>, c: EventCol, look: &mut Look<'_>) -> bool {
        let p = cell.p;
        match c {
            EventCol::What => {
                let (glyph, color) = match self.kind {
                    EventKind::Started | EventKind::Service(ServiceState::Running) => {
                        (glyph::PLAY, p.good)
                    }
                    EventKind::Recovered { .. } => (glyph::CHECK, p.good),
                    _ if self.kind.is_problem() => (glyph::WARNING, p.serious),
                    _ => (glyph::STOP, p.dim),
                };
                cell.status(glyph, color, what(&self.kind));
            }
            EventCol::Name => {
                // Still running, or a program seen before: then its icon is known.
                look.process(cell, self.key.pid, &self.name);
            }
            EventCol::Result if self.kind.is_problem() => {
                cell.text(&self.text(c));
            }
            _ => {
                cell.dim(&self.text(c));
            }
        }
        false
    }
}

pub struct Activity {
    show: Show,
    list: List<EventCol>,
    rows: Vec<Event>,
    made: Option<(u64, Show)>,
    menu: MenuAt,
    chosen: Option<Event>,
}

impl Default for Activity {
    fn default() -> Self {
        let columns = vec![
            Col::new(EventCol::Time, "Time", 76.0),
            Col::new(EventCol::What, "What", 170.0),
            Col::new(EventCol::Name, "Name", 220.0),
            Col::new(EventCol::Pid, "PID", 66.0).number(),
            Col::new(EventCol::Lasted, "Ran for", 96.0).number(),
            Col::new(EventCol::Result, "Result", 200.0).help("What its exit code means"),
            Col::new(EventCol::Parent, "Started by", 140.0),
            Col::new(EventCol::Command, "Command line", 620.0),
        ];
        Self {
            show: Show::All,
            list: List::new("activity", columns, EventCol::Time, true),
            rows: Vec::new(),
            made: None,
            menu: MenuAt::default(),
            chosen: None,
        }
    }
}

impl Activity {
    pub const SEARCH: &str = "activity search";

    pub fn search(&mut self) -> &mut String {
        &mut self.list.search
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let p = Palette::of(ui.visuals());
        widgets::toolbar(ui, |ui| {
            let id = Id::unique(Self::SEARCH);
            search_box(ui, id, &mut self.list.search, "Search activity", 280.0);
            let options = [
                (Show::All, "All", ""),
                (Show::Problems, "Problems", "Crashes and programs that stopped responding"),
                (Show::Started, "Started", ""),
                (Show::Ended, "Ended", ""),
                (Show::Services, "Services", ""),
            ];
            segmented(ui, &mut self.show, &options);
            if ui.button("Clear").clicked() {
                shell.engine.events().clear();
            }
            let text = format!("{} shown", count(self.list.matches() as u64));
            ui.label(RichText::new(text).color(p.dim));
        });
        let revision = {
            let log = shell.engine.events();
            let now = (log.revision(), self.show);
            if self.made != Some(now) {
                let wanted = |e: &&Event| match self.show {
                    Show::All => true,
                    Show::Problems => e.kind.is_problem(),
                    Show::Started => e.kind == EventKind::Started,
                    Show::Ended => matches!(e.kind, EventKind::Exited { .. }),
                    Show::Services => matches!(e.kind, EventKind::Service(_)),
                };
                self.rows = log.items.iter().filter(wanted).cloned().collect();
                self.made = Some(now);
            }
            now.0
        };
        if self.rows.is_empty() {
            let (title, text) = match self.show {
                Show::Problems => ("No problems", "Nothing crashed or froze so far."),
                _ => ("Nothing yet", "Programs show up here as they start and end."),
            };
            return widgets::empty(ui, glyph::ACTIVITY, title, text);
        }
        let version = revision * 8 + self.show as u64;
        let out = self.list.show(ui, &self.rows, version, &mut shell.look());
        if let Some(i) = out.opened {
            open(shell, &self.rows[i]);
        }
        if let Some((i, at)) = out.menu {
            self.chosen = Some(self.rows[i].clone());
            self.menu.open(at);
        }
        let Some(e) = &self.chosen else { return };
        self.menu.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if entry(ui, glyph::PROCESSES, "Show in Processes").clicked() {
                open(shell, e);
            }
            let command = e.command.as_deref().unwrap_or("");
            if !command.is_empty() {
                if entry(ui, glyph::COPY, "Copy command line").clicked() {
                    ui.ctx().copy_text(command.to_owned());
                }
                if entry(ui, glyph::REFRESH, "Run it again").clicked() {
                    match actions::start(command, false) {
                        Ok(message) => shell.jobs.good(message),
                        Err(e) => shell.jobs.problem(e.message),
                    }
                }
            }
            if entry(ui, glyph::SEARCH, "Search online").clicked() {
                actions::search_online(&e.name);
            }
        });
    }
}

fn open(shell: &mut Shell, e: &Event) {
    let s = &shell.snapshot;
    // Services are not logged with a start time, so go by the ID alone.
    let found = s.get(e.key).or_else(|| s.by_pid(e.key.pid).filter(|_| e.key.start == 0));
    match found.filter(|p| p.key.pid != 0) {
        Some(p) => shell.go = Some(Go::Process(p.key)),
        None => shell.go = Some(Go::Search(format!("name:{}", e.name))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_read_like_sentences() {
        let ended = |code| EventKind::Exited { code, seconds: 1.0 };
        assert_eq!(result(&ended(Some(0))), "OK");
        assert_eq!(result(&ended(Some(1))), "Code 1");
        assert_eq!(result(&ended(Some(0xC000_0005))), "Crashed: invalid memory access");
        assert_eq!(result(&ended(Some(0xFFFF_FFFF))), "Code 4294967295 (0xFFFFFFFF)");
        assert_eq!(what(&ended(Some(0xC000_0005))), "Crashed");
        assert_eq!(what(&ended(Some(0xC000_013A))), "Ended", "Ctrl+C is not a crash");
        assert_eq!(result(&EventKind::Started), "");
    }
}
