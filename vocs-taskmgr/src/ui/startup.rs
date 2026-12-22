//! What starts with Windows, from every place Windows looks.

use super::jobs::Fetch;
use super::list::{Item, List, Look, MenuAt};
use super::table::{Cell, Col};
use super::theme::{Palette, glyph};
use super::widgets::{self, icon_button, paint_switch, search_box, segmented};
use super::{Shell, dialogs::entry};
use crate::model::format::{bytes, plural};
use crate::model::snapshot::Snapshot;
use crate::sys::actions::{self, Action};
use crate::sys::startup::{self, StartupEntry};
use eframe::egui::{Id, Rect, RichText, Ui, vec2};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum StartCol {
    On,
    Name,
    Publisher,
    Now,
    Source,
    Command,
}

struct StartRow {
    entry: StartupEntry,
    path: Option<Arc<str>>,
    publisher: Arc<str>,
    /// What it uses at the moment. `None` when it is not running.
    memory: Option<u64>,
}

impl Item<StartCol> for StartRow {
    fn key(&self) -> u64 {
        Id::unique((self.entry.source as u8, &self.entry.id)).value()
    }

    fn text(&self, c: StartCol) -> Cow<'_, str> {
        let e = &self.entry;
        match c {
            StartCol::On => if e.enabled { "On" } else { "Off" }.into(),
            StartCol::Name => e.name.as_str().into(),
            StartCol::Publisher if e.missing => "Program is gone".into(),
            StartCol::Publisher => (&*self.publisher).into(),
            StartCol::Now => self.memory.map(bytes).unwrap_or_default().into(),
            StartCol::Source => e.source.label().into(),
            StartCol::Command => e.command.as_str().into(),
        }
    }

    fn number(&self, c: StartCol) -> Option<f64> {
        (c == StartCol::Now).then(|| self.memory.unwrap_or(0) as f64)
    }

    fn paint(&self, cell: &Cell<'_>, c: StartCol, look: &mut Look<'_>) -> bool {
        let e = &self.entry;
        match c {
            StartCol::On => {
                let at = cell.inner();
                let size = vec2(30.0, 16.0);
                let rect = Rect::from_min_size(at.left_center() - vec2(0.0, 8.0), size);
                let name = format!("Start {} with Windows", e.name);
                return paint_switch(cell.ui, rect, cell.id, e.enabled, &name).clicked();
            }
            StartCol::Name => look.program(cell, self.path.as_ref(), &e.name),
            StartCol::Publisher if e.missing => {
                cell.status(glyph::WARNING, cell.p.warning, "Program is gone");
            }
            StartCol::Now => {
                cell.text(&self.text(c));
            }
            _ => {
                cell.dim(&self.text(c));
            }
        }
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Show {
    Apps,
    On,
    All,
}

pub struct Startup {
    show: Show,
    list: List<StartCol>,
    found: Fetch<Vec<StartupEntry>>,
    rows: Vec<StartRow>,
    version: u64,
    /// Actions finished when this was loaded, to notice a change made from here.
    changes: u64,
    /// Publishers still being read.
    waiting: bool,
    /// The picture that the memory column was worked out from.
    seen: u64,
    menu: MenuAt,
    chosen: Option<StartupEntry>,
}

impl Default for Startup {
    fn default() -> Self {
        let columns = vec![
            Col::new(StartCol::On, "On", 56.0),
            Col::new(StartCol::Name, "Name", 260.0),
            Col::new(StartCol::Publisher, "Publisher", 180.0),
            Col::new(StartCol::Now, "Memory now", 96.0)
                .number()
                .help("What it uses right now, with all its processes. Empty when not running"),
            Col::new(StartCol::Source, "Started from", 190.0),
            Col::new(StartCol::Command, "Command", 680.0),
        ];
        Self {
            show: Show::Apps,
            list: List::new("startup", columns, StartCol::Name, false),
            found: Fetch::default(),
            rows: Vec::new(),
            version: 0,
            changes: 0,
            waiting: false,
            seen: 0,
            menu: MenuAt::default(),
            chosen: None,
        }
    }
}

/// Windows' own scheduled tasks are plumbing that nobody should switch off by accident.
fn is_plumbing(e: &StartupEntry) -> bool {
    e.source == startup::Source::Task && e.id.to_lowercase().starts_with(r"\microsoft\")
}

impl Startup {
    pub const SEARCH: &str = "startup search";

    pub fn search(&mut self) -> &mut String {
        &mut self.list.search
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let p = Palette::of(ui.visuals());
        if self.found.value.is_none() && !self.found.busy() || self.changes != shell.changes {
            self.changes = shell.changes;
            self.found.start(ui.ctx(), startup::list);
        }
        let mut refresh = self.found.poll();
        widgets::toolbar(ui, |ui| {
            let id = Id::unique(Self::SEARCH);
            search_box(ui, id, &mut self.list.search, "Search startup programs", 280.0);
            let options = [
                (Show::Apps, "Programs", "Everything that is not part of Windows"),
                (Show::On, "Switched on", ""),
                (Show::All, "All", "Also Windows' own scheduled tasks"),
            ];
            refresh |= segmented(ui, &mut self.show, &options);
            if icon_button(ui, glyph::REFRESH, "Look again").clicked() {
                self.found.start(ui.ctx(), startup::list);
            }
            let on = self.rows.iter().filter(|r| r.entry.enabled);
            let now: u64 = on.clone().filter_map(|r| r.memory).sum();
            let text = format!(
                "{}, {} on, using {} right now",
                plural(self.rows.len(), "entry", "entries"),
                on.count(),
                bytes(now)
            );
            ui.label(RichText::new(text).color(p.dim));
        });
        if refresh || self.waiting || self.seen != shell.snapshot.seq {
            self.fill(shell);
        }
        if self.found.value.is_none() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| ui.spinner());
            return;
        }
        let out = self.list.show(ui, &self.rows, self.version, &mut shell.look());
        if let Some((i, _)) = out.pressed {
            toggle(shell, &self.rows[i].entry);
        }
        if let Some((i, at)) = out.menu {
            self.chosen = Some(self.rows[i].entry.clone());
            self.menu.open(at);
        }
        let Some(e) = &self.chosen else { return };
        self.menu.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let text = if e.enabled { "Don't start with Windows" } else { "Start with Windows" };
            if entry(ui, glyph::STARTUP, text).clicked() {
                toggle(shell, e);
            }
            if let Some(exe) = e.exe.as_ref().filter(|_| !e.missing) {
                if entry(ui, glyph::FOLDER, "Show program file").clicked() {
                    actions::show_in_explorer(&exe.to_string_lossy());
                }
                if entry(ui, glyph::PLAY, "Start it now").clicked() {
                    match actions::start(&e.command, false) {
                        Ok(message) => shell.jobs.good(message),
                        Err(e) => shell.jobs.problem(e.message),
                    }
                }
            }
            if entry(ui, glyph::COPY, "Copy command").clicked() {
                ui.ctx().copy_text(e.command.clone());
            }
            if entry(ui, glyph::SEARCH, "Search online").clicked() {
                actions::search_online(&e.name);
            }
        });
    }

    fn fill(&mut self, shell: &Shell) {
        let Some(found) = &self.found.value else { return };
        self.waiting = false;
        self.seen = shell.snapshot.seq;
        let running = Running::of(&shell.snapshot);
        let mut rows = Vec::with_capacity(found.len());
        for e in found {
            let shown = match self.show {
                Show::Apps => !is_plumbing(e),
                Show::On => e.enabled && !is_plumbing(e),
                Show::All => true,
            };
            if !shown {
                continue;
            }
            let path: Option<Arc<str>> = e.exe.as_ref().map(|p| p.to_string_lossy().into());
            let version = path.as_ref().filter(|_| !e.missing).map(|path| {
                let known = shell.engine.files.versions.get(path);
                self.waiting |= known.is_none();
                known.flatten()
            });
            let publisher = match &e.publisher {
                Some(known) => known.as_str().into(),
                None => version.flatten().map(|v| v.company.clone()).unwrap_or_default(),
            };
            let memory = path.as_deref().and_then(|path| running.memory(path, &e.command));
            rows.push(StartRow { entry: e.clone(), path, publisher, memory });
        }
        self.rows = rows;
        self.version += 1;
    }
}

