//! Windows services: what they are for, whether they run, and starting or stopping them.

use super::list::{Item, List, Look, MenuAt};
use super::table::{Cell, Col};
use super::theme::{Palette, glyph};
use super::widgets::{self, icon_button, search_box, segmented};
use super::{Go, Shell, dialogs::entry};
use crate::model::format::count;
use crate::sys::actions::{self, Action, ServiceOp};
use crate::sys::services::{Service, ServiceState, StartType};
use eframe::egui::{Id, RichText, Ui};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Show {
    All,
    Running,
    Stopped,
    Added,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum ServiceCol {
    Display,
    State,
    Start,
    Pid,
    Name,
    Account,
    Description,
}

impl Item<ServiceCol> for Service {
    fn key(&self) -> u64 {
        Id::unique((&self.name, "service")).value()
    }

    fn text(&self, c: ServiceCol) -> Cow<'_, str> {
        match c {
            ServiceCol::Display => (&*self.display).into(),
            ServiceCol::State => self.state.label().into(),
            ServiceCol::Start => self.config.start.label().into(),
            ServiceCol::Pid if self.pid == 0 => "".into(),
            ServiceCol::Pid => self.pid.to_string().into(),
            ServiceCol::Name => (&*self.name).into(),
            ServiceCol::Account => (&*self.config.account).into(),
            ServiceCol::Description => (&*self.config.description).into(),
        }
    }

    fn number(&self, c: ServiceCol) -> Option<f64> {
        (c == ServiceCol::Pid).then_some(self.pid as f64)
    }

    fn paint(&self, cell: &Cell<'_>, c: ServiceCol, _: &mut Look<'_>) -> bool {
        let text = self.text(c);
        match c {
            ServiceCol::State => {
                let (glyph, color) = match self.state {
                    ServiceState::Running => (glyph::PLAY, cell.p.good),
                    ServiceState::Stopped if self.should_run() => (glyph::WARNING, cell.p.warning),
                    ServiceState::Stopped => (glyph::STOP, cell.p.faint),
                    _ => (glyph::REFRESH, cell.p.warning),
                };
                cell.status(glyph, color, &text);
            }
            ServiceCol::Display => {
                cell.text(&text);
            }
            _ => {
                cell.dim(&text);
            }
        }
        false
    }
}

impl Service {
    /// Set to start with Windows. Delayed and triggered ones may rightly be stopped, so only the
    /// plain kind counts.
    fn should_run(&self) -> bool {
        self.config.start == StartType::Automatic
    }

    /// Not part of Windows itself.
    fn added(&self) -> bool {
        let command = self.config.command.to_lowercase();
        let command = command.trim_start_matches('"');
        let inside = ["c:\\windows\\", "%systemroot%", "\\systemroot", "system32\\"];
        !command.is_empty() && !inside.iter().any(|w| command.starts_with(w))
    }
}

pub struct Services {
    show: Show,
    list: List<ServiceCol>,
    rows: Vec<Service>,
    made: Option<(u64, Show)>,
    menu: MenuAt,
    chosen: Option<Service>,
}

impl Default for Services {
    fn default() -> Self {
        let columns = vec![
            Col::new(ServiceCol::Display, "Name", 290.0),
            Col::new(ServiceCol::State, "State", 110.0),
            Col::new(ServiceCol::Start, "Starts", 140.0)
                .help("Whether Windows starts it by itself"),
            Col::new(ServiceCol::Pid, "PID", 70.0).number(),
            Col::new(ServiceCol::Name, "Short name", 180.0),
            Col::new(ServiceCol::Account, "Account", 170.0),
            Col::new(ServiceCol::Description, "What it does", 620.0),
        ];
        Self {
            show: Show::All,
            list: List::new("services", columns, ServiceCol::Display, false),
            rows: Vec::new(),
            made: None,
            menu: MenuAt::default(),
            chosen: None,
        }
    }
}

impl Services {
    pub const SEARCH: &str = "service search";

