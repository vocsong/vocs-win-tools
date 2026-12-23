//! The real window contents, run off-screen with made-up tools.

use super::*;
use crate::model::listing::tests::tool;
use crate::model::listing::{Listing, Version};
use crate::sys::programs::Running;
use eframe::egui::{Key, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_system_font_provider::SystemFontProvider;
use std::path::Path;

const HOME: &str = r"C:\made up";

fn made_up() -> State {
    let tools: [(&str, &str, &str, &str, &[&str]); 4] = [
        ("vocs-win-tools", "vocs win tools", "", "0.1.4", &["Say why a download failed"]),
        (
            "vocs-spotlight",
            "Spotlight",
            "Press Win+Space to find apps, files and settings",
            "0.1.6",
            &["Open folders in vocs-explorer", "Make it out of glass", "Curved corners"],
        ),
        (
            "vocs-explorer",
            "Explorer",
            "A file explorer that previews nearly everything",
            "0.1.3",
            &["Put the tabs into the title bar"],
        ),
        ("vocs-taskmgr", "Task manager", "Shows more, and tells you what's wrong", "0.1.2", &[]),
    ];
    let tools = tools.map(|(name, title, about, version, changes)| {
        let mut t = tool(name, version);
        (t.title, t.about) = (title.into(), about.into());
        t.changes = changes.iter().map(|c| (*c).to_owned()).collect();
        t.files[0].size = 9 << 20;
        t.quiet = (name != "vocs-explorer").then(|| "--quiet".into());
        t
    });
    let here = |version: &str, running: &[&str]| Here {
        installed: Version::parse(version),
        incomplete: false,
        running: running.iter().map(|path| Running { pid: 1, path: (*path).into() }).collect(),
        auto: Auto::Off,
    };
    let programs = |name: &str| format!(r"{HOME}\programs\{name}");
    let mut state = State {
        listing: Some(Listing {
            schema: 1,
            release: "r1".into(),
            published: String::new(),
            tools: tools.into(),
        }),
        looked: true,
        ..State::default()
    };
    state.here = HashMap::from([
        ("vocs-win-tools".into(), here("0.1.4", &[])),
        ("vocs-spotlight".into(), here("0.1.4", &[&programs("vocs-spotlight.exe")])),
        ("vocs-explorer".into(), here("0.1.3", &[])),
    ]);
    state
}

struct Stage(Harness<'static, Option<App>>);

impl Stage {
    fn new(edit: impl FnOnce(&mut State) + 'static) -> Self {
        let mut make = Some(edit);
        let run = move |ui: &mut Ui, app: &mut Option<App>| {
            let ctx = ui.ctx().clone();
            let app = app.get_or_insert_with(|| {
                let mut state = made_up();
                make.take().expect("made once")(&mut state);
                let manager = Manager::still(Places::within(Path::new(HOME), None), state);
                App::with(&ctx, manager, Config { theme: Theme::Dark, ..Config::default() })
            });
            app.step(&ctx);
            let window = ctx.viewport_rect();
            ui.scope_builder(UiBuilder::new().max_rect(window), |ui| {
                ui.set_clip_rect(window);
                app.draw(ui);
            });
        };
        let harness = Harness::builder()
            .with_size(Vec2::from((720.0, 560.0)))
            .with_max_steps(30)
            .with_context_setup(|ctx| {
                theme::install(ctx);
                ctx.add_font_provider(Arc::new(SystemFontProvider::new()));
            })
            .build_ui_state(run, None);
        let mut stage = Self(harness);
        stage.settle();
        stage
    }

    fn settle(&mut self) {
        self.0.run_ok();
        self.0.run_ok();
    }

    fn app(&mut self) -> &mut App {
        self.0.state_mut().as_mut().expect("made in the first frame")
    }

    fn says(&self, text: &str) -> bool {
        self.0.query_all_by_label_contains(text).next().is_some()
    }

    #[track_caller]
    fn click(&mut self, label: &str) -> Vec<Job> {
        self.app().manager.asked.lock().unwrap().clear();
        self.0.get_by_label(label).click();
        self.settle();
        let asked = self.app().manager.asked.lock().unwrap().clone();
        asked.into_iter().filter(|j| *j != Job::Look).collect()
    }
}

#[test]
fn each_tool_offers_what_is_next() {
    let mut stage = Stage::new(|_| {});
    assert!(stage.says("1 update") && stage.says("0.1.4 → 0.1.6"));
    assert!(stage.says("Make it out of glass"), "what is new comes with an update");
    assert!(!stage.says("Put the tabs into the title bar"), "but not without");
    assert_eq!(stage.click("Update"), [Job::Install("vocs-spotlight".into())]);
    assert!(stage.says("Waiting"));
    assert_eq!(stage.click("Install"), [Job::Install("vocs-taskmgr".into())]);
    assert_eq!(stage.click("Open"), [Job::Open("vocs-explorer".into())]);
}

#[test]
fn all_updates_at_once_and_this_program_last() {
    let mut stage = Stage::new(|s| {
        s.here.get_mut("vocs-win-tools").unwrap().installed = Version::parse("0.1.1");
        s.here.get_mut("vocs-explorer").unwrap().installed = Version::parse("0.1.1");
    });
    assert!(stage.says("3 updates") && stage.says("This program itself"));
    let names = ["vocs-spotlight", "vocs-explorer", "vocs-win-tools"];
    assert_eq!(stage.click("Update all"), names.map(|n| Job::Install(n.into())));
}

#[test]
fn the_menu_has_the_rest() {
    let mut stage = Stage::new(|_| {});
    assert!(stage.click("More about Spotlight").is_empty());
    let on = Job::Auto("vocs-spotlight".into(), true);
    assert_eq!(stage.click("Start with Windows"), [on]);
    stage.click("More about Explorer");
    assert!(!stage.says("Start with Windows"), "it has no quiet way to start");
    stage.click("What's new");
    assert!(stage.says("Put the tabs into the title bar"));
    stage.click("More about Explorer");
    assert_eq!(stage.click("Uninstall"), [Job::Uninstall("vocs-explorer".into())]);
}

#[test]
fn an_open_program_is_only_closed_when_asked() {
    let mut stage = Stage::new(|s| {
        let old = Running { pid: 1, path: format!(r"{HOME}\programs\vocs-explorer.exe.old-1") };
        s.here.get_mut("vocs-explorer").unwrap().running = vec![old];
    });
    assert!(stage.says("The new version is ready"));
    assert_eq!(stage.click("Restart"), [Job::Restart("vocs-explorer".into())]);
}

#[test]
fn problems_and_other_copies_are_named() {
    let stage = Stage::new(|s| {
        s.problems.insert("vocs-spotlight".into(), "The connection broke off".into());
        let built = r"G:\dev\vocs-taskmgr.exe";
        let taskmgr = Here {
            running: vec![Running { pid: 1, path: built.into() }],
            auto: Auto::Elsewhere(built.into()),
            ..Here::default()
        };
        s.here.insert("vocs-taskmgr".into(), taskmgr);
    });
    assert!(stage.says("The connection broke off"));
    assert!(stage.says(r"Runs from G:\dev\vocs-taskmgr.exe. Installing replaces it."));
}

#[test]
fn without_anything_it_says_why() {
    let stage = Stage::new(|s| {
        s.listing = None;
        s.offline = Some("GitHub cannot be reached.".into());
    });
    assert!(stage.says("GitHub cannot be reached."));
}

#[test]
fn settings_are_reached_and_left() {
    let mut stage = Stage::new(|_| {});
    stage.click("Settings");
    let tell = Job::Auto(OWN.into(), true);
    stage.0.get_by_role_and_label(Role::Switch, "Tell me about updates").click();
    stage.settle();
    assert!(stage.app().manager.asked.lock().unwrap().contains(&tell));
    stage.click("Nord");
    assert_eq!(stage.app().config.dark_theme, "Nord");
    stage.0.key_press(Key::Escape);
    stage.settle();
    assert!(stage.says("Task manager"));
}

#[test]
fn the_background_can_be_switched_off_again() {
    let mut stage = Stage::new(|s| s.here.get_mut(OWN).unwrap().auto = Auto::On);
    stage.click("Settings");
    stage.0.get_by_role_and_label(Role::Switch, "Tell me about updates").click();
    stage.settle();
    let asked = stage.app().manager.asked.lock().unwrap().clone();
    assert!(asked.contains(&Job::Auto(OWN.into(), false)), "{asked:?}");
}

#[test]
fn icons_are_not_read_out_as_codes() {
    let mut stage = Stage::new(|_| {});
    let icon = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c);
    for settings in [false, true] {
        stage.app().settings = settings;
        stage.settle();
        let named = stage.0.query_all_by(|n| {
            n.role() != Role::Label && n.label().is_some_and(|l| l.contains(icon))
        });
        let named: Vec<_> = named.map(|n| n.accesskit_node().label()).collect();
        assert!(named.is_empty(), "{named:?}");
    }
}

/// Saves pictures to `VWT_LOOK_DIR`: `cargo test --lib look -- --ignored`
#[test]
#[ignore = "draws pictures to look at"]
fn look() {
    let folder = std::env::var_os("VWT_LOOK_DIR").map_or_else(std::env::temp_dir, Into::into);
    let mut stage = Stage::new(|s| {
        let work = Work { what: "Downloading", done: 4 << 20, all: 9 << 20 };
        s.work.insert("vocs-taskmgr".into(), work);
    });
    stage.0.set_pixels_per_point(1.5);
    stage.0.set_size(Vec2::from((720.0, 520.0)));
    let shot = |stage: &mut Stage, name: &str| {
        stage.settle();
        let picture = stage.0.render().expect("can be drawn");
        picture.save(folder.join(format!("{name}.png"))).expect("saved");
    };
    shot(&mut stage, "tools");
    stage.app().config.theme = Theme::Light;
    shot(&mut stage, "light");
    stage.app().config.theme = Theme::Dark;
    stage.app().settings = true;
    shot(&mut stage, "settings");
}

#[test]
fn a_failed_handoff_is_visible_even_when_the_version_is_current() {
    for version in ["0.1.1", "0.1.4"] {
        let stage = Stage::new(|s| {
            s.here.get_mut(OWN).unwrap().installed = Version::parse(version);
            s.problems.insert(OWN.into(), "Could not reopen the installer".into());
        });
        assert!(stage.says("Could not reopen the installer"));
    }
}
