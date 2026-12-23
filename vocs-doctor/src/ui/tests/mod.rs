//! The real pages, run off-screen, mostly on a made-up PC.

mod behaviour;
mod demo;

use super::*;
use crate::model::facts::Facts;
use eframe::egui::accesskit::Role;
use eframe::egui::{Event, OutputCommand, Pos2, UiBuilder, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_system_font_provider::SystemFontProvider;
use std::path::Path;

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };

struct Stage(Harness<'static, Option<App>>);

impl Stage {
    fn new(size: (f32, f32), make: impl FnOnce(&egui::Context) -> App + 'static) -> Self {
        let mut make = Some(make);
        let run = move |ui: &mut Ui, app: &mut Option<App>| {
            let ctx = ui.ctx().clone();
            let app = app.get_or_insert_with(|| make.take().expect("made once")(&ctx));
            app.step(&ctx);
            let window = ctx.viewport_rect();
            ui.scope_builder(UiBuilder::new().max_rect(window), |ui| {
                ui.set_clip_rect(window);
                app.draw(ui);
            });
        };
        let harness = Harness::builder()
            .with_size(Vec2::from(size))
            .with_step_dt(1.0 / 60.0)
            .with_max_steps(60)
            .with_context_setup(|ctx| {
                theme::install(ctx);
                ctx.add_font_provider(Arc::new(SystemFontProvider::new()));
            })
            .build_ui_state(run, None);
        let mut stage = Self(harness);
        stage.settle();
        stage
    }

    /// A PC with these facts.
    fn of(size: (f32, f32), facts: Facts, edit: impl FnOnce(&mut App) + 'static) -> Self {
        Self::new(size, move |ctx| {
            let wake = {
                let ctx = ctx.clone();
                Arc::new(move || ctx.request_repaint())
            };
            let config = Config { theme: Theme::Dark, ..Config::default() };
            let mut app = App::with(ctx, demo::doctor(&facts, wake), config);
            app.cleanup = demo::cleanup("");
            edit(&mut app);
            app
        })
    }

    /// The made-up PC with some trouble.
    fn demo(size: (f32, f32)) -> Self {
        Self::of(size, demo::facts(), |_| {})
    }

    /// Before the first check-up.
    fn fresh(size: (f32, f32)) -> Self {
        Self::new(size, |ctx| {
            let config = Config { theme: Theme::Dark, ..Config::default() };
            App::with(ctx, Doctor::new(None, Arc::new(|| {})), config)
        })
    }

    fn settle(&mut self) {
        self.0.run_ok();
    }

    fn app(&mut self) -> &mut App {
        self.0.state_mut().as_mut().expect("made in the first frame")
    }

    fn go(&mut self, page: Page) {
        self.app().page = page;
        self.settle();
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        self.0.key_press_modifiers(modifiers, key);
        self.settle();
    }

    fn click(&mut self, label: &str) {
        self.0.get_by_label(label).click();
        self.settle();
    }

    fn click_role(&mut self, role: Role, label: &str) {
        self.0.get_by_role_and_label(role, label).click();
        self.settle();
    }

    fn tap(&mut self, at: Pos2) {
        self.0.hover_at(at);
        for pressed in [true, false] {
            let (button, modifiers) = (egui::PointerButton::Primary, Modifiers::NONE);
            self.0.event(Event::PointerButton { pos: at, button, pressed, modifiers });
        }
        self.settle();
    }

    fn scroll(&mut self, at: Pos2, down: f32) {
        self.0.hover_at(at);
        self.0.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -down),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        self.0.run_steps(30);
    }

    /// Whether something on the screen has exactly this text.
    fn says(&self, text: &str) -> bool {
        self.0.query_all_by_label(text).next().is_some()
    }

    /// Whether something on the screen contains this text.
    fn mentions(&self, text: &str) -> bool {
        self.0.query_all_by_label_contains(text).next().is_some()
    }

    /// Whatever contains an icon, which a screen reader cannot say.
    fn icon_codes(&self) -> Vec<String> {
        let icon = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c);
        let has = |text: Option<String>| text.filter(|t| t.contains(icon));
        let all = self.0.query_all_by(|_| true).map(|n| n.accesskit_node());
        all.filter_map(|n| has(n.label()).or(has(n.value()))).collect()
    }

    /// Everything copied while `act` is worked off.
    fn copied(&mut self, act: impl FnOnce(&mut Self)) -> Vec<String> {
        act(self);
        let mut out = Vec::new();
        for _ in 0..10 {
            self.0.step();
            out.extend(self.0.output().platform_output.commands.iter().filter_map(|c| match c {
                OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            }));
        }
        out
    }

    fn picture(&mut self, path: &Path) {
        self.0.render().expect("the picture can be drawn").save(path).expect("saved");
    }
}

impl Page {
    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name))
    }
}

