//! The window: live numbers on top, pages on the left, details on the right.

mod activity;
mod chart;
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
use crate::model::format::{bits, bytes, count, duration, ghz, rate};
use crate::model::history::Metric;
use crate::model::snapshot::Snapshot;
use crate::sys::process::ProcKey;
use activity::Activity;
use details::Details;
use dialogs::Dialog;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Event, Frame, Id, Key, Layout, Margin, Modifiers, Panel,
    Rect, RichText, Sense, Stroke, ThemePreference, Ui, ViewportCommand, WidgetInfo,
    accesskit::Role, pos2, vec2,
};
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
use widgets::{icon, icon_button, line};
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
        Self::Services,
        Self::Startup,
        Self::Insights,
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
    changed_at: Option<Instant>,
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
            changed_at: None,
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
        let bar = |fill| Frame::new().fill(fill).inner_margin(0);
        Panel::top("meters").frame(bar(p.page)).show_separator_line(false).show(ui, |ui| {
            self.meters(ui);
        });
        Panel::bottom("status").frame(bar(p.surface)).exact_size(28.0).show(ui, |ui| {
            self.status_bar(ui);
        });
        let narrow = ui.available_width() < 900.0;
        let width = if narrow { 48.0 } else { 148.0 };
        Panel::left("pages")
            .frame(bar(p.page))
            .resizable(false)
            .exact_size(width)
            .show_separator_line(false)
            .show(ui, |ui| self.navigation(ui, narrow));
        egui::CentralPanel::default().frame(bar(p.surface)).show(ui, |ui| {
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
        });
        self.dropped_files(&ctx);
        dialogs::show(&mut self.shell, &ctx);
        if let Some(go) = self.shell.jobs.show(&ctx) {
            self.shell.go = Some(go);
        }
        if let Some(go) = self.shell.go.take() {
            self.go(go);
            ctx.request_repaint();
        }
    }

    fn go(&mut self, go: Go) {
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
        let ignored = now.ignored.len() != c.ignored.len();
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
            self.changed_at = None;
            return;
        }
        let since = *self.changed_at.get_or_insert_with(Instant::now);
        if since.elapsed() >= SAVE_AFTER {
            self.write_config();
        } else {
            ctx.request_repaint_after(SAVE_AFTER);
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
            let text = format!(
                "CPU {:.0}%, memory {:.0}%, disk {:.0}%",
                s.cpu.total,
                s.memory.used_percent(),
                s.disk_active()
            );
            tray.show(s.cpu.total, &text, theme::DARK);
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
        self.changed_at = None;
        if self.shell.config == self.saved {
            return;
        }
        self.saved = self.shell.config.clone();
        if let Some(path) = &self.shell.config_path
            && let Err(e) = self.saved.save(path)
        {
            self.shell.jobs.problem(format!("Settings could not be saved: {e}"));
        }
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

    /// Live numbers that are visible on every page.
    fn meters(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui.visuals());
        let s = self.shell.snapshot.clone();
        let history = self.shell.engine.history();
        let points: Vec<_> = history.recent(Duration::from_secs(120)).collect();
        let peak = |least: f32, f: &dyn Fn(&crate::model::history::Point) -> f32| {
            points.iter().map(|x| f(x)).fold(least, f32::max) * 1.1
        };
        let (read, write) = s.disk_totals();
        let temperature = s.gpus.iter().filter_map(|g| g.sensors.temperature).fold(0.0, f32::max);
        let net_top = peak(125_000.0, &|x| x.received + x.sent);
        let whole = |v: f32| format!("{v:.0}%");
        type Get = fn(&crate::model::history::Point) -> f32;
        let tiles: [(&str, String, String, Color32, Get, f32); Metric::ALL.len()] = [
            ("CPU", whole(s.cpu.total), ghz(s.cpu.mhz), p.cpu, |x| x.cpu, 100.0),
            (
                "Memory",
                whole(s.memory.used_percent()),
                format!("{} free", bytes(s.memory.available)),
                p.memory,
                |x| x.memory,
                100.0,
            ),
            (
                "Disk",
                whole(s.disk_active()),
                Some(rate(read + write)).filter(|t| !t.is_empty()).unwrap_or("Idle".into()),
                p.disk,
                |x| x.disk_active,
                100.0,
            ),
            (
                "Network",
                bits((s.net_in + s.net_out) * 8.0),
                format!("{} down", bits(s.net_in * 8.0)),
                p.network,
                |x| x.received + x.sent,
                net_top,
            ),
            (
                "GPU",
                whole(s.gpu_usage()),
                if temperature > 0.0 { format!("{temperature:.0} °C") } else { String::new() },
                p.gpu,
                |x| x.gpu,
                100.0,
            ),
        ];
        Frame::new().inner_margin(Margin { left: 8, right: 8, top: 8, bottom: 8 }).show(ui, |ui| {
            let gap = 8.0;
            let width = ((ui.available_width() - gap * 4.0) / 5.0).floor();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for ((name, value, note, color, get, top), metric) in
                    tiles.into_iter().zip(Metric::ALL)
                {
                    let (rect, r) = ui.allocate_exact_size(vec2(width, 54.0), Sense::click());
                    r.widget_info(|| {
                        WidgetInfo::labeled(Role::Button, true, format!("{name} {value}, {note}"))
                    });
                    let edge = if r.hovered() || r.has_focus() { p.axis } else { p.line };
                    let radius = CornerRadius::same(7);
                    ui.painter().rect(
                        rect,
                        radius,
                        p.surface,
                        Stroke::new(1.0, edge),
                        egui::StrokeKind::Inside,
                    );
                    let text = if width > 190.0 { 96.0 } else { width - 20.0 };
                    let left = rect.with_max_x(rect.left() + 10.0 + text).shrink2(vec2(10.0, 0.0));
                    let left = left.with_max_x(rect.left() + 10.0 + text);
                    let row = |top: f32, height: f32| {
                        Rect::from_min_size(pos2(left.left(), rect.top() + top), vec2(text, height))
                    };
                    let painter = ui.painter_at(rect);
                    line(&painter, row(4.0, 15.0), name, theme::small(), p.dim, false);
                    let big = egui::FontId::new(16.0, theme::bold());
                    line(&painter, row(18.0, 19.0), &value, big, p.text, false);
                    line(&painter, row(36.0, 14.0), &note, theme::small(), p.dim, false);
                    if width > 190.0 {
                        let plot = rect.with_min_x(left.right() + 6.0).shrink2(vec2(6.0, 7.0));
                        let painter = ui.painter_at(plot.expand(1.0));
                        let values = points.iter().map(|x| get(x));
                        let slots = points.len().max(60);
                        chart::sparkline(&painter, plot, values, slots, top, color);
                    }
                    if r.clicked() {
                        self.shell.go = Some(Go::Hardware(metric));
                    }
                }
            });
        });
    }

    fn navigation(&mut self, ui: &mut Ui, narrow: bool) {
        let p = Palette::of(ui.visuals());
        let problems = self
            .shell
            .engine
            .insights()
            .iter()
            .filter(|i| i.severity > crate::model::insights::Severity::Info)
            .count();
        ui.spacing_mut().item_spacing.y = 2.0;
        // In a low window they move closer together, so that all of them stay in view.
        let each = (ui.available_height() - 6.0) / Page::ALL.len() as f32;
        let height = (each - 2.0).clamp(20.0, 34.0);
        let item = |ui: &mut Ui, page: Page, on: bool| {
            let size = vec2(ui.available_width() - 8.0, height);
            let r = ui
                .horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(8.0);
                    ui.allocate_exact_size(vec2(size.x, size.y), Sense::click())
                })
                .inner;
            let (rect, r) = r;
            r.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, page.name()));
            if on || r.hovered() || r.has_focus() {
                ui.painter().rect_filled(rect, 6.0, if on { p.raised } else { p.hover });
            }
            if on {
                let mark =
                    Rect::from_min_size(pos2(rect.left(), rect.center().y - 8.0), vec2(3.0, 16.0));
                ui.painter().rect_filled(mark, 1.5, p.accent);
            }
            let color = if on { p.text } else { p.dim };
            let at = pos2(rect.left() + 20.0, rect.center().y);
            widgets::glyph_at(ui.painter(), at, page.glyph(), 16.0, color);
            if !narrow {
                let rest = rect.with_min_x(rect.left() + 38.0);
                line(ui.painter(), rest, page.name(), theme::body(), color, false);
            }
            if page == Page::Insights && problems > 0 {
                let x = if narrow { rect.right() - 9.0 } else { rect.right() - 16.0 };
                let y = if narrow { rect.top() + 9.0 } else { rect.center().y };
                ui.painter().circle_filled(pos2(x, y), 9.0, p.serious);
                let font = egui::FontId::new(11.0, theme::bold());
                let text = problems.min(99).to_string();
                let ink = Color32::BLACK;
                ui.painter().text(pos2(x, y), egui::Align2::CENTER_CENTER, text, font, ink);
            }
            if narrow { r.on_hover_text(page.name()) } else { r }
        };
        for page in Page::ALL.into_iter().filter(|p| *p != Page::Settings) {
            if item(ui, page, self.page == page).clicked() {
                self.page = page;
            }
        }
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(6.0);
            if item(ui, Page::Settings, self.page == Page::Settings).clicked() {
                self.page = Page::Settings;
            }
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui.visuals());
        let s = self.shell.snapshot.clone();
        let paused = self.shell.engine.settings().paused;
        ui.horizontal_centered(|ui| {
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.x = 14.0;
            let dim = |text: String| RichText::new(text).font(theme::small()).color(p.dim);
            ui.label(dim(format!("{} processes", count(s.memory.processes as u64))));
            ui.label(dim(format!("{} threads", count(s.memory.threads as u64))));
            ui.label(dim(format!("{} handles", count(s.memory.handles as u64))));
            ui.label(dim(format!("Up {}", duration(s.uptime))));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                if self.shell.engine.machine.elevated {
                    widgets::status(ui, glyph::SHIELD, "Administrator", p.good);
                } else {
                    let name = "Run as administrator";
                    let button = egui::Button::new((icon(glyph::SHIELD).size(12.0), name)).small();
                    let hint = "Restart with administrator rights, to see and control everything";
                    let button = widgets::named(ui.add(button), Role::Button, name);
                    if button.on_hover_text(hint).clicked()
                        && crate::sys::actions::restart_as_admin(RESTARTED_FLAG)
                    {
                        self.quitting = true;
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                let (glyph, name) = if paused {
                    (glyph::PLAY, "Resume updates (Pause)")
                } else {
                    (glyph::PAUSE, "Freeze the numbers (Pause)")
                };
                if icon_button(ui, glyph, name).clicked() {
                    self.shell.engine.change(|s| s.paused = !paused);
                }
                if paused {
                    widgets::status(ui, glyph::PAUSE, "Paused", p.warning);
                }
                let c = s.cost;
                let ms = |us: u32| us as f32 / 1000.0;
                let text = format!("Read in {:.0} ms", ms(c.total));
                ui.label(dim(text)).on_hover_ui(|ui| {
                    ui.label("How long the last refresh took, in the background:");
                    for (name, us) in [
                        ("Process list", c.list),
                        ("Process details", c.details),
                        ("Graphics", c.gpu),
                        ("CPU, memory, disks", c.system),
                        ("Network", c.network),
                        ("Windows", c.windows),
                        ("Services", c.services),
                    ] {
                        ui.label(dim(format!("{name}: {:.1} ms", ms(us))));
                    }
                });
                if let Some(own) = s.by_pid(std::process::id()) {
                    let u = &own.usage;
                    let text = format!("This app: {:.1}% CPU, {}", u.cpu_smooth, bytes(u.memory));
                    ui.label(dim(text)).on_hover_text("What watching costs");
                    ui.add_space(8.0);
                }
            });
        });
    }
}
