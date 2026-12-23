//! Everything about the selected process, next to the list.

use super::jobs::Fetch;
use super::list::{Item, List, Look, MenuAt};
use super::menu::{self, Target};
use super::processes::Subject;
use super::table::{Cell, Col};
use super::theme::{self, Palette, glyph};
use super::widgets::{self, fact, icon, icon_button, line, named, search_box};
use super::{Go, Shell, chart};
use crate::model::format::{bytes, count, cpu_time, duration, percent, plural, rate};
use crate::model::history::ProcPoint;
use crate::model::snapshot::{Proc, Status, Usage};
use crate::sys::actions::{self, Action, Priority};
use crate::sys::conns::Conn;
use crate::sys::handles::{self, HandleInfo};
use crate::sys::inspect::{self, Module, ThreadInfo};
use crate::sys::process::{ProcKey, thread_state_label};
use crate::sys::signature::Signature;
use crate::sys::{LocalTime, TICKS_PER_SEC};
use eframe::egui::{
    self, Align, Button, CornerRadius, Frame, Id, Label, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Overview,
    Threads,
    Modules,
    Handles,
    Network,
    Environment,
}

impl Tab {
    const ALL: [(Self, &str, &str); 6] = [
        (Self::Overview, "Overview", "What it is and what it costs"),
        (Self::Threads, "Threads", "What each thread is doing"),
        (Self::Modules, "Modules", "Programs and DLLs loaded into it"),
        (Self::Handles, "Handles", "Files, registry keys and more that it has open"),
        (Self::Network, "Network", "Its connections and open ports"),
        (Self::Environment, "Env", "Its environment variables"),
    ];
}

struct ThreadRow {
    info: ThreadInfo,
    /// Share of one processor since the last look.
    load: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum ThreadCol {
    Load,
    Id,
    Name,
    Start,
    State,
    Time,
    Priority,
}

impl Item<ThreadCol> for ThreadRow {
    fn key(&self) -> u64 {
        self.info.raw.tid as u64
    }

    fn text(&self, c: ThreadCol) -> Cow<'_, str> {
        let t = &self.info.raw;
        match c {
            ThreadCol::Load => self.load.map(percent).unwrap_or_default().into(),
            ThreadCol::Id => t.tid.to_string().into(),
            ThreadCol::Name => self.info.description.as_str().into(),
            ThreadCol::Start => self.info.start.as_str().into(),
            ThreadCol::State => thread_state_label(t.state, t.wait_reason).into(),
            ThreadCol::Time => cpu_time(t.kernel_time + t.user_time).into(),
            ThreadCol::Priority => t.priority.to_string().into(),
        }
    }

    fn number(&self, c: ThreadCol) -> Option<f64> {
        let t = &self.info.raw;
        match c {
            ThreadCol::Load => Some(self.load.unwrap_or(0.0) as f64),
            ThreadCol::Id => Some(t.tid as f64),
            ThreadCol::Time => Some((t.kernel_time + t.user_time) as f64),
            ThreadCol::Priority => Some(t.priority as f64),
            _ => None,
        }
    }

