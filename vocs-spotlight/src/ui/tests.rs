//! The real window contents, run off-screen on a made-up PC.

use super::*;
use crate::model::index::Index;
use crate::model::index::tests::plant;
use crate::model::query::KnownApp;
use crate::model::usage::Usage;
use crate::sys;
use eframe::egui::accesskit::Role;
use eframe::egui::{Event, OutputCommand, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_system_font_provider::SystemFontProvider;

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };

fn made_up() -> (Vec<KnownApp>, Index) {
    let app = |name: &str, id: &str| {
        let app = sys::apps::App { name: name.into(), id: id.into(), path: None };
        KnownApp::from(app)
    };
    let mut index = Index::default();
    let home = std::env::var("USERPROFILE").unwrap();
    for (path, age) in [
        (r"~\Documents\Notes for the trip.txt", 2),
        (r"~\Documents\Budget 2026.xlsx", 1),
        (r"~\Documents\Budget 2025.xlsx", 380),
        (r"~\Downloads\budget-template.pdf", 12),
        (r"~\Pictures\Norway\northern lights.jpg", 90),
        (r"D:\work\notes\release notes.md", 0),
        (r"D:\work\notes\meeting notes.md", 5),
        (r"D:\work\a project with a really long name\and\many\folders\in it\notes.docx", 40),
        (r"D:\work\website\index.html", 30),
    ] {
        // Ages in this index count from a fixed day, which is close enough here.
        plant(&mut index, &path.replace('~', &home), age);
    }
    let apps = vec![
        app("Notepad", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"),
        app("Calculator", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
        app("File Explorer", "Microsoft.Windows.Explorer"),
        app("Paint", "Microsoft.Paint_8wekyb3d8bbwe!App"),
    ];
    (apps, index)
}

/// A made-up desktop: a colourful picture, and pages with writing.
fn desktop([width, height]: [usize; 2]) -> sys::images::Image {
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (x as f32 / width as f32, y as f32 / height as f32);
            let wave = (
                (u * 7.0 + (v * 5.0).sin()).sin() * 0.5 + 0.5,
                (v * 6.0 + u * 3.0).cos() * 0.5 + 0.5,
            );
            let mut color = [40.0 + 200.0 * wave.0, 70.0 + 110.0 * wave.1, 230.0 - 150.0 * u];
            let page = |left: f32, right: f32, top: f32| u > left && u < right && v > top;
            if page(0.55, 0.92, 0.25) || page(0.04, 0.2, 0.05) {
                let written = y % 22 < 9 && (x / 9 + y / 22 * 7) % 11 > 2;
                color = if written { [60.0; 3] } else { [246.0; 3] };
            }
            rgba.extend(color.map(|c| c as u8));
            rgba.push(255);
        }
    }
    sys::images::Image { size: [width, height], rgba }
}

