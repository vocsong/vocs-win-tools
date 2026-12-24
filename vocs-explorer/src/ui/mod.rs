//! The window.

mod bar;
mod dialogs;
mod files;
mod frame;
mod icons;
mod jobs;
mod look;
mod menu;
mod side;
mod tab;
mod tabs;
mod theme;
mod trash;
mod widgets;
mod window;

#[cfg(test)]
mod tests;

use crate::model::config::{Config, Theme, View};
use crate::model::entry::Entry;
use crate::model::folders::Folders;
use crate::model::format::{bytes, count, many};
use crate::model::rename::{self, Rule};
use crate::model::sort::{By, Sort};
use crate::model::visits;
use crate::sys::arrive::{self, Arrival};
use crate::sys::ops::Op;
use crate::sys::{clip, drag, open, time};
use bar::Typing;
use dialogs::{Dialog, Many};
use eframe::egui::{
    self, Context, CornerRadius, Event, Id, Key, Modifiers, PointerButton, Pos2, Rect, Sense,
    ThemePreference, Ui, UiBuilder, WidgetInfo, accesskit::Role, pos2, vec2,
};
use files::Renaming;
use icons::Icons;
use jobs::Jobs;
use look::Look;
use side::Side;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use tab::Tab;
use theme::Palette;
use widgets::line;
use window::Window;

/// Something to be done after everything is drawn.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Go(Option<PathBuf>),
    /// A folder is entered, a file is given to its program.
    Open(PathBuf),
    OpenChosen,
    OpenWith(PathBuf),
    Elevated(PathBuf),
    /// Go to the folder of a file and select it.
    Reveal(PathBuf),
    NewTab(Option<PathBuf>),
    Back,
    Forward,
    Up,
    TypePath,
    Sort(By, bool),
    View,
    Hidden,
    Zoom(i32),
    Copy(bool),
    CopyPath,
    Paste,
    PasteInto(PathBuf),
    Rename,
    RenameTo(PathBuf, String),
    Run(Op),
    /// Shows how much is in the recycle bin, and asks.
    Bin,
    /// Empties what the open question is about.
    EmptyBin,
    ShowBin,
    NewFolder,
    NewFile,
    Compress,
    Extract(PathBuf),
    Delete,
    Drag(Vec<PathBuf>),
    Properties,
    PropertiesOf(PathBuf),
    WindowsMenu,
    Terminal(PathBuf),
    Pin(PathBuf),
    Unpin(PathBuf),
    QuickLook,
    Settings,
}

/// What all parts of the window share.
pub struct Shared {
    pub config: Config,
    pub jobs: Jobs,
    pub icons: Icons,
    pub dialog: Option<Dialog>,
    pub renaming: Option<Renaming>,
    pub typing: Option<Typing>,
    pub folders: Arc<Folders>,
    pub todo: Vec<Do>,
    /// Cut, but not pasted yet.
    cut: Vec<PathBuf>,
    /// Where dragged files can be dropped in this frame.
    pub drops: Vec<(Rect, PathBuf)>,
    pub now: i64,
    pub find_bins: trash::Find,
    pub emptying: Option<trash::Emptying>,
}

impl Shared {
    pub fn is_cut(&self, path: &Path) -> bool {
        self.cut.iter().any(|c| c == path)
    }
}

pub struct App {
    s: Shared,
    tabs: Vec<Tab>,
    active: usize,
    look: Look,
    /// The preview has the whole window.
    quick: bool,
    side: Side,
    window: Option<Window>,
    config_path: Option<PathBuf>,
    saved: Config,
    save_at: Option<Instant>,
    applied: Option<(Theme, String, String, u32, bool)>,
    closed: Vec<PathBuf>,
    closing: bool,
    list_size: Rect,
    /// What is about to be opened, as soon as it is known what it is.
    opening: Option<Receiver<Opened>>,
    /// Given to other programs. Tests must not start any.
    #[cfg(test)]
    opened: Vec<PathBuf>,
}

enum Opened {
    Folder(PathBuf),
    File(PathBuf),
    Gone(PathBuf),
}

