//! The real pages, run off-screen.

mod behaviour;
mod demo;

use super::*;
use eframe::egui::accesskit::Role;
use eframe::egui::{OutputCommand, PointerButton, Pos2, Rect, UiBuilder, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_system_font_provider::SystemFontProvider;
use std::path::Path;

/// Five minutes of recording.
const STEPS: u32 = 300;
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

    /// The made-up PC, five minutes in.
    fn demo(size: (f32, f32), edit: impl FnOnce(&mut Config) + 'static) -> Self {
        Self::demo_saving_to(None, size, edit)
    }

    fn demo_saving_to(
        path: Option<PathBuf>,
        size: (f32, f32),
        edit: impl FnOnce(&mut Config) + 'static,
    ) -> Self {
        Self::new(size, |ctx| {
            let mut config = Config { theme: Theme::Dark, ..Config::default() };
            edit(&mut config);
            let wake = {
                let ctx = ctx.clone();
                Arc::new(move || ctx.request_repaint())
            };
            let engine = Engine::still(settings_of(&config), demo::machine(), wake);
            demo::play(&engine, STEPS);
            let mut app = App::with_engine(ctx, engine, config, path);
            app.startup = Startup::given(demo::startup());
            app
        })
    }

    /// This PC.
    fn real(size: (f32, f32), config: Config) -> Self {
        Self::new(size, |ctx| App::with_context(ctx, config, None))
    }

    fn settle(&mut self) {
        self.0.run_ok();
    }

    fn app(&mut self) -> &mut App {
        self.0.state_mut().as_mut().expect("made in the first frame")
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        self.0.key_press_modifiers(modifiers, key);
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        self.0.event(Event::Text(text.to_owned()));
        self.settle();
    }

    fn click(&mut self, label: &str) {
        self.0.get_by_label(label).click();
        self.settle();
    }

    fn tap(&mut self, at: Pos2, button: PointerButton) {
        self.0.hover_at(at);
        for pressed in [true, false] {
            let modifiers = Modifiers::NONE;
            self.0.event(Event::PointerButton { pos: at, button, pressed, modifiers });
        }
        self.settle();
    }

    fn click_role(&mut self, role: Role, label: &str) {
        self.0.get_by_role_and_label(role, label).click();
        self.settle();
    }

    /// Whether something on the screen has exactly this text.
    fn says(&self, text: &str) -> bool {
        self.0.query_all_by_label(text).next().is_some()
    }

    /// What the rows of the table say to a screen reader, from top to bottom.
    fn rows(&self) -> Vec<String> {
        let mut rows: Vec<(f32, String)> = self
            .0
            .query_all_by_role(Role::Row)
            .map(|n| (n.rect().top(), n.accesskit_node().label().unwrap_or_default()))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        rows.into_iter().map(|(_, text)| text).collect()
    }

    /// Where to point at the row that starts with this text.
    fn row(&self, start: &str) -> Pos2 {
        let starts = |n: &egui_kittest::Node<'_>| {
            n.accesskit_node().label().is_some_and(|l| l.starts_with(start))
        };
        match self.0.query_all_by_role(Role::Row).find(starts) {
            Some(row) => row.rect().left_center() + vec2(60.0, 0.0),
            None => panic!("no row starts with {start:?} in {:#?}", self.rows()),
        }
    }

    /// Controls whose name contains an icon, which a screen reader cannot say.
    fn icon_codes(&self) -> Vec<String> {
        let icon = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c);
        let named = self.0.query_all_by(|n| {
            n.role() != Role::Label && n.label().is_some_and(|l| l.contains(icon))
        });
        named.filter_map(|n| n.accesskit_node().label()).collect()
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

