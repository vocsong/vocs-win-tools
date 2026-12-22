//! The process list: what is running, what it costs and what it belongs to.

use super::details::Details;
use super::icons::Icons;
use super::list::MenuAt;
use super::menu::{self, Target};
use super::table::{self, Cell, Col, PAD, ROW, Source, Table};
use super::theme::{self, Palette, glyph};
use super::widgets::{self, check, glyph_at, icon_button, line, search_box, segmented, toolbar};
use super::{Go, Shell, chart, dialogs};
use crate::model::cells;
use crate::model::config::{ColumnState, default_columns};
use crate::model::files::Files;
use crate::model::format::{bytes, count, percent, plural};
use crate::model::history::History;
use crate::model::query::Query;
use crate::model::rows::{
    self, Column, Expansion, GroupBy, Order, Row, RowId, RowKind, Rows, View,
};
use crate::model::snapshot::{Proc, Snapshot, Status, Usage};
use crate::sys::process::ProcKey;
use eframe::egui::{
    self, Align, Color32, Event, Id, Key, Layout, Modifiers, Panel, Popup, PopupCloseBehavior,
    Pos2, Rect, RichText, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2,
};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Rows keep their places this long after the pointer last moved over them.
const HOLD: Duration = Duration::from_millis(1500);
const TREND: usize = 60;
const INDENT: f32 = 14.0;

pub struct Processes {
    pub search: String,
    query: Query,
    columns: Vec<Col<Column>>,
    expansion: Expansion,
    rows: Rows,
    order: Order,
    /// Snapshot the rows were made from.
    built: Option<u64>,
    selected: HashSet<RowId>,
    /// The row shown in the details panel, and where the arrow keys start.
    focus: Option<RowId>,
    /// The other end of a Shift-click range.
    anchor: Option<RowId>,
    reveal: bool,
    aiming: Option<Instant>,
    page: usize,
    menu: MenuAt,
    target: Target,
    /// How wide the buttons behind the search box were in the last frame.
    buttons: f32,
}

/// How much is said about the rows behind the buttons.
enum Summary {
    Long,
    Short,
    None,
}

fn to_col(c: &ColumnState) -> Col<Column> {
    Col {
        id: c.column,
        title: c.column.title(),
        help: c.column.help(),
        width: c.width,
        numeric: c.column.numeric(),
    }
}

impl Processes {
    pub fn new(shell: &Shell) -> Self {
        Self {
            search: String::new(),
            query: Query::default(),
            columns: shell.config.columns.iter().map(to_col).collect(),
            expansion: Expansion::default(),
            rows: Rows::default(),
            order: Order::default(),
            built: None,
            selected: HashSet::new(),
            focus: None,
            anchor: None,
            reveal: false,
            aiming: None,
            page: 20,
            menu: MenuAt::default(),
            target: Target::default(),
            buttons: 360.0,
        }
    }

    pub const SEARCH: &str = "process search";

    pub fn search_for(&mut self, text: &str) {
        text.clone_into(&mut self.search);
        self.built = None;
    }

    /// Selects a process and brings it into view, whatever was searched or closed before.
    pub fn reveal(&mut self, shell: &Shell, key: ProcKey) {
        let s = &shell.snapshot;
        let Some(p) = s.get(key) else { return };
        if !self.query.matches(p, s.at) {
            self.search.clear();
        }
        // Open everything above it.
        let mut at = p.parent;
        let mut steps = 0;
        while let Some(parent) = at.filter(|_| steps < 128) {
            self.expansion.collapsed.remove(&parent);
            at = s.get(parent).and_then(|p| p.parent);
            steps += 1;
        }
        self.select_only(RowId::Process(key));
        self.built = None;
        self.reveal = true;
    }

    fn select_only(&mut self, id: RowId) {
        self.selected.clear();
        self.selected.insert(id.clone());
        self.focus = Some(id.clone());
        self.anchor = Some(id);
    }

    fn holding(&self) -> bool {
        self.menu.is_open() || self.aiming.is_some_and(|t| t.elapsed() < HOLD)
    }