/// Running programs by the path of their file.
struct Running<'a>(HashMap<String, Vec<(&'a str, u64)>>);

impl<'a> Running<'a> {
    fn of(s: &'a Snapshot) -> Self {
        let mut all: HashMap<String, Vec<(&str, u64)>> = HashMap::new();
        for p in s.alive() {
            if let Some(path) = &p.info.path {
                let command = p.info.cmdline.as_deref().unwrap_or_default();
                all.entry(path.to_lowercase()).or_default().push((command, p.usage.memory));
            }
        }
        Self(all)
    }

    /// Windows' own programs, such as `rundll32`, run many unrelated things, so there the
    /// arguments have to match too.
    fn memory(&self, path: &str, command: &str) -> Option<u64> {
        let path = path.to_lowercase();
        let windows = std::env::var("SystemRoot").unwrap_or_default().to_lowercase();
        let shared = !windows.is_empty() && path.starts_with(&windows);
        let arguments = command.rsplit_once(".exe").map_or("", |(_, a)| a).trim_matches(['"', ' ']);
        let found = self.0.get(&path)?.iter().filter(|(running, _)| {
            !shared || !arguments.is_empty() && running.ends_with(arguments)
        });
        let memory: Vec<u64> = found.map(|(_, memory)| *memory).collect();
        (!memory.is_empty()).then(|| memory.iter().sum())
    }
}