    pub fn search(&mut self) -> &mut String {
        &mut self.list.search
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let p = Palette::of(ui.visuals());
        let s = shell.snapshot.clone();
        widgets::toolbar(ui, |ui| {
            let id = Id::unique(Self::SEARCH);
            search_box(ui, id, &mut self.list.search, "Search services", 280.0);
            let options = [
                (Show::All, "All", ""),
                (Show::Running, "Running", ""),
                (Show::Stopped, "Stopped", ""),
                (Show::Added, "Not from Windows", "Installed by other programs"),
            ];
            segmented(ui, &mut self.show, &options);
            if icon_button(ui, glyph::OPEN, "Open the Windows services console").clicked() {
                actions::open("services.msc");
            }
            let text = format!("{} shown", count(self.list.matches() as u64));
            ui.label(RichText::new(text).color(p.dim));
        });
        // The list is replaced every few seconds, not with every picture.
        let version = std::sync::Arc::as_ptr(&s.services) as u64;
        if self.made != Some((version, self.show)) {
            let wanted = |x: &&Service| match self.show {
                Show::All => true,
                Show::Running => x.state == ServiceState::Running,
                Show::Stopped => x.state == ServiceState::Stopped,
                Show::Added => x.added(),
            };
            self.rows = s.services.iter().filter(wanted).cloned().collect();
            self.made = Some((version, self.show));
        }
        let seen = version ^ self.show as u64;
        let out = self.list.show(ui, &self.rows, seen, &mut shell.look());
        if let Some(p) = out.opened.and_then(|i| s.by_pid(self.rows[i].pid)) {
            shell.go = Some(Go::Process(p.key));
        }
        if let Some((i, at)) = out.menu {
            self.chosen = Some(self.rows[i].clone());
            self.menu.open(at);
        }
        let Some(chosen) = &self.chosen else { return };
        self.menu.show(ui, |ui| menu(ui, shell, chosen));
    }
}

fn menu(ui: &mut Ui, shell: &mut Shell, x: &Service) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut run = |op| shell.jobs.run(&*x.display, Action::Service(x.name.to_string(), op));
    if x.state == ServiceState::Stopped {
        if entry(ui, glyph::PLAY, "Start").clicked() {
            run(ServiceOp::Start);
        }
    } else {
        if entry(ui, glyph::STOP, "Stop").clicked() {
            run(ServiceOp::Stop);
        }
        if entry(ui, glyph::REFRESH, "Restart").clicked() {
            run(ServiceOp::Restart);
        }
    }
    ui.separator();
    if let Some(p) = shell.snapshot.by_pid(x.pid).filter(|_| x.pid != 0)
        && entry(ui, glyph::PROCESSES, "Show its process").clicked()
    {
        shell.go = Some(Go::Process(p.key));
    }
    if entry(ui, glyph::COPY, "Copy short name").clicked() {
        ui.ctx().copy_text(x.name.to_string());
    }
    if entry(ui, glyph::COPY, "Copy command").clicked() {
        ui.ctx().copy_text(x.config.command.to_string());
    }
    if entry(ui, glyph::SEARCH, "Search online").clicked() {
        actions::search_online(&format!("{} service", x.name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::services::ServiceConfig;
    use std::sync::Arc;

    #[test]
    fn tells_windows_services_from_added_ones() {
        let service = |command: &str| Service {
            name: "x".into(),
            display: "X".into(),
            state: ServiceState::Stopped,
            pid: 0,
            config: Arc::new(ServiceConfig { command: command.into(), ..Default::default() }),
        };
        assert!(!service(r"C:\WINDOWS\system32\svchost.exe -k netsvcs").added());
        assert!(!service(r#""C:\Windows\servicing\TrustedInstaller.exe""#).added());
        assert!(!service(r"\SystemRoot\System32\drivers\x.sys").added());
        assert!(service(r#""C:\Program Files\Docker\com.docker.service""#).added());
    }
}