    fn view<'a>(&'a self, shell: &Shell, hold: bool) -> View<'a> {
        View {
            query: &self.query,
            group: shell.config.group,
            sort: shell.config.sort,
            descending: shell.config.descending,
            expansion: &self.expansion,
            hold: hold.then_some(&self.order),
        }
    }

    fn rebuild(&mut self, shell: &Shell) {
        let s = &*shell.snapshot;
        if self.built == Some(s.seq) {
            return;
        }
        let hold = self.built.is_some() && self.holding();
        self.query = Query::parse(&self.search);
        let mut rows = rows::build(s, &self.view(shell, hold));
        // A process that has to be shown may sit in a group that is still closed.
        if let Some(RowId::Process(key)) = self.focus.as_ref().filter(|_| self.reveal) {
            let hidden = rows.rows.iter().find_map(|r| match &r.kind {
                RowKind::Group { id, .. } if !r.expanded => {
                    let inside = rows.members(r).iter().any(|&i| s.procs[i].key == *key);
                    inside.then(|| id.clone())
                }
                _ => None,
            });
            if let Some(id) = hidden {
                self.expansion.groups.insert(id);
                rows = rows::build(s, &self.view(shell, hold));
            }
        }
        self.rows = rows;
        self.order = self.rows.rows.iter().enumerate().map(|(i, r)| (r.id(s), i as u32)).collect();
        self.selected.retain(|id| match id {
            RowId::Process(k) => s.get(*k).is_some(),
            RowId::Group(_) => self.order.contains_key(id),
        });
        self.built = Some(s.seq);
    }

    /// The processes behind the selected rows.
    fn targets(&self, s: &Snapshot) -> Vec<ProcKey> {
        let mut out = Vec::new();
        for row in self.rows.rows.iter().filter(|r| self.selected.contains(&r.id(s))) {
            let members = match row.kind {
                RowKind::Process => std::slice::from_ref(&row.index),
                RowKind::Group { .. } => self.rows.members(row),
            };
            for &i in members {
                let key = s.procs[i].key;
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
        out
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell, details: &mut Details) {
        self.rebuild(shell);
        // Across the whole page, so that the rows stay where they are when the details open.
        self.toolbar(ui, shell);
        let below = UiBuilder::new().max_rect(ui.available_rect_before_wrap());
        ui.scope_builder(below, |ui| self.list_and_details(ui, shell, details));
        self.menu(ui, shell);
    }

    fn list_and_details(&mut self, ui: &mut Ui, shell: &mut Shell, details: &mut Details) {
        let p = Palette::of(ui.visuals());
        let subject = self.focus.as_ref().and_then(|id| self.subject(shell, id));
        if let Some(subject) = subject.filter(|_| shell.config.details_open) {
            let width = shell.config.details_width;
            let most = (ui.available_width() - 420.0).max(280.0);
            // A panel remembers its size. In a small window it gets one of its own, so that the
            // chosen size is back as soon as there is room for it.
            let cramped = most < width;
            let panel = Panel::right(if cramped { "small details" } else { "details" })
                .resizable(true)
                .default_size(width.min(most))
                .size_range(280.0..=most)
                .frame(egui::Frame::new().fill(p.surface).inner_margin(0))
                .show(ui, |ui| details.show(ui, shell, &subject));
            let shown = panel.response.rect.width().round();
            if (shown - width).abs() >= 1.0 && !cramped {
                shell.config.details_width = shown;
            }
        }
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.keys(ui, shell);
            self.table(ui, shell);
        });
    }

    fn subject(&self, shell: &Shell, id: &RowId) -> Option<Subject> {
        let s = &shell.snapshot;
        match id {
            RowId::Process(key) => Some(Subject::Process(*key)),
            RowId::Group(_) => {
                let row = self.rows.find(s, id)?;
                let RowKind::Group { label, .. } = &row.kind else { return None };
                Some(Subject::Group {
                    label: label.clone(),
                    keys: self.rows.members(row).iter().map(|&i| s.procs[i].key).collect(),
                    usage: row.usage,
                })
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let p = Palette::of(ui.visuals());
        toolbar(ui, |ui| {
            // What the buttons leave for the search box and the summary behind them.
            let room = ui.available_width() - self.buttons - 2.0 * ui.spacing().item_spacing.x;
            let (summary, space) = match room {
                400.0.. => (Summary::Long, 215.0),
                250.0.. => (Summary::Short, 100.0),
                _ => (Summary::None, 0.0),
            };
            let width = (room - space).clamp(140.0, 340.0);
            let hint = "Search";
            let search = search_box(ui, Id::unique(Self::SEARCH), &mut self.search, hint, width);
            if search.changed() {
                self.built = None;
            }
            let mut group = shell.config.group;
            if segmented(ui, &mut group, &GroupBy::ALL.map(|g| (g, g.label(), g.hint()))) {
                shell.config.group = group;
                self.built = None;
                self.aiming = None;
                self.reveal = self.focus.is_some();
            }
            let more = icon_button(ui, glyph::MORE, "More");
            Popup::menu(&more).width(theme::MENU_WIDTH).show(|ui| more_menu(ui, shell, more.rect));
            if more.rect.left() > search.rect.right() {
                self.buttons = more.rect.right() - search.rect.right();
            }
            if let Some(problem) = &self.query.problem {
                widgets::status(ui, glyph::WARNING, problem, p.warning);
                return;
            }
            let total = shell.snapshot.alive().filter(|p| p.key.pid != 0).count();
            let u = &self.rows.total;
            let text = match (self.query.is_empty(), summary) {
                (_, Summary::None) => return,
                (true, _) => plural(total, "process", "processes"),
                (false, Summary::Short) => format!("{} of {total}", self.rows.matched),
                (false, Summary::Long) => {
                    let cpu = percent(u.cpu_smooth);
                    let cpu = if cpu.is_empty() { "0" } else { &cpu };
                    let memory = bytes(u.memory);
                    format!("{} of {total} · {cpu}% CPU · {memory}", self.rows.matched)
                }
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
                ui.label(RichText::new(text).color(p.dim));
            });
        });
        self.column_chooser(ui, shell);
    }

    fn column_chooser(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let id = Id::unique(COLUMN_CHOOSER);
        let Some(at) = ui.memory(|m| m.data.get_temp::<Pos2>(id)) else { return };
        let mut open = true;
        let mut chosen: Vec<Column> = self.columns.iter().map(|c| c.id).collect();
        let before = chosen.clone();
        let mut reset = false;
        Popup::new(id, ui.ctx().clone(), at, ui.layer_id())
            .open_bool(&mut open)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(520.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Columns").font(theme::strong()));
                    reset = ui.button("Reset").clicked();
                });
                ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    ui.columns(3, |parts| {
                        let per = Column::ALL.len().div_ceil(3);
                        for (i, c) in Column::ALL.into_iter().enumerate() {
                            let ui = &mut parts[i / per];
                            let mut on = chosen.contains(&c);
                            let fixed = c == Column::Name;
                            let r = check(ui, !fixed, &mut on, c.title()).on_hover_text(c.help());
                            if r.changed() {
                                toggle_column(&mut chosen, c);
                            }
                        }
                    });
                });
            });
        if !open {
            ui.memory_mut(|m| m.data.remove::<Pos2>(id));
        }
        if reset {
            shell.config.columns = default_columns();
        } else if chosen != before {
            let old = shell.config.columns.clone();
            shell.config.columns = chosen
                .into_iter()
                .map(|column| {
                    let width = old
                        .iter()
                        .find(|c| c.column == column)
                        .map_or(column.default_width(), |c| c.width);
                    ColumnState { column, width }
                })
                .collect();
        } else {
            return;
        }
        self.columns = shell.config.columns.iter().map(to_col).collect();
    }

    fn keys(&mut self, ui: &mut Ui, shell: &mut Shell) {
        if ui.ctx().egui_wants_keyboard_input() || self.menu.is_open() || shell.dialog.is_some() {
            return;
        }
        let s = shell.snapshot.clone();
        let at = self.focus.as_ref().and_then(|id| self.order.get(id)).map(|i| *i as usize);
        if let Some(to) = table::navigate(ui, at, self.rows.rows.len(), self.page) {
            self.select_only(self.rows.rows[to].id(&s));
            self.reveal = true;
        }
        let pressed = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        let tree = pressed(Modifiers::SHIFT, Key::Delete);
        if tree || pressed(Modifiers::NONE, Key::Delete) {
            let keys = self.targets(&s);
            if !keys.is_empty() {
                shell.end(&keys, tree && keys.len() == 1);
            }
        }
        if pressed(Modifiers::NONE, Key::Enter) && self.focus.is_some() {
            shell.config.details_open = !shell.config.details_open;
        }
        if pressed(Modifiers::NONE, Key::Escape) {
            if self.search.is_empty() {
                self.selected.clear();
                self.focus = None;
            } else {
                self.search_for("");
            }
        }
        if ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) {
            self.copy(ui, &s);
        }
        if let Some(row) = at {
            let left = pressed(Modifiers::NONE, Key::ArrowLeft);
            let right = pressed(Modifiers::NONE, Key::ArrowRight);
            let r = &self.rows.rows[row];
            if left && !r.expanded && r.depth > 0 {
                // Already closed, so go up to the one that contains it.
                let depth = r.depth;
                if let Some(up) = (0..row).rev().find(|&i| self.rows.rows[i].depth < depth) {
                    self.select_only(self.rows.rows[up].id(&s));
                    self.reveal = true;
                }
            } else if r.children > 0 && ((left && r.expanded) || (right && !r.expanded)) {
                self.toggle(&s, row);
            }
        }
    }

    fn copy(&self, ui: &Ui, s: &Snapshot) {
        let mut lines = vec![self.columns.iter().map(|c| c.title).collect::<Vec<_>>().join("\t")];
        for row in self.rows.rows.iter().filter(|r| self.selected.contains(&r.id(s))) {
            let p = &s.procs[row.index];
            let cells: Vec<String> = self
                .columns
                .iter()
                .map(|c| match &row.kind {
                    RowKind::Group { label, .. } if c.id == Column::Name => label.to_string(),
                    RowKind::Group { .. } => {
                        cells::usage_text(&row.usage, c.id).unwrap_or_default()
                    }
                    RowKind::Process => cells::text(p, &row.usage, c.id, s.at).into_owned(),
                })
                .collect();
            lines.push(cells.join("\t"));
        }
        if lines.len() > 1 {
            ui.ctx().copy_text(lines.join("\r\n"));
        }
    }

    fn toggle(&mut self, s: &Snapshot, row: usize) {
        let r = &self.rows.rows[row];
        match &r.kind {
            RowKind::Group { id, .. } => {
                if !self.expansion.groups.remove(id) {
                    self.expansion.groups.insert(id.clone());
                }
            }
            RowKind::Process => {
                let key = s.procs[r.index].key;
                if !self.expansion.collapsed.remove(&key) {
                    self.expansion.collapsed.insert(key);
                }
            }
        }
        self.built = None;
        // Everything else stays where it is.
        self.aiming = Some(Instant::now());
    }

    fn click(&mut self, ui: &Ui, s: &Snapshot, row: usize) {
        let id = self.rows.rows[row].id(s);
        let m = ui.input(|i| i.modifiers);
        if m.shift
            && let Some(from) = self.anchor.as_ref().and_then(|a| self.order.get(a))
        {
            let from = *from as usize;
            self.selected =
                (from.min(row)..=from.max(row)).map(|i| self.rows.rows[i].id(s)).collect();
            self.focus = Some(id);
        } else if m.command {
            if !self.selected.remove(&id) {
                self.selected.insert(id.clone());
            }
            self.focus = Some(id.clone());
            self.anchor = Some(id);
        } else {
            self.select_only(id);
        }
    }

    fn table(&mut self, ui: &mut Ui, shell: &mut Shell) {
        self.rebuild(shell);
        let s = shell.snapshot.clone();
        if self.rows.rows.is_empty() && s.seq > 0 {
            widgets::empty(
                ui,
                glyph::SEARCH,
                "Nothing matches",
                "Try fewer words, or press Esc to clear the search.",
            );
            return;
        }
        let at = self.focus.as_ref().and_then(|id| self.order.get(id)).map(|i| *i as usize);
        let (sort, descending) = (shell.config.sort, shell.config.descending);
        let mut table =
            Table::new("processes", &mut self.columns, self.rows.rows.len()).sort(sort, descending);
        table.movable = true;
        // Any wider, and it is hard to see which numbers belong to a name.
        table.stretch = 760.0;
        table.scroll_to = at.filter(|_| std::mem::take(&mut self.reveal));
        let history = shell.engine.history();
        let mut source = ProcessRows {
            s: &s,
            rows: &self.rows,
            selected: &self.selected,
            icons: &mut shell.icons,
            files: &shell.engine.files,
            history: &history,
            group: shell.config.group,
            logical: shell.engine.machine.logical() as f32,
            now: s.at,
            toggled: None,
            values: Vec::with_capacity(TREND),
        };
        let out = table.show(ui, &mut source);
        let toggled = source.toggled;
        drop(history);

        self.page = out.visible_rows;
        let moving = ui.input(|i| i.pointer.velocity() != egui::Vec2::ZERO || i.pointer.any_down());
        if out.hovering && moving {
            self.aiming = Some(Instant::now());
        } else if !out.hovering && !self.menu.is_open() {
            self.aiming = None;
        }
        if out.changed {
            shell.config.columns =
                self.columns.iter().map(|c| ColumnState { column: c.id, width: c.width }).collect();
        }
        if let Some(column) = out.sort {
            let c = &mut shell.config;
            c.descending =
                if c.sort == column { !c.descending } else { column.starts_descending() };
            c.sort = column;
            self.built = None;
            self.aiming = None;
        }
        if let Some(row) = toggled {
            self.toggle(&s, row);
        } else if let Some(row) = out.clicked {
            self.click(ui, &s, row);
        }
        if let Some(row) = out.double_clicked.filter(|_| toggled.is_none()) {
            if self.rows.rows[row].children > 0 {
                self.toggle(&s, row);
            } else {
                shell.config.details_open = true;
            }
        }
        if let Some((row, at)) = out.menu {
            let id = self.rows.rows[row].id(&s);
            if !self.selected.contains(&id) {
                self.select_only(id);
            }
            self.target = Target::new(self.targets(&s));
            self.menu.open(at);
        }
        if let Some(at) = out.header_menu {
            open_column_chooser(ui, at);
        }
    }

    fn menu(&mut self, ui: &Ui, shell: &mut Shell) {
        let target = &self.target;
        self.menu.show(ui, |ui| menu::process(ui, shell, target));
    }
}