    fn paint(&self, cell: &Cell<'_>, c: ThreadCol, _: &mut Look<'_>) -> bool {
        if c == ThreadCol::Load && self.load.is_some_and(|l| l > 0.5) {
            let load = (self.load.unwrap_or(0.0) / 100.0).clamp(0.0, 1.0);
            let tint = cell.p.cpu.gamma_multiply(0.06 + 0.5 * load.sqrt());
            cell.painter.rect_filled(cell.rect.shrink2(vec2(1.0, 4.0)), 5.0, tint);
        }
        cell.text(&self.text(c));
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum ModuleCol {
    Name,
    Size,
    Path,
}

impl Item<ModuleCol> for Module {
    fn key(&self) -> u64 {
        self.base as u64
    }

    fn text(&self, c: ModuleCol) -> Cow<'_, str> {
        match c {
            ModuleCol::Name => self.name.as_str().into(),
            ModuleCol::Size => bytes(self.size as u64).into(),
            ModuleCol::Path => (&*self.path).into(),
        }
    }

    fn number(&self, c: ModuleCol) -> Option<f64> {
        (c == ModuleCol::Size).then_some(self.size as f64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum HandleCol {
    Kind,
    Name,
}

impl Item<HandleCol> for HandleInfo {
    fn key(&self) -> u64 {
        self.value as u64
    }

    fn text(&self, c: HandleCol) -> Cow<'_, str> {
        match c {
            HandleCol::Kind => self.kind.as_str().into(),
            HandleCol::Name if self.name.is_empty() => {
                format!("{} without a name", count(self.count as u64)).into()
            }
            HandleCol::Name => self.name.as_str().into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
enum ConnCol {
    Proto,
    Local,
    Remote,
    State,
}

struct ConnRow(Conn);

impl Item<ConnCol> for ConnRow {
    fn key(&self) -> u64 {
        Id::unique(self.0).value()
    }

    fn text(&self, c: ConnCol) -> Cow<'_, str> {
        match c {
            ConnCol::Proto => self.0.proto.label().into(),
            ConnCol::Local => self.0.local.to_string().into(),
            ConnCol::Remote => self.0.remote.map(|r| r.to_string()).unwrap_or_default().into(),
            ConnCol::State => self.0.state.map_or("", |s| s.label()).into(),
        }
    }
}

struct Variable(String, String);

impl Item<bool> for Variable {
    fn key(&self) -> u64 {
        Id::unique(&self.0).value()
    }

    fn text(&self, value: bool) -> Cow<'_, str> {
        if value { self.1.as_str() } else { self.0.as_str() }.into()
    }
}

type Loaded<T> = Fetch<(ProcKey, Result<T, String>)>;

pub struct Details {
    tab: Tab,
    /// The process everything below was loaded for.
    about: Option<ProcKey>,
    threads: Loaded<Vec<ThreadInfo>>,
    thread_rows: Vec<ThreadRow>,
    /// Processor time of each thread at the last look.
    thread_times: (Option<Instant>, HashMap<u32, i64>),
    modules: Loaded<Vec<Module>>,
    handles: Loaded<Vec<HandleInfo>>,
    environment: Loaded<Vec<Variable>>,
    thread_list: List<ThreadCol>,
    module_list: List<ModuleCol>,
    handle_list: List<HandleCol>,
    conn_list: List<ConnCol>,
    variable_list: List<bool>,
    /// Counts loads, so the lists know when to sort again.
    version: u64,
    menu: MenuAt,
    target: Target,
}

impl Default for Details {
    fn default() -> Self {
        Self {
            tab: Tab::default(),
            about: None,
            threads: Fetch::default(),
            thread_rows: Vec::new(),
            thread_times: (None, HashMap::new()),
            modules: Fetch::default(),
            handles: Fetch::default(),
            environment: Fetch::default(),
            thread_list: List::new(
                "threads",
                vec![
                    Col::new(ThreadCol::Load, "Core %", 60.0)
                        .number()
                        .help("Share of one processor it is using"),
                    Col::new(ThreadCol::Id, "ID", 58.0).number(),
                    Col::new(ThreadCol::Name, "Name", 130.0).help("Set by the program itself"),
                    Col::new(ThreadCol::Start, "Started in", 190.0),
                    Col::new(ThreadCol::State, "State", 130.0),
                    Col::new(ThreadCol::Time, "CPU time", 72.0).number(),
                    Col::new(ThreadCol::Priority, "Priority", 60.0).number(),
                ],
                ThreadCol::Load,
                true,
            ),
            module_list: List::new(
                "modules",
                vec![
                    Col::new(ModuleCol::Name, "Name", 170.0),
                    Col::new(ModuleCol::Size, "Size", 70.0).number(),
                    Col::new(ModuleCol::Path, "Path", 420.0),
                ],
                ModuleCol::Name,
                false,
            ),
            handle_list: List::new(
                "handles",
                vec![
                    Col::new(HandleCol::Kind, "Type", 90.0),
                    Col::new(HandleCol::Name, "Name", 560.0),
                ],
                HandleCol::Kind,
                false,
            ),
            conn_list: List::new(
                "process connections",
                vec![
                    Col::new(ConnCol::Proto, "", 44.0),
                    Col::new(ConnCol::Local, "Local", 140.0),
                    Col::new(ConnCol::Remote, "Remote", 150.0),
                    Col::new(ConnCol::State, "State", 100.0),
                ],
                ConnCol::State,
                true,
            ),
            variable_list: List::new(
                "environment",
                vec![Col::new(false, "Name", 170.0), Col::new(true, "Value", 560.0)],
                false,
                false,
            ),
            version: 0,
            menu: MenuAt::default(),
            target: Target::default(),
        }
    }
}

impl Details {
    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell, subject: &Subject) {
        match subject {
            Subject::Process(key) => {
                let s = shell.snapshot.clone();
                match s.get(*key) {
                    Some(p) => self.process(ui, shell, p),
                    None => widgets::empty(ui, glyph::STOP, "It has ended", ""),
                }
            }
            Subject::Group { label, keys, usage } => self.group(ui, shell, label, keys, usage),
        }
        let target = &self.target;
        self.menu.show(ui, |ui| menu::process(ui, shell, target));
    }

    fn process(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        if self.about != Some(p.key) {
            self.about = Some(p.key);
            self.conn_list.change_source();
            self.threads = Fetch::default();
            self.thread_rows.clear();
            self.thread_times = (None, HashMap::new());
            self.modules = Fetch::default();
            self.handles = Fetch::default();
            self.environment = Fetch::default();
        }
        let margin = Frame::new().inner_margin(Margin { left: 14, right: 10, top: 12, bottom: 0 });
        margin.show(ui, |ui| {
            self.heading(ui, shell, p);
            ui.add_space(6.0);
            self.buttons(ui, shell, p);
            ui.add_space(6.0);
            self.tabs(ui);
        });
        match self.tab {
            Tab::Overview => overview(ui, shell, p),
            Tab::Threads => self.threads(ui, shell, p),
            Tab::Modules => self.modules(ui, shell, p),
            Tab::Handles => self.handles(ui, shell, p),
            Tab::Network => self.network(ui, shell, p),
            Tab::Environment => self.environment(ui, shell, p),
        }
    }

    fn heading(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        let c = Palette::of(ui.visuals());
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
            let ended = p.status == Status::Exited;
            let path = p.info.path.as_ref();
            shell.icons.paint(ui.painter(), rect, &shell.engine.files, path, c, ended);
            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                if icon_button(ui, glyph::CLOSE, "Hide details").clicked() {
                    shell.config.details_open = false;
                }
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let name = RichText::new(&*p.name)
                        .font(egui::FontId::new(theme::size::TITLE, theme::bold()));
                    ui.add(Label::new(name).truncate());
                    let mut about = p.description().to_owned();
                    if !p.company().is_empty() {
                        let gap = if about.is_empty() { "" } else { " · " };
                        about = format!("{about}{gap}{}", p.company());
                    }
                    if about.is_empty() {
                        about = format!("PID {}", p.key.pid);
                    }
                    ui.add(Label::new(RichText::new(about).color(c.dim)).truncate());
                });
            });
        });
    }

    fn buttons(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        let c = Palette::of(ui.visuals());
        if p.status == Status::Exited {
            widgets::status(ui, glyph::STOP, "This process has ended", c.dim);
            return;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let end = Button::new((icon(glyph::STOP).color(c.critical), "End"));
            let end = named(ui.add(end), Role::Button, "End");
            if end.on_hover_text("End this process (Delete)").clicked() {
                shell.end(&[p.key], false);
            }
            if p.is_app() && ui.button("Close window").clicked() {
                shell.jobs.run(&*p.name, Action::Close(p.key));
            }
            if p.status == Status::Suspended {
                if ui.button("Resume").clicked() {
                    shell.jobs.run(&*p.name, Action::Resume(p.key));
                }
            } else if p.key.pid != std::process::id()
                && icon_button(ui, glyph::PAUSE, "Suspend").clicked()
            {
                shell.jobs.run(&*p.name, Action::Suspend(p.key));
            }
            if p.key.pid != std::process::id()
                && icon_button(ui, glyph::REFRESH, "Restart with the same command").clicked()
            {
                shell.jobs.run(&*p.name, Action::Relaunch(p.key));
            }
            if let Some(folder) = p.info.cwd.as_deref()
                && icon_button(ui, glyph::TERMINAL, "Terminal in its working folder").clicked()
                && let Err(e) = actions::open_terminal(folder)
            {
                shell.jobs.problem(e.message);
            }
            if let Some(path) = p.info.path.as_deref()
                && icon_button(ui, glyph::FOLDER, "Show the program file").clicked()
            {
                actions::show_in_explorer(path);
            }
            let more = icon_button(ui, glyph::MORE, "More actions");
            if more.clicked() {
                self.target = Target::new(vec![p.key]);
                self.menu.open(more.rect.left_bottom());
            }
        });
    }

    fn tabs(&mut self, ui: &mut Ui) {
        let c = Palette::of(ui.visuals());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (tab, name, hint) in Tab::ALL {
                let on = self.tab == tab;
                let color = if on { c.text } else { c.dim };
                let text = ui.painter().layout_no_wrap(name.to_owned(), theme::body(), color);
                let size = vec2(text.size().x + 14.0, 28.0);
                let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                r.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, name));
                if r.hovered() || r.has_focus() {
                    ui.painter().rect_filled(rect, 4.0, c.hover);
                }
                let at = rect.center() - text.size() / 2.0;
                ui.painter().galley(at, text, color);
                if on {
                    let under = rect.x_range().shrink(5.0);
                    ui.painter().hline(under, rect.bottom() - 1.0, Stroke::new(2.0, c.accent));
                }
                if r.on_hover_text(hint).clicked() {
                    self.tab = tab;
                }
            }
        });
        let y = ui.min_rect().bottom() - 0.5;
        let across = ui.max_rect().x_range().expand(14.0);
        ui.painter().hline(across, y, Stroke::new(1.0, c.line));
    }

    fn threads(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        let key = p.key;
        self.threads
            .keep_fresh(ui.ctx(), Duration::from_secs(1), move || (key, inspect::threads(key.pid)));
        if self.threads.poll()
            && let Some((k, Ok(list))) = self.threads.value.take()
            && k == key
        {
            self.note_threads(list);
        }
        if let Some((_, Err(e))) = &self.threads.value {
            return refused(ui, e);
        }
        let n = self.thread_rows.len();
        filter(ui, &mut self.thread_list.search, &plural(n, "thread", "threads"));
        let mut look = shell.look();
        self.thread_list.show(ui, &self.thread_rows, self.version, &mut look);
    }

    /// Works out how busy each thread was since the last look.
    fn note_threads(&mut self, list: Vec<ThreadInfo>) {
        let now = Instant::now();
        let passed = self.thread_times.0.map(|t| (now - t).as_secs_f64() * TICKS_PER_SEC);
        let time = |t: &ThreadInfo| t.raw.kernel_time + t.raw.user_time;
        let times: HashMap<u32, i64> = list.iter().map(|t| (t.raw.tid, time(t))).collect();
        self.thread_rows = list
            .into_iter()
            .map(|info| {
                let before = self.thread_times.1.get(&info.raw.tid);
                let load = passed.zip(before).map(|(passed, before)| {
                    ((time(&info) - before).max(0) as f64 / passed * 100.0).min(100.0) as f32
                });
                ThreadRow { info, load }
            })
            .collect();
        self.thread_times = (Some(now), times);
        self.version += 1;
    }

    fn modules(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        let key = p.key;
        self.modules.keep_fresh(ui.ctx(), Duration::MAX, move || (key, inspect::modules(key.pid)));
        self.version += self.modules.poll() as u64;
        let Some(list) = ready(ui, &self.modules, key) else { return };
        filter(ui, &mut self.module_list.search, &plural(list.len(), "module", "modules"));
        let out = self.module_list.show(ui, list, self.version, &mut shell.look());
        if let Some(i) = out.opened {
            actions::show_in_explorer(&list[i].path);
        }
    }

    fn handles(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        let key = p.key;
        self.handles.keep_fresh(ui.ctx(), Duration::from_secs(5), move || {
            (key, handles::list_for(key.pid))
        });
        self.version += self.handles.poll() as u64;
        let Some(list) = ready(ui, &self.handles, key) else { return };
        let named = list.iter().filter(|h| !h.name.is_empty()).count();
        let all = list.iter().map(|h| h.count).sum::<usize>().max(p.usage.handles as usize);
        let text = format!("{} with a name, {} in all", count(named as u64), count(all as u64));
        filter(ui, &mut self.handle_list.search, &text);
        let out = self.handle_list.show(ui, list, self.version, &mut shell.look());
        if let Some(i) = out.opened.filter(|&i| list[i].kind == "File") {
            actions::show_in_explorer(&list[i].name);
        }
    }

    fn network(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        let s = shell.snapshot.clone();
        let list: Vec<ConnRow> =
            s.conns.iter().filter(|c| c.pid == p.key.pid).map(|c| ConnRow(*c)).collect();
        if list.is_empty() {
            return widgets::empty(ui, glyph::NETWORK, "No connections", "");
        }
        let total = p.net_total.map(|n| format!(" · {} since it started", bytes(n)));
        let text = plural(list.len(), "connection", "connections") + &total.unwrap_or_default();
        filter(ui, &mut self.conn_list.search, &text);
        self.conn_list.show(ui, &list, s.seq, &mut shell.look());
    }

    fn environment(&mut self, ui: &mut Ui, shell: &mut Shell, p: &Proc) {
        let key = p.key;
        self.environment.keep_fresh(ui.ctx(), Duration::MAX, move || {
            let list = inspect::environment(key.pid);
            (key, list.map(|l| l.into_iter().map(|(k, v)| Variable(k, v)).collect()))
        });
        self.version += self.environment.poll() as u64;
        let Some(list) = ready(ui, &self.environment, key) else { return };
        filter(ui, &mut self.variable_list.search, &plural(list.len(), "variable", "variables"));
        self.variable_list.show(ui, list, self.version, &mut shell.look());
    }

    fn group(
        &mut self,
        ui: &mut Ui,
        shell: &mut Shell,
        label: &str,
        keys: &[ProcKey],
        usage: &Usage,
    ) {
        self.about = None;
        let c = Palette::of(ui.visuals());
        let s = shell.snapshot.clone();
        let mut procs: Vec<&Proc> = keys.iter().filter_map(|k| s.get(*k)).collect();
        Frame::new().inner_margin(Margin { left: 14, right: 10, top: 12, bottom: 8 }).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                        if icon_button(ui, glyph::CLOSE, "Hide details").clicked() {
                            shell.config.details_open = false;
                        }
                        ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                            let font = egui::FontId::new(theme::size::TITLE, theme::bold());
                            ui.add(Label::new(RichText::new(label).font(font)).truncate());
                            let n = plural(procs.len(), "process", "processes");
                            ui.label(RichText::new(n).color(c.dim));
                        });
                    });
                });
                ui.horizontal(|ui| {
                    let end = Button::new((icon(glyph::STOP).color(c.critical), "End all…"));
                    if named(ui.add(end), Role::Button, "End all…").clicked() {
                        shell.end(keys, false);
                    }
                    let more = icon_button(ui, glyph::MORE, "More actions");
                    if more.clicked() {
                        self.target = Target::new(keys.to_vec());
                        self.menu.open(more.rect.left_bottom());
                    }
                });
            },
        );
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(14, 6)).show(ui, |ui| {
                charts(ui, shell, keys, usage);
                ui.add_space(8.0);
                fact(ui, "Threads", &count(usage.threads as u64));
                fact(ui, "Handles", &count(usage.handles as u64));
                fact(ui, "Committed", &bytes(usage.commit));
                ui.add_space(8.0);
                ui.label(RichText::new("Most memory").font(theme::strong()));
                procs.sort_by_key(|p| std::cmp::Reverse(p.usage.memory));
                for p in procs.iter().take(12) {
                    let hint = crate::model::cells::hint(p);
                    link(ui, shell, p, &format!("{} · {hint}", bytes(p.usage.memory)));
                }
            });
        });
    }
}

