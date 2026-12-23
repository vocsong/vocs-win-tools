//! The window: one row for each tool, and what can be done about it.

mod settings;
#[cfg(test)]
mod tests;
mod theme;
mod widgets;
mod window;

use crate::model::config::{Config, Theme};
use crate::model::listing::Tool;
use crate::model::manager::{Job, Manager, OWN, Places, State, Wake, Work};
use crate::model::state::{Auto, Here, Status};
use eframe::egui::{
    self, Align, Color32, ColorImage, Context, FontId, Frame, Label, Layout, Margin, Rect,
    RichText, ScrollArea, Sense, TextureHandle, TextureOptions, ThemePreference, Ui, UiBuilder,
    ViewportCommand, WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use theme::{Palette, glyph};
use widgets::{icon_button, primary};
use window::Window;

pub use window::{TITLE, show_other};

/// Tells the new version to wait until this one has closed.
pub const AFTER_FLAG: &str = "--after";
const LOOK_EVERY: Duration = Duration::from_secs(2);
const CHECK_EVERY: Duration = Duration::from_secs(3600);

/// The icons of the tools that were there when this was built. New ones get a general one.
const ICONS: [(&str, &[u8]); 4] = [
    ("vocs-taskmgr", include_bytes!("../../../vocs-taskmgr/assets/icon.png")),
    ("vocs-explorer", include_bytes!("../../../vocs-explorer/assets/icon.png")),
    ("vocs-spotlight", include_bytes!("../../../vocs-spotlight/assets/icon.png")),
    ("vocs-doctor", include_bytes!("../../../vocs-doctor/assets/icon.png")),
];

pub struct App {
    manager: Manager,
    config: Config,
    saved: Config,
    save_retry: Option<Instant>,
    recovery: Option<String>,
    applied: Option<(Theme, bool, [&'static str; 2])>,
    icons: HashMap<&'static str, TextureHandle>,
    /// Tools whose news are shown though there is no update.
    open: HashSet<String>,
    settings: bool,
    window: Option<Window>,
    looked: Instant,
    checked: Instant,
}

/// What a row needs to know, taken out so that the lock is not held while drawing.
struct Row {
    tool: Tool,
    here: Here,
    status: Status,
    work: Option<Work>,
    problem: Option<String>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, places: Places) -> Self {
        let ctx = cc.egui_ctx.clone();
        let wake: Wake = Arc::new(move || ctx.request_repaint());
        let config = Config::load(&places.config);
        let mut app = Self::with(&cc.egui_ctx, Manager::start(places, wake), config);
        app.window = Window::of(cc);
        if let Some(w) = app.window {
            w.use_program_icon();
        }
        app
    }

    fn with(ctx: &Context, manager: Manager, config: Config) -> Self {
        theme::install(ctx);
        let icons = ICONS.into_iter().filter_map(|(name, data)| {
            let image = image::load_from_memory(data).ok()?.thumbnail(128, 128).into_rgba8();
            let size = [image.width() as usize, image.height() as usize];
            let image = ColorImage::from_rgba_unmultiplied(size, image.as_raw());
            let how = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
            Some((name, ctx.load_texture(name, image, how)))
        });
        Self {
            manager,
            saved: config.clone(),
            save_retry: None,
            recovery: None,
            config,
            applied: None,
            icons: icons.collect(),
            open: HashSet::new(),
            settings: false,
            window: None,
            looked: Instant::now(),
            checked: Instant::now(),
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.window.is_some() && self.config != self.saved {
            let _ = self.config.save(&self.manager.places().config);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.step(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        Palette::of(visuals).page.to_normalized_gamma_f32()
    }
}

impl App {
    pub fn recovery_error(&mut self, error: std::io::Error) {
        self.recovery = Some(format!(
            "An interrupted change needs recovery. Close the tools and try again. {error}"
        ));
    }

    fn step(&mut self, ctx: &Context) {
        self.apply_config(ctx);
        if self.looked.elapsed() >= LOOK_EVERY {
            self.looked = Instant::now();
            self.manager.ask(Job::Look);
        }
        if self.checked.elapsed() >= CHECK_EVERY {
            self.checked = Instant::now();
            self.manager.ask(Job::Check);
        }
        // Not while nobody can see it.
        if ctx.input(|i| i.viewport().minimized) != Some(true) {
            ctx.request_repaint_after(LOOK_EVERY);
        }
        let replaced = self.manager.state().replaced;
        if replaced && self.window.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if ctx.input(|i| i.viewport().close_requested())
            && !self.manager.state().work.is_empty()
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
    }

    fn apply_config(&mut self, ctx: &Context) {
        let c = &self.config;
        let themes = [theme::named(&c.dark_theme, true), theme::named(&c.light_theme, false)];
        let dark = match c.theme {
            Theme::System => ctx.system_theme() != Some(egui::Theme::Light),
            Theme::Dark => true,
            Theme::Light => false,
        };
        let wanted = (c.theme, dark, themes.map(|t| t.name));
        if self.applied != Some(wanted) {
            theme::wear(ctx, themes[0], themes[1]);
            ctx.set_theme(match c.theme {
                Theme::System => ThemePreference::System,
                Theme::Dark => ThemePreference::Dark,
                Theme::Light => ThemePreference::Light,
            });
            if let Some(w) = self.window {
                w.colour_frame(themes[usize::from(!dark)], dark);
            }
            self.applied = Some(wanted);
        }
        if self.config == self.saved {
            self.save_retry = None;
        } else if self.window.is_some() && self.save_retry.is_none_or(|t| Instant::now() >= t) {
            if self.config.save(&self.manager.places().config).is_ok() {
                self.saved = self.config.clone();
                self.save_retry = None;
            } else {
                let delay = Duration::from_secs(5);
                self.save_retry = Some(Instant::now() + delay);
                ctx.request_repaint_after(delay);
            }
        }
    }

    fn draw(&mut self, ui: &mut Ui) {
        let p = Palette::of(ui.visuals());
        ui.painter().rect_filled(ui.max_rect(), 0.0, p.page);
        let room = ui.max_rect().shrink2(vec2(22.0, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
            if let Some(problem) = &self.recovery {
                ui.colored_label(p.critical, problem);
                if ui.button("Retry recovery").clicked() {
                    self.recovery = None;
                    if let Err(error) = crate::model::place::clean(&self.manager.places().folder) {
                        self.recovery_error(error);
                    } else {
                        self.manager.ask(Job::Look);
                    }
                }
                return;
            }
            if self.save_retry.is_some() {
                ui.colored_label(p.critical, "Settings could not be saved. Retrying shortly.");
            }
            if self.manager.state().handoff() {
                ui.label("The installer is updating. Wait for it to reopen before starting another change.");
                ui.disable();
            }
            if self.settings {
                return settings::show(self, ui, p);
            }
            self.header(ui, p);
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                self.settle(ui, p);
                let (tools, own): (Vec<Row>, Vec<Row>) =
                    self.rows().into_iter().partition(|r| r.tool.name != OWN);
                for row in &tools {
                    self.card(ui, p, row);
                }
                for row in &own {
                    self.own(ui, p, row);
                }
                ui.add_space(12.0);
            });
        });
    }

    fn rows(&self) -> Vec<Row> {
        let state = self.manager.state();
        let tools = state.listing.iter().flat_map(|l| &l.tools);
        tools
            .map(|tool| Row {
                here: state.here.get(&tool.name).cloned().unwrap_or_default(),
                status: state.status(tool, self.manager.places()),
                work: state.work.get(&tool.name).cloned(),
                problem: state.problems.get(&tool.name).cloned(),
                tool: tool.clone(),
            })
            .collect()
    }

    fn header(&mut self, ui: &mut Ui, p: &Palette) {
        let (says, updates, checking) = {
            let state = self.manager.state();
            let updates = state.updates(self.manager.places());
            (summary(&state, updates.len()), updates, state.checking)
        };
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, glyph::SETTINGS, "Settings").clicked() {
                    self.settings = true;
                }
                ui.add_enabled_ui(!checking, |ui| {
                    if icon_button(ui, glyph::REFRESH, "Check for updates").clicked() {
                        self.checked = Instant::now();
                        self.manager.ask(Job::Check);
                    }
                });
                if updates.len() > 1 && primary(ui, "Update all").clicked() {
                    updates.into_iter().for_each(|name| self.manager.ask(Job::Install(name)));
                }
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new("Tools").heading());
                    ui.add(Label::new(RichText::new(says).color(p.dim)).wrap());
                });
            });
        });
        ui.add_space(12.0);
    }

    /// Offers to put a copy that was just downloaded where it can keep itself up to date.
    fn settle(&mut self, ui: &mut Ui, p: &Palette) {
        if self.window.is_none() || self.manager.places().is_home() {
            return;
        }
        let problem = self.manager.state().problems.get(OWN).cloned();
        card(ui, p.selected, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, "Install").clicked() {
                        self.manager.ask(Job::Settle);
                    }
                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                        ui.label(
                            RichText::new("Keep vocs win tools on this PC").font(theme::strong()),
                        );
                        let text = "It gets an entry in the Start menu and can update itself. You \
                                    can delete this download afterwards.";
                        ui.add(Label::new(RichText::new(text).color(p.dim)).wrap());
                        if let Some(problem) = problem {
                            ui.label(RichText::new(problem).color(p.critical));
                        }
                    });
                });
            });
        });
    }

    fn card(&mut self, ui: &mut Ui, p: &Palette, row: &Row) {
        let tool = &row.tool;
        let news = matches!(row.status, Status::Update { .. }) || self.open.contains(&tool.name);
        card(ui, p.surface, |ui| {
            ui.horizontal(|ui| {
                self.icon(ui, p, &tool.name);
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.actions(ui, row);
                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        title(ui, p, row);
                        ui.add(Label::new(RichText::new(&tool.about).color(p.dim)).truncate());
                        self.notes(ui, p, row);
                    });
                });
            });
            if let Some(work) = &row.work {
                progress(ui, p, work);
            } else if news && !tool.changes.is_empty() {
                ui.add_space(4.0);
                ui.painter().hline(
                    ui.max_rect().x_range(),
                    ui.cursor().top(),
                    egui::Stroke::new(1.0, p.line),
                );
                ui.add_space(8.0);
                whats_new(ui, p, tool, if self.open.contains(&tool.name) { 12 } else { 3 });
            }
        });
    }

    fn icon(&self, ui: &mut Ui, p: &Palette, name: &str) {
        let (at, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
        match self.icons.get(name) {
            Some(icon) => {
                let all = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(icon.id(), at, all, Color32::WHITE);
            }
            None => {
                ui.painter().rect_filled(at, 10.0, p.raised);
                widgets::glyph_at(ui.painter(), at.center(), glyph::TOOL, 20.0, p.dim);
            }
        }
    }

    /// Below the description: what somebody should know about this tool right now.
    fn notes(&self, ui: &mut Ui, p: &Palette, row: &Row) {
        let small = |text: String, color| RichText::new(text).font(theme::small()).color(color);
        if let Some(problem) = &row.problem {
            ui.add(Label::new(small(problem.clone(), p.critical)).wrap());
        }
        let folder = &self.manager.places().folder;
        if let Some(path) = row.here.elsewhere(folder) {
            let text = match &row.here.auto {
                Auto::Elsewhere(auto) if auto.eq_ignore_ascii_case(path) => {
                    format!("Runs from {path}. Installing replaces it.")
                }
                _ => format!("Another copy runs from {path}"),
            };
            ui.add(Label::new(small(text, p.dim)).wrap());
        }
        if row.status == Status::Restart {
            let text = "The new version is ready, and is used once this one is closed.";
            ui.add(Label::new(small(text.into(), p.warning)).wrap());
        }
    }

    /// From the right: the menu, and the one thing that is most likely wanted.
    fn actions(&mut self, ui: &mut Ui, row: &Row) {
        let name = || row.tool.name.clone();
        ui.add_enabled_ui(row.work.is_none(), |ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if row.status != Status::New || row.here.incomplete {
                    self.menu(ui, row);
                } else {
                    ui.add_space(28.0 + ui.spacing().item_spacing.x);
                }
                let job = match row.status {
                    Status::New => {
                        let label = if row.here.incomplete { "Repair" } else { "Install" };
                        primary(ui, label).clicked().then(|| Job::Install(name()))
                    }
                    Status::Update { .. } => {
                        primary(ui, "Update").clicked().then(|| Job::Install(name()))
                    }
                    Status::Restart => {
                        primary(ui, "Restart").clicked().then(|| Job::Restart(name()))
                    }
                    Status::Fine => ui.button("Open").clicked().then(|| Job::Open(name())),
                };
                job.into_iter().for_each(|job| self.manager.ask(job));
            });
        });
    }

    fn menu(&mut self, ui: &mut Ui, row: &Row) {
        let tool = &row.tool;
        let r = icon_button(ui, glyph::MORE, &format!("More about {}", tool.title));
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(200.0);
            let job = |job: Job| self.manager.ask(job);
            let name = || tool.name.clone();
            if row.here.installed.is_some()
                && row.status != Status::Fine
                && ui.button("Open").clicked()
            {
                job(Job::Open(name()));
            }
            if row.here.installed.is_some() && tool.quiet.is_some() {
                let on = row.here.auto == Auto::On;
                if ui.selectable_label(on, "Start with Windows").clicked() {
                    job(Job::Auto(name(), !on));
                }
            }
            if ui.button("What's new").clicked() && !self.open.remove(&tool.name) {
                self.open.insert(name());
            }
            if ui.button("Show in folder").clicked() {
                self.manager.show_in_folder(tool);
            }
            ui.separator();
            if ui.button("Uninstall").clicked() {
                job(Job::Uninstall(name()));
            }
        });
    }

    /// This program, in one quiet line unless there is something to do.
    fn own(&mut self, ui: &mut Ui, p: &Palette, row: &Row) {
        let Status::Update { to, .. } = row.status else {
            ui.vertical_centered(|ui| {
                let version = row.here.installed.map(|v| v.to_string()).unwrap_or_default();
                let text = format!("vocs win tools {version}");
                ui.label(RichText::new(text).font(theme::small()).color(p.faint));
                if let Some(problem) = &row.problem {
                    ui.colored_label(p.critical, problem);
                }
            });
            return;
        };
        card(ui, p.surface, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_enabled_ui(row.work.is_none(), |ui| {
                        if primary(ui, "Update").clicked() {
                            self.manager.ask(Job::Install(OWN.into()));
                        }
                    });
                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                        ui.label(
                            RichText::new(format!("vocs win tools {to}")).font(theme::strong()),
                        );
                        let text = "This program itself. It closes and opens again.";
                        ui.label(RichText::new(text).color(p.dim));
                        self.notes(ui, p, row);
                    });
                });
            });
            match &row.work {
                Some(work) => progress(ui, p, work),
                None => whats_new(ui, p, &row.tool, 3),
            }
        });
    }
}