/// What the details panel is about.
pub enum Subject {
    Process(ProcKey),
    Group { label: Arc<str>, keys: Vec<ProcKey>, usage: Usage },
}

const COLUMN_CHOOSER: &str = "column chooser";

fn open_column_chooser(ui: &Ui, at: Pos2) {
    ui.memory_mut(|m| m.data.insert_temp(Id::unique(COLUMN_CHOOSER), at));
}

/// Adds a column where it normally belongs, or removes it.
fn toggle_column(chosen: &mut Vec<Column>, c: Column) {
    if let Some(i) = chosen.iter().position(|x| *x == c) {
        chosen.remove(i);
        return;
    }
    let place = |c: Column| Column::ALL.iter().position(|x| *x == c).unwrap_or(0);
    let at = chosen.iter().rposition(|x| place(*x) < place(c)).map_or(0, |i| i + 1);
    chosen.insert(at, c);
}

/// What is not needed often enough for a button of its own.
fn more_menu(ui: &mut Ui, shell: &mut Shell, button: Rect) {
    if dialogs::entry(ui, glyph::ADD, "Run new task").clicked() {
        shell.dialog = Some(dialogs::Dialog::Start(Default::default()));
    }
    if dialogs::entry(ui, glyph::COLUMNS, "Choose columns").clicked() {
        open_column_chooser(ui, button.left_bottom() + vec2(0.0, 4.0));
    }
    let open = shell.config.details_open;
    let name = if open { "Hide details" } else { "Show details" };
    if dialogs::entry(ui, glyph::DETAILS, name).clicked() {
        shell.config.details_open = !open;
    }
    if dialogs::entry(ui, glyph::SEARCH, "What can I search for?").clicked() {
        shell.dialog = Some(dialogs::Dialog::Help);
    }
    ui.separator();
    if !shell.engine.settings().paused
        && dialogs::entry(ui, glyph::PAUSE, "Freeze the numbers").clicked()
    {
        shell.engine.change(|s| s.paused = true);
    }
    if !shell.engine.machine.elevated
        && dialogs::entry(ui, glyph::SHIELD, "Run as administrator").clicked()
    {
        shell.go = Some(Go::Administrator);
    }
}