/// Runs the app off-screen, step by step, and saves pictures. For people and agents who want to
/// see a page without disturbing a desktop:
///
/// ```text
/// set VDR_LOOK=demo; size 1180 820; page Timeline; hover 400 300; shot timeline
/// cargo test --lib look -- --ignored --nocapture
/// ```
#[test]
#[ignore = "draws pictures to look at"]
fn look() {
    let script = std::env::var("VDR_LOOK").expect("VDR_LOOK says what to do");
    let folder = std::env::var_os("VDR_LOOK_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let mut stage: Option<Stage> = None;
    let mut size = (1180.0, 820.0);
    for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
        let rest = rest.trim();
        let numbers: Vec<f32> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
        let at = |i: usize| pos2(numbers[i], numbers[i + 1]);
        match verb {
            "size" => {
                size = (numbers[0], numbers[1]);
                if let Some(s) = &mut stage {
                    s.0.set_size(size.into());
                    s.settle();
                }
                continue;
            }
            "demo" => stage = Some(Stage::demo(size)),
            "user" => stage = Some(Stage::of(size, demo::without_admin(), |_| {})),
            "healthy" => {
                stage = Some(Stage::of(size, crate::model::facts::testing::healthy(), |_| {}));
            }
            "fresh" => stage = Some(Stage::fresh(size)),
            // This PC. Its pictures are for nobody else.
            "real" => {
                let mut s = Stage::fresh(size);
                s.app().shell.doctor.check();
                while s.app().shell.doctor.progress().is_some() {
                    std::thread::sleep(Duration::from_millis(50));
                }
                stage = Some(s);
            }
            _ => {}
        }
        let s = stage.as_mut().expect("starts with demo, user, healthy, fresh or real");
        match verb {
            "demo" | "user" | "healthy" | "fresh" | "real" => {}
            "theme" => {
                let light = theme::ALL.iter().any(|t| t.name == rest && !t.dark);
                let c = &mut s.app().shell.config;
                if light {
                    (c.theme, c.light_theme) = (Theme::Light, rest.to_owned());
                } else {
                    (c.theme, c.dark_theme) = (Theme::Dark, rest.to_owned());
                }
            }
            "page" => s.app().page = Page::named(rest).expect("a page"),
            "trial" => {
                s.app().page = Page::Tests;
                s.app().trials = demo::trials(rest);
            }
            "cleanup" => {
                s.app().page = Page::CleanUp;
                s.app().cleanup = demo::cleanup(rest);
                // This PC. Its pictures are for nobody else.
                if rest == "real" {
                    s.app().cleanup = CleanUp::default();
                    s.app().cleanup.by_itself = true;
                }
            }
            "wait" => std::thread::sleep(Duration::from_secs_f32(numbers[0])),
            "dialog" => s.app().shell.dialog = Some(demo::dialog(rest)),
            "checking" => {
                let waiting_for = vec!["disk space", "the event log"];
                let progress = crate::model::scan::Progress { done: 21, all: 27, waiting_for };
                s.app().shell.doctor.set_progress(Some(progress));
            }
            "scale" => {
                s.0.set_pixels_per_point(numbers[0]);
            }
            "click" => s.click(rest),
            "tap" => s.tap(at(0)),
            "hover" => {
                s.0.hover_at(at(0));
                s.0.run_steps(40);
            }
            "scroll" => s.scroll(at(0), numbers[2]),
            "key" => {
                let (modifiers, key) = match rest.rsplit_once('+') {
                    Some(("ctrl", key)) => (CTRL, key),
                    Some(("shift", key)) => (Modifiers::SHIFT, key),
                    _ => (Modifiers::NONE, rest),
                };
                s.press(modifiers, Key::from_name(key).expect("a key"));
            }
            "shot" => {
                s.settle();
                let path = folder.join(format!("{rest}.png"));
                s.picture(&path);
                println!("{}", path.display());
            }
            _ => panic!("{verb} is not a step"),
        }
        s.settle();
    }
}

#[test]
fn every_page_draws_at_every_size() {
    let sizes = [(560.0, 400.0), (900.0, 600.0), (1180.0, 820.0), (3840.0, 1200.0)];
    for (n, size) in sizes.into_iter().enumerate() {
        let mut stage = Stage::demo(size);
        stage.app().shell.config.theme = if n % 2 == 0 { Theme::Light } else { Theme::Dark };
        for page in Page::ALL {
            stage.go(page);
            assert!(stage.says(page.name()), "{page:?} at {size:?}");
            let codes = stage.icon_codes();
            assert!(codes.is_empty(), "read out as codes on {page:?}: {codes:?}");
        }
    }
}

#[test]
fn every_page_says_what_to_do_before_the_first_check_up() {
    let mut stage = Stage::fresh((900.0, 600.0));
    for page in Page::ALL {
        stage.go(page);
        let expected = match page {
            Page::Tests | Page::CleanUp | Page::Settings => page.name(),
            _ => "Nothing has been checked yet",
        };
        assert!(stage.says(expected), "{page:?}");
    }
}