fn summary(state: &State, updates: usize) -> String {
    let tools = state.listing.as_ref().map_or(0, |l| l.tools.len());
    match (&state.offline, updates) {
        _ if tools == 0 && state.checking => "Looking at what there is…".into(),
        (Some(why), _) if tools == 0 => why.clone(),
        (Some(why), 0) => format!("{why} This is from last time."),
        (_, 1) => "1 update".into(),
        (_, n) if n > 1 => format!("{n} updates"),
        _ if state.checking => "Checking for updates…".into(),
        _ => "Everything is up to date".into(),
    }
}

fn card(ui: &mut Ui, fill: Color32, add: impl FnOnce(&mut Ui)) {
    Frame::new().fill(fill).corner_radius(12).inner_margin(Margin::same(16)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

fn title(ui: &mut Ui, p: &Palette, row: &Row) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(RichText::new(&row.tool.title).font(FontId::new(15.0, theme::bold())));
        let small = |text: String, color| RichText::new(text).font(theme::small()).color(color);
        match row.status {
            Status::Update { from, to } if from == to => {
                ui.label(small(format!("{from}, a part is missing"), p.warning));
            }
            Status::Update { from, to } => {
                ui.label(small(format!("{from} → {to}"), p.accent));
            }
            Status::New => {
                ui.label(small(format!("{}, not installed", row.tool.version), p.dim));
            }
            _ => {
                let version = row.here.installed.map(|v| v.to_string()).unwrap_or_default();
                ui.label(small(version, p.dim));
            }
        }
        if !row.here.running.is_empty() {
            let (dot, _) = ui.allocate_exact_size(vec2(7.0, 7.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, p.accent);
            ui.label(small("Running".into(), p.dim));
        }
    });
}

fn whats_new(ui: &mut Ui, p: &Palette, tool: &Tool, most: usize) {
    ui.spacing_mut().item_spacing.y = 3.0;
    for change in tool.changes.iter().take(most) {
        let text = RichText::new(format!("•  {change}")).font(theme::small()).color(p.dim);
        ui.add(Label::new(text).wrap());
    }
}

fn progress(ui: &mut Ui, p: &Palette, work: &Work) {
    ui.add_space(4.0);
    let share = if work.all == 0 { 0.0 } else { work.done as f32 / work.all as f32 };
    let (at, r) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    let mb = |n: u64| n as f64 / f64::from(1 << 20);
    let text = match work.all {
        0 => format!("{}…", work.what),
        all => format!("{}, {:.1} of {:.1} MB", work.what, mb(work.done), mb(all)),
    };
    r.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, &text));
    ui.painter().rect_filled(at, 2.5, p.raised);
    let done = Rect::from_min_size(at.min, vec2(at.width() * share.clamp(0.0, 1.0), 5.0));
    ui.painter().rect_filled(done, 2.5, p.accent);
    ui.label(RichText::new(text).font(theme::small()).color(p.dim));
}