struct ProcessRows<'a> {
    s: &'a Snapshot,
    rows: &'a Rows,
    selected: &'a HashSet<RowId>,
    icons: &'a mut Icons,
    files: &'a Files,
    history: &'a History,
    group: GroupBy,
    logical: f32,
    now: i64,
    /// The row whose arrow was clicked.
    toggled: Option<usize>,
    values: Vec<f32>,
}

/// How much of a lot this is, or `None` for amounts not worth pointing out.
fn heat(column: Column, u: &Usage, s: &Snapshot) -> Option<f32> {
    // Each scale ends where one process is clearly a lot. Rates span many sizes, so those are
    // logarithmic.
    let rate =
        |bytes: f64, small: f64, big: f64| ((bytes / small).ln() / (big / small).ln()) as f32;
    let of = |part: u64, whole: u64| part as f32 / whole.max(1) as f32;
    const MB: f64 = 1048576.0;
    let share = match column {
        Column::Cpu => u.cpu_smooth / 40.0,
        Column::Memory => of(u.memory, s.memory.total) * 8.0,
        Column::Commit => of(u.commit, s.memory.total) * 8.0,
        Column::Disk => rate(u.disk(), 0.1 * MB, 500.0 * MB),
        Column::DiskRead => rate(u.read, 0.1 * MB, 500.0 * MB),
        Column::DiskWrite => rate(u.write, 0.1 * MB, 500.0 * MB),
        Column::Network => rate(u.net.unwrap_or(0.0), 0.01 * MB, 50.0 * MB),
        Column::Gpu => u.gpu / 60.0,
        Column::GpuMemory => {
            let total = s.gpus.iter().map(|g| g.info.dedicated_total).max().unwrap_or(0);
            of(u.gpu_memory, total) * 3.0
        }
        _ => return None,
    };
    (share > 0.012).then_some(share)
}

