//! The window: pages on the left, and what they show on a sheet with round corners.

mod chrome;
mod cleanup;
mod dialogs;
mod everything;
mod findings;
mod notes;
mod overview;
mod pc;
mod settings;
mod theme;
mod timeline;
mod trials;
mod widgets;
mod window;

#[cfg(test)]
mod tests;

use crate::model::config::{Config, Theme};
use crate::model::doctor::Doctor;
use crate::model::finding::Finding;
use crate::model::fix::{Fix, Trial};
use crate::sys::act;
use cleanup::CleanUp;
use dialogs::Dialog;
use eframe::egui::{self, Key, Modifiers, ThemePreference, Ui, ViewportCommand};
use notes::Notes;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use theme::{Palette, glyph};
use trials::Trials;
use window::Window;

pub use window::{Only, TITLE, instance_name, show_other};

/// Tells a new copy to wait until this one has closed.
pub const RESTARTED_FLAG: &str = "--restarted";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Overview,
    Timeline,
    Tests,
    CleanUp,
    Everything,
    Pc,
    Settings,
}

impl Page {
    const ALL: [Self; 7] = [
        Self::Overview,
        Self::Timeline,
        Self::Tests,
        Self::CleanUp,
        Self::Everything,
        Self::Pc,
        Self::Settings,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Overview => "Check-up",
            Self::Timeline => "Timeline",
            Self::Tests => "Tests",
            Self::CleanUp => "Clean up",
            Self::Everything => "All checks",
            Self::Pc => "This PC",
            Self::Settings => "Settings",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            Self::Overview => glyph::HEALTH,
            Self::Timeline => glyph::TIMELINE,
            Self::Tests => glyph::TESTS,
            Self::CleanUp => glyph::CLEAN_UP,
            Self::Everything => glyph::CHECKS,
            Self::Pc => glyph::PC,
            Self::Settings => glyph::SETTINGS,
        }
    }
}

/// What all pages share.
pub struct Shell {
    pub doctor: Doctor,
    pub config: Config,
    pub notes: Notes,
    pub dialog: Option<Dialog>,
    /// Somewhere another page wants to take the user.
    pub go: Option<Go>,
    /// Something was cleaned up, so what is known about it is old. Holds whether it went well.
    pub cleaned: Option<bool>,
    /// Where results and settings are kept.
    pub home: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Go {
    Test(Trial),
    CleanUp,
    /// The finding with this id, on the first page.
    Finding(String),
    /// A copy of this app with administrator rights, which takes over.
    Administrator,
}

impl Shell {
    /// Does what a button on a finding says.
    pub fn apply(&mut self, fix: &Fix) {
        match fix {
            Fix::Open(page) => {
                if !act::open(page) {
                    self.notes.problem("Windows could not open that.");
                }
            }
            Fix::Do(action) => match &mut self.dialog {
                Some(running) if running.is_running() => {
                    running.reveal();
                    self.notes.problem("One after the other. This has to finish first.");
                }
                _ => self.dialog = Some(Dialog::ask(action.clone())),
            },
            Fix::Try(trial) => self.go = Some(Go::Test(*trial)),
            Fix::AsAdmin => self.go = Some(Go::Administrator),
            Fix::CleanUp => self.go = Some(Go::CleanUp),
        }
    }

    pub fn ignore(&mut self, finding: &Finding) {
        self.config.ignore(finding);
        self.notes.good("Not mentioned again, unless it gets worse. Settings can bring it back.");
    }

    /// The findings that are to be shown, the worst first.
    pub fn findings(&self) -> Vec<Finding> {
        let last = self.doctor.last();
        let mut all = last.map(|l| l.findings()).unwrap_or_default();
        all.retain(|f| !self.config.ignores(f));
        all
    }
}

pub struct App {
    shell: Shell,
    page: Page,
    overview: overview::Overview,
    timeline: timeline::Timeline,
    trials: Trials,
    cleanup: CleanUp,
    everything: everything::Everything,
    window: Option<Window>,
    config_path: Option<PathBuf>,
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
    dark: bool,
    /// Names of the dark and the light theme.
    names: [&'static str; 2],
}

const SAVE_AFTER: Duration = Duration::from_secs(1);

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, home: Option<PathBuf>, config: Config) -> Self {
        let ctx = cc.egui_ctx.clone();
        let doctor = Doctor::new(home.clone(), Arc::new(move || ctx.request_repaint()));
        if config.check_on_open {
            doctor.check();
        }
        let window = Window::of(cc);
        if let Some(w) = window {
            w.use_program_icon();
            if let Some(at) = config.window {
                w.place(at);
            }
        }
        let mut app = Self::with(&cc.egui_ctx, doctor, config);
        app.config_path = home.as_deref().map(|h| h.join("config.json"));
        app.shell.home = home;
        app.cleanup.by_itself = true;
        app.window = window;
        app
    }