struct Stage(Harness<'static, Option<App>>);

impl Stage {
    fn new(edit: impl FnOnce(&mut Config) + 'static) -> Self {
        Self::with(edit, |ctx, wake| {
            let (apps, index) = made_up();
            let _ = ctx;
            Engine::still(apps, index, Usage::default(), wake)
        })
    }

    fn with(
        edit: impl FnOnce(&mut Config) + 'static,
        engine: impl FnOnce(&egui::Context, Wake) -> Engine + 'static,
    ) -> Self {
        let mut make = Some((edit, engine));
        let run = move |ui: &mut Ui, app: &mut Option<App>| {
            let ctx = ui.ctx().clone();
            let app = app.get_or_insert_with(|| {
                let (edit, engine) = make.take().expect("made once");
                let mut config = Config { theme: Theme::Dark, ..Config::default() };
                edit(&mut config);
                let wake: Wake = {
                    let ctx = ctx.clone();
                    Arc::new(move || ctx.request_repaint())
                };
                let engine = engine(&ctx, wake.clone());
                let mut app = App::with_engine(&ctx, engine, config, None, wake);
                app.show(&ctx);
                app
            });
            app.step(&ctx);
            let window = ctx.viewport_rect();
            ui.scope_builder(UiBuilder::new().max_rect(window), |ui| {
                ui.set_clip_rect(window);
                // Stands in for the desktop, which shows around the window.
                ui.painter().rect_filled(window, 0.0, egui::Color32::from_rgb(0x8f, 0xa3, 0xbf));
                let desktop =
                    ctx.data(|d| d.get_temp::<egui::TextureHandle>(Id::unique("desktop")));
                if let Some(desktop) = desktop {
                    let [w, h] = desktop.resolution();
                    let size = vec2(w as f32, h as f32) / ctx.pixels_per_point();
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    let all = Rect::from_min_size(pos2(0.0, 0.0), size);
                    ui.painter().image(desktop.id(), all, uv, egui::Color32::WHITE);
                }
                app.draw(ui);
            });
        };
        let harness = Harness::builder()
            .with_size(size::with_shadow(vec2(size::WIDTH, size::BAR)))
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

    /// Also gives the window the size it wants, as the real one does.
    fn settle(&mut self) {
        for _ in 0..3 {
            self.0.run_ok();
            let size: Vec2 = size::with_shadow(self.app().wanted_size());
            self.0.set_size(size);
        }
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

    /// What the rows say to a screen reader, from top to bottom.
    fn rows(&self) -> Vec<String> {
        let mut rows: Vec<(f32, String)> = self
            .0
            .query_all_by_role(Role::ListBoxOption)
            .map(|n| (n.rect().top(), n.accesskit_node().label().unwrap_or_default()))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        rows.into_iter().map(|(_, text)| text).collect()
    }

    fn selected(&mut self) -> String {
        let app = self.app();
        app.hit().map(|h| h.title.clone()).unwrap_or_default()
    }

    /// What it tried to start. Nothing ever is started from here.
    fn opened(&mut self) -> String {
        self.app().problem.clone().unwrap_or_default()
    }

    /// Everything copied while `act` is worked off.
    fn copied(&mut self, act: impl FnOnce(&mut Harness<'static, Option<App>>)) -> Vec<String> {
        act(&mut self.0);
        let mut out = Vec::new();
        for _ in 0..5 {
            self.0.step();
            out.extend(self.0.output().platform_output.commands.iter().filter_map(|c| match c {
                OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            }));
        }
        out
    }
}

#[test]
fn starts_as_one_line_and_grows_with_what_is_found() {
    let mut stage = Stage::new(|_| {});
    assert_eq!(stage.app().wanted_size(), vec2(size::WIDTH, size::BAR));
    stage.type_text("notep");
    assert_eq!(stage.rows()[0], "Notepad, App");
    let one = stage.app().wanted_size().y;
    stage.press(Modifiers::NONE, Key::Backspace);
    assert!(stage.app().wanted_size().y > one, "more is found");
    stage.press(Modifiers::NONE, Key::Escape);
    assert_eq!(stage.app().text, "");
    assert_eq!(stage.app().wanted_size(), vec2(size::WIDTH, size::BAR));
    assert!(stage.app().open);
    stage.press(Modifiers::NONE, Key::Escape);
    assert!(!stage.app().open);
}

#[test]
fn the_best_one_is_never_scrolled_away() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("n");
    assert!(stage.app().shown.hits.len() > size::ROWS, "enough to scroll");
    let first = stage.selected();
    assert!(stage.rows()[0].starts_with(&first), "{:?}", stage.rows());
    for _ in 0..size::ROWS {
        stage.press(Modifiers::NONE, Key::ArrowDown);
    }
    let last = stage.selected();
    assert!(stage.rows().iter().any(|r| r.starts_with(&last)), "{last} in {:?}", stage.rows());
    stage.type_text("o");
    let first = stage.selected();
    assert!(stage.rows()[0].starts_with(&first), "back at the top");
}

#[test]
fn a_click_on_the_shadow_closes_it() {
    let mut stage = Stage::new(|_| {});
    let click = |stage: &mut Stage, pos| {
        stage.0.hover_at(pos);
        for pressed in [true, false] {
            let (button, modifiers) = (egui::PointerButton::Primary, Modifiers::NONE);
            stage.0.event(Event::PointerButton { pos, button, pressed, modifiers });
        }
        stage.settle();
    };
    click(&mut stage, pos2(curve::MARGIN + 200.0, curve::MARGIN + 20.0));
    assert!(stage.app().open, "in the bar");
    click(&mut stage, pos2(curve::MARGIN + 200.0, curve::MARGIN - 8.0));
    assert!(!stage.app().open);
}

#[test]
fn enter_opens_what_is_selected() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("budget");
    assert_eq!(stage.selected(), "Budget 2026.xlsx");
    stage.press(Modifiers::NONE, Key::ArrowDown);
    let second = stage.selected();
    assert_ne!(second, "Budget 2026.xlsx");
    stage.press(Modifiers::NONE, Key::ArrowUp);
    stage.press(Modifiers::NONE, Key::ArrowUp);
    assert!(stage.selected().starts_with("Search the web"), "round to the end");
    stage.press(Modifiers::NONE, Key::ArrowDown);
    stage.press(Modifiers::NONE, Key::ArrowDown);
    stage.press(Modifiers::NONE, Key::Enter);
    assert!(stage.opened().contains(&second), "{}", stage.opened());
}

#[test]
fn what_was_picked_comes_first_the_next_time() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("no");
    assert_eq!(stage.selected(), "Notepad");
    let hits = stage.app().shown.clone();
    let at = hits.hits.iter().position(|h| h.title == "meeting notes.md").unwrap();
    for _ in 0..at {
        stage.press(Modifiers::NONE, Key::ArrowDown);
    }
    stage.press(Modifiers::NONE, Key::Enter);
    stage.press(Modifiers::NONE, Key::Escape);
    stage.type_text("no");
    assert_eq!(stage.selected(), "meeting notes.md");
}

#[test]
fn an_answer_is_copied() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("1500 * 2");
    assert_eq!(stage.rows()[0], "3,000, = 1500 * 2, Copy");
    // Pressing and releasing take a frame each, and only what the last one copied can be seen.
    let copied = stage.copied(|s| {
        s.event(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
    });
    assert_eq!(copied, ["3000"]);
    assert!(!stage.app().open);
}

#[test]
fn copying_takes_the_path_unless_text_is_marked() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("release");
    let copied = stage.copied(|s| s.event(Event::Copy));
    assert_eq!(copied, [r"D:\work\notes\release notes.md"]);

    let mut stage = Stage::new(|_| {});
    stage.type_text("release");
    stage.press(CTRL, Key::A);
    let copied = stage.copied(|s| s.event(Event::Copy));
    assert_eq!(copied, ["release"]);
}

