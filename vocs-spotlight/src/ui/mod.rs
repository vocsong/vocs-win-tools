//! The window: one line to type in, and what was found below it.

mod curve;
mod glass;
mod icons;
mod results;
mod settings;
mod theme;
mod tray;
mod widgets;
mod window;

#[cfg(test)]
mod tests;

use crate::model::commands::{self, Command};
use crate::model::config::{Config, Theme};
use crate::model::engine::{Answer, Asked as Question, Engine, Wake};
use crate::model::format::count;
use crate::model::query::{Hit, Scope, Target};
use crate::sys::hook::{self, Hook};
use crate::sys::{Com, launch, screen, winlist};
use eframe::egui::{
    self, FontId, Id, Key, Modifiers, Rect, RichText, TextEdit, ThemePreference, Ui, UiBuilder,
    ViewportCommand, pos2, vec2,
};
use glass::Glass;
use icons::{Icons, Peeker};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use theme::{Palette, glyph};
use tray::{Asked, Tray};
use window::{Area, Other, Window};

pub use tray::wake_other;
pub use window::{Only, instance_name};

/// How things are laid out, before the display scale.
pub mod size {
    pub const WIDTH: f32 = 700.0;
    pub const PREVIEW: f32 = 300.0;
    pub const BAR: f32 = 58.0;
    pub const ROW: f32 = 42.0;
    pub const ROWS: usize = 8;
    pub const FOOT: f32 = 34.0;
    pub const PAD: f32 = 8.0;
    pub const SETTINGS: f32 = 560.0;

    /// The native window is larger than what looks like the window.
    pub fn with_shadow(size: eframe::egui::Vec2) -> eframe::egui::Vec2 {
        size + eframe::egui::Vec2::splat(2.0 * super::curve::MARGIN)
    }
}

/// Typed text is kept for this long after closing, in case it was closed by accident.
const KEEP_TEXT: Duration = Duration::from_secs(45);
const SEARCH: &str = "Search";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Search,
    Settings,
}

/// What to do with a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Open,
    Folder,
    Admin,
    Copy,
}

/// How the app was started.
#[derive(Clone, Debug, Default)]
pub struct Start {
    /// Without showing the window.
    pub quiet: bool,
}

