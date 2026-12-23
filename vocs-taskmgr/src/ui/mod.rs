//! The window: live numbers on top, pages on the left, details on the right.

mod activity;
mod chart;
mod chrome;
mod details;
mod dialogs;
mod icons;
mod insights;
mod jobs;
mod list;
mod locks;
mod menu;
mod network;
mod performance;
mod processes;
mod services;
mod settings;
mod startup;
mod table;
mod theme;
mod tray;
mod widgets;
mod window;

#[cfg(test)]
mod tests;

use crate::model::config::{Config, Theme};
use crate::model::engine::{Engine, Settings};
use crate::model::history::Metric;
use crate::model::snapshot::Snapshot;
use crate::sys::process::ProcKey;
use activity::Activity;
use details::Details;
use dialogs::Dialog;
use eframe::egui::{self, Event, Id, Key, Modifiers, ThemePreference, Ui, ViewportCommand};
use icons::Icons;
use jobs::Jobs;
use list::Look;
use locks::Locks;
use network::Network;
use performance::Performance;
use processes::Processes;
use services::Services;
use startup::Startup;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use theme::{Palette, glyph};
use tray::{Asked, Tray};
use window::Window;

pub use tray::wake_other;
pub use window::{Only, instance_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Processes,
    Performance,
    Network,
    Services,
    Startup,
    Insights,
    Locks,
    Activity,
    Settings,
}

impl Page {
    const ALL: [Self; 9] = [
        Self::Processes,
        Self::Performance,
        Self::Network,
        Self::Insights,
        Self::Services,
        Self::Startup,
        Self::Locks,
        Self::Activity,
        Self::Settings,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Processes => "Processes",
            Self::Performance => "Performance",
            Self::Network => "Network",
            Self::Services => "Services",
            Self::Startup => "Startup",
            Self::Insights => "Insights",
            Self::Locks => "File locks",
            Self::Activity => "Activity",
            Self::Settings => "Settings",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Processes => glyph::PROCESSES,
            Self::Performance => glyph::PERFORMANCE,
            Self::Network => glyph::NETWORK,
            Self::Services => glyph::SERVICES,
            Self::Startup => glyph::STARTUP,
            Self::Insights => glyph::INSIGHTS,
            Self::Locks => glyph::LOCK,
            Self::Activity => glyph::ACTIVITY,
            Self::Settings => glyph::SETTINGS,
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// Somewhere another page wants to take the user.
#[derive(Clone, Debug)]
pub enum Go {
    /// The performance page, at the card about this.
    Hardware(Metric),
    Process(ProcKey),
    Search(String),
    /// A copy of this app with administrator rights, which takes over.
    Administrator,
}

/// What all pages share.
pub struct Shell {
    pub engine: Engine,
    /// The same picture for everything drawn in one frame.
    pub snapshot: Arc<Snapshot>,
    pub config: Config,
    /// Where the settings are kept. Nowhere if this is `None`.
    pub config_path: Option<PathBuf>,
    pub icons: Icons,
    pub jobs: Jobs,
    pub dialog: Option<Dialog>,
    pub go: Option<Go>,
    /// Counts finished actions, so pages know when to look again.
    pub changes: u64,
}

impl Shell {
    pub fn look(&mut self) -> Look<'_> {
        Look { icons: &mut self.icons, files: &self.engine.files, snapshot: &self.snapshot }
    }
}

pub struct App {
    shell: Shell,
    page: Page,
    processes: Processes,
    details: Details,
    performance: Performance,
    network: Network,
    services: Services,
    startup: Startup,
    locks: Locks,
    activity: Activity,
    settings: settings::Settings,
    window: Option<Window>,
    tray: Option<Tray>,
    /// Closing really ends the app.
    quitting: bool,
    hidden: bool,
    /// As it is on disk.
    saved: Config,
    save_due: Option<Instant>,
    save_failed: bool,
    applied: Option<Applied>,
}

/// The settings that were last handed to egui and Windows.
#[derive(PartialEq)]
struct Applied {
    theme: Theme,
    zoom: f32,
    on_top: bool,
    dark: bool,
    /// Names of the dark and the light theme.
    names: [&'static str; 2],
}

/// How the app was started.
#[derive(Clone, Debug, Default)]
pub struct Start {
    /// In the notification area, without a window.
    pub hidden: bool,
}

const SAVE_AFTER: Duration = Duration::from_secs(1);
/// Tells a new copy to wait until this one has closed.
pub const RESTARTED_FLAG: &str = "--restarted";

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        config: Config,
        config_path: Option<PathBuf>,
        start: &Start,
    ) -> Self {
        window::stay_responsive();
        let window = Window::of(cc);
        if let Some(w) = window {
            w.use_program_icon();
            if let Some(at) = config.window {
                w.place(at);
            }
        }
        let mut app = Self::with_context(&cc.egui_ctx, config, config_path);
        let ctx = cc.egui_ctx.clone();
        let name = window::instance_name(app.shell.config_path.as_deref());
        app.tray = Tray::new(&name, Arc::new(move || ctx.request_repaint()));
        app.window = window;
        if let Some(w) = window.filter(|_| start.hidden) {
            w.keep_hidden(true);
            // Carried out after the first frame, when eframe believes that it has shown the window.
            cc.egui_ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            app.hidden = true;
        }
        app
    }