fn refused(ui: &mut Ui, why: &str) {
    widgets::empty(ui, glyph::LOCK, "Windows keeps this private", why);
}

/// The loaded list for this process, or a note about why there is none yet.
fn ready<'a, T: Send + 'static>(
    ui: &mut Ui,
    loaded: &'a Loaded<Vec<T>>,
    key: ProcKey,
) -> Option<&'a Vec<T>> {
    match &loaded.value {
        Some((k, Ok(list))) if *k == key => return Some(list),
        Some((k, Err(e))) if *k == key => refused(ui, e),
        _ => {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.spinner());
        }
    }
    None
}

fn filter(ui: &mut Ui, search: &mut String, count: &str) {
    let c = Palette::of(ui.visuals());
    Frame::new().inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.horizontal(|ui| {
            search_box(ui, Id::unique("details search"), search, "Filter", 170.0);
            ui.add(Label::new(RichText::new(count).color(c.dim)).truncate());
        });
    });
}

/// A process as a clickable line.
fn link(ui: &mut Ui, shell: &mut Shell, p: &Proc, note: &str) {
    let c = Palette::of(ui.visuals());
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Link, true, &*p.name));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect.expand2(vec2(4.0, 0.0)), 4.0, c.hover);
    }
    let place = Rect::from_min_size(pos2(rect.left(), rect.center().y - 8.0), vec2(16.0, 16.0));
    let path = p.info.path.as_ref();
    shell.icons.paint(ui.painter(), place, &shell.engine.files, path, c, false);
    let rest = rect.with_min_x(rect.left() + 23.0);
    let end = line(ui.painter(), rest, &p.name, theme::body(), c.text, false);
    line(ui.painter(), rest.with_min_x(end + 8.0), note, theme::body(), c.dim, false);
    if r.clicked() {
        shell.go = Some(Go::Process(p.key));
    }
}