/// Runs the app off-screen, step by step, and saves pictures. For people and agents who want to
/// see a page without disturbing a desktop:
///
/// ```text
/// set VTM_LOOK=demo; size 1400 900; page Performance; hover 400 300; shot performance
/// cargo test --lib look -- --ignored --nocapture
/// ```
#[test]
#[ignore = "draws pictures to look at"]
fn look() {
    let script = std::env::var("VTM_LOOK").expect("VTM_LOOK says what to do");
    let folder = std::env::var_os("VTM_LOOK_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let mut stage: Option<Stage> = None;
    let mut size = (1400.0, 900.0);
    for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
        let rest = rest.trim();
        let numbers: Vec<f32> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
        let at = |i: usize| pos2(numbers[i], numbers[i + 1]);
        if verb == "size" {
            size = (numbers[0], numbers[1]);
            if let Some(s) = &mut stage {
                s.0.set_size(size.into());
                s.settle();
            }
            continue;
        }
        match verb {
            "demo" => stage = Some(Stage::demo(size, |_| {})),
            "real" => {
                let mut s = Stage::real(size, Config { theme: Theme::Dark, ..Config::default() });
                wait(&mut s, 2.5);
                stage = Some(s);
            }
            _ => {}
        }
        let s = stage.as_mut().expect("starts with demo or real");
        match verb {
            "demo" | "real" => {}
            "theme" if rest == "light" => s.app().shell.config.theme = Theme::Light,
            "theme" => s.app().shell.config.theme = Theme::Dark,
            "page" => s.app().page = Page::named(rest).expect("a page"),
            // This test program, the one process whose details nobody minds in a picture.
            "self" => {
                let own = s.app().shell.snapshot.by_pid(std::process::id()).map(|p| p.key);
                s.app().shell.go = own.map(Go::Process);
            }
            "scale" => {
                s.0.set_pixels_per_point(numbers[0]);
            }
            "click" => s.click(rest),
            "right" => s.0.get_by_label(rest).click_secondary(),
            "tap" => s.tap(at(0), PointerButton::Primary),
            "righttap" => s.tap(at(0), PointerButton::Secondary),
            "hover" => {
                s.0.hover_at(at(0));
                s.0.run_steps(40);
            }
            "scroll" => {
                s.0.hover_at(at(0));
                s.0.event(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -numbers[2]),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                });
                s.0.run_steps(30);
            }
            "type" => s.type_text(rest),
            "key" => {
                let (modifiers, key) = match rest.rsplit_once('+') {
                    Some(("ctrl", key)) => (CTRL, key),
                    Some(("shift", key)) => (Modifiers::SHIFT, key),
                    _ => (Modifiers::NONE, rest),
                };
                s.press(modifiers, Key::from_name(key).expect("a key"));
            }
            "wait" => wait(s, numbers[0]),
            "frames" => frames(s, numbers[0] as usize),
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

/// How long the processor needs for one frame while the mouse moves over the page. The real
/// window needs less, because it only describes itself to screen readers when one is running.
fn frames(stage: &mut Stage, count: usize) {
    let size = stage.0.ctx.viewport_rect().size();
    let mut times = Vec::new();
    for i in 0..count {
        let along = i as f32 / count as f32;
        let down = (along * 9.0).fract();
        stage.0.hover_at(pos2(size.x * (0.2 + 0.6 * along), size.y * (0.2 + 0.7 * down)));
        let begin = Instant::now();
        stage.0.step();
        let shapes = stage.0.output().shapes.clone();
        let triangles = stage.0.ctx.tessellate(shapes, stage.0.ctx.pixels_per_point());
        times.push(begin.elapsed());
        assert!(!triangles.is_empty());
    }
    times.sort();
    let [typical, slow] = [50, 99].map(|share| times[count * share / 100]);
    println!("{count} frames: {typical:.2?} typical, 1 in 100 takes {slow:.2?} or more");
}

/// Lets background work, such as loading icons, finish and be drawn.
fn wait(stage: &mut Stage, seconds: f32) {
    let until = Instant::now() + Duration::from_secs_f32(seconds);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        stage.0.step();
    }
}

#[test]
fn every_page_draws_at_every_size() {
    let sizes =
        [(640.0, 360.0), (900.0, 600.0), (1400.0, 900.0), (1920.0, 515.0), (3840.0, 1200.0)];
    for theme in [Theme::Dark, Theme::Light] {
        let mut stage = Stage::demo(sizes[0], move |c| c.theme = theme);
        for size in sizes {
            stage.0.set_size(size.into());
            for page in Page::ALL {
                stage.app().page = page;
                stage.settle();
                let on = stage.0.query_all_by_label(page.name()).count();
                assert!(on >= 1, "{page:?} at {size:?}");
                let codes = stage.icon_codes();
                assert!(codes.is_empty(), "read out as codes on {page:?}: {codes:?}");
            }
        }
    }
}