#[test]
fn shutting_down_takes_two_enters() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("shut down");
    stage.press(Modifiers::NONE, Key::Enter);
    assert_eq!((stage.app().armed, stage.opened().as_str()), (Some(Command::ShutDown), ""));
    // Anything else calls it off.
    stage.press(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(stage.app().armed, None);
    stage.press(Modifiers::NONE, Key::ArrowUp);
    stage.press(Modifiers::NONE, Key::Enter);
    stage.press(Modifiers::NONE, Key::Escape);
    assert_eq!((stage.app().armed, stage.app().text.as_str()), (None, "shut down"));
    stage.press(Modifiers::NONE, Key::Enter);
    stage.press(Modifiers::NONE, Key::Enter);
    assert!(stage.opened().contains("ShutDown"));
}

#[test]
fn enter_waits_for_the_answer_to_what_was_typed() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("paint");
    let app = stage.app();
    // As if the search for the last letter were still running.
    app.asked.text = "notep".into();
    stage.press(Modifiers::NONE, Key::Enter);
    assert_eq!((stage.app().waiting, stage.opened().as_str()), (Some(How::Open), ""));
    let asked = stage.app().asked.clone();
    stage.app().serial = stage.app().engine.ask(asked);
    stage.settle();
    assert!(stage.opened().contains("Notepad"), "{}", stage.opened());
}