impl ProcessRows<'_> {
    fn name(&mut self, cell: &Cell<'_>, at: usize, row: &Row, p: &Proc) {
        let palette = cell.p;
        let inner = cell.inner();
        let middle = inner.center().y;
        let nested = !matches!(self.group, GroupBy::None);
        let mut x = inner.left() - 2.0;
        x += row.depth.min(24) as f32 * INDENT;
        if row.children > 0 {
            let spot = Rect::from_center_size(pos2(x + 7.0, middle), vec2(18.0, ROW));
            let r = cell.ui.interact(spot, cell.id.with("arrow"), Sense::click());
            let arrow = if row.expanded { glyph::DOWN } else { glyph::RIGHT };
            let color = if r.hovered() { palette.text } else { palette.dim };
            glyph_at(&cell.painter, spot.center(), arrow, 9.0, color);
            if r.clicked() {
                self.toggled = Some(at);
            }
        }
        if nested {
            x += 18.0;
        }

        let ended = p.status == Status::Exited;
        let place = Rect::from_min_size(pos2(x, middle - 8.0), vec2(16.0, 16.0));
        let heading = matches!(row.kind, RowKind::Group { .. });
        match self.group {
            GroupBy::Folder if heading => {
                glyph_at(&cell.painter, place.center(), glyph::FOLDER, 14.0, palette.dim);
            }
            GroupBy::User if heading => {
                glyph_at(&cell.painter, place.center(), glyph::USER, 14.0, palette.dim);
            }
            _ => {
                let faded = ended || row.dimmed;
                let path = p.info.path.as_ref();
                self.icons.paint(&cell.painter, place, self.files, path, palette, faded);
            }
        }
        x += 23.0;

        let rest = |x: f32| inner.with_min_x(x);
        let color = if ended || row.dimmed { palette.faint } else { palette.text };
        let name = match &row.kind {
            RowKind::Group { label, .. } => label,
            RowKind::Process => &p.name,
        };
        let font = theme::body();
        // Nearly every name ends in this. The details say it in full.
        let short = name.len().checked_sub(4).and_then(|at| name.split_at_checked(at));
        let short =
            short.filter(|(_, end)| end.eq_ignore_ascii_case(".exe")).map_or(&**name, |s| s.0);
        let own = if row.depth == 0 { theme::strong() } else { font.clone() };
        x = line(&cell.painter, rest(x), short, own, color, false) + 7.0;
        if heading {
            let number = count(row.children as u64);
            x = line(&cell.painter, rest(x), &number, theme::small(), palette.dim, false) + 7.0;
        }
        x = tag(cell, x, row, p);
        let hint = match (&row.kind, self.group) {
            (RowKind::Group { .. }, GroupBy::Folder | GroupBy::User) => "".into(),
            (RowKind::Group { .. }, _) if !p.is_app() => p.description().into(),
            _ => cells::hint(p),
        };
        line(&cell.painter, rest(x), &hint, font, palette.dim, false);
    }

    fn trend(&mut self, cell: &Cell<'_>, row: &Row) {
        self.values.clear();
        for &i in self.rows.members(row) {
            let Some(h) = self.history.procs.get(&self.s.procs[i].key) else { continue };
            // Lined up at the newest end, as some have not been running for as long.
            for (n, point) in h.points.iter().rev().take(TREND).enumerate() {
                if n == self.values.len() {
                    self.values.push(0.0);
                }
                self.values[n] += point.cpu;
            }
        }
        // At least two processors' worth, so that background noise stays flat.
        let top = self.values.iter().copied().fold(200.0 / self.logical, f32::max);
        let rect = cell.rect.shrink2(vec2(4.0, 4.0));
        let values = self.values.iter().rev().copied();
        chart::sparkline(&cell.painter, rect, values, TREND, top, cell.p.cpu);
    }
}