/// Four small graphs of the last few minutes, added up over `keys`.
fn charts(ui: &mut Ui, shell: &Shell, keys: &[ProcKey], u: &Usage) {
    let c = Palette::of(ui.visuals());
    let history = shell.engine.history();
    let mut sums: Vec<ProcPoint> = Vec::new();
    for h in keys.iter().filter_map(|k| history.procs.get(k)) {
        for (i, x) in h.points.iter().rev().enumerate() {
            if i == sums.len() {
                sums.push(ProcPoint::default());
            }
            let to = &mut sums[i];
            to.cpu += x.cpu;
            to.memory += x.memory;
            to.disk += x.disk;
            to.net += x.net;
            to.gpu += x.gpu;
        }
    }
    drop(history);
    let or_zero = |text: String, zero: &str| if text.is_empty() { zero.to_owned() } else { text };
    let net = u.net.map_or("needs admin".into(), |n| or_zero(rate(n), "0"));
    type Pick = fn(&ProcPoint) -> f32;
    let logical = shell.engine.machine.logical() as f32;
    let tiles: [(&str, String, egui::Color32, Pick, f32); 4] = [
        ("CPU", or_zero(percent(u.cpu_smooth), "0") + "%", c.cpu, |x| x.cpu, 200.0 / logical),
        ("Memory", bytes(u.memory), c.memory, |x| x.memory, 1e6),
        ("Disk", or_zero(rate(u.disk()), "0"), c.disk, |x| x.disk, 1e5),
        if u.gpu > 0.0 || sums.iter().any(|x| x.gpu > 0.0) {
            ("GPU", or_zero(percent(u.gpu), "0") + "%", c.gpu, |x| x.gpu, 5.0)
        } else {
            ("Network", net, c.network, |x| x.net, 1e4)
        },
    ];
    let gap = 8.0;
    let width = (ui.available_width() - gap) / 2.0;
    for pair in tiles.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (name, value, color, pick, least) in pair {
                let (rect, r) = ui.allocate_exact_size(vec2(width, 58.0), Sense::hover());
                r.widget_info(|| WidgetInfo::labeled(Role::Image, true, format!("{name} {value}")));
                ui.painter().rect_filled(rect, CornerRadius::same(6), c.page);
                let top = sums.iter().map(pick).fold(*least, f32::max) * 1.05;
                let plot = rect.with_min_y(rect.top() + 20.0).shrink(1.0);
                let painter = ui.painter_at(rect);
                let values = sums.iter().rev().map(pick);
                chart::sparkline(&painter, plot, values, sums.len().max(60), top, *color);
                let text = rect.with_max_y(rect.top() + 20.0).shrink2(vec2(7.0, 0.0));
                line(&painter, text, name, theme::small(), c.dim, false);
                line(&painter, text, value, theme::strong(), c.text, true);
            }
        });
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).font(theme::strong()));
    ui.add_space(1.0);
}