pub struct App {
    engine: Engine,
    config: Config,
    config_path: Option<PathBuf>,
    /// As it is on disk.
    saved: Config,
    save_error: Option<String>,
    applied_skip: Vec<String>,
    applied: Option<(Theme, f32, bool, [&'static str; 2])>,

    page: Page,
    settings: settings::Settings,
    text: String,
    scope: Scope,
    shown: Arc<Answer>,
    asked: Question,
    /// Distinguishes repeated requests for the same text, including A → B → A.
    serial: u64,
    /// Which rows the user could see when pressing a numbered shortcut.
    rendered: Option<u64>,
    /// A refresh removed the selected target. Wait for its replacement to be drawn.
    selection_replaced: bool,
    asked_at: Option<Instant>,
    /// What was known when it was asked.
    revision: u64,
    selected: usize,
    /// Move the list so that the selected row can be seen.
    reveal: bool,
    /// An explicit Enter for the pending query. A row action must never be deferred.
    waiting: Option<How>,
    /// A command that waits for a second Enter.
    armed: Option<Command>,
    /// Shows what is used most though nothing is typed.
    recents: bool,
    problem: Option<String>,
    icons: Icons,
    /// The same, larger, for the preview.
    large: Icons,
    peeker: Peeker,

    window: Option<Window>,
    /// What is behind the window, unless it is solid.
    glass: Option<Arc<Glass>>,
    tray: Option<Tray>,
    hook: Option<Hook>,
    open: bool,
    /// Closing the window really ends the app.
    quitting: bool,
    /// Since when it is open, to uncloak it once it is drawn.
    opened: Opened,
    screen: Option<Area>,
    /// Whether there was to be glass, and the scale, when the picture was taken.
    behind: (bool, f32),
    before: Option<Other>,
    closed: Option<Instant>,
    /// Problems from the threads that open things.
    failed: Arc<Mutex<Option<String>>>,
    wake: Wake,
}

#[derive(Clone, Copy, Debug, Default)]
struct Opened {
    frames: u32,
    uncloaked: bool,
    /// It had the keyboard. From then on, losing it closes the window.
    focused: bool,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: Config,
        config_path: Option<PathBuf>,
        start: &Start,
    ) -> Self {
        hook::stop_raw_input();
        let window = Window::of(cc);
        if let Some(w) = window {
            w.cloak(true);
            w.prepare();
        }
        let ctx = cc.egui_ctx.clone();
        let wake: Wake = Arc::new(move || ctx.request_repaint());
        let engine = Engine::start(&config, config_path.is_some(), wake.clone());
        let mut app = Self::with_engine(&cc.egui_ctx, engine, config, config_path, wake.clone());
        let name = window::instance_name(app.config_path.as_deref());
        app.tray = Tray::new(&name, wake);
        app.window = window;
        app.hook = Some(Hook::start(app.config.hotkey, Arc::new(|| tray::ask(Asked::Toggle))));
        app.engine.refresh();
        if !start.quiet {
            tray::ask(Asked::Show);
        }
        app
    }

    /// Everything but the native window.
    fn with_engine(
        ctx: &egui::Context,
        engine: Engine,
        config: Config,
        config_path: Option<PathBuf>,
        wake: Wake,
    ) -> Self {
        theme::install(ctx);
        Self {
            engine,
            saved: config.clone(),
            save_error: None,
            applied_skip: config.skip.clone(),
            config,
            config_path,
            applied: None,
            page: Page::Search,
            settings: settings::Settings::default(),
            text: String::new(),
            scope: Scope::All,
            shown: Arc::default(),
            asked: Question::default(),
            serial: 0,
            rendered: None,
            selection_replaced: false,
            asked_at: None,
            revision: 0,
            selected: 0,
            reveal: false,
            waiting: None,
            armed: None,
            recents: false,
            problem: None,
            icons: Icons::new(wake.clone()),
            large: Icons::new(wake.clone()),
            peeker: Peeker::new(wake.clone()),
            window: None,
            glass: None,
            tray: None,
            hook: None,
            open: false,
            quitting: false,
            opened: Opened::default(),
            screen: None,
            behind: (false, 0.0),
            before: None,
            closed: None,
            failed: Arc::default(),
            wake,
        }
    }
}

/// Whether this is a path rather than words.
fn query_path(text: &str) -> bool {
    crate::model::query::as_path(text.trim_start(), "").is_some()
}

/// What to give vocs-explorer, if this is something for it.
fn for_explorer(target: &Target, how: How) -> Option<Vec<String>> {
    let path = target.path()?.to_owned();
    match (target, how) {
        (Target::File { dir: true, .. }, How::Open) => Some(vec![path]),
        // Files are selected anyway. Without this it would go into the folder.
        (Target::File { dir: true, .. }, How::Folder) => Some(vec!["--select".into(), path]),
        (_, How::Folder) => Some(vec![path]),
        _ => None,
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.step(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config();
        self.engine.close();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
}

impl App {
    fn step(&mut self, ctx: &egui::Context) {
        for asked in self.tray.as_ref().map(Tray::take).unwrap_or_default() {
            match asked {
                Asked::Toggle if self.open => self.close(true),
                Asked::Toggle | Asked::Show => self.show(ctx),
                Asked::Settings => {
                    self.show(ctx);
                    self.page = Page::Settings;
                }
                Asked::Quit => self.quit(ctx),
            }
        }
        // Alt+F4 means this search, not the hotkey.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close(true);
        }
        self.apply_config(ctx);
        let failed = self.failed.lock().unwrap().take();
        if let Some(problem) = failed {
            self.show(ctx);
            self.problem = Some(problem);
        }
        self.icons.poll(ctx);
        self.large.poll(ctx);
        self.follow_changes(ctx);
        self.take_answer(ctx);
        self.follow_window(ctx);
        if let Some(tray) = &mut self.tray
            && let Some(delay) =
                tray.show(&format!("vocs spotlight ({})", self.config.hotkey.name()))
        {
            ctx.request_repaint_after(delay);
        }
    }

    fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn show(&mut self, ctx: &egui::Context) {
        self.engine.refresh();
        self.page = Page::Search;
        self.problem = None;
        self.waiting = None;
        self.rendered = None;
        self.selection_replaced = false;
        self.armed = None;
        if self.closed.is_none_or(|at| at.elapsed() > KEEP_TEXT) {
            self.text.clear();
        }
        widgets::put_cursor(ctx, Id::unique(SEARCH), &self.text, true);
        self.recents = false;
        self.selected = 0;
        self.peeker.forget();
        self.ask();
        if self.open {
            if let Some(w) = self.window {
                w.to_front();
            }
            return;
        }
        self.open = true;
        self.opened = Opened::default();
        if let Some(w) = self.window {
            self.before = Other::in_front(w).or(self.before);
            self.screen = Window::screen_of_mouse().or_else(|| w.screen());
            // It may have closed a moment ago, and must not see itself.
            if self.closed.is_some_and(|at| at.elapsed() < Duration::from_millis(100)) {
                screen::settle();
            }
        }
        self.look_behind(ctx);
        ctx.request_repaint();
    }

    /// Takes the picture for the glass. The window must not be seen while this happens.
    fn look_behind(&mut self, ctx: &egui::Context) {
        let Some(on) = self.screen.filter(|_| self.window.is_some()) else { return };
        self.glass = None;
        if self.config.glass {
            let size = glass::largest() * ctx.pixels_per_point();
            let area = window::place(on, size.x.ceil() as i32, size.y.ceil() as i32, 0);
            let at = pos2(area[0] as f32, area[1] as f32);
            self.glass = screen::capture(area).map(|i| Arc::new(Glass::new(ctx, &i, at)));
        }
        self.behind = (self.config.glass, ctx.pixels_per_point());
    }

    /// With `back`, the program that was used before gets the keyboard again.
    fn close(&mut self, back: bool) {
        if !self.open {
            return;
        }
        self.open = false;
        self.closed = Some(Instant::now());
        self.scope = Scope::All;
        self.waiting = None;
        self.armed = None;
        self.glass = None;
        self.save_config();
        if let Some(w) = self.window {
            w.cloak(true);
            if back
                && w.is_in_front()
                && let Some(before) = self.before
            {
                before.to_front();
            }
        }
        (self.wake)();
    }

    /// The size of the window as it should be now.
    fn wanted_size(&self) -> egui::Vec2 {
        if self.page == Page::Settings {
            return vec2(size::WIDTH, size::SETTINGS);
        }
        let rows = self.shown.hits.len().min(size::ROWS);
        if !self.has_list() {
            return vec2(size::WIDTH, size::BAR);
        }
        let (width, rows) = match self.config.preview {
            true => (size::WIDTH + size::PREVIEW, size::ROWS),
            false => (size::WIDTH, rows),
        };
        vec2(width, size::BAR + rows as f32 * size::ROW + 2.0 * size::PAD + size::FOOT)
    }

    fn has_list(&self) -> bool {
        let typed = !self.text.trim().is_empty() || self.recents || self.scope != Scope::All;
        (typed && !self.shown.hits.is_empty())
            || self.problem.is_some()
            || self.save_error.is_some()
    }

    fn follow_window(&mut self, ctx: &egui::Context) {
        let Some(w) = self.window else { return };
        if !self.open {
            // Something that was opened took the keyboard, or nothing did.
            let long = self.closed.is_some_and(|at| at.elapsed() > Duration::from_secs(2));
            if w.is_in_front() && self.before.is_some() {
                match long {
                    true => self.before.take().into_iter().for_each(Other::to_front),
                    false => ctx.request_repaint_after(Duration::from_millis(500)),
                }
            }
            return;
        }
        let scale = ctx.pixels_per_point();
        let size = self.wanted_size() * scale;
        let around = (curve::MARGIN * scale).round() as i32;
        let placed = self
            .screen
            .is_none_or(|s| w.fit(s, size.x.round() as i32, size.y.round() as i32, around));
        self.opened.frames += 1;
        if !self.opened.uncloaked {
            // The first frame still has the old size.
            if (placed && self.opened.frames > 1) || self.opened.frames > 6 {
                w.cloak(false);
                w.to_front();
                self.opened.uncloaked = true;
            }
            ctx.request_repaint();
            return;
        }
        if self.behind != (self.config.glass, scale) {
            w.cloak(true);
            screen::settle();
            self.look_behind(ctx);
            w.cloak(false);
            ctx.request_repaint();
        }
        if w.is_in_front() {
            self.opened.focused = true;
        } else if self.opened.focused {
            self.close(false);
        } else if self.opened.frames < 30 {
            w.to_front();
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    fn apply_config(&mut self, ctx: &egui::Context) {
        let c = &self.config;
        let themes = [theme::named(&c.dark_theme, true), theme::named(&c.light_theme, false)];
        let dark = match c.theme {
            Theme::System => ctx.system_theme() != Some(egui::Theme::Light),
            Theme::Dark => true,
            Theme::Light => false,
        };
        let wanted = (c.theme, c.zoom, dark, themes.map(|t| t.name));
        if self.applied == Some(wanted) {
            return;
        }
        theme::wear(ctx, themes[0], themes[1]);
        ctx.set_theme(match c.theme {
            Theme::System => ThemePreference::System,
            Theme::Dark => ThemePreference::Dark,
            Theme::Light => ThemePreference::Light,
        });
        ctx.set_zoom_factor(c.zoom);
        self.applied = Some(wanted);
    }

    fn save_config(&mut self) {
        if self.config.skip != self.applied_skip {
            self.engine.rescan(&self.config);
            self.applied_skip.clone_from(&self.config.skip);
        }
        self.save_error = None;
        if self.config == self.saved {
            return;
        }
        if let Some(path) = &self.config_path
            && let Err(e) = self.config.save(path)
        {
            // Retry at the next close or on exit, even if nothing else changes.
            self.save_error = Some(format!("Could not save settings. Will retry on close. {e}"));
            return;
        }
        self.saved.clone_from(&self.config);
    }

    fn ask(&mut self) {
        self.asked = Question { text: self.text.clone(), scope: self.scope };
        self.asked_at = Some(Instant::now());
        self.revision = self.engine.revision();
        // Remembered for when it is closed.
        if let Some(path) = self.engine.running(launch::EXPLORER) {
            self.config.explorer = Some(path);
        }
        self.serial = self.engine.ask(self.asked.clone());
    }

    /// Asks again when there is something new to find, and all the time during the first scan.
    fn follow_changes(&mut self, ctx: &egui::Context) {
        const AGAIN: Duration = Duration::from_millis(500);
        let status = self.engine.status();
        if !self.open {
            return;
        }
        let first = status.first && status.scanning.is_some();
        if self.current() && (first || self.revision != self.engine.revision()) {
            match self.asked_at.is_none_or(|at| at.elapsed() >= AGAIN) {
                true => self.ask(),
                false => ctx.request_repaint_after(AGAIN),
            }
        }
        if status.scanning.is_some() {
            ctx.request_repaint_after(AGAIN);
        }
    }

    fn take_answer(&mut self, ctx: &egui::Context) {
        let answer = self.engine.answer();
        if Arc::ptr_eq(&answer, &self.shown)
            || answer.to != self.asked
            || answer.serial != self.serial
        {
            return;
        }
        // The same question again. What is selected must not become something else under the finger.
        let selected = self.hit().filter(|_| self.shown.to == answer.to);
        let still =
            selected.and_then(|old| answer.hits.iter().position(|h| h.target == old.target));
        if selected.is_some() && still.is_none() {
            // Input for this frame was sent while the previous answer was on screen.
            self.selection_replaced = true;
            self.armed = None;
        }
        self.shown = answer;
        // A background check may have finished while the answer was pending. Revisit its
        // revision even if this was the final wake from any worker.
        if self.revision != self.engine.revision() {
            ctx.request_repaint();
        }
        self.reveal |= still.is_some_and(|row| row != self.selected);
        self.selected = still.unwrap_or(self.selected).min(self.shown.hits.len().saturating_sub(1));
        if let Some(how) = self.waiting.take()
            && self.open
            && self.page == Page::Search
        {
            self.act(ctx, how);
        }
    }

    fn current(&self) -> bool {
        self.shown.serial == self.serial && self.shown.to == self.asked
    }

    fn hit(&self) -> Option<&Hit> {
        self.shown.hits.get(self.selected)
    }

    /// Does it to the selected result.
    fn act(&mut self, ctx: &egui::Context, how: How) {
        if self.selection_replaced || !self.current() || !self.has_list() {
            return;
        }
        let Some(hit) = self.hit().cloned() else { return };
        self.problem = None;
        if how == How::Copy {
            let text = match &hit.target {
                Target::Answer(value) => value.clone(),
                Target::Url(url) | Target::Web(url) => url.clone(),
                Target::Run(line) => line.clone(),
                other => other.path().unwrap_or(&hit.title).to_owned(),
            };
            ctx.copy_text(text);
            self.close(true);
            return;
        }
        if let Target::Command(command) = hit.target
            && command.asks().is_some()
            && self.armed != Some(command)
        {
            self.armed = Some(command);
            return;
        }
        if how == How::Folder && hit.target.path().is_none() {
            return;
        }
        if let Some(id) = hit.target.id().filter(|_| how != How::Folder) {
            self.engine.picked(id, &self.asked.text);
        }
        self.text.clear();
        match hit.target {
            Target::Answer(value) => {
                ctx.copy_text(value);
                self.close(true);
            }
            Target::Window { hwnd, .. } if how == How::Open => {
                // While the keyboard is still ours to give away.
                winlist::bring_to_front(hwnd);
                self.close(false);
            }
            Target::Command(Command::Settings) => self.page = Page::Settings,
            Target::Command(Command::Reindex) => {
                self.engine.rescan(&self.config);
                self.close(true);
            }
            Target::Command(Command::Quit) => self.quit(ctx),
            target => {
                self.close(false);
                self.launch(target, how);
            }
        }
    }

    /// Where vocs-explorer may be, best first. The one in use is the one that is wanted.
    fn known_explorers(&self) -> Vec<String> {
        let running = self.engine.running(launch::EXPLORER);
        running.into_iter().chain(self.config.explorer.clone()).collect()
    }

    /// Beside the window. Some programs take seconds to answer.
    fn launch(&self, target: Target, how: How) {
        let (failed, wake) = (self.failed.clone(), self.wake.clone());
        let folder = for_explorer(&target, how).filter(|_| self.config.use_explorer);
        let known = self.known_explorers();
        if self.window.is_none() {
            // Tests must not start anything.
            let explorer = folder.zip(launch::find_explorer(known));
            *failed.lock().unwrap() = Some(match explorer {
                Some((what, explorer)) => format!("Would open {} with {explorer}", what.join(" ")),
                None => format!("Would open {target:?}"),
            });
            return;
        }
        let _ = std::thread::Builder::new().name("open".into()).spawn(move || {
            let _com = Com::new();
            // Windows itself does it if that does not start.
            let explorer = folder.and_then(|what| Some((what, launch::find_explorer(known)?)));
            if explorer.is_some_and(|(what, explorer)| launch::explore(&explorer, &what).is_ok()) {
                return;
            }
            let admin = how == How::Admin;
            let done = match (&target, target.path()) {
                (_, Some(path)) if how == How::Folder => launch::show_in_folder(path),
                (Target::Window { .. }, Some(path)) => launch::open(path, None, admin),
                (Target::App { id, .. }, _) => launch::open(&launch::app_address(id), None, admin),
                (Target::File { path, .. }, _) => launch::open(path, None, admin),
                (Target::Page(at), _) => {
                    launch::open(at, None, admin && commands::Page::is_tool(at))
                }
                (Target::Url(at) | Target::Web(at), _) => launch::open(at, None, false),
                (Target::Run(line), _) => launch::run(line, admin),
                (Target::Command(what), _) => launch::command(*what),
                (Target::Window { .. } | Target::Answer(_), _) => Ok(()),
            };
            if let Err(e) = done {
                *failed.lock().unwrap() = Some(e);
                wake();
            }
        });
    }

    fn draw(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui.visuals());
        // What was opened may take a second to appear. Until then the keyboard is still here, and
        // what is typed must not start anything else.
        if !self.open {
            return;
        }
        let window = ui.max_rect().shrink(curve::MARGIN);
        // The shadow is not part of the window, so that is a click somewhere else.
        let beside = |i: &egui::InputState| {
            i.pointer.any_pressed()
                && i.pointer.interact_pos().is_some_and(|at| !window.contains(at))
        };
        if ui.input(beside) {
            return self.close(true);
        }
        let Some(glass) = self.glass.clone() else {
            curve::window(ui.painter(), window, p);
            ui.scope_builder(UiBuilder::new().max_rect(window), |ui| self.page(ui, p));
            curve::edge(ui.painter(), window, p);
            return;
        };
        let [x, y] = self.window.map_or([0, 0], Window::origin);
        let clear = glass::on_glass(p);
        // Settings has more small print, and takes its colours from the theme itself.
        let p = if self.page == Page::Settings { p } else { &clear };
        glass.window(ui.painter(), window, pos2(x as f32, y as f32), p);
        ui.scope_builder(UiBuilder::new().max_rect(window), |ui| self.page(ui, p));
    }

    fn page(&mut self, ui: &mut Ui, p: &Palette) {
        match self.page {
            Page::Search => {
                let enter = self.keys(ui.ctx());
                self.bar(ui, p);
                if let Some(how) = enter
                    && self.open
                    && self.page == Page::Search
                {
                    if self.current() {
                        self.act(ui.ctx(), how);
                    } else if self.shown.to != self.asked || self.shown.hits.is_empty() {
                        // Only defer Enter for a new query. A refresh may remove a selected row.
                        self.waiting = Some(how);
                    }
                }
                self.rendered = None;
                if self.has_list() {
                    self.results(ui, p);
                    self.rendered = Some(self.shown.serial);
                    self.selection_replaced = false;
                }
            }
            Page::Settings => {
                let escape = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
                if settings::show(self, ui) || escape {
                    self.page = Page::Search;
                    self.save_config();
                    widgets::put_cursor(ui.ctx(), Id::unique(SEARCH), &self.text, false);
                    self.ask();
                }
            }
        }
    }

    /// Everything the text field would otherwise take for itself. Returns what Enter asks for, which
    /// has to wait for everything else that was pressed since the last frame.
    fn keys(&mut self, ctx: &egui::Context) -> Option<How> {
        // Holding Enter down must not answer the question whether to shut down.
        let held = |e: &egui::Event| {
            matches!(e, egui::Event::Key { key: Key::Enter, pressed: true, repeat: true, .. })
        };
        ctx.input_mut(|i| i.events.retain(|e| !held(e)));
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let pressed = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        const NUMBERS: [Key; size::ROWS] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
        ];
        for (i, key) in NUMBERS.into_iter().enumerate() {
            if pressed(Modifiers::COMMAND, key)
                && self.current()
                && self.rendered == Some(self.serial)
                && i < self.shown.hits.len()
            {
                self.select(i);
                self.act(ctx, How::Open);
            }
        }
        if pressed(Modifiers::NONE, Key::ArrowDown) {
            if self.has_list() {
                self.go(1);
            } else if self.text.trim().is_empty() {
                self.recents = true;
            }
        }
        if pressed(Modifiers::NONE, Key::ArrowUp) {
            match self.recents && self.selected == 0 && self.text.is_empty() {
                true => self.recents = false,
                false => self.go(-1),
            }
        }
        for (key, by) in [(Key::PageDown, size::ROWS as i32), (Key::PageUp, -(size::ROWS as i32))] {
            if pressed(Modifiers::NONE, key) && !self.shown.hits.is_empty() {
                let to = self.selected as i32 + by;
                self.select(to.clamp(0, self.shown.hits.len() as i32 - 1) as usize);
            }
        }
        for (modifiers, back) in [(Modifiers::SHIFT, true), (Modifiers::NONE, false)] {
            if pressed(modifiers, Key::Tab) {
                self.tab(ctx, back);
            }
        }
        if pressed(Modifiers::COMMAND, Key::Comma) {
            self.waiting = None;
            self.page = Page::Settings;
        }
        if pressed(Modifiers::NONE, Key::Escape) {
            if self.armed.take().is_some() || self.problem.take().is_some() {
            } else if !self.text.is_empty() || self.scope != Scope::All || self.recents {
                self.text.clear();
                self.scope = Scope::All;
                self.recents = false;
                self.changed();
            } else {
                self.close(true);
            }
        }
        let cursor =
            TextEdit::load_state(ctx, Id::unique(SEARCH)).and_then(|s| s.cursor.char_range());
        let nothing_marked = cursor.is_none_or(|c| c.is_empty());
        let at_end =
            cursor.is_none_or(|c| c.is_empty() && c.primary.index.0 >= self.text.chars().count());
        if at_end && self.has_list() && pressed(Modifiers::NONE, Key::ArrowRight) {
            self.config.preview = true;
        }
        if at_end
            && self.config.preview
            && self.has_list()
            && pressed(Modifiers::NONE, Key::ArrowLeft)
        {
            self.config.preview = false;
        }
        // Without anything marked, copying means the result.
        let copies = |e: &egui::Event| matches!(e, egui::Event::Copy);
        if nothing_marked && self.has_list() && ctx.input(|i| i.events.iter().any(copies)) {
            ctx.input_mut(|i| i.events.retain(|e| !copies(e)));
            self.act(ctx, How::Copy);
        }
        let mut enter = None;
        // More keys first, because fewer also fit when more are held.
        for (modifiers, how) in [
            (ctrl_shift, How::Admin),
            (Modifiers::COMMAND, How::Folder),
            (Modifiers::NONE, How::Open),
        ] {
            if pressed(modifiers, Key::Enter) {
                enter = Some(how);
            }
        }
        enter
    }

    /// Completes a path, or changes what is searched.
    fn tab(&mut self, ctx: &egui::Context, back: bool) {
        if query_path(&self.text) {
            // What is shown may still be about another folder.
            if !self.current() {
                return;
            }
            // The first row is the folder itself when nothing after it is typed.
            let whole = self.scope != Scope::Files && self.text.ends_with(['\\', '/', '~']);
            let at = if whole && self.selected == 0 { 1 } else { self.selected };
            if let Some(Hit { target: Target::File { path, dir }, .. }) = self.shown.hits.get(at) {
                let end = if *dir && !path.ends_with('\\') { "\\" } else { "" };
                self.text = format!("{path}{end}");
                widgets::put_cursor(ctx, Id::unique(SEARCH), &self.text, false);
                self.changed();
            }
            return;
        }
        self.scope = self.scope.next(back);
        self.changed();
    }

    /// Round and round.
    fn go(&mut self, by: i32) {
        let n = self.shown.hits.len() as i32;
        if n > 0 {
            self.select((self.selected as i32 + by).rem_euclid(n) as usize);
        }
    }

    fn select(&mut self, row: usize) {
        self.armed = None;
        self.selected = row;
        self.reveal = true;
    }

    /// Something else is wanted now.
    fn changed(&mut self) {
        self.selection_replaced = false;
        self.selected = 0;
        self.reveal = true;
        self.armed = None;
        self.waiting = None;
        self.problem = None;
        self.ask();
    }

    fn bar(&mut self, ui: &mut Ui, p: &Palette) {
        let bar = Rect::from_min_size(ui.max_rect().min, vec2(ui.max_rect().width(), size::BAR));
        let icon = pos2(bar.left() + 28.0, bar.center().y);
        widgets::glyph_at(ui.painter(), icon, glyph::SEARCH, 18.0, p.dim);

        let mut right = bar.right() - 14.0;
        if self.scope != Scope::All {
            let font = theme::body();
            let text = ui.painter().layout_no_wrap(self.scope.name().into(), font, p.on_accent);
            let chip = Rect::from_min_max(
                pos2(right - text.size().x - 18.0, bar.center().y - 12.0),
                pos2(right, bar.center().y + 12.0),
            );
            ui.painter().rect_filled(chip, 12.0, p.accent);
            ui.painter().galley(chip.center() - text.size() / 2.0, text, p.on_accent);
            right = chip.left() - 8.0;
        } else if self.text.is_empty() {
            let place =
                Rect::from_center_size(pos2(right - 14.0, bar.center().y), vec2(28.0, 28.0));
            let gear = |ui: &mut Ui| widgets::icon_button(ui, glyph::SETTINGS, "Settings (Ctrl+,)");
            if ui.scope_builder(UiBuilder::new().max_rect(place), gear).inner.clicked() {
                self.page = Page::Settings;
            }
            right = place.left() - 8.0;
        }

        let font = FontId::proportional(21.0);
        let high = ui.fonts_mut(|f| f.row_height(&font));
        let room = Rect::from_min_max(
            pos2(bar.left() + 50.0, bar.center().y - high / 2.0),
            pos2(right, bar.center().y + high / 2.0),
        );
        let status = self.engine.status();
        let hint = match status.scanning {
            Some(n) if status.first => {
                format!("Search  ·  reading your drives, {} files so far", count(n))
            }
            _ => match self.scope {
                Scope::All => SEARCH.to_owned(),
                scope => format!("Search {}", scope.name().to_lowercase()),
            },
        };
        let edit = TextEdit::singleline(&mut self.text)
            .id(Id::unique(SEARCH))
            .font(font.clone())
            .hint_text(RichText::new(hint).font(font).color(p.faint))
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .return_key(None)
            .desired_width(room.width());
        let r = ui
            .scope_builder(UiBuilder::new().max_rect(room), |ui| ui.add_sized(room.size(), edit))
            .inner;
        ui.ctx().accesskit_node_builder(r.id, |node| node.set_label(SEARCH));
        if r.changed() {
            self.recents = false;
            self.changed();
        }
        // There is nothing else to type into.
        if !r.has_focus() {
            r.request_focus();
        }
    }
}