/// Quiet by default, so that whatever uses a lot stands out by itself.
fn amount(cell: &Cell<'_>, column: Column, text: &str, share: Option<f32>, color: Color32) {
    let bytes_per_second =
        matches!(column, Column::Disk | Column::DiskRead | Column::DiskWrite | Column::Network);
    // Rates are on a logarithmic scale, where small ones already take up some room.
    let (noticeable, a_lot) = if bytes_per_second { (0.25, 0.53) } else { (0.12, 0.4) };
    let share = share.unwrap_or(0.0);
    let font = if share > a_lot { theme::strong() } else { theme::body() };
    let color = if share > noticeable { color } else { cell.p.dim };
    let unit =
        if matches!(column, Column::Cpu | Column::Gpu) && !text.is_empty() { "%" } else { "" };
    line(&cell.painter, cell.inner(), &format!("{text}{unit}"), font, color, true);
}

/// A small label with an icon and a background. Returns where it ended.
fn pill(cell: &Cell<'_>, x: f32, text: &str, (glyph, color): (&str, Color32)) -> f32 {
    let p = cell.p;
    let font = egui::FontId::proportional(11.0);
    let galley = cell.painter.layout_no_wrap(text.to_owned(), font, p.text);
    let lead = 16.0;
    let size = vec2(galley.size().x + 10.0 + lead, 16.0);
    let rect = Rect::from_min_size(pos2(x, cell.rect.center().y - 8.0), size);
    cell.painter.rect_filled(rect, 5.0, color.gamma_multiply(0.18));
    glyph_at(&cell.painter, pos2(rect.left() + 10.0, rect.center().y), glyph, 10.0, color);
    let at = pos2(rect.left() + 5.0 + lead, rect.center().y - galley.size().y / 2.0);
    cell.painter.galley(at, galley, p.text);
    rect.right()
}