#[test]
fn keys_pressed_in_the_same_frame_count_in_order() {
    let down = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let mut stage = Stage::new(|_| {});
    stage.type_text("budget");
    let second = stage.app().shown.hits[1].title.clone();
    stage.0.input_mut().events.extend([down(Key::ArrowDown), down(Key::Enter)]);
    stage.settle();
    assert!(stage.opened().contains(&second), "{}", stage.opened());

    let mut stage = Stage::new(|_| {});
    stage.type_text("pain");
    stage.0.input_mut().events.extend([Event::Text(" 3*4".into()), down(Key::Enter)]);
    stage.settle();
    assert!(
        stage.opened().contains("pain+3%2A4"),
        "opened what was there before: {}",
        stage.opened()
    );
}

#[test]
fn holding_enter_or_a_double_click_does_not_shut_down() {
    let enter = |repeat| Event::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: Modifiers::NONE,
    };
    let mut stage = Stage::new(|_| {});
    stage.type_text("shut down");
    for i in 0..30 {
        stage.0.event(enter(i > 0));
        stage.0.step();
    }
    stage.settle();
    assert_eq!((stage.app().armed, stage.opened()), (Some(Command::ShutDown), String::new()));

    let mut stage = Stage::new(|_| {});
    stage.type_text("shut down");
    let at = stage.0.query_all_by_role(Role::ListBoxOption).next().unwrap().rect().center();
    let button = egui::PointerButton::Primary;
    let modifiers = Modifiers::NONE;
    stage.0.hover_at(at);
    for pressed in [true, false, true, false] {
        stage.0.event(Event::PointerButton { pos: at, button, pressed, modifiers });
    }
    stage.settle();
    assert_eq!((stage.app().armed, stage.opened()), (Some(Command::ShutDown), String::new()));
}

#[test]
fn no_key_minds_an_empty_list() {
    let mut stage = Stage::new(|_| {});
    stage.type_text(">");
    assert_eq!(stage.app().shown.hits, []);
    for key in [
        Key::PageDown,
        Key::PageUp,
        Key::ArrowDown,
        Key::ArrowUp,
        Key::Enter,
        Key::Tab,
        Key::ArrowRight,
        Key::ArrowLeft,
    ] {
        stage.press(Modifiers::NONE, key);
    }
    assert_eq!(stage.opened(), "");
}

#[test]
fn a_new_file_appears_without_moving_what_is_selected() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("budget");
    let (rows, selected) = (stage.app().shown.hits.len(), stage.selected());
    stage.app().engine.plant(|index| {
        plant(index, r"D:\budget", 0);
    });
    stage.app().asked_at = None;
    stage.settle();
    assert_eq!(stage.app().shown.hits.len(), rows + 1);
    assert_eq!(stage.app().shown.hits[0].title, "budget", "a better one");
    assert_eq!(stage.selected(), selected);

    let mut stage = Stage::new(|_| {});
    stage.type_text("no");
    for _ in 1..size::ROWS {
        stage.press(Modifiers::NONE, Key::ArrowDown);
    }
    let last = stage.selected();
    stage.app().engine.plant(|index| {
        plant(index, r"D:\no", 0);
    });
    stage.app().asked_at = None;
    stage.settle();
    assert_eq!(stage.selected(), last);
    assert!(stage.rows().iter().any(|r| r.starts_with(&last)), "still to be seen");
}

#[test]
fn enter_cannot_open_a_replacement_that_has_not_been_drawn() {
    for modifiers in [Modifiers::NONE, CTRL, CTRL | Modifiers::SHIFT] {
        let mut stage = Stage::new(|_| {});
        stage.type_text("budget");
        assert_eq!(stage.selected(), "Budget 2026.xlsx");
        // The harness draws once for every queued event. Press the modifiers before the
        // refresh. Calling stage.press here would draw the replacement before Enter.
        stage.0.event(Event::ModifiersChanged(modifiers));
        stage.0.step();
        stage.app().engine.plant(|index| {
            *index = Index::default();
            plant(index, r"D:\budget.txt", 0);
        });
        stage.app().ask();
        assert_eq!(stage.selected(), "Budget 2026.xlsx");
        assert!(!stage.app().current());
        for pressed in [true, false] {
            stage.0.event(Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed,
                modifiers,
                repeat: false,
            });
        }
        stage.0.event(Event::ModifiersChanged(Modifiers::NONE));
        stage.settle();
        assert_eq!(stage.opened(), "");
        assert!(stage.app().open && stage.app().waiting.is_none());
        assert_eq!(stage.selected(), "budget.txt");
        stage.press(Modifiers::NONE, Key::Enter);
        assert!(stage.opened().contains("budget.txt"));
    }
}

