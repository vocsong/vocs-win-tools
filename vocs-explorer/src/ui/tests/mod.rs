//! The real window's contents, run off-screen on real folders.

mod behaviour;
mod samples;

use super::*;
use crate::sys::testing::{Scratch, processor_times};
use eframe::egui::Vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_system_font_provider::SystemFontProvider;

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
const SHIFT: Modifiers = Modifiers::SHIFT;

struct Stage(Harness<'static, Option<App>>);

impl Stage {
    fn new(size: (f32, f32), folder: &Path, edit: impl FnOnce(&mut Config)) -> Self {
        let mut config = Config { theme: Theme::Dark, ..Config::default() };
        edit(&mut config);
        let folder = folder.to_owned();
        let mut make = Some(move |ctx: &Context| {
            let mut app = App::with_context(ctx, config, None, &[folder]);
            app.s.jobs.owner.quiet = true;
            app.side = samples::side();
            app
        });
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
            .with_max_steps(8)
            .with_context_setup(|ctx| {
                theme::install(ctx);
                ctx.add_font_provider(Arc::new(SystemFontProvider::new()));
            })
            .build_ui_state(run, None);
        let mut stage = Self(harness);
        stage.settle();
        stage
    }

    fn app(&mut self) -> &mut App {
        self.0.state_mut().as_mut().expect("made in the first frame")
    }

    fn tab(&mut self) -> &mut Tab {
        let app = self.app();
        &mut app.tabs[app.active]
    }

    fn step(&mut self) {
        self.0.step();
    }

    /// Lets everything in the background finish and be drawn.
    fn settle(&mut self) {
        self.step();
        self.wait_for("nothing is going on", |app| {
            let tab = &app.tabs[app.active];
            app.s.jobs.is_idle()
                && app.opening.is_none()
                && !tab.is_loading()
                && !tab.is_searching()
                && app.look.is_settled()
        });
        self.step();
        self.step();
    }

    #[track_caller]
    fn wait_for(&mut self, what: &str, mut done: impl FnMut(&mut App) -> bool) {
        let begin = Instant::now();
        while !done(self.app()) {
            assert!(begin.elapsed() < Duration::from_secs(20), "waited for too long: {what}");
            std::thread::sleep(Duration::from_millis(4));
            self.step();
        }
    }

    #[track_caller]
    fn wait_until_it_says(&mut self, text: &str) {
        let begin = Instant::now();
        while !self.says(text) {
            assert!(begin.elapsed() < Duration::from_secs(20), "never said {text:?}");
            std::thread::sleep(Duration::from_millis(4));
            self.step();
        }
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        self.0.key_press_modifiers(modifiers, key);
        self.settle();
    }

    fn key(&mut self, key: Key) {
        self.press(Modifiers::NONE, key);
    }

    fn type_text(&mut self, text: &str) {
        self.0.event(Event::Text(text.to_owned()));
        self.settle();
    }

    #[track_caller]
    fn click(&mut self, label: &str) {
        self.0.get_by_label(label).click();
        self.settle();
    }

    /// As when files are dropped onto the window from elsewhere.
    fn drop_files(&mut self, at: Pos2, paths: &[PathBuf]) {
        #[derive(Debug)]
        struct Dropped(PathBuf);
        impl egui::DroppedFile for Dropped {
            fn path(&self) -> &Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                Err("nobody needs them".into())
            }
        }
        self.0.hover_at(at);
        self.step();
        let files = paths.iter().map(|p| Arc::new(Dropped(p.clone())) as egui::DroppedFileHandle);
        self.0.input_mut().dropped_files = files.collect();
        self.settle();
    }

    fn select(&mut self, name: &str) {
        let row = self.names().iter().position(|n| n == name).expect("it is there");
        self.tab().select_only(row);
        self.settle();
    }

    fn tap(&mut self, at: Pos2, button: PointerButton) {
        self.0.hover_at(at);
        for pressed in [true, false] {
            self.0.event(Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        self.settle();
    }

    fn says(&self, text: &str) -> bool {
        self.0.query_all_by_label(text).next().is_some()
    }

    /// Pulls a frame over the empty part of the list, from one place to the other.
    fn pull(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.0.hover_at(from);
        self.step();
        self.0.event(button(from, true));
        self.step();
        for i in 1..=10 {
            self.0.hover_at(from + (to - from) * (i as f32 / 10.0));
            self.step();
        }
        self.0.event(button(to, false));
        self.settle();
    }

    /// The names in the list, from top to bottom.
    fn names(&mut self) -> Vec<String> {
        let tab = self.tab();
        (0..tab.len()).map(|i| tab.item(i).name.to_string()).collect()
    }

    fn chosen(&mut self) -> Vec<String> {
        self.tab().chosen().iter().map(|e| e.name.to_string()).collect()
    }

    #[track_caller]
    fn row(&self, name: &str) -> Rect {
        let rows = self.0.query_all_by_role(Role::Row);
        let row = rows.into_iter().find(|n| n.accesskit_node().label().is_some_and(|l| l == name));
        row.unwrap_or_else(|| panic!("no row is called {name}")).rect()
    }

    /// Controls whose name is an icon, which a screen reader cannot say.
    fn icon_codes(&self) -> Vec<String> {
        let icon = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c);
        let named = self.0.query_all_by(|n| {
            n.role() != Role::Label && n.label().is_some_and(|l| l.contains(icon))
        });
        named.filter_map(|n| n.accesskit_node().label()).collect()
    }

    fn picture(&mut self, path: &Path) {
        self.0.render().expect("the picture can be drawn").save(path).expect("saved");
    }
}

/// Runs the app off-screen, step by step, and saves pictures. For people and agents who want to
/// see it without disturbing a desktop:
///
/// ```text
/// set VX_LOOK=samples; size 1320 820; select notes.md; shot notes
/// cargo test --lib look_at -- --ignored --nocapture
/// ```
#[test]
#[ignore = "draws pictures to look at"]
fn look_at() {
    let script = std::env::var("VX_LOOK").expect("VX_LOOK says what to do");
    let out = std::env::var_os("VX_LOOK_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let place = std::env::var_os("VX_LOOK_AT").map(PathBuf::from);
    let mut size = (1320.0, 820.0);
    let mut stage: Option<Stage> = None;
    let scratch = Scratch::new("look");
    for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
        let numbers: Vec<f32> = rest.split(' ').filter_map(|n| n.parse().ok()).collect();
        match verb {
            "size" => {
                size = (numbers[0], numbers[1]);
                if let Some(s) = &mut stage {
                    s.0.set_size(size.into());
                    s.settle();
                }
                continue;
            }
            "samples" => {
                let root = place.clone().unwrap_or_else(|| scratch.path().to_owned());
                samples::fill(&root);
                stage = Some(Stage::new(size, &root, |_| {}));
                continue;
            }
            "open" => {
                stage = Some(Stage::new(size, Path::new(rest), |_| {}));
                continue;
            }
            _ => {}
        }
        let s = stage.as_mut().expect("begins with samples or open");
        match verb {
            "theme" => {
                let t = theme::ALL.iter().find(|t| t.name == rest).expect("a theme");
                let c = &mut s.app().s.config;
                c.theme = if t.dark { Theme::Dark } else { Theme::Light };
                *(if t.dark { &mut c.dark_theme } else { &mut c.light_theme }) = rest.into();
            }
            "select" => {
                let row =
                    s.names().iter().position(|n| n == rest).unwrap_or_else(|| panic!("no {rest}"));
                s.tab().select_only(row);
                s.tab().reveal = true;
                s.settle();
            }
            "go" => {
                let ctx = s.0.ctx.clone();
                let to = s.tab().folder.as_ref().map(|f| f.join(rest));
                s.app().go(&ctx, to.filter(|_| !rest.is_empty()));
            }
            "tiles" => s.app().set_view(View::Tiles),
            "list" => s.app().set_view(View::List),
            "scale" => {
                s.0.set_pixels_per_point(numbers[0]);
            }
            "click" => s.click(rest),
            "tap" => s.tap(pos2(numbers[0], numbers[1]), PointerButton::Primary),
            "righttap" => s.tap(pos2(numbers[0], numbers[1]), PointerButton::Secondary),
            "hover" => s.0.hover_at(pos2(numbers[0], numbers[1])),
            "type" => s.type_text(rest),
            "key" => {
                let (m, k) = match rest.rsplit_once('+') {
                    Some(("ctrl", k)) => (CTRL, k),
                    Some(("shift", k)) => (SHIFT, k),
                    _ => (Modifiers::NONE, rest),
                };
                s.press(m, Key::from_name(k).expect("a key"));
            }
            // Folders on the drives, with a `|` between them.
            "folders" => {
                let all: Vec<&Path> = rest.split('|').map(Path::new).collect();
                s.app().s.folders = crate::model::folders::Folders::still(&all);
            }
            // As if the drives were still being read.
            "reading" => s.app().s.folders.pretend_to_read(Some(numbers[0] as usize)),
            // A made-up bin with this many files in it.
            "bin" => {
                let bin = crate::sys::bin::tests::pretend(&scratch);
                let names: Vec<String> =
                    (0..numbers[0] as usize).map(|i| format!("{i}.js")).collect();
                let files: Vec<(&str, usize)> = names.iter().map(|n| (n.as_str(), 2000)).collect();
                crate::sys::bin::tests::throw_away(&bin, "AAA", &files);
                s.app().s.find_bins = Arc::new(move || vec![bin.clone()]);
            }
            "wait" => {
                let until = Instant::now() + Duration::from_secs_f32(numbers[0]);
                while Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(15));
                    s.step();
                }
            }
            "frames" => {
                frames(s, numbers[0] as usize);
            }
            "shot" => {
                s.settle();
                let path = out.join(format!("{rest}.png"));
                s.picture(&path);
                println!("{}", path.display());
            }
            _ => panic!("{verb} is not a step"),
        }
        s.settle();
    }
}