/// Says so when a process is anything but running normally.
fn tag(cell: &Cell<'_>, x: f32, row: &Row, p: &Proc) -> f32 {
    if matches!(row.kind, RowKind::Group { .. }) {
        return x;
    }
    let c = cell.p;
    let (glyph, color) = match p.status {
        Status::NotResponding => (glyph::WARNING, c.serious),
        Status::Suspended => (glyph::PAUSE, c.warning),
        Status::Exited => (glyph::STOP, c.dim),
        Status::Running if p.fresh => {
            return pill(cell, x, "New", (glyph::PLAY, c.good)) + 6.0;
        }
        Status::Running => return x,
    };
    pill(cell, x, p.status.label(), (glyph, color)) + 6.0
}

impl Source for ProcessRows<'_> {
    type Column = Column;

    fn key(&self, row: usize) -> u64 {
        Id::unique(self.rows.rows[row].id(self.s)).value()
    }

    fn selected(&self, row: usize) -> bool {
        self.selected.contains(&self.rows.rows[row].id(self.s))
    }

    fn label(&self, row: usize) -> String {
        let r = &self.rows.rows[row];
        let p = &self.s.procs[r.index];
        let name = match &r.kind {
            RowKind::Group { label, .. } => {
                format!("{label}, {}", plural(r.children as usize, "process", "processes"))
            }
            RowKind::Process => format!("{}, PID {}, {}", p.name, p.key.pid, p.status.label()),
        };
        let u = &r.usage;
        format!("{name}, CPU {:.1}%, memory {}", u.cpu_smooth, bytes(u.memory))
    }

    fn cell(&mut self, cell: &Cell<'_>, at: usize, column: Column) {
        let rows = self.rows;
        let (row, s) = (&rows.rows[at], self.s);
        let p = &s.procs[row.index];
        match column {
            Column::Name => return self.name(cell, at, row, p),
            Column::CpuGraph => return self.trend(cell, row),
            _ => {}
        }
        let faint = p.status == Status::Exited || row.dimmed;
        let color = if faint { cell.p.faint } else { cell.p.text };
        if matches!(row.kind, RowKind::Group { .. }) {
            if let Some(text) = cells::usage_text(&row.usage, column) {
                amount(cell, column, &text, heat(column, &row.usage, s), color);
            } else if column == Column::Ports {
                let ports = rows.members(row).iter().flat_map(|&i| s.procs[i].ports.iter());
                let ports: BTreeSet<&u16> = ports.collect();
                let ports: Vec<String> = ports.iter().take(6).map(|p| p.to_string()).collect();
                cell.colored(&ports.join(" "), color);
            }
            return;
        }
        if let Some(text) = cells::usage_text(&row.usage, column) {
            amount(cell, column, &text, heat(column, &row.usage, s), color);
            return;
        }
        let text = cells::text(p, &row.usage, column, self.now);
        if column == Column::Elevated && text == "Administrator" {
            cell.status(glyph::SHIELD, cell.p.warning, &text);
            return;
        }
        let quiet = matches!(
            column,
            Column::Pid | Column::Started | Column::Folder | Column::CommandLine | Column::Path
        );
        let end = cell.colored(&text, if quiet && !faint { cell.p.dim } else { color });
        // The whole text, for cells that had to be cut.
        if !cell.numeric && end >= cell.rect.right() - PAD - 12.0 {
            cell.ui.interact(cell.rect, cell.id, Sense::hover()).on_hover_ui_at_pointer(|ui| {
                ui.set_max_width(680.0);
                let shown: String = text.chars().take(4000).collect();
                ui.label(shown);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_column_goes_where_it_belongs() {
        let mut c = vec![Column::Name, Column::Cpu, Column::Memory, Column::CommandLine];
        toggle_column(&mut c, Column::User);
        assert_eq!(c[3], Column::User);
        toggle_column(&mut c, Column::Pid);
        assert_eq!(c[1], Column::Pid);
        toggle_column(&mut c, Column::User);
        assert_eq!(c.len(), 5);
    }

    #[test]
    fn only_real_amounts_stand_out() {
        let mut s = Snapshot::default();
        s.memory.total = 64 << 30;
        let idle = Usage { memory: 5 << 20, ..Default::default() };
        let busy = Usage { cpu_smooth: 30.0, memory: 8 << 30, read: 50e6, ..Default::default() };
        for c in [Column::Cpu, Column::Memory, Column::Disk, Column::Network, Column::Gpu] {
            assert_eq!(heat(c, &idle, &s), None, "{c:?}");
        }
        for c in [Column::Cpu, Column::Memory, Column::Disk] {
            assert!(heat(c, &busy, &s).unwrap() > 0.3, "{c:?}");
        }
        assert_eq!(heat(Column::Pid, &busy, &s), None);
    }
}