#[test]
fn tab_does_not_complete_from_another_folder() {
    let mut stage = Stage::new(|_| {});
    stage.type_text(r"C:\Win");
    stage.app().asked.text = r"C:\Use".into();
    stage.app().text = r"C:\Use".into();
    let ctx = stage.0.ctx.clone();
    stage.app().tab(&ctx, false);
    assert_eq!(stage.app().text, r"C:\Use");
}

#[test]
fn nothing_typed_after_closing_counts() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("notepad");
    stage.app().close(false);
    stage.settle();
    stage.type_text("x");
    stage.press(Modifiers::NONE, Key::Enter);
    assert_eq!((stage.app().text.clone(), stage.opened()), ("notepad".into(), String::new()));
    let ctx = stage.0.ctx.clone();
    stage.app().show(&ctx);
    stage.settle();
    stage.type_text("paint");
    assert_eq!(stage.app().text, "paint", "replaces what was there, and has the keyboard again");
}

#[test]
fn tab_narrows_the_search() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("no");
    stage.press(Modifiers::NONE, Key::Tab);
    assert_eq!((stage.app().scope, stage.rows()), (Scope::Apps, vec!["Notepad, App".to_owned()]));
    stage.press(Modifiers::NONE, Key::Tab);
    assert!(stage.rows().iter().all(|r| r.ends_with(", File")), "{:?}", stage.rows());
    stage.press(Modifiers::SHIFT, Key::Tab);
    stage.press(Modifiers::SHIFT, Key::Tab);
    assert_eq!(stage.app().scope, Scope::All);
}