    /// Everything but the native window.
    fn with(ctx: &egui::Context, doctor: Doctor, config: Config) -> Self {
        theme::install(ctx);
        Self {
            page: Page::Overview,
            overview: overview::Overview::default(),
            timeline: timeline::Timeline::default(),
            trials: Trials::default(),
            cleanup: CleanUp::default(),
            everything: everything::Everything::default(),
            window: None,
            config_path: None,
            saved: config.clone(),
            changed_at: None,
            applied: None,
            shell: Shell {
                doctor,
                config,
                notes: Notes::default(),
                dialog: None,
                go: None,
                cleaned: None,
                home: None,
            },
        }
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
        self.write_config();
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        Palette::of(visuals).page.to_normalized_gamma_f32()
    }
}

impl App {
    fn step(&mut self, ctx: &egui::Context) {
        self.apply_config(ctx);
        if let Some(problem) = self.shell.doctor.take_problem() {
            self.shell.notes.problem(problem);
        }
        self.trials.step(&mut self.shell);
        self.cleanup.step(&mut self.shell, ctx);
        if let Some((at, maximized)) = self.window.and_then(Window::placement) {
            self.shell.config.window = Some(at);
            self.shell.config.maximized = maximized;
        }
        self.save_config(ctx);
    }

    fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let p = Palette::of(ui.visuals());
        self.shortcuts(&ctx);
        self.hold_open(&ctx);
        self.chrome(ui, p);
        dialogs::show(&mut self.shell, &ctx);
        self.shell.notes.show(&ctx);
        if let Some(go) = self.shell.go.take() {
            self.go(&ctx, &go);
            ctx.request_repaint();
        }
    }

    /// Whatever this app has started ends with it, and a repair of Windows must not end halfway.
    fn hold_open(&mut self, ctx: &egui::Context) {
        let closing = ctx.input(|i| i.viewport().close_requested());
        let running = self.shell.dialog.as_mut().filter(|d| closing && d.is_running());
        if let Some(dialog) = running {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            dialog.reveal();
            let text = "Wait until this is done, or stop it. Then the window can close.";
            self.shell.notes.problem(text);
        }
    }

    fn content(&mut self, ui: &mut Ui) {
        let shell = &mut self.shell;
        match self.page {
            Page::Overview => self.overview.show(ui, shell),
            Page::Timeline => self.timeline.show(ui, shell),
            Page::Tests => self.trials.show(ui, shell),
            Page::CleanUp => self.cleanup.show(ui, shell),
            Page::Everything => self.everything.show(ui, shell),
            Page::Pc => pc::show(ui, shell),
            Page::Settings => settings::show(ui, shell),
        }
    }

    fn go(&mut self, ctx: &egui::Context, go: &Go) {
        match go {
            Go::Test(trial) => {
                self.page = Page::Tests;
                self.trials.reveal = Some(*trial);
            }
            Go::CleanUp => self.page = Page::CleanUp,
            Go::Finding(id) => {
                self.page = Page::Overview;
                self.overview.reveal(id);
            }
            Go::Administrator => {
                if act::restart_as_admin(RESTARTED_FLAG) {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn apply_config(&mut self, ctx: &egui::Context) {
        let c = &self.shell.config;
        let themes = [theme::named(&c.dark_theme, true), theme::named(&c.light_theme, false)];
        // The theme that is about to be set, which egui itself only knows from the next frame on.
        let dark = match c.theme {
            Theme::System => ctx.system_theme() != Some(egui::Theme::Light),
            Theme::Dark => true,
            Theme::Light => false,
        };
        let wanted = Applied { theme: c.theme, zoom: c.zoom, dark, names: themes.map(|t| t.name) };
        if self.applied.as_ref() == Some(&wanted) {
            return;
        }
        theme::wear(ctx, themes[0], themes[1]);
        ctx.set_theme(match c.theme {
            Theme::System => ThemePreference::System,
            Theme::Dark => ThemePreference::Dark,
            Theme::Light => ThemePreference::Light,
        });
        ctx.set_zoom_factor(c.zoom);
        if let Some(w) = self.window {
            w.colour_frame(themes[usize::from(!dark)], dark);
        }
        self.applied = Some(wanted);
    }

    /// Saves a moment after the last change, so moving the window does not write a hundred files.
    fn save_config(&mut self, ctx: &egui::Context) {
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

    fn write_config(&mut self) {
        self.changed_at = None;
        if self.shell.config == self.saved {
            return;
        }
        self.saved = self.shell.config.clone();
        if let Some(path) = &self.config_path
            && let Err(e) = self.saved.save(path)
        {
            self.shell.notes.problem(format!("The settings could not be saved: {e}"));
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let pressed = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        const NUMBERS: [Key; 7] =
            [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7];
        for (key, page) in NUMBERS.into_iter().zip(Page::ALL) {
            if pressed(Modifiers::COMMAND, key) {
                self.page = page;
            }
        }
        if pressed(Modifiers::NONE, Key::F5) {
            self.shell.doctor.check();
        }
        for (key, step) in [(Key::Plus, 1), (Key::Equals, 1), (Key::Minus, -1)] {
            if pressed(Modifiers::COMMAND, key) {
                self.shell.config.zoom = settings::zoomed(self.shell.config.zoom, step);
            }
        }
        if pressed(Modifiers::COMMAND, Key::Num0) {
            self.shell.config.zoom = 1.0;
        }
    }
}