const SAVE_AFTER: Duration = Duration::from_secs(1);

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: Config,
        path: Option<PathBuf>,
        open: &[PathBuf],
    ) -> Self {
        let window = Window::of(cc);
        if let Some(w) = window {
            w.use_program_icon();
            w.listen_for_keys();
            w.take_title_bar(&cc.egui_ctx, path.as_deref());
            if let Some(at) = config.window {
                w.place(at);
            }
        }
        let mut app = Self::with_context(&cc.egui_ctx, config, path, open);
        if let Some(w) = window {
            app.s.jobs.owner.window = w.number();
        }
        app.window = window;
        app
    }

    fn with_context(
        ctx: &Context,
        config: Config,
        config_path: Option<PathBuf>,
        open: &[PathBuf],
    ) -> Self {
        theme::install(ctx);
        let s = Shared {
            jobs: Jobs::new(ctx.clone()),
            icons: Icons::new(ctx),
            dialog: None,
            renaming: None,
            typing: None,
            // Tests bring their own ones, and never read all of this PC.
            #[cfg(not(test))]
            folders: Folders::of_this_pc(Folders::path(), wake(ctx)),
            #[cfg(test)]
            folders: Arc::default(),
            todo: Vec::new(),
            cut: Vec::new(),
            drops: Vec::new(),
            now: time::now(),
            // Tests say themselves which ones they mean, and never the real ones.
            #[cfg(not(test))]
            find_bins: Arc::new(crate::sys::bin::all),
            #[cfg(test)]
            find_bins: Arc::new(Vec::new),
            emptying: None,
            config,
        };
        let mut app = Self {
            tabs: Vec::new(),
            active: 0,
            look: Look::default(),
            quick: false,
            side: Side::new(),
            window: None,
            config_path,
            saved: s.config.clone(),
            save_at: None,
            applied: None,
            closed: Vec::new(),
            closing: false,
            list_size: Rect::ZERO,
            opening: None,
            #[cfg(test)]
            opened: Vec::new(),
            s,
        };
        if open.is_empty() {
            for path in app.s.config.tabs.clone() {
                // If it is gone, the tab says so. Asking first could take long on a network.
                app.new_tab(ctx, Some(path));
            }
            app.active = app.s.config.active.min(app.tabs.len().saturating_sub(1));
        }
        for path in open {
            if path.is_dir() {
                app.new_tab(ctx, Some(path.clone()));
            } else {
                app.new_tab(ctx, path.parent().filter(|p| p.is_dir()).map(Path::to_owned));
                app.tabs[app.active].wanted = vec![path.clone()];
                app.tabs[app.active].refresh(ctx);
            }
        }
        if app.tabs.is_empty() {
            app.new_tab(ctx, None);
        }
        app
    }

    fn sort_for(config: &Config, folder: Option<&Path>) -> Sort {
        folder.and_then(|f| config.sorts.get(f)).copied().unwrap_or_default()
    }

    fn new_tab(&mut self, ctx: &Context, folder: Option<PathBuf>) {
        let sort = Self::sort_for(&self.s.config, folder.as_deref());
        let tab = Tab::new(ctx, folder, sort, self.s.config.hidden_files);
        let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        self.tabs.insert(at, tab);
        self.active = at;
        self.visit();
    }

    /// Something that another program wants to be shown. A tab that is there already is used again.
    fn arrive(&mut self, ctx: &Context, what: Arrival) {
        let (folder, select) = match what {
            Arrival::Show(folder) => (Some(folder), None),
            Arrival::Select(path) => (path.parent().map(Path::to_owned), Some(path)),
            Arrival::Gone(path) => {
                return self.s.jobs.problem(format!("{} is not there.", path.display()));
            }
        };
        self.quick = false;
        self.s.typing = None;
        let same = |a: &Path, b: &Path| a.as_os_str().eq_ignore_ascii_case(b.as_os_str());
        let there = self.tabs.iter().position(|t| {
            let both = t.folder.as_deref().zip(folder.as_deref());
            both.is_some_and(|(a, b)| same(a, b)) && t.search.is_empty()
        });
        match there {
            Some(i) => self.switch(i),
            None => self.new_tab(ctx, folder),
        }
        if let Some(path) = select {
            let tab = &mut self.tabs[self.active];
            tab.wanted = vec![path];
            tab.refresh(ctx);
        }
    }

    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() < 2 {
            return;
        }
        self.s.renaming = None;
        let tab = self.tabs.remove(i);
        self.closed.extend(tab.folder);
        if self.active > i || self.active >= self.tabs.len() {
            self.active -= 1;
        }
    }

    fn visit(&mut self) {
        if let Some(folder) = &self.tabs[self.active].folder {
            visits::add(&mut self.s.config.visits, folder, self.s.now);
        }
    }
}

fn wake(ctx: &Context) -> impl Fn() + Send + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

/// Whether dropped files are moved instead of copied. `None` if it would change nothing. The same
/// rules as in Explorer: move on one drive, copy to another, and Ctrl or Shift decide otherwise.
fn moves(items: &[PathBuf], to: &Path, ctrl: bool, shift: bool) -> Option<bool> {
    let drive = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
    let moves = shift || !ctrl && items.iter().all(|i| drive(i) == drive(to));
    let pointless =
        items.iter().any(|i| i == to) || moves && items.iter().all(|i| i.parent() == Some(to));
    (!pointless).then_some(moves)
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.step(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.write_config();
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        Palette::of(visuals).page.to_normalized_gamma_f32()
    }
}