#[test]
fn tab_completes_a_path() {
    let root = std::env::temp_dir().join(format!("vsp-tab-{}", std::process::id()));
    std::fs::create_dir_all(root.join("holiday photos")).unwrap();
    std::fs::write(root.join(r"holiday photos\beach.txt"), "sand").unwrap();
    let root_text = root.to_string_lossy().into_owned();
    let mut stage = Stage::new(|_| {});
    stage.type_text(&format!("{root_text}\\hol"));
    stage.press(Modifiers::NONE, Key::Tab);
    assert_eq!(stage.app().text, format!("{root_text}\\holiday photos\\"));
    stage.press(Modifiers::NONE, Key::Tab);
    assert_eq!(stage.app().text, format!("{root_text}\\holiday photos\\beach.txt"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn arrows_move_the_cursor_until_the_end_and_then_open_the_preview() {
    let mut stage = Stage::new(|_| {});
    stage.type_text("notes");
    stage.press(Modifiers::NONE, Key::ArrowLeft);
    stage.press(Modifiers::NONE, Key::ArrowRight);
    assert!(!stage.app().config.preview, "only moved the cursor");
    stage.press(Modifiers::NONE, Key::ArrowRight);
    assert!(stage.app().config.preview);
    assert_eq!(stage.app().wanted_size().x, size::WIDTH + size::PREVIEW);
    stage.press(Modifiers::NONE, Key::ArrowLeft);
    assert!(!stage.app().config.preview);
}

#[test]
fn down_shows_what_is_used_most() {
    let mut stage = Stage::new(|_| {});
    stage.app().engine.picked("app:Microsoft.Windows.Explorer".into(), "e");
    stage.app().ask();
    stage.settle();
    assert_eq!(stage.rows(), [""; 0]);
    stage.press(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(stage.rows(), ["File Explorer, App"]);
    stage.press(Modifiers::NONE, Key::ArrowUp);
    assert_eq!(stage.rows(), [""; 0]);
}

#[test]
fn settings_are_reached_and_left_with_the_keyboard() {
    let mut stage = Stage::new(|_| {});
    stage.press(CTRL, Key::Comma);
    assert_eq!(stage.app().page, Page::Settings);
    stage.0.get_by_label("Nord").click();
    stage.settle();
    assert_eq!(stage.app().config.dark_theme, "Nord");
    stage.press(Modifiers::NONE, Key::Escape);
    assert_eq!(stage.app().page, Page::Search);
    stage.type_text("pai");
    assert_eq!(stage.selected(), "Paint", "typing works at once");
}

#[test]
fn folders_open_in_vocs_explorer_once_it_was_seen() {
    let folder = std::env::temp_dir().join(format!("vsp-explorer-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let explorer = folder.join("vocs-explorer.exe");
    std::fs::write(&explorer, "").unwrap();
    let explorer = explorer.to_string_lossy().into_owned();
    let mut stage = Stage::new(|_| {});
    let open = |stage: &mut Stage, text: &str, modifiers| {
        stage.app().problem = None;
        stage.press(CTRL, Key::A);
        stage.type_text(text);
        stage.press(modifiers, Key::Enter);
        let opened = stage.opened();
        // It closed, as it would to make room for what opens.
        let ctx = stage.0.ctx.clone();
        stage.app().show(&ctx);
        stage.settle();
        opened
    };
    let none = Modifiers::NONE;
    assert!(open(&mut stage, "norway", none).starts_with("Would open File"), "never seen");

    let window = sys::winlist::WindowInfo {
        hwnd: 1,
        title: "Pictures".into(),
        path: Some(explorer.clone()),
    };
    stage.app().engine.open_windows(vec![window]);
    let home = std::env::var("USERPROFILE").unwrap();
    let with = |path: String| format!("Would open {path} with {explorer}");
    let norway = format!(r"{home}\Pictures\Norway");
    assert_eq!(open(&mut stage, "norway", none), with(norway.clone()));
    stage.app().engine.open_windows(Vec::new());
    assert_eq!(open(&mut stage, "norway", none), with(norway.clone()), "remembered");
    assert_eq!(open(&mut stage, "norway", CTRL), with(format!("--select {norway}")));
    let lights = format!(r"{norway}\northern lights.jpg");
    assert_eq!(open(&mut stage, "northern lights", CTRL), with(lights));
    let file = open(&mut stage, "northern lights", none);
    assert!(file.starts_with("Would open File"), "a file opens as always: {file}");

    stage.app().config.use_explorer = false;
    assert!(open(&mut stage, "norway", none).starts_with("Would open File"), "not wanted");
    stage.app().config.use_explorer = true;
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(open(&mut stage, "norway", none).starts_with("Would open File"), "gone");
}

#[test]
fn glass_can_be_switched_off() {
    let mut stage = Stage::new(|_| {});
    stage.press(CTRL, Key::Comma);
    let switch = stage.0.get_by_role_and_label(Role::Switch, "Glass");
    println!("the switch is at {:?}", switch.rect().center());
    switch.click();
    stage.settle();
    assert!(!stage.app().config.glass);
}

#[test]
fn icons_are_not_read_out_as_codes() {
    let mut stage = Stage::new(|c| c.preview = true);
    let icon = |c: char| ('\u{E000}'..='\u{F8FF}').contains(&c);
    for page in [Page::Search, Page::Settings] {
        stage.app().page = page;
        stage.settle();
        let named = stage.0.query_all_by(|n| {
            n.role() != Role::Label && n.label().is_some_and(|l| l.contains(icon))
        });
        assert_eq!(named.count(), 0, "{page:?}");
    }
}

/// Runs the window off-screen, step by step, and saves pictures:
///
/// ```text
/// set VSP_LOOK=type notes; shot notes; key ArrowRight; wait 1; shot preview
/// cargo test --lib look -- --ignored --nocapture
/// ```
#[test]
#[ignore = "draws pictures to look at"]
fn look() {
    let script = std::env::var("VSP_LOOK").expect("VSP_LOOK says what to do");
    let folder = std::env::var_os("VSP_LOOK_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let mut stage = Stage::new(|_| {});
    stage.0.set_pixels_per_point(1.5);
    for step in script.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
        match verb {
            "real" => {
                let engine = |_: &egui::Context, wake: Wake| {
                    let engine = Engine::start(&Config::default(), true, wake);
                    engine.refresh_now();
                    engine
                };
                stage = Stage::with(|_| {}, engine);
                stage.0.set_pixels_per_point(1.5);
            }
            "theme" => {
                let dark = theme::ALL.iter().find(|t| t.name == rest).expect("a theme").dark;
                let c = &mut stage.app().config;
                (c.dark_theme, c.light_theme) = (rest.into(), rest.into());
                c.theme = if dark { Theme::Dark } else { Theme::Light };
            }
            "glass" => {
                let image = desktop([1700, 1000]);
                let ctx = stage.0.ctx.clone();
                stage.app().glass = Some(Arc::new(Glass::new(&ctx, &image, pos2(0.0, 0.0))));
                let pixels = egui::ColorImage::from_rgba_premultiplied(image.size, &image.rgba);
                let texture = ctx.load_texture("desktop", pixels, Default::default());
                ctx.data_mut(|d| d.insert_temp(Id::unique("desktop"), texture));
            }
            "type" => {
                stage.type_text(rest);
            }
            "key" => {
                let (modifiers, key) = match rest.split_once('+') {
                    Some(("ctrl", key)) => (CTRL, key),
                    Some(("shift", key)) => (Modifiers::SHIFT, key),
                    _ => (Modifiers::NONE, rest),
                };
                stage.press(modifiers, Key::from_name(key).expect("a key"));
            }
            "wait" => {
                let until = Instant::now() + Duration::from_secs_f32(rest.parse().unwrap());
                while Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(30));
                    stage.0.step();
                }
            }
            "shot" => {
                let path = folder.join(format!("{rest}.png"));
                stage.settle();
                stage.0.render().expect("can be drawn").save(&path).expect("saved");
                println!("{}", path.display());
            }
            _ => panic!("{verb} is not a step"),
        }
        stage.settle();
    }
}

#[test]
fn an_old_row_cannot_defer_a_click_or_numbered_shortcut_to_a_new_answer() {
    for key in [false, true] {
        let mut stage = Stage::new(|_| {});
        stage.type_text("budget");
        let at = stage.0.query_all_by_role(Role::ListBoxOption).next().unwrap().rect().center();
        let app = stage.app();
        app.text = "how to boil an egg".into();
        app.asked.text = app.text.clone();
        app.serial += 1;
        if key {
            stage.press(CTRL, Key::Num1);
        } else {
            stage.0.hover_at(at);
            for pressed in [true, false] {
                stage.0.event(Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                });
            }
            stage.settle();
        }
        assert!(stage.app().waiting.is_none());
        let asked = stage.app().asked.clone();
        stage.app().serial = stage.app().engine.ask(asked);
        stage.settle();
        assert_eq!(stage.app().shown.hits.len(), 1);
        assert!(matches!(stage.app().shown.hits[0].target, Target::Web(_)));
        assert_eq!(stage.opened(), "");
        assert!(stage.app().open);
    }
}

#[test]
fn failed_settings_write_retries_on_close_without_another_edit() {
    let mut stage = Stage::new(|_| {});
    let app = stage.app();
    let folder = std::env::temp_dir().join(format!("vsp-retry-{}", std::process::id()));
    let path = folder.join("config.json");
    std::fs::write(&folder, "not a folder").unwrap();
    app.config_path = Some(path.clone());
    app.config.preview = !app.config.preview;
    app.save_config();
    assert!(app.save_error.is_some());
    assert_ne!(app.config, app.saved);
    std::fs::remove_file(&folder).unwrap();
    app.close(false);
    assert!(app.save_error.is_none());
    assert_eq!(app.config, app.saved);
    assert_eq!(Config::load(&path), app.config);
    std::fs::remove_dir_all(folder).unwrap();
}