    /// Everything but the native window.
    fn with_context(ctx: &egui::Context, config: Config, config_path: Option<PathBuf>) -> Self {
        let wake = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let scale = ctx.native_pixels_per_point().unwrap_or(1.0) * config.zoom;
        let engine = Engine::start(settings_of(&config), (16.0 * scale).round() as i32, wake);
        Self::with_engine(ctx, engine, config, config_path)
    }

    fn with_engine(
        ctx: &egui::Context,
        engine: Engine,
        config: Config,
        config_path: Option<PathBuf>,
    ) -> Self {
        theme::install(ctx);
        let shell = Shell {
            snapshot: engine.snapshot(),
            engine,
            icons: Icons::default(),
            jobs: Jobs::new(ctx.clone()),
            dialog: None,
            go: None,
            changes: 0,
            config,
            config_path,
        };
        Self {
            page: Page::named(&shell.config.page).unwrap_or(Page::Processes),
            processes: Processes::new(&shell),
            details: Details::default(),
            performance: Performance::default(),
            network: Network::default(),
            services: Services::default(),
            startup: Startup::default(),
            locks: Locks::default(),
            activity: Activity::default(),
            settings: Default::default(),
            window: None,
            tray: None,
            quitting: false,
            hidden: false,
            saved: shell.config.clone(),
            save_due: None,
            save_failed: false,
            applied: None,
            shell,
        }
    }
}

/// The part of the configuration that the engine works by.
fn settings_of(config: &Config) -> Settings {
    Settings {
        interval: Duration::from_millis(config.interval_ms),
        paused: false,
        rules: Arc::new(config.rules.clone()),
        ignored: Arc::new(config.ignored.iter().cloned().collect()),
    }
}

impl eframe::App for App {
    /// Runs before every frame, and also while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.step(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        // eframe asks for frames of a hidden window too.
        if !self.hidden {
            self.draw(ui);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.write_config();
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        Palette::of(visuals).page.to_normalized_gamma_f32()
    }
}

impl App {
    fn step(&mut self, ctx: &egui::Context) {
        self.shell.snapshot = self.shell.engine.snapshot();
        if self.shell.jobs.poll() {
            self.shell.changes += 1;
            self.shell.engine.refresh();
            self.shell.engine.refresh_services();
        }
        self.apply_config(ctx);
        self.tray(ctx);
        self.closing(ctx);
        self.save_config(ctx);
    }

    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = Palette::of(ui.visuals());
        self.shortcuts(&ctx);
        self.chrome(ui, p);
        self.dropped_files(&ctx);
        dialogs::show(&mut self.shell, &ctx);
        if let Some(go) = self.shell.jobs.show(&ctx) {
            self.shell.go = Some(go);
        }
        if let Some(go) = self.shell.go.take() {
            self.go(&ctx, go);
            ctx.request_repaint();
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        let shell = &mut self.shell;
        match self.page {
            Page::Processes => self.processes.show(ui, shell, &mut self.details),
            Page::Performance => self.performance.show(ui, shell),
            Page::Network => self.network.show(ui, shell),
            Page::Services => self.services.show(ui, shell),
            Page::Startup => self.startup.show(ui, shell),
            Page::Insights => insights::show(ui, shell),
            Page::Locks => self.locks.show(ui, shell),
            Page::Activity => self.activity.show(ui, shell),
            Page::Settings => self.settings.show(ui, shell),
        }
    }