fn toggle(shell: &mut Shell, e: &StartupEntry) {
    let action = Action::Startup { source: e.source, id: e.id.clone(), enabled: !e.enabled };
    shell.jobs.run(e.name.clone(), action);
}

#[cfg(test)]
impl Startup {
    /// Shows these entries instead of the ones of this PC.
    pub fn given(entries: Vec<StartupEntry>) -> Self {
        let mut page = Self { waiting: true, ..Self::default() };
        page.found.value = Some(entries);
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::snapshot::testing::{proc, snapshot};
    use crate::sys::procinfo::ProcInfo;

    #[test]
    fn counts_what_is_running_now() {
        let running = |pid, path: &str, command: &str, memory| {
            let mut p = proc(pid, 0, "x.exe");
            p.info = Arc::new(ProcInfo {
                path: Some(path.into()),
                cmdline: Some(command.into()),
                ..Default::default()
            });
            p.usage.memory = memory;
            p
        };
        let windows = std::env::var("SystemRoot").unwrap();
        let host = format!(r"{windows}\System32\rundll32.exe");
        let s = snapshot(vec![
            running(1, r"C:\Apps\Chat.exe", "chat", 5),
            running(2, r"C:\Apps\chat.exe", "chat --renderer", 7),
            running(3, &host, &format!("\"{host}\" tray.dll,Run"), 11),
            running(4, &host, &format!("\"{host}\" other.dll,Run"), 13),
        ]);
        let r = Running::of(&s);
        assert_eq!(r.memory(r"c:\apps\CHAT.exe", r"C:\Apps\Chat.exe --hidden"), Some(12));
        assert_eq!(r.memory(&host, &format!("{host} tray.dll,Run")), Some(11));
        assert_eq!(r.memory(&host, &host), None, "no telling which one it is");
        assert_eq!(r.memory(r"C:\Apps\Gone.exe", "gone"), None);
    }
}