impl App {
    fn step(&mut self, ctx: &Context) {
        let requested = ctx.input(|i| i.viewport().close_requested());
        self.closing |= requested;
        self.s.now = time::now();
        self.apply_config(ctx);
        for tab in &mut self.tabs {
            tab.poll(ctx);
        }
        if ctx.input(|i| i.raw.events.contains(&Event::WindowFocused(true))) {
            self.side.look_again();
        }
        self.side.poll(ctx);
        if let Some(what) = self.opening.as_ref().and_then(|o| o.try_recv().ok()) {
            self.opening = None;
            self.enter(ctx, what);
        }
        for what in arrive::take() {
            self.arrive(ctx, what);
            ctx.request_repaint();
        }
        self.s.icons.poll(ctx);
        let mut failed = false;
        for finished in self.s.jobs.poll() {
            failed |= !finished.good;
            let Some(done) = finished.done else { continue };
            self.side.look_again();
            if matches!(finished.op, Op::Move { .. }) {
                self.s.cut.clear();
            }
            let new = matches!(finished.op, Op::NewFolder(_) | Op::NewFile(..));
            let tab = &mut self.tabs[self.active];
            if !done.made.is_empty() {
                tab.wanted = done.made;
            }
            tab.rename_wanted = new;
            for tab in &mut self.tabs {
                tab.forget(&done.gone);
                tab.refresh(ctx);
            }
        }
        let tab = &mut self.tabs[self.active];
        // A new folder is there to be named.
        if tab.rename_wanted && tab.wanted.is_empty() {
            tab.rename_wanted = false;
            self.s.todo.push(Do::Rename);
        }
        if let Some(e) = &self.s.emptying {
            ctx.request_repaint_after(Duration::from_millis(200));
            if let Some((good, text)) = e.finished() {
                self.s.emptying = None;
                if matches!(self.s.dialog, Some(Dialog::Bin(_))) {
                    self.s.dialog = None;
                }
                self.s.jobs.open_bin();
                if good {
                    self.s.jobs.good(text)
                } else {
                    failed = true;
                    self.s.jobs.problem(text)
                }
                self.side.look_again();
            }
        }
        self.save_config(ctx);
        // Also runs while minimised. Keep pumping the window so the shell can finish
        // (or the user can cancel its progress dialog) before eframe exits.
        if self.closing && failed {
            // Return to the normal view so the user can see what failed and retry.
            self.closing = false;
            if requested {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        } else if self.closing {
            if self.s.jobs.is_idle() && self.s.emptying.is_none() {
                if !requested {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            } else {
                if requested {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                }
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.closing {
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.label("Finishing file operations before closing…");
                if ui.button("Keep window open").clicked() {
                    self.closing = false;
                }
            });
            return;
        }
        let p = Palette::of(ui.visuals());
        self.s.drops.clear();
        self.shortcuts(&ctx);
        self.layout(ui, p);
        self.dropping(ui, p);
        dialogs::show(&ctx, &mut self.s);
        self.s.jobs.show(&ctx);
        for what in std::mem::take(&mut self.s.todo) {
            self.act(&ctx, what);
            ctx.request_repaint();
        }
        if self.closing {
            ctx.request_repaint();
        }
    }

    fn layout(&mut self, ui: &mut Ui, p: &'static Palette) {
        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0.0, p.page);
        let mut left = all.left() + 8.0;
        let side = self.s.config.sidebar && all.width() > 620.0 && !self.quick;
        if side {
            left = all.left() + 204.0;
            let at = Rect::from_min_max(
                pos2(all.left() + 8.0, all.top() + tabs::HEIGHT),
                pos2(left - 4.0, all.bottom() - 8.0),
            );
            let now = self.tabs[self.active].folder.clone();
            self.side.show(ui, p, at, now.as_deref(), &mut self.s);
        }
        // The active tab grows out of this.
        let mut top = all.top() + tabs::HEIGHT;
        let panel =
            Rect::from_min_max(pos2(left, top), pos2(all.right() - 8.0, all.bottom() - 28.0));
        let first = self.active == 0 && !self.quick;
        let mut round = CornerRadius::same(12);
        round.nw = if first { 0 } else { 12 };
        ui.painter().rect_filled(panel, round, if self.quick { p.surface } else { tabs::fill(p) });
        self.title_bar(ui, p, all, left);
        if !self.quick {
            let at =
                Rect::from_min_max(pos2(left, top), pos2(all.right() - 8.0, top + bar::HEIGHT));
            bar::show(ui, p, at, &mut self.tabs[self.active], &mut self.s);
            top += bar::HEIGHT;
            ui.painter().hline(at.x_range(), top, egui::Stroke::new(1.0, p.line));
        }
        let sheet = panel.with_min_y(top);
        if !self.quick {
            let round = CornerRadius { nw: 0, ne: 0, ..CornerRadius::same(12) };
            ui.painter().rect_filled(sheet, round, p.surface);
        }
        self.status(
            ui,
            p,
            Rect::from_min_max(pos2(left, sheet.bottom()), pos2(sheet.right(), all.bottom())),
        );

        let tab = &mut self.tabs[self.active];
        let wanted = tab.focused().filter(|_| tab.selected.len() == 1).map(|e| (tab.path(e), e));
        let beside = self.s.config.preview && sheet.width() > 560.0 && tab.folder.is_some();
        // Not while something is being moved or deleted, or the file would be opened again.
        // Nor while asking whether to delete it for good.
        let asking = matches!(self.s.dialog, Some(Dialog::Erase(_) | Dialog::RenameMany(_)));
        if (beside || self.quick) && self.s.jobs.is_idle() && !asking {
            self.look.want(ui.ctx(), wanted, self.s.config.volume, (tab.id, tab.revision));
        } else if !beside && !self.quick {
            self.look.want(ui.ctx(), None, 0.0, (tab.id, tab.revision));
        }
        if self.quick {
            return self.look.show(ui, sheet.shrink2(vec2(4.0, 4.0)), &mut self.s, true);
        }
        let mut list = sheet.shrink2(vec2(2.0, 6.0));
        if beside {
            let width =
                (sheet.width() * self.s.config.preview_share).clamp(220.0, sheet.width() - 260.0);
            let edge = sheet.right() - width;
            list.max.x = edge;
            let grip = Rect::from_center_size(
                pos2(edge, sheet.center().y),
                vec2(8.0, sheet.height() - 16.0),
            );
            let r = ui.interact(grip, Id::unique("edge"), Sense::drag());
            let hot = r.hovered() || r.dragged();
            if hot {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if let Some(at) = r.interact_pointer_pos().filter(|_| r.dragged()) {
                self.s.config.preview_share =
                    ((sheet.right() - at.x) / sheet.width()).clamp(0.15, 0.8);
            }
            ui.painter().vline(
                edge,
                grip.y_range(),
                egui::Stroke::new(1.0, if hot { p.accent } else { p.line }),
            );
            let pane =
                Rect::from_min_max(pos2(edge + 4.0, sheet.top() + 4.0), sheet.max - vec2(4.0, 6.0));
            self.look.show(ui, pane, &mut self.s, false);
        }
        self.list_size = list;
        let tab = &mut self.tabs[self.active];
        ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
            ui.set_clip_rect(list);
            if tab.folder.is_some() {
                files::show(ui, tab, &mut self.s);
            } else {
                side::home(ui, p, &self.side, &mut self.s);
            }
        });
    }