/// Long text in a box of its own, with a copy button.
fn quote(ui: &mut Ui, title: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let c = Palette::of(ui.visuals());
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(theme::strong()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon_button(ui, glyph::COPY, &format!("Copy {}", title.to_lowercase())).clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
        });
    });
    Frame::new().fill(c.page).corner_radius(CornerRadius::same(6)).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // A browser's command line can fill the screen. The copy button has all of it.
        let shown: String = text.chars().take(900).collect();
        let shown = if shown.len() < text.len() { shown + "…" } else { shown };
        ui.add(Label::new(RichText::new(shown).monospace()).wrap());
    });
}

fn overview(ui: &mut Ui, shell: &mut Shell, p: &Proc) {
    let c = Palette::of(ui.visuals());
    let s = shell.snapshot.clone();
    ScrollArea::vertical().id_salt("overview").auto_shrink(false).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            charts(ui, shell, &[p.key], &p.usage);
            ui.add_space(6.0);
            fact(ui, "Process ID", &p.key.pid.to_string());
            if let Some(started) = LocalTime::from_filetime(p.key.start) {
                let age = duration(p.age(s.at));
                fact(ui, "Started", &format!("{} ({age} ago)", started.full()));
            }
            fact(ui, "CPU time", &cpu_time(p.cpu_time));
            fact(ui, "Status", p.status.label());
            fact(ui, "User", &user(p));
            signature(ui, shell, p);
            if let Some(v) = &p.version {
                fact(ui, "Version", &v.version);
                if v.product != v.description {
                    fact(ui, "Product", &v.product);
                }
            }
            fact(ui, "Window", &p.titles.join("\n"));
            fact(ui, "Services", &p.services.join("\n"));
            fact(ui, "Package", p.info.package.as_deref().unwrap_or(""));
            fact(ui, "Priority", Priority::from_base(p.base_priority));
            fact(ui, "Type", p.info.arch.label());
            ports(ui, p, c);

            quote(ui, "Command line", p.info.cmdline.as_deref().unwrap_or(""));
            quote(ui, "Working folder", p.info.cwd.as_deref().unwrap_or(""));
            quote(ui, "Program", p.info.path.as_deref().unwrap_or(""));
            if p.info.restricted && !shell.engine.machine.elevated {
                ui.add_space(6.0);
                let text = "Windows hides the rest unless this app runs as administrator.";
                ui.label(RichText::new(text).color(c.dim));
            }

            section(ui, "Memory");
            fact(ui, "Only its own", &bytes(p.usage.memory));
            fact(ui, "With shared", &bytes(p.ws));
            fact(ui, "Most so far", &bytes(p.ws_peak));
            let committed = format!("{} (most: {})", bytes(p.usage.commit), bytes(p.commit_peak));
            fact(ui, "Committed", &committed);
            let kernel = format!("{} paged, {} fixed", bytes(p.paged_pool), bytes(p.nonpaged_pool));
            fact(ui, "In the kernel", &kernel);
            if p.usage.gpu_memory + p.gpu_shared > 0 {
                let shared = bytes(p.gpu_shared);
                fact(ui, "Graphics", &format!("{} + {shared} shared", bytes(p.usage.gpu_memory)));
            }

            section(ui, "Activity");
            fact(ui, "Read", &format!("{} in all", bytes(p.read_total)));
            fact(ui, "Written", &format!("{} in all", bytes(p.write_total)));
            if let Some(n) = p.net_total {
                fact(ui, "Network", &format!("{} in all", bytes(n)));
            }
            fact(ui, "Threads", &count(p.usage.threads as u64));
            fact(ui, "Handles", &count(p.usage.handles as u64));
            fact(ui, "Switches", &format!("{} per second", count(p.context_switches as u64)));
            fact(ui, "Page faults", &faults(p));

            relatives(ui, shell, p);
            ui.add_space(12.0);
        });
    });
}