    fn go(&mut self, ctx: &egui::Context, go: Go) {
        match go {
            Go::Hardware(metric) => {
                self.page = Page::Performance;
                self.performance.reveal = Some(metric);
            }
            Go::Process(key) => {
                self.page = Page::Processes;
                self.processes.reveal(&self.shell, key);
                self.shell.config.details_open = true;
            }
            Go::Search(text) => {
                self.page = Page::Processes;
                self.processes.search_for(&text);
            }
            Go::Administrator => {
                if crate::sys::actions::restart_as_admin(RESTARTED_FLAG) {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn apply_config(&mut self, ctx: &egui::Context) {
        let c = &self.shell.config;
        let themes = [theme::named(&c.dark_theme, true), theme::named(&c.light_theme, false)];
        let wanted = Applied {
            theme: c.theme,
            zoom: c.zoom,
            on_top: c.always_on_top,
            dark: ctx.theme() == egui::Theme::Dark,
            names: themes.map(|t| t.name),
        };
        if self.applied.as_ref() != Some(&wanted) {
            theme::wear(ctx, themes[0], themes[1]);
            ctx.set_theme(match c.theme {
                Theme::System => ThemePreference::System,
                Theme::Dark => ThemePreference::Dark,
                Theme::Light => ThemePreference::Light,
            });
            ctx.set_zoom_factor(c.zoom);
            if self.applied.as_ref().is_some_and(|a| a.on_top) != c.always_on_top {
                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(match c.always_on_top {
                    true => egui::WindowLevel::AlwaysOnTop,
                    false => egui::WindowLevel::Normal,
                }));
            }
            // The theme that was just set, which egui itself only knows from the next frame on.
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
        let now = self.shell.engine.settings();
        let interval = Duration::from_millis(c.interval_ms);
        let rules = *now.rules != c.rules;
        let ignored = now.ignored.len() != c.ignored.len()
            || c.ignored.iter().any(|id| !now.ignored.contains(id));
        if now.interval != interval || rules || ignored {
            self.shell.engine.change(|s| {
                s.interval = interval;
                if rules {
                    s.rules = Arc::new(c.rules.clone());
                }
                s.ignored = Arc::new(c.ignored.iter().cloned().collect());
            });
        }
    }

    /// Saves a moment after the last change, so dragging a column does not write a hundred files.
    fn save_config(&mut self, ctx: &egui::Context) {
        self.shell.config.page = self.page.name().to_owned();
        if self.shell.config == self.saved {
            self.save_due = None;
            self.save_failed = false;
            return;
        }
        let now = Instant::now();
        if now >= *self.save_due.get_or_insert(now + SAVE_AFTER) {
            self.write_config();
        }
        if let Some(due) = self.save_due {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }

    /// Notices what was clicked in the notification area, and keeps the icon up to date.
    fn tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = &mut self.tray else { return };
        for asked in tray.take() {
            match asked {
                Asked::Show => {
                    self.hidden = false;
                    if let Some(w) = self.window {
                        w.keep_hidden(false);
                    }
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    if self.shell.config.maximized {
                        ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
                    }
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                Asked::Pause => self.shell.engine.change(|s| s.paused = !s.paused),
                Asked::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if self.shell.config.close_to_tray || self.hidden {
            let s = &self.shell.snapshot;
            let text = self.shell.engine.sample_error().map_or_else(
                || {
                    format!(
                        "CPU {:.0}%, memory {:.0}%, disk {:.0}%",
                        s.cpu.total,
                        s.memory.used_percent(),
                        s.disk_active()
                    )
                },
                |error| format!("Data may be stale. {error}"),
            );
            if !tray.show(s.cpu.total, &text, theme::DARK) {
                ctx.request_repaint_after(Duration::from_secs(2));
            }
        } else {
            tray.hide();
        }
    }

    /// With the notification area in use, closing only hides the window.
    fn closing(&mut self, ctx: &egui::Context) {
        if let Some((at, maximized)) = self.window.and_then(Window::placement)
            && !self.hidden
        {
            self.shell.config.window = Some(at);
            self.shell.config.maximized = maximized;
        }
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.shell.config.close_to_tray && !self.quitting && self.tray.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.hidden = true;
        }
    }

    /// A file dropped on the window asks who is using it.
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let path = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned()));
        if let Some(path) = path {
            self.page = Page::Locks;
            self.locks.look_up(ctx, &path.to_string_lossy());
        }
    }

    fn write_config(&mut self) {
        self.save_due = None;
        if self.shell.config == self.saved {
            return;
        }
        if let Some(path) = &self.shell.config_path
            && let Err(e) = self.shell.config.save(path)
        {
            if !self.save_failed {
                self.shell
                    .jobs
                    .problem(format!("Settings could not be saved. Retrying in 10 seconds. {e}"));
            }
            self.save_failed = true;
            self.save_due = Some(Instant::now() + Duration::from_secs(10));
            return;
        }
        self.save_failed = false;
        self.saved = self.shell.config.clone();
    }

    fn search(&mut self) -> Option<(&'static str, &mut String)> {
        match self.page {
            Page::Processes => Some((Processes::SEARCH, &mut self.processes.search)),
            Page::Network => Some((Network::SEARCH, &mut self.network.search)),
            Page::Services => Some((Services::SEARCH, self.services.search())),
            Page::Startup => Some((Startup::SEARCH, self.startup.search())),
            Page::Activity => Some((Activity::SEARCH, self.activity.search())),
            _ => None,
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        const NUMBERS: [Key; 9] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        for (key, page) in NUMBERS.into_iter().zip(Page::ALL) {
            if pressed(Modifiers::COMMAND, key) {
                self.page = page;
            }
        }
        if pressed(Modifiers::COMMAND, Key::N) {
            self.shell.dialog = Some(Dialog::Start(Default::default()));
        }
        if pressed(Modifiers::NONE, Key::F1) {
            self.shell.dialog = Some(Dialog::Help);
        }
        if pressed(Modifiers::NONE, Key::F5) {
            self.shell.engine.refresh();
            self.shell.engine.refresh_services();
        }
        if pressed(Modifiers::NONE, Key::Pause) {
            self.shell.engine.change(|s| s.paused = !s.paused);
        }
        for (key, step) in [(Key::Plus, 1), (Key::Equals, 1), (Key::Minus, -1)] {
            if pressed(Modifiers::COMMAND, key) {
                self.shell.config.zoom = settings::zoomed(self.shell.config.zoom, step);
            }
        }
        if pressed(Modifiers::COMMAND, Key::Num0) {
            self.shell.config.zoom = 1.0;
        }
        if self.shell.dialog.is_some() || egui::Popup::is_any_open(ctx) {
            return;
        }
        if pressed(Modifiers::COMMAND, Key::F) {
            if self.search().is_none() {
                self.page = Page::Processes;
            }
            if let Some((id, text)) = self.search() {
                widgets::cursor_to_end(ctx, Id::unique(id), text);
            }
        }
        // Typing anywhere starts a search.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let typed: String = ctx.input(|i| {
            let texts = i.events.iter().filter_map(|e| match e {
                Event::Text(t) => Some(t.as_str()),
                _ => None,
            });
            texts.collect()
        });
        let typed = typed.trim_start();
        if typed.is_empty() {
            return;
        }
        if self.search().is_none() {
            self.page = Page::Processes;
        }
        let typed = typed.to_owned();
        // The search box gets the focus now, and would add the same letters again.
        ctx.input_mut(|i| i.events.retain(|e| !matches!(e, Event::Text(_))));
        if let Some((id, text)) = self.search() {
            text.push_str(&typed);
            widgets::cursor_to_end(ctx, Id::unique(id), text);
        }
        if self.page == Page::Processes {
            let text = self.processes.search.clone();
            self.processes.search_for(&text);
        }
    }
}