    fn status(&self, ui: &mut Ui, p: &Palette, rect: Rect) {
        let tab = &self.tabs[self.active];
        let rect = rect.shrink2(vec2(12.0, 0.0));
        let mut parts = Vec::new();
        if tab.folder.is_some() {
            if tab.query.is_empty() {
                parts.push(many(tab.len() as u64, "item", "items"));
            } else if tab.is_searching() {
                parts.push(format!("{} found, still looking…", count(tab.len() as u64)));
            } else {
                let more = tab.sought.is_some_and(|(_, more, _)| more);
                parts.push(format!(
                    "{} found{}",
                    count(tab.len() as u64),
                    if more { ", and there are more" } else { "" }
                ));
                if let Some((seen, _, partial)) = tab.sought {
                    parts.push(format!("looked at {}", count(seen as u64)));
                    if partial {
                        parts.push("Some locations were skipped".into());
                    }
                }
            }
            // Adding up tens of thousands of sizes in every frame would be felt.
            if tab.selected.len() > 1 {
                let chosen = tab.selected.len();
                let size: u64 = if chosen < 5000 {
                    tab.chosen().iter().map(|e| if e.is_folder() { 0 } else { e.size }).sum()
                } else {
                    0
                };
                parts.push(match size {
                    0 => format!("{} selected", count(chosen as u64)),
                    size => format!("{} selected, {}", count(chosen as u64), bytes(size)),
                });
            }
            if let Some(git) = &tab.git {
                parts.push(format!("on {}", git.branch));
            }
        }
        if let Some(busy) = self.s.jobs.busy() {
            parts.push(busy.into());
        }
        parts.extend(self.s.emptying.as_ref().map(trash::Emptying::told));
        let text = parts.join("   ·   ");
        line(ui.painter(), rect, &text, theme::small(), p.dim, false);
        let r = ui.interact(rect, Id::unique("status"), Sense::hover());
        r.widget_info(|| WidgetInfo::labeled(Role::Status, true, &text));
    }

    // ---- Dropping files onto the window ----