fn user(p: &Proc) -> String {
    let who = p.info.user.as_deref().unwrap_or("");
    let rights = match p.info.elevated {
        Some(true) => "administrator rights",
        _ => match p.info.integrity.label() {
            "Low" | "Untrusted" => "sandboxed",
            _ => "",
        },
    };
    match (who, rights) {
        ("", r) => r.to_owned(),
        (w, "") => w.to_owned(),
        (w, r) => format!("{w} · {r}"),
    }
}

fn faults(p: &Proc) -> String {
    let hard = count(p.hard_faults as u64);
    format!("{} per second, {hard} from disk", count(p.page_faults as u64))
}

fn signature(ui: &mut Ui, shell: &Shell, p: &Proc) {
    let c = Palette::of(ui.visuals());
    let Some(path) = &p.info.path else { return };
    let checked = shell.engine.files.signatures.get(path);
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(112.0, 18.0), Sense::hover());
        line(ui.painter(), rect, "Signed by", theme::body(), c.dim, false);
        ui.spacing_mut().item_spacing.x = 5.0;
        let (glyph, color) = match checked {
            None => {
                ui.label(RichText::new("checking…").color(c.dim));
                return;
            }
            Some(Signature::Signed(_)) => (glyph::SHIELD, c.good),
            Some(Signature::Untrusted(_)) => (glyph::WARNING, c.serious),
            Some(_) => (glyph::INFO, c.dim),
        };
        ui.label(icon(glyph).size(13.0).color(color));
        let text = checked.map(|s| s.label()).unwrap_or_default();
        ui.add(Label::new(text).wrap());
    });
}