/// How long the processor needs for a frame while the mouse moves over everything.
fn frames(stage: &mut Stage, n: usize) -> (Duration, Duration) {
    let size = stage.0.ctx.viewport_rect().size();
    let mut times = Vec::new();
    for i in 0..n {
        let along = i as f32 / n as f32;
        stage.0.hover_at(pos2(
            size.x * (0.2 + 0.7 * along),
            size.y * (0.2 + 0.7 * (along * 9.0).fract()),
        ));
        let begin = Instant::now();
        stage.step();
        let shapes = stage.0.output().shapes.clone();
        stage.0.ctx.tessellate(shapes, stage.0.ctx.pixels_per_point());
        times.push(begin.elapsed());
    }
    times.sort();
    let [typical, slow] = [50, 99].map(|share| times[n * share / 100]);
    println!("{n} frames: {typical:.2?} typical, 1 in 100 takes {slow:.2?} or more");
    (typical, slow)
}

/// Clicks through the largest folders of this PC, then a small one. Its size should be there at
/// once, and the processor should have nothing left to do.
#[test]
#[ignore = "goes through all of C:"]
fn browsing_big_folders() {
    let s = Scratch::new("browse");
    (0..40).for_each(|i| {
        s.file(&format!(r"small\{i}\file.txt"), b"some text");
    });
    let mut stage = Stage::new((1320.0, 820.0), Path::new(r"C:\"), |_| {});
    let run = |stage: &mut Stage, what: &str, time: Duration| {
        let (begin, before) = (Instant::now(), processor_times());
        while begin.elapsed() < time {
            std::thread::sleep(Duration::from_millis(15));
            stage.step();
        }
        let after = processor_times();
        let used = (after.0 - before.0) + (after.1 - before.1);
        let cores = used.as_secs_f64() / begin.elapsed().as_secs_f64();
        println!("{what}: {cores:.1} cores");
    };
    for name in ["Program Files", "Program Files (x86)", "Users", "Windows"] {
        stage.select(name);
        run(&mut stage, name, Duration::from_millis(700));
    }
    let ctx = stage.0.ctx.clone();
    stage.app().go(&ctx, Some(s.path().to_owned()));
    stage.settle();
    let begin = Instant::now();
    stage.select("small");
    while !stage.app().look.is_measured() && begin.elapsed() < Duration::from_secs(40) {
        std::thread::sleep(Duration::from_millis(4));
        stage.step();
    }
    println!("the small folder: {:.0?}", begin.elapsed());
    for i in 1..=5 {
        run(&mut stage, &format!("second {i} after that"), Duration::from_secs(1));
    }
}