    fn dropping(&mut self, ui: &Ui, p: &Palette) {
        let ctx = ui.ctx();
        let (over, dropped): (Vec<PathBuf>, Vec<PathBuf>) = ctx.input(|i| {
            (
                i.raw.hovered_files.iter().filter_map(|f| f.path.clone()).collect(),
                i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect(),
            )
        });
        let items = if dropped.is_empty() { &over } else { &dropped };
        if items.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(30));
        let at = self
            .window
            .and_then(|w| drag::pointer(w.number()))
            .map(|(x, y)| pos2(x as f32, y as f32) / ctx.pixels_per_point())
            .or_else(|| ctx.input(|i| i.pointer.latest_pos()));
        let Some((rect, to)) = at.and_then(|at| self.target(at)) else { return };
        let (ctrl, shift) = drag::keys();
        let Some(moves) = moves(items, &to, ctrl, shift) else { return };
        if dropped.is_empty() {
            let name = tab::folder_name(&to);
            files::mark_drop(
                ui,
                p,
                rect,
                &format!("{} to {name}", if moves { "Move" } else { "Copy" }),
            );
        } else {
            self.look.release();
            self.s.jobs.run(if moves {
                Op::Move { items: dropped, to }
            } else {
                Op::Copy { items: dropped, to }
            });
        }
    }

    /// The folder under the mouse. The last one drawn is on top.
    fn target(&self, at: Pos2) -> Option<(Rect, PathBuf)> {
        let hit = self.s.drops.iter().rev().find(|(r, _)| r.contains(at)).cloned();
        hit.or_else(|| {
            let folder = self.tabs[self.active].folder.clone()?;
            self.list_size.contains(at).then_some((self.list_size, folder))
        })
    }

    // ---- Doing things ----

    fn go(&mut self, ctx: &Context, to: Option<PathBuf>) {
        let sort = Self::sort_for(&self.s.config, to.as_deref());
        self.tabs[self.active].go(ctx, to, sort);
        self.arrived(ctx);
    }

    fn arrived(&mut self, ctx: &Context) {
        self.quick = false;
        self.s.typing = None;
        self.s.renaming = None;
        self.s.icons.forget();
        ctx.memory_mut(|m| m.stop_text_input());
        self.visit();
    }

    fn run(&mut self, op: Op) {
        // A file that is being looked at cannot be moved.
        self.look.release();
        self.s.jobs.run(op);
    }

    fn act(&mut self, ctx: &Context, what: Do) {
        let window = self.s.jobs.owner.window;
        let config = self.s.config.clone();
        let sort = move |to: &Option<PathBuf>| Self::sort_for(&config, to.as_deref());
        let folder = self.tabs[self.active].folder.clone();
        match what {
            Do::Go(to) => self.go(ctx, to),
            Do::Open(path) => self.open(ctx, path),
            Do::OpenChosen => {
                let tab = &self.tabs[self.active];
                let chosen: Vec<(PathBuf, bool)> =
                    tab.chosen().into_iter().map(|e| (tab.path(e), e.is_folder())).collect();
                match &chosen[..] {
                    [(path, _)] => self.open(ctx, path.clone()),
                    many if many.len() <= 15 => {
                        for (path, is_folder) in many {
                            if *is_folder {
                                self.new_tab(ctx, Some(path.clone()))
                            } else {
                                open::open(window, path.clone())
                            }
                        }
                    }
                    many => self
                        .s
                        .jobs
                        .problem(format!("{} files at once are too many to open.", many.len())),
                }
            }
            Do::OpenWith(path) => open::choose_program(window, path),
            Do::Elevated(path) => open::as_administrator(window, path),
            Do::Reveal(path) => {
                self.go(ctx, path.parent().map(Path::to_owned));
                let tab = &mut self.tabs[self.active];
                tab.wanted = vec![path];
                tab.refresh(ctx);
            }
            Do::NewTab(to) => {
                self.new_tab(ctx, to);
                self.quick = false;
            }
            Do::Back => {
                self.tabs[self.active].go_back(ctx, sort);
                self.arrived(ctx);
            }
            Do::Forward => {
                self.tabs[self.active].go_forward(ctx, sort);
                self.arrived(ctx);
            }
            Do::Up => {
                if let Some(folder) = folder {
                    self.go(ctx, folder.parent().map(Path::to_owned));
                }
            }
            Do::TypePath => {
                self.s.typing = Some(Typing::new(folder.as_deref()));
                self.s.folders.look(wake(ctx));
            }
            Do::Sort(by, descending) => {
                let sort = Sort { by, descending };
                if let Some(folder) = folder {
                    if sort == Sort::default() {
                        self.s.config.sorts.remove(&folder);
                    } else {
                        self.s.config.sorts.insert(folder, sort);
                    }
                }
                let tab = &mut self.tabs[self.active];
                tab.sort = sort;
                tab.arrange();
                tab.reveal = true;
            }
            Do::View => {
                let now = files::view_of(&self.tabs[self.active], &self.s);
                self.set_view(if now == View::List { View::Tiles } else { View::List });
            }
            Do::Hidden => {
                let on = !self.s.config.hidden_files;
                self.s.config.hidden_files = on;
                for tab in &mut self.tabs {
                    tab.show_hidden(on);
                }
            }
            Do::Zoom(by) => {
                const STEPS: [f32; 11] = [0.6, 0.7, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5];
                let z = &mut self.s.config.zoom;
                let now = STEPS.iter().position(|s| *s >= *z - 0.01).unwrap_or(4) as i32;
                *z = if by == 0 { 1.0 } else { STEPS[(now + by).clamp(0, 10) as usize] };
            }
            Do::Copy(cut) => {
                let paths = self.tabs[self.active].chosen_paths();
                if paths.is_empty() {
                    return;
                }
                if clip::put(window, &paths, cut) {
                    self.s.cut = if cut { paths } else { Vec::new() };
                } else {
                    self.s.jobs.problem("The clipboard is in use by another program.");
                }
            }
            Do::CopyPath => {
                let mut paths = self.tabs[self.active].chosen_paths();
                if paths.is_empty() {
                    paths.extend(folder);
                }
                let text: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                ctx.copy_text(text.join("\n"));
                self.s.jobs.good(if text.len() == 1 {
                    "Copied the path"
                } else {
                    "Copied the paths"
                });
            }
            Do::Paste => {
                if let Some(to) = folder {
                    self.paste(to);
                }
            }
            Do::PasteInto(to) => self.paste(to),
            Do::Rename => self.rename(),
            Do::RenameTo(path, name) => match rename::problem(&name) {
                Some(why) => self.s.jobs.problem(why),
                None => self.run(Op::Rename(vec![(path, name)])),
            },
            Do::Run(op) => self.run(op),
            Do::Bin => {
                // While it is being emptied, only how far that is gets shown.
                let busy = self.s.emptying.is_some();
                let find = if busy { Arc::new(Vec::new) } else { self.s.find_bins.clone() };
                let look = trash::Look::new(ctx, find);
                self.s.dialog = Some(Dialog::Bin(look));
            }
            Do::EmptyBin => {
                if let Some(Dialog::Bin(look)) = &self.s.dialog
                    && self.s.emptying.is_none()
                    && let Some((contents, files)) = look.take()
                {
                    self.s.jobs.close_bin();
                    self.s.emptying = Some(trash::Emptying::start(ctx, contents, files));
                }
            }
            Do::ShowBin => open::recycle_bin(),
            Do::NewFolder | Do::NewFile => {
                let Some(folder) = folder else { return };
                let new = what == Do::NewFolder;
                let name = if new { "New folder" } else { "New text.txt" };
                let path = folder.join(rename::free(name, new, |n| folder.join(n).exists()));
                self.tabs[self.active].set_search(String::new());
                self.s.jobs.run(if new {
                    Op::NewFolder(path)
                } else {
                    Op::NewFile(path, Arc::default())
                });
            }
            Do::Compress => {
                let tab = &self.tabs[self.active];
                let items = tab.chosen_paths();
                let (Some(first), Some(folder)) =
                    (items.first(), items.first().and_then(|i| i.parent()))
                else {
                    return;
                };
                let stem = if items.len() == 1 && !first.is_dir() {
                    first.file_stem()
                } else {
                    first.file_name()
                };
                let stem = match (items.len(), stem) {
                    (1, Some(stem)) => stem.to_string_lossy().into_owned(),
                    _ => tab::folder_name(folder),
                };
                let name = rename::free(&format!("{stem}.zip"), false, |n| folder.join(n).exists());
                let archive = folder.join(name);
                self.s.jobs.run(Op::Compress { items, archive });
            }
            Do::Extract(archive) => {
                let (Some(folder), Some(name)) = (archive.parent(), archive.file_stem()) else {
                    return;
                };
                let stem = name.to_string_lossy();
                let stem = stem.strip_suffix(".tar").unwrap_or(&stem);
                let to = folder.join(rename::free(stem, true, |n| folder.join(n).exists()));
                self.s.jobs.run(Op::Extract { archive, to });
            }
            Do::Delete => {
                let items = self.tabs[self.active].chosen_paths();
                if !items.is_empty() {
                    self.stay_near();
                    self.run(Op::Recycle(items));
                }
            }
            Do::Drag(paths) => {
                // Outside of tests, Windows takes over until the button is released.
                if window != 0 {
                    drag::start(window, &paths);
                    // egui never hears that the button was released.
                    ctx.input_mut(|i| i.pointer = Default::default());
                    ctx.stop_dragging();
                }
            }
            Do::Properties => {
                let paths = self.tabs[self.active].chosen_paths();
                if let Some(path) = paths.into_iter().next().or(folder) {
                    open::properties(window, path);
                }
            }
            Do::PropertiesOf(path) => open::properties(window, path),
            Do::WindowsMenu => {
                let paths = self.tabs[self.active].chosen_paths();
                let at = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_default()
                    * ctx.pixels_per_point();
                if let Some(w) = self.window {
                    self.look.release();
                    let ctx = ctx.clone();
                    open::menu(window, paths, w.on_screen(at.x as i32, at.y as i32), move || {
                        ctx.request_repaint()
                    });
                }
            }
            Do::Terminal(path) => open::terminal(path),
            Do::Pin(path) => {
                if !self.s.config.pinned.contains(&path) {
                    self.s.config.pinned.push(path);
                }
            }
            Do::Unpin(path) => self.s.config.pinned.retain(|p| *p != path),
            Do::QuickLook => {
                let tab = &self.tabs[self.active];
                self.quick = !self.quick && tab.focused().is_some() && tab.selected.len() == 1;
                self.look.play_or_pause(self.quick);
            }
            Do::Settings => self.s.dialog = Some(Dialog::Settings),
        }
    }

    /// After deleting, the next file is selected, so that one can go on.
    fn stay_near(&mut self) {
        let tab = &mut self.tabs[self.active];
        let rows: Vec<usize> = (0..tab.len()).filter(|&i| tab.is_selected(tab.item(i))).collect();
        let Some(last) = rows.last() else { return };
        let next =
            (last + 1..tab.len()).next().or_else(|| (0..*last).rev().find(|i| !rows.contains(i)));
        if let Some(path) = next.map(|i| tab.path(tab.item(i))) {
            // Only matters once the others are gone.
            tab.wanted = vec![path];
        }
    }

    fn open(&mut self, ctx: &Context, path: PathBuf) {
        self.s.typing = None;
        let (out, opened) = channel();
        let ctx2 = ctx.clone();
        // Something on a server that is switched off takes many seconds to say so.
        std::thread::spawn(move || {
            let ending = path.extension().map(|e| e.to_string_lossy().to_lowercase());
            let is_link = ending.as_deref() == Some("lnk");
            let target = is_link.then(|| open::target(&path)).flatten().filter(|t| t.is_dir());
            let _ = out.send(match target {
                Some(folder) => Opened::Folder(folder),
                None if path.is_dir() => Opened::Folder(path),
                None if path.exists() => Opened::File(path),
                None => Opened::Gone(path),
            });
            ctx2.request_repaint();
        });
        // Nearly always known at once, and then there is nothing to wait for.
        match opened.recv_timeout(Duration::from_millis(25)) {
            Ok(what) => self.enter(ctx, what),
            Err(_) => self.opening = Some(opened),
        }
    }

    fn enter(&mut self, ctx: &Context, what: Opened) {
        match what {
            Opened::Folder(path) => self.go(ctx, Some(path)),
            Opened::File(path) => {
                #[cfg(test)]
                self.opened.push(path);
                #[cfg(not(test))]
                open::open(self.s.jobs.owner.window, path);
            }
            Opened::Gone(path) => {
                self.s.jobs.problem(format!("{} is not there.", path.display()));
            }
        }
    }

    /// Another tab. A name that is half typed belongs to the one before.
    fn switch(&mut self, to: usize) {
        if self.active != to {
            self.active = to;
            self.s.renaming = None;
            self.s.typing = None;
        }
    }

    fn set_view(&mut self, view: View) {
        if self.tabs[self.active].is_visual() {
            self.s.config.visual_view = view;
        } else {
            self.s.config.view = view;
        }
        self.tabs[self.active].reveal = true;
    }

    fn paste(&mut self, to: PathBuf) {
        let Some((items, cut)) = clip::take(self.s.jobs.owner.window) else { return };
        if cut {
            clip::clear(self.s.jobs.owner.window);
            self.run(Op::Move { items, to });
        } else {
            self.run(Op::Copy { items, to });
        }
    }

    fn rename(&mut self) {
        let tab = &mut self.tabs[self.active];
        if tab.selected.len() < 2 {
            if let Some(e) = tab.focused() {
                self.s.renaming = Some(Renaming {
                    key: e.key(),
                    path: tab.path(e),
                    text: e.name.to_string(),
                    fresh: true,
                });
                tab.reveal = true;
            }
            return;
        }
        let chosen: Vec<&Entry> = tab.chosen();
        let items: Vec<PathBuf> = chosen.iter().map(|e| tab.path(e)).collect();
        if items.iter().any(|i| i.parent() != items[0].parent()) {
            return self.s.jobs.problem("Only files in the same folder can be renamed together.");
        }
        let names = chosen.iter().map(|e| (e.name.to_string(), e.is_folder())).collect();
        let taken =
            tab.all().filter(|e| !tab.is_selected(e)).map(|e| e.name.to_lowercase()).collect();
        self.s.dialog = Some(Dialog::RenameMany(Many { items, names, taken, rule: Rule::new() }));
    }

    // ---- Keys ----

    fn shortcuts(&mut self, ctx: &Context) {
        if self.s.dialog.is_some() || egui::Popup::is_any_open(ctx) {
            window::special_keys();
            return;
        }
        const CTRL: Modifiers = Modifiers::COMMAND;
        const ALT: Modifiers = Modifiers::ALT;
        const NONE: Modifiers = Modifiers::NONE;
        let shift = CTRL | Modifiers::SHIFT;
        let pressed = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        let typing = ctx.text_edit_focused();
        let searching = ctx.memory(|m| m.has_focus(Id::unique(bar::SEARCH)));
        let folder = self.tabs[self.active].folder.clone();
        let mut todo = Vec::new();
        // Those with more keys come first, as the others would take them too.
        let always: [(Modifiers, Key, Do); 14] = [
            (shift, Key::N, Do::NewFolder),
            (ALT, Key::ArrowLeft, Do::Back),
            (ALT, Key::ArrowRight, Do::Forward),
            (ALT, Key::ArrowUp, Do::Up),
            (ALT, Key::Enter, Do::Properties),
            (CTRL, Key::L, Do::TypePath),
            (ALT, Key::D, Do::TypePath),
            (CTRL, Key::H, Do::Hidden),
            (CTRL, Key::Comma, Do::Settings),
            (CTRL, Key::Plus, Do::Zoom(1)),
            (CTRL, Key::Equals, Do::Zoom(1)),
            (CTRL, Key::Minus, Do::Zoom(-1)),
            (CTRL, Key::Num0, Do::Zoom(0)),
            (CTRL, Key::T, Do::NewTab(folder.clone())),
        ];
        if pressed(shift, Key::T)
            && let Some(path) = self.closed.pop()
        {
            todo.push(Do::NewTab(Some(path)));
        }
        todo.extend(always.into_iter().filter(|(m, k, _)| pressed(*m, *k)).map(|(.., what)| what));
        if pressed(CTRL, Key::W) {
            if self.tabs.len() > 1 {
                self.close_tab(self.active);
            } else {
                self.closing = true;
            }
        }
        let count = self.tabs.len();
        if pressed(shift, Key::Tab) {
            self.switch((self.active + count - 1) % count);
        } else if pressed(CTRL, Key::Tab) {
            self.switch((self.active + 1) % count);
        }
        if pressed(CTRL, Key::B) {
            self.s.config.sidebar = !self.s.config.sidebar;
        }
        if pressed(CTRL, Key::P) {
            self.s.config.preview = !self.s.config.preview;
        }
        if pressed(CTRL, Key::Num1) {
            self.set_view(View::List);
        }
        if pressed(CTRL, Key::Num2) {
            self.set_view(View::Tiles);
        }
        if pressed(NONE, Key::F1) {
            self.s.dialog = Some(Dialog::Help);
        }
        if pressed(NONE, Key::F5) {
            self.tabs[self.active].refresh(ctx);
        }
        if let Some(folder) = &folder {
            if pressed(CTRL, Key::D) {
                todo.push(Do::Pin(folder.clone()));
            }
            if pressed(CTRL, Key::Backtick) {
                todo.push(Do::Terminal(folder.clone()));
            }
        }
        if pressed(CTRL, Key::F) || pressed(NONE, Key::F3) {
            self.quick = false;
            widgets::cursor_to_end(ctx, Id::unique(bar::SEARCH), &self.tabs[self.active].search);
        }
        let (back, forward) = ctx.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Extra1),
                i.pointer.button_pressed(PointerButton::Extra2),
            )
        });
        if back {
            todo.push(Do::Back);
        }
        if forward {
            todo.push(Do::Forward);
        }
        // The arrow keys move through the matches while one is still typing.
        if (!typing || searching) && self.s.typing.is_none() && folder.is_some() {
            self.arrows(ctx, searching);
            // Means nothing in a text box, so there is no doubt what it is for.
            if searching && pressed(NONE, Key::F2) {
                todo.push(Do::Rename);
            }
        }
        let special = window::special_keys();
        // The search box may just have let go of the keyboard.
        let typing = typing && ctx.text_edit_focused();
        if !typing && folder.is_some() {
            self.plain_keys(ctx, special, &mut todo);
        }
        self.s.todo.splice(0..0, todo);
    }

    fn arrows(&mut self, ctx: &Context, searching: bool) {
        let tab = &mut self.tabs[self.active];
        let tiles = files::view_of(tab, &self.s) == View::Tiles && !self.quick;
        let row = if tiles { tab.columns as isize } else { 1 };
        let page = tab.page as isize;
        let end = tab.len() as isize;
        let mut keys = vec![
            (Key::ArrowDown, row),
            (Key::ArrowUp, -row),
            (Key::PageDown, page),
            (Key::PageUp, -page),
        ];
        if !searching {
            keys.extend([(Key::Home, -end), (Key::End, end)]);
            // In a film or a list, left and right have no meaning of their own.
            if tiles || self.quick {
                keys.extend([(Key::ArrowRight, 1), (Key::ArrowLeft, -1)]);
            }
        }
        let mut left = searching && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Tab));
        for (key, by) in keys {
            for (modifiers, extend) in [(Modifiers::SHIFT, true), (Modifiers::NONE, false)] {
                while ctx.input_mut(|i| i.consume_key(modifiers, key)) {
                    tab.step(by, extend);
                    left = searching;
                }
            }
        }
        // From here on the keys are for the files that were found. Letters still go on searching.
        if left {
            ctx.memory_mut(|m| {
                m.surrender_focus(Id::unique(bar::SEARCH));
                // Tab would go on to the next button instead.
                m.move_focus(egui::FocusDirection::None);
            });
        }
    }

    fn plain_keys(&mut self, ctx: &Context, special: window::Special, todo: &mut Vec<Do>) {
        let pressed = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        const CTRL: Modifiers = Modifiers::COMMAND;
        const NONE: Modifiers = Modifiers::NONE;
        let shift = CTRL | Modifiers::SHIFT;
        let tab = &mut self.tabs[self.active];
        if pressed(shift, Key::C) {
            todo.push(Do::CopyPath);
        }
        if pressed(CTRL, Key::A) {
            tab.select_all();
        }
        if pressed(CTRL, Key::Z) {
            self.look.release();
            self.s.jobs.undo();
        }
        if pressed(Modifiers::SHIFT, Key::Delete) || special.erase {
            let items = tab.chosen_paths();
            if !items.is_empty() {
                self.look.release();
                self.s.dialog = Some(Dialog::Erase(items));
            }
        }
        // With something in the search box, this is about its last letter.
        if !tab.search.is_empty() && pressed(NONE, Key::Backspace) {
            tab.search.pop();
            tab.search_changed();
            widgets::cursor_to_end(ctx, Id::unique(bar::SEARCH), &tab.search);
        }
        let keys = [(Key::Delete, Do::Delete), (Key::F2, Do::Rename), (Key::Backspace, Do::Up)];
        todo.extend(keys.into_iter().filter(|(k, _)| pressed(NONE, *k)).map(|(_, what)| what));
        // A button that was reached with Tab wants these two for itself.
        let button = ctx.memory(|m| m.focused().is_some());
        if !button && pressed(NONE, Key::Enter) {
            todo.push(Do::OpenChosen);
        }
        if !button && pressed(NONE, Key::Space) {
            todo.push(Do::QuickLook);
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(t) if t == " ")));
        }
        let tab = &mut self.tabs[self.active];
        if pressed(NONE, Key::Escape) {
            if self.quick {
                todo.push(Do::QuickLook);
            } else if !tab.search.is_empty() {
                tab.search.clear();
                tab.search_changed();
            } else {
                tab.select_none();
            }
        }
        let (mut copied, mut cut, mut pasted, mut typed) =
            (false, false, special.paste, String::new());
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    Event::Copy => copied = true,
                    Event::Cut => cut = true,
                    Event::Paste(_) | Event::PasteImage(_) => pasted = true,
                    Event::Text(t) => typed.push_str(t),
                    _ => {}
                }
            }
        });
        // Text that is selected in the preview is meant to be copied, not the file.
        let words =
            ctx.plugin::<egui::text_selection::LabelSelectionState>().lock().has_selection();
        if copied && !words {
            todo.push(Do::Copy(false));
        }
        if cut && !special.erase {
            todo.push(Do::Copy(true));
        }
        if pasted {
            todo.push(Do::Paste);
        }
        let typed = typed.trim_start();
        if !typed.is_empty() {
            // The box gets the keyboard now, and would add the same letters again.
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
            self.quick = false;
            tab.search.push_str(typed);
            tab.search_changed();
            widgets::cursor_to_end(ctx, Id::unique(bar::SEARCH), &tab.search);
        }
    }

    // ---- Settings ----

    fn apply_config(&mut self, ctx: &Context) {
        let c = &self.s.config;
        let dark = ctx.theme() == egui::Theme::Dark;
        let wanted = (c.theme, c.dark_theme.clone(), c.light_theme.clone(), c.zoom.to_bits(), dark);
        if self.applied.as_ref() == Some(&wanted) {
            return;
        }
        let themes = [theme::named(&c.dark_theme, true), theme::named(&c.light_theme, false)];
        theme::wear(ctx, themes[0], themes[1]);
        ctx.set_theme(match c.theme {
            Theme::System => ThemePreference::System,
            Theme::Dark => ThemePreference::Dark,
            Theme::Light => ThemePreference::Light,
        });
        ctx.set_zoom_factor(c.zoom);
        // egui itself only knows from the next frame on.
        let dark = match c.theme {
            Theme::System => ctx.system_theme() != Some(egui::Theme::Light),
            Theme::Dark => true,
            Theme::Light => false,
        };
        if let Some(w) = self.window {
            w.colour_frame(themes[usize::from(!dark)], dark);
        }
        self.applied = Some(wanted);
    }

    /// Saves a moment after the last change, so pulling an edge does not write a hundred files.
    fn save_config(&mut self, ctx: &Context) {
        if let Some((at, maximized)) = self.window.and_then(Window::placement) {
            self.s.config.window = Some(at);
            self.s.config.maximized = maximized;
        }
        self.s.config.tabs = self.tabs.iter().filter_map(|t| t.folder.clone()).collect();
        self.s.config.active = self.active;
        if self.s.config == self.saved {
            self.save_at = None;
            return;
        }
        let now = Instant::now();
        let due = *self.save_at.get_or_insert(now + SAVE_AFTER);
        if now >= due {
            self.write_config();
        }
        if let Some(at) = self.save_at {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
    }

    fn write_config(&mut self) {
        self.save_at = None;
        if self.s.config == self.saved {
            return;
        }
        if let Some(path) = &self.config_path
            && let Err(e) = self.s.config.save(path)
        {
            // Keep the dirty copy for a delayed retry and for on_exit.
            self.save_at = Some(Instant::now() + Duration::from_secs(10));
            self.s.jobs.problem(format!("Settings could not be saved: {e}"));
            return;
        }
        self.saved = self.s.config.clone();
    }
}