fn ports(ui: &mut Ui, p: &Proc, c: &Palette) {
    if p.ports.is_empty() {
        return;
    }
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(112.0, 18.0), Sense::hover());
        line(ui.painter(), rect, "Listening on", theme::body(), c.dim, false);
        ui.horizontal_wrapped(|ui| {
            for port in p.ports.iter().take(24) {
                let url = format!("http://localhost:{port}");
                if ui.link(port.to_string()).on_hover_text(format!("Open {url}")).clicked() {
                    actions::open(&url);
                }
            }
        });
    });
}

fn relatives(ui: &mut Ui, shell: &mut Shell, p: &Proc) {
    let s = shell.snapshot.clone();
    let mut above: Vec<&Proc> = Vec::new();
    let mut at = p.parent;
    while let Some(parent) = at.and_then(|k| s.get(k)).filter(|_| above.len() < 32) {
        above.push(parent);
        at = parent.parent;
    }
    section(ui, "Started by");
    if above.is_empty() {
        let c = Palette::of(ui.visuals());
        let text = match p.ppid {
            0 => "Windows".to_owned(),
            pid => format!("A process that is gone (PID {pid})"),
        };
        ui.label(RichText::new(text).color(c.dim));
    }
    for (depth, parent) in above.iter().rev().enumerate() {
        ui.horizontal(|ui| {
            ui.add_space(depth.min(10) as f32 * 12.0);
            link(ui, shell, parent, &parent.key.pid.to_string());
        });
    }
    let below: Vec<&Proc> = s.procs.iter().filter(|c| c.parent == Some(p.key)).collect();
    if below.is_empty() {
        return;
    }
    section(ui, &format!("Started {}", plural(below.len(), "process", "processes")));
    for child in below.iter().take(20) {
        let hint: Cow<'_, str> = crate::model::cells::hint(child);
        link(ui, shell, child, &format!("{} · {hint}", child.key.pid));
    }
    if below.len() > 20 {
        ui.label(format!("and {} more", below.len() - 20));
    }
}
