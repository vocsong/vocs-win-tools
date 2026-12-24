use super::*;
use crate::model::walk::{Held, MEASURERS};
use crate::sys::testing::Scratch;

const SIZE: (f32, f32) = (1200.0, 760.0);

fn small(name: &str) -> Scratch {
    let s = Scratch::new(name);
    s.file("b10.txt", b"ten");
    s.file("b2.txt", b"two");
    s.file("Alpha.md", b"# Title\n\nBody");
    s.file(r"dir\inner\deep.txt", b"deep down");
    s.file(r"dir\b3.txt", b"three");
    s
}

#[test]
fn every_kind_of_file_is_drawn_at_every_size() {
    let s = Scratch::new("kinds");
    samples::fill(s.path());
    // And some that are not what they say.
    for lie in
        ["lie.pdf", "lie.jpg", "lie.mp4", "lie.xlsx", "lie.stl", "lie.ttf", "lie.zip", "lie.db"]
    {
        s.file(lie, b"\0\x01\x02 not what it says \0\xff\xfe");
    }
    for theme in [Theme::Dark, Theme::Light] {
        let mut stage = Stage::new((1320.0, 820.0), s.path(), move |c| c.theme = theme);
        let names = stage.names();
        assert!(names.len() > 15 && !names.contains(&".hidden".to_owned()), "{names:?}");
        for (i, name) in names.iter().enumerate() {
            stage.tab().select_only(i);
            stage.settle();
            let shown = stage.app().look.shown_name();
            assert_eq!(shown.as_deref(), Some(name.as_str()));
            let codes = stage.icon_codes();
            assert!(codes.is_empty(), "read out as codes with {name}: {codes:?}");
        }
        for size in [(420.0, 300.0), (700.0, 500.0), (3840.0, 1200.0)] {
            stage.0.set_size(size.into());
            for view in [View::List, View::Tiles] {
                stage.app().set_view(view);
                stage.settle();
                // The one that is selected is in view, whole and inside of the window.
                let last = names.last().unwrap();
                stage.select(last);
                stage.tab().reveal = true;
                stage.settle();
                let row = stage.row(last);
                assert!(
                    row.is_positive() && row.right() <= size.0 && row.bottom() <= size.1,
                    "{row:?} at {size:?}"
                );
                assert!(stage.icon_codes().is_empty());
            }
            stage.app().quick = true;
            stage.settle();
            assert!(stage.says("Close") && stage.icon_codes().is_empty(), "at {size:?}");
            stage.app().quick = false;
            stage.settle();
        }
    }
}

#[test]
fn typing_searches_here_and_below_and_enter_opens() {
    let s = small("typing");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    assert_eq!(stage.names(), ["dir", "Alpha.md", "b2.txt", "b10.txt"]);
    stage.type_text("b");
    stage.type_text("3");
    assert_eq!(stage.names(), ["b3.txt"], "found below, although nothing is here");
    assert_eq!(stage.chosen(), ["b3.txt"]);
    stage.key(Key::Escape);
    assert_eq!(stage.names().len(), 4, "escape shows everything again");
    stage.type_text("txt");
    assert_eq!(stage.names(), ["b2.txt", "b10.txt", "b3.txt", "deep.txt"], "those here come first");
    stage.key(Key::ArrowDown);
    assert_eq!(stage.chosen(), ["b10.txt"], "arrows work while typing");
    stage.key(Key::Escape);
    stage.type_text("dir");
    stage.key(Key::Enter);
    assert_eq!(stage.tab().title(), "dir");
    assert_eq!(stage.names(), ["inner", "b3.txt"]);
    stage.key(Key::Backspace);
    assert_eq!(stage.chosen(), ["dir"], "going up selects where one came from");
    stage.press(Modifiers::ALT, Key::ArrowLeft);
    assert_eq!(stage.tab().title(), "dir");
}

#[test]
fn the_keyboard_selects_like_everywhere() {
    let s = small("select");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.key(Key::ArrowDown);
    stage.press(SHIFT, Key::ArrowDown);
    stage.press(SHIFT, Key::ArrowDown);
    assert_eq!(stage.chosen(), ["dir", "Alpha.md", "b2.txt"]);
    stage.press(SHIFT, Key::ArrowUp);
    assert_eq!(stage.chosen(), ["dir", "Alpha.md"]);
    stage.key(Key::End);
    assert_eq!(stage.chosen(), ["b10.txt"]);
    stage.press(CTRL, Key::A);
    assert_eq!(stage.chosen().len(), 4);
    let row = stage.row("b2.txt");
    stage.tap(row.left_center() + vec2(60.0, 0.0), PointerButton::Primary);
    assert_eq!(stage.chosen(), ["b2.txt"]);
    stage.click("Size");
    assert_eq!(stage.names(), ["dir", "Alpha.md", "b2.txt", "b10.txt"]);
    stage.click("Name");
    stage.click("Name");
    assert_eq!(stage.names(), ["dir", "b10.txt", "b2.txt", "Alpha.md"]);
    let folder = s.path().to_owned();
    assert!(stage.app().s.config.sorts[&folder].descending, "remembered for this folder");
}

#[test]
fn renaming_deleting_and_taking_it_back() {
    let s = small("change");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let there = |n: &str| s.path().join(n).exists();
    // All by keyboard: look for it, go to it, rename it.
    stage.type_text("b2");
    stage.key(Key::Tab);
    stage.key(Key::F2);
    // The name is selected without its ending.
    stage.type_text("second");
    stage.key(Key::Enter);
    assert!(there("second.txt") && !there("b2.txt"));
    assert!(stage.names().is_empty(), "its new name is not what was searched for");
    stage.key(Key::Escape);
    assert_eq!(stage.chosen(), ["second.txt"], "still selected under its new name");
    stage.press(CTRL, Key::Z);
    assert!(there("b2.txt") && !there("second.txt"));

    let row = stage.names().iter().position(|n| n == "Alpha.md").unwrap();
    stage.tab().select_only(row);
    stage.settle();
    stage.key(Key::Delete);
    assert!(!there("Alpha.md"));
    assert_eq!(stage.chosen(), ["b2.txt"], "the next one is selected");
    assert!(stage.says("Undo"));
    stage.click("Undo");
    assert!(there("Alpha.md"));
}

#[test]
fn deleting_for_good_asks_first() {
    let s = small("erase");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let row = stage.names().iter().position(|n| n == "b10.txt").unwrap();
    stage.tab().select_only(row);
    stage.press(SHIFT, Key::Delete);
    assert!(s.path().join("b10.txt").exists() && stage.says("Delete for good"));
    stage.key(Key::Escape);
    assert!(s.path().join("b10.txt").exists() && !stage.says("Delete for good"));
    stage.press(SHIFT, Key::Delete);
    stage.click("Delete for good");
    assert!(!s.path().join("b10.txt").exists());
}

#[test]
fn new_folders_are_named_at_once() {
    let s = small("new");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.press(CTRL | SHIFT, Key::N);
    stage.wait_for("the name can be typed", |app| app.s.renaming.is_some());
    stage.settle();
    stage.type_text("Plans");
    stage.key(Key::Enter);
    assert!(s.path().join("Plans").is_dir());
    assert_eq!(stage.chosen(), ["Plans"]);
}

#[test]
fn many_files_are_renamed_together() {
    let s = small("many");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.type_text("txt");
    stage.key(Key::Escape);
    let rows: Vec<usize> = (0..4).filter(|&i| stage.tab().item(i).name.ends_with(".txt")).collect();
    stage.tab().select_only(rows[0]);
    stage.tab().select_to(rows[1]);
    stage.key(Key::F2);
    let Some(Dialog::RenameMany(many)) = &mut stage.app().s.dialog else { panic!("no dialog") };
    many.rule.pattern = "Alpha".into();
    stage.settle();
    assert!(stage.says("There would be two files called Alpha.txt"));
    let Some(Dialog::RenameMany(many)) = &mut stage.app().s.dialog else { panic!("no dialog") };
    many.rule.pattern = "Note {n:2}".into();
    stage.settle();
    stage.click("Rename");
    assert_eq!(stage.names(), ["dir", "Alpha.md", "Note 01.txt", "Note 02.txt"]);
    stage.press(CTRL, Key::Z);
    assert_eq!(stage.names(), ["dir", "Alpha.md", "b2.txt", "b10.txt"]);
}

#[test]
fn space_shows_a_file_in_the_whole_window() {
    let s = small("space");
    let mut stage = Stage::new(SIZE, s.path(), |c| c.preview = false);
    stage.key(Key::ArrowDown);
    stage.key(Key::ArrowDown);
    stage.key(Key::Space);
    assert!(stage.app().quick);
    assert_eq!(stage.app().look.shown_name().as_deref(), Some("Alpha.md"));
    stage.key(Key::ArrowDown);
    assert_eq!(stage.app().look.shown_name().as_deref(), Some("b2.txt"), "goes on to the next");
    stage.key(Key::Escape);
    assert!(!stage.app().quick);
    assert_eq!(stage.tab().search, "");
}

#[test]
fn a_typed_path_is_completed() {
    let s = small("path");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.press(CTRL, Key::L);
    stage.type_text(&format!("{}\\di", s.path().display()));
    let expected = s.path().join("dir").to_string_lossy().into_owned();
    stage.wait_until_it_says(&expected);
    stage.key(Key::Enter);
    assert_eq!(stage.tab().title(), "dir");
    stage.press(CTRL, Key::L);
    stage.type_text("..");
    stage.key(Key::Enter);
    let folder = s.path().to_owned();
    assert_eq!(stage.tab().folder, Some(folder));
    stage.press(CTRL, Key::L);
    stage.key(Key::Escape);
    assert!(stage.app().s.typing.is_none());
}

/// A stage in `at`, where the drives have these folders and nobody has been to any of them.
fn with_folders(at: &Path, folders: &[&Path]) -> Stage {
    let mut stage = Stage::new(SIZE, at, |_| {});
    stage.app().s.folders = crate::model::folders::Folders::still(folders);
    stage
}

#[test]
fn a_name_and_enter_lead_to_a_folder_anywhere() {
    let (s, away) = (small("go"), Scratch::new("far away"));
    let (game, sound) = (away.path().join("Vocs Game Dev"), away.path().join("deep/Sound Effects"));
    let sound = PathBuf::from(sound.to_string_lossy().replace('/', "\\"));
    for folder in [&game, &sound] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let mut stage = with_folders(s.path(), &[&game, &sound]);
    for (typed, folder) in [("game", &game), ("effects SOUND", &sound), ("vocs game dev", &game)] {
        stage.press(CTRL, Key::L);
        stage.type_text(typed);
        assert!(stage.says(&folder.to_string_lossy()), "{typed} is offered at once");
        stage.key(Key::Enter);
        assert_eq!(stage.tab().folder.as_ref(), Some(folder), "{typed}");
    }
    // As quickly as somebody can type.
    stage.press(CTRL, Key::L);
    stage.0.event(Event::Text("effects".into()));
    stage.0.key_press(Key::Enter);
    stage.settle();
    assert_eq!(stage.tab().folder, Some(sound));
}

#[test]
fn a_folder_that_is_right_here_comes_first() {
    let (s, away) = (small("here"), Scratch::new("elsewhere"));
    let other = away.path().join("dir");
    std::fs::create_dir(&other).unwrap();
    let mut stage = with_folders(s.path(), &[&other]);
    stage.press(CTRL, Key::L);
    stage.type_text("DIR");
    stage.key(Key::Enter);
    assert_eq!(stage.tab().folder, Some(s.path().join("dir")), "written as on the drive");
    let ctx = stage.0.ctx.clone();
    stage.app().go(&ctx, Some(s.path().to_owned()));
    stage.settle();
    stage.press(CTRL, Key::L);
    stage.type_text("dir");
    stage.key(Key::ArrowDown);
    stage.key(Key::Enter);
    assert_eq!(stage.tab().folder, Some(other), "one step down from the one that is marked");
}

#[test]
fn a_folder_that_is_gone_is_passed_over_and_none_at_all_is_said() {
    let (s, away) = (small("gone"), Scratch::new("still there"));
    let there = away.path().join("a project of mine");
    std::fs::create_dir(&there).unwrap();
    let gone = away.path().join("project");
    let mut stage = with_folders(s.path(), &[&gone, &there]);
    stage.press(CTRL, Key::L);
    stage.type_text("project");
    let is_offered = |app: &mut App, path: &Path| {
        app.s.typing.as_ref().is_some_and(|t| t.offers.first().is_some_and(|o| o == path))
    };
    stage.wait_for("the one that is gone leaves", |app| is_offered(app, &there));
    stage.key(Key::Enter);
    assert_eq!(stage.tab().folder.as_ref(), Some(&there));
    // Before that was found out: it says so, and does not open another one.
    let mut stage = with_folders(s.path(), &[&gone, &there]);
    stage.press(CTRL, Key::L);
    stage.0.event(Event::Text("project".into()));
    stage.0.key_press(Key::Enter);
    stage.settle();
    assert!(stage.says(&format!("{} is not there.", gone.display())));
    assert_eq!(stage.tab().folder.as_deref(), Some(s.path()));
    stage.app().s.folders = crate::model::folders::Folders::still(&[]);
    stage.press(CTRL, Key::L);
    stage.type_text("nothing like it");
    stage.key(Key::Enter);
    assert!(stage.says("There is no nothing like it"));
    assert_eq!(stage.tab().folder.as_deref(), Some(s.path()), "and one stays where one is");
}

#[test]
fn enter_does_what_is_marked_and_files_and_paths_still_work() {
    let (s, away) = (small("marked"), Scratch::new("same name"));
    let folder = away.path().join("alpha.md files");
    std::fs::create_dir(&folder).unwrap();
    let mut stage = with_folders(s.path(), &[&folder]);
    let ctx = stage.0.ctx.clone();
    stage.press(CTRL, Key::L);
    stage.type_text("Alpha.md");
    stage.key(Key::Enter);
    assert_eq!(stage.tab().folder, Some(folder), "it was marked, and the file was not");
    for (typed, to) in [("..", s.path().parent().unwrap()), ("~", Path::new("")), (".", s.path())] {
        stage.app().go(&ctx, Some(s.path().to_owned()));
        stage.settle();
        stage.press(CTRL, Key::L);
        stage.type_text(typed);
        stage.key(Key::Enter);
        let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
        let to = if typed == "~" { &home } else { to };
        assert_eq!(stage.tab().folder.as_deref(), Some(to), "{typed}");
    }
    stage.press(CTRL, Key::L);
    stage.type_text("b2.txt");
    stage.key(Key::Enter);
    assert_eq!(stage.app().opened, [s.path().join("b2.txt")], "a file that is right here");
}

#[test]
fn what_was_found_by_name_does_not_count_for_a_path() {
    let (s, away) = (small("switch"), Scratch::new("by name"));
    let mut stage = with_folders(s.path(), &[away.path()]);
    stage.press(CTRL, Key::L);
    stage.type_text("by name");
    assert!(stage.says(&away.path().to_string_lossy()));
    // Both at once, before anybody could look what is there.
    stage.press(CTRL, Key::A);
    stage.0.event(Event::Text(r"C:\no such folder\x".into()));
    stage.0.key_press(Key::Enter);
    stage.settle();
    assert_eq!(stage.tab().folder.as_deref(), Some(s.path()));
}

#[test]
fn says_that_the_drives_are_still_being_read() {
    let s = small("reading");
    let mut stage = with_folders(s.path(), &[s.path()]);
    stage.app().s.folders.pretend_to_read(Some(12_345));
    stage.press(CTRL, Key::L);
    assert!(!stage.says("Still reading your drives, 12,345 folders so far"), "nobody asked yet");
    stage.type_text("zzz");
    assert!(stage.says("Still reading your drives, 12,345 folders so far"));
    stage.key(Key::Enter);
    assert!(stage.says("There is no zzz so far"));
    stage.app().s.folders.pretend_to_read(None);
    stage.press(CTRL, Key::L);
    stage.type_text("zzz");
    assert!(!stage.says("Still reading your drives, 12,345 folders so far"));
}

#[test]
fn what_other_programs_ask_for_opens_as_a_tab() {
    let s = small("arrive");
    let mut stage = Stage::new((1100.0, 700.0), s.path(), |_| {});
    let ctx = stage.0.ctx.clone();
    let dir = s.path().join("dir");
    stage.app().arrive(&ctx, Arrival::Show(dir.clone()));
    stage.settle();
    assert_eq!((stage.app().tabs.len(), stage.tab().folder.clone()), (2, Some(dir.clone())));

    // The folder it is in is open already.
    stage.app().arrive(&ctx, Arrival::Select(dir.clone()));
    stage.settle();
    assert_eq!((stage.app().tabs.len(), stage.app().active), (2, 0));
    assert_eq!(stage.chosen(), ["dir"], "a folder can be selected too");
    let shouted = PathBuf::from(dir.to_string_lossy().to_uppercase());
    stage.app().arrive(&ctx, Arrival::Show(shouted));
    stage.settle();
    assert_eq!((stage.app().tabs.len(), stage.app().active), (2, 1), "whatever the case");

    stage.app().arrive(&ctx, Arrival::Gone(r"C:\gone".into()));
    stage.settle();
    assert_eq!(stage.app().tabs.len(), 2);
    assert!(stage.says(r"C:\gone is not there."));
}

#[test]
fn the_active_tab_is_always_to_be_seen() {
    let s = small("many tabs");
    let mut stage = Stage::new((700.0, 500.0), s.path(), |_| {});
    let ctx = stage.0.ctx.clone();
    assert_eq!(stage.0.query_all_by_role(Role::Tab).count(), 1, "also when there is only one");
    for _ in 0..14 {
        stage.app().new_tab(&ctx, Some(s.path().join("dir")));
    }
    let close = stage.0.get_by_label("Close").rect();
    for active in [14, 0, 7] {
        stage.app().switch(active);
        stage.settle();
        let tabs: Vec<_> = stage.0.query_all_by_role(Role::Tab).collect();
        assert!((3..15).contains(&tabs.len()), "{}", tabs.len());
        assert!(tabs.iter().all(|t| t.rect().width() > 60.0 && t.rect().right() < close.left()));
        let on = tabs
            .iter()
            .filter(|t| t.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True));
        assert_eq!(on.count(), 1, "tab {active}");
    }
}

#[test]
fn the_buttons_at_the_top_keep_to_their_place() {
    let s = small("top buttons");
    for size in [SIZE, (700.0, 500.0), (420.0, 300.0)] {
        let stage = Stage::new(size, s.path(), |_| {});
        let at = |name: &str| stage.0.get_by_label(name).rect();
        // The panel ends 8 before the window does, and keeps the same distance on its inside.
        let settings = at("Settings");
        assert!(settings.right() <= size.0 - 8.0 - 6.0, "{settings:?} sticks out at {size:?}");
        let path = at(&format!("Path: {}", s.path().display()));
        assert!(at("Up").right() <= path.left(), "Up lies on the path at {size:?}");
        assert!(at("Search").right() <= at("Show as tiles").left(), "at {size:?}");
    }
}

#[test]
fn the_buttons_above_the_preview_lie_side_by_side() {
    let s = small("preview buttons");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.select("Alpha.md");
    let at = |name: &str| stage.0.get_by_label(name).rect();
    let (source, whole) = (at("Show the source"), at("Whole window"));
    assert!(source.right() <= whole.left(), "{source:?} lies on {whole:?}");
}

#[test]
fn tabs_come_and_go() {
    let s = small("tabs");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let row = stage.row("dir");
    stage.tap(row.left_center() + vec2(60.0, 0.0), PointerButton::Middle);
    assert_eq!((stage.app().tabs.len(), stage.tab().title().as_str()), (2, "dir"));
    stage.press(CTRL, Key::Tab);
    assert_ne!(stage.tab().title(), "dir");
    stage.press(CTRL, Key::Tab);
    stage.press(CTRL, Key::W);
    assert_eq!(stage.app().tabs.len(), 1);
    stage.press(CTRL | SHIFT, Key::T);
    assert_eq!(stage.tab().title(), "dir", "a closed one comes back");
}

#[test]
fn a_tab_in_the_background_closes_with_its_cross() {
    let s = small("cross");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let ctx = stage.0.ctx.clone();
    stage.app().new_tab(&ctx, Some(s.path().join("dir")));
    stage.settle();
    let first = stage.0.query_all_by_role(Role::Tab).next().unwrap().rect();
    let crosses = |stage: &Stage| stage.0.query_all_by_label("Close tab").count();
    assert_eq!(crosses(&stage), 1, "only the active one has it");
    // The way a hand does it: onto the tab, over to the cross, and a moment later the click.
    let cross = pos2(first.right() - 16.0, first.center().y);
    for at in [first.center(), cross] {
        stage.0.hover_at(at);
        for _ in 0..4 {
            stage.step();
        }
        for _ in 0..4 {
            stage.step();
            assert_eq!(crosses(&stage), 2, "it stays, and does not flicker, at {at:?}");
        }
    }
    for pressed in [true, false] {
        let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
        stage.0.event(Event::PointerButton { pos: cross, button, pressed, modifiers });
        stage.step();
        stage.step();
    }
    stage.settle();
    assert_eq!((stage.app().tabs.len(), stage.tab().title().as_str()), (1, "dir"));
}

#[test]
fn changes_from_outside_show_up_by_themselves() {
    let s = small("outside");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let row = stage.names().iter().position(|n| n == "b2.txt").unwrap();
    stage.tab().select_only(row);
    s.file("another.txt", b"x");
    stage.wait_for("the new file is seen", |app| app.tabs[0].len() == 5);
    assert_eq!(stage.chosen(), ["b2.txt"], "the selection stays");
    std::fs::remove_dir_all(s.path().join("dir")).unwrap();
    stage.wait_for("the folder is gone", |app| app.tabs[0].len() == 4);
}

#[test]
fn a_right_click_offers_what_fits() {
    let s = small("menu");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let row = stage.row("dir");
    stage.tap(row.left_center() + vec2(60.0, 0.0), PointerButton::Secondary);
    assert_eq!(stage.chosen(), ["dir"]);
    assert!(
        stage.says("Open in new tab")
            && stage.says("More from Windows…")
            && !stage.says("Open with…")
    );
    stage.click("Pin to sidebar");
    let dir = s.path().join("dir");
    assert_eq!(stage.app().s.config.pinned, [dir]);
}

#[test]
fn a_hundred_thousand_files_stay_quick() {
    let s = Scratch::new("quick");
    let mut stage = Stage::new((1320.0, 820.0), s.path(), |_| {});
    let entries: Vec<Entry> =
        (0..100_000).map(|i| Entry::new(&format!("file number {i}.txt"), 0)).collect();
    let begin = Instant::now();
    stage.tab().pretend(entries);
    let sorted = begin.elapsed();
    stage.settle();
    let (typical, _) = frames(&mut stage, 100);
    let begin = Instant::now();
    stage.tab().search = "99".into();
    stage.tab().search_changed();
    let filtered = begin.elapsed();
    println!(
        "100,000 files: sorted in {sorted:.1?}, filtered in {filtered:.1?}, a frame takes {typical:.1?}"
    );
    // Far more than it takes, as test machines are busy. Only a real mistake is this slow.
    assert!(sorted.as_millis() < 1500 && filtered.as_millis() < 700 && typical.as_millis() < 60);
}

#[test]
fn an_idle_window_rests() {
    let s = small("idle");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    for select in [false, true] {
        if select {
            stage.key(Key::ArrowDown);
            stage.key(Key::ArrowDown);
        }
        std::thread::sleep(Duration::from_millis(1200));
        for _ in 0..90 {
            stage.step();
        }
        let output = &stage.0.output().viewport_output;
        let delay = output.values().map(|v| v.repaint_delay).min().unwrap();
        let why = stage.0.ctx.repaint_causes();
        assert!(delay >= Duration::from_secs(1), "wants to be drawn again in {delay:?}: {why:?}");
    }
}

#[test]
fn what_was_found_can_be_used_by_keyboard() {
    let s = small("found");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.type_text("b2");
    stage.key(Key::Enter);
    assert_eq!(stage.app().opened, [s.path().join("b2.txt")]);
    stage.key(Key::Space);
    assert!(stage.app().quick, "space looks at it");
    stage.key(Key::Space);
    stage.key(Key::Delete);
    assert!(!s.path().join("b2.txt").exists());
    stage.press(CTRL, Key::Z);
    assert!(s.path().join("b2.txt").exists());
    stage.key(Key::Backspace);
    assert_eq!(stage.tab().search, "b", "back to the search, not one folder up");
    stage.type_text("1");
    assert_eq!(stage.names(), ["b10.txt"]);
}

#[test]
fn a_new_name_goes_to_the_file_it_was_typed_for() {
    let s = small("whose");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.select("b2.txt");
    stage.key(Key::F2);
    stage.type_text("mine");
    // Something else gets selected in the meantime.
    let row = stage.names().iter().position(|n| n == "b10.txt").unwrap();
    stage.tab().select_only(row);
    stage.key(Key::Enter);
    assert!(s.path().join("mine.txt").exists() && s.path().join("b10.txt").exists());

    stage.select("b10.txt");
    stage.key(Key::F2);
    stage.press(CTRL, Key::T);
    stage.press(CTRL, Key::Tab);
    assert!(stage.app().s.renaming.is_none(), "given up when going to another tab");
}

#[test]
fn the_button_takes_back_what_its_message_says() {
    let s = small("button");
    let there = |n: &str| s.path().join(n).exists();
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.select("b2.txt");
    stage.key(Key::Delete);
    // Something without a message of its own comes after it.
    stage.select("b10.txt");
    stage.key(Key::F2);
    stage.type_text("later");
    stage.key(Key::Enter);
    assert!(there("later.txt") && !there("b2.txt"));
    stage.click("Undo");
    assert!(there("b2.txt") && there("later.txt"), "the deleting, not the renaming");
    stage.press(CTRL, Key::Z);
    assert!(there("b10.txt") && !there("later.txt"));

    stage.select("b2.txt");
    stage.key(Key::Delete);
    stage.press(CTRL, Key::Z);
    assert!(there("b2.txt") && !stage.says("Undo"), "nothing is left for the button to do");
}

#[test]
fn dropped_files_go_where_they_are_dropped() {
    let s = small("drop");
    let from = Scratch::new("drop-from");
    let (one, two) = (from.file("one.txt", b"1"), from.file("two.txt", b"2"));
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let row = stage.row("dir");
    stage.drop_files(row.center(), std::slice::from_ref(&one));
    assert!(s.path().join(r"dir\one.txt").exists() && !one.exists(), "moved into the folder");
    let below = pos2(row.center().x, 700.0);
    stage.drop_files(below, std::slice::from_ref(&two));
    assert!(s.path().join("two.txt").exists() && !two.exists());
    assert_eq!(stage.chosen(), ["two.txt"]);
}

#[test]
fn moving_or_copying_follows_the_drives() {
    let is = |items: &[&str], to: &str, ctrl, shift| {
        let items: Vec<PathBuf> = items.iter().map(PathBuf::from).collect();
        moves(&items, Path::new(to), ctrl, shift)
    };
    assert_eq!(is(&[r"C:\a\x"], r"c:\b", false, false), Some(true));
    assert_eq!(is(&[r"C:\a\x"], r"D:\b", false, false), Some(false));
    assert_eq!(is(&[r"C:\a\x", r"D:\y"], r"C:\b", false, false), Some(false));
    assert_eq!(is(&[r"C:\a\x"], r"C:\b", true, false), Some(false), "Ctrl copies");
    assert_eq!(is(&[r"C:\a\x"], r"D:\b", false, true), Some(true), "Shift moves");
    assert_eq!(is(&[r"C:\a\x"], r"C:\a", false, false), None, "it is there already");
    assert_eq!(is(&[r"C:\a\x"], r"C:\a", true, false), Some(false), "a copy beside it");
    assert_eq!(is(&[r"C:\a"], r"C:\a", false, false), None, "into itself");
}

#[test]
fn opening_what_is_gone_says_so() {
    let s = small("gone");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let gone = s.path().join("nothing here");
    stage.app().s.todo.push(Do::Open(gone.clone()));
    stage.settle();
    assert!(stage.says(&format!("{} is not there.", gone.display())));
    assert!(stage.app().opened.is_empty());
}

#[test]
fn folders_one_has_left_are_not_added_up_any_more() {
    let s = Scratch::new("left");
    for name in ["one", "two", "three", "four"] {
        s.file(&format!(r"{name}\inside\file.txt"), &[7; 4096]);
    }
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let slow = Held::new(&MEASURERS);
    for name in ["one", "two", "three", "four"] {
        stage.select(name);
        assert_eq!(stage.app().look.adding_up(), 1, "only {name}, which is the one in view");
    }
    drop(slow);
    // Those that were left half done begin again.
    for name in ["four", "one"] {
        stage.select(name);
        stage.wait_for("it is added up", |app| app.look.is_measured());
        stage.settle();
        assert!(stage.says("4.00 KB on disk"), "{name}");
    }
}

#[test]
fn a_folder_that_keeps_changing_is_still_added_up() {
    let s = Scratch::new("changing");
    s.file(r"busy\inside\file.txt", &[7; 4096]);
    // Windows takes its time until a listing says that something in a folder has changed. If someone
    // sets the date, it does so at once.
    let begin = std::time::SystemTime::now();
    let change = |i: u64| {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_WRITE_ATTRIBUTES,
        };
        s.file(&format!(r"busy\{i}.txt"), &[7; 4096]);
        let folder = std::fs::File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(s.path().join("busy"));
        folder.unwrap().set_modified(begin + Duration::from_secs(i)).unwrap();
    };
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let slow = Held::new(&MEASURERS);
    stage.select("busy");
    for i in 1..=4 {
        let before = stage.tab().focused().unwrap().modified;
        change(i);
        stage.wait_for("the change is noticed", |app| {
            app.tabs[app.active].focused().is_some_and(|e| e.modified != before)
        });
        stage.settle();
        assert_eq!(stage.app().look.adding_up(), 1, "after {i} changes");
    }
    drop(slow);
    stage.wait_for("it is added up", |app| app.look.is_measured());
    // What came later is counted too, a little later.
    change(5);
    stage.wait_until_it_says("24.0 KB on disk");
}

#[test]
fn what_is_only_in_the_cloud_takes_up_no_space() {
    let s = Scratch::new("cloud");
    s.file(r"photos\here.jpg", &[7; 40_960]);
    s.in_the_cloud(r"photos\trip\film.mov", 64 << 20);
    s.in_the_cloud(r"photos\away.jpg", 5 << 20);
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.select("photos");
    stage.wait_for("it is added up", |app| app.look.is_measured());
    stage.settle();
    for (name, says) in [
        ("the whole", "40.0 KB on disk, 69.0 MB more in the cloud"),
        ("a file that is here", "here.jpg 40.0 KB"),
        ("a folder that is not", "trip 0 B, 64.0 MB more in the cloud"),
        ("a file that is not", "away.jpg 0 B, 5.00 MB more in the cloud"),
    ] {
        // A late note about a change can make it add up once more.
        println!("{name}");
        stage.wait_until_it_says(says);
    }
    // What takes up space comes first, then what would if it were downloaded.
    let top = |name: &str| stage.row(name).top();
    assert!(top("here.jpg 40.0 KB") < top("trip 0 B, 64.0 MB more in the cloud"));
    assert!(
        top("trip 0 B, 64.0 MB more in the cloud") < top("away.jpg 0 B, 5.00 MB more in the cloud")
    );
}

#[test]
fn the_recycle_bin_is_emptied_after_asking() {
    use crate::sys::bin::tests::{names, pretend, throw_away};
    let s = small("bin-ui");
    let place = Scratch::new("bin-place");
    let bin = pretend(&place);
    throw_away(&bin, "AAA", &[("one.txt", 1000), (r"deep\two.txt", 500)]);
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let bins = vec![bin.clone()];
    stage.app().s.find_bins = Arc::new(move || bins.clone());
    // This one is in the real bin, which has nothing to do with the made-up one.
    stage.select("b2.txt");
    stage.key(Key::Delete);
    assert!(stage.says("Undo"));

    stage.click("Recycle bin");
    stage.click("Cancel");
    assert_eq!(names(&bin).len(), 2, "asking changes nothing");
    stage.click("Recycle bin");
    stage.wait_until_it_says("Empty the recycle bin?");
    assert!(stage.says("2 files, 1.46 KB"));
    stage.click("Empty for good");
    stage.wait_for("it is empty", |app| app.s.emptying.is_none());
    stage.settle();
    assert!(names(&bin).is_empty());
    assert!(stage.says("Emptied the recycle bin: 2 files, 1.46 KB"));
    assert!(!stage.says("Undo") && !stage.says("Empty for good"));
    stage.press(CTRL, Key::Z);
    assert!(s.path().join("b2.txt").exists(), "it is still in its bin, so it can come back");

    stage.click("Recycle bin");
    stage.wait_until_it_says("The recycle bin is empty");
}

#[test]
fn undo_waits_while_the_bin_is_emptied() {
    let s = small("bin-undo");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    let there = |n: &str| s.path().join(n).exists();
    stage.select("b10.txt");
    stage.key(Key::F2);
    stage.type_text("renamed");
    stage.key(Key::Enter);
    stage.select("b2.txt");
    stage.key(Key::Delete);
    stage.app().s.jobs.close_bin();
    stage.press(CTRL, Key::Z);
    assert!(!there("b2.txt") && there("renamed.txt"), "neither this nor the one before");
    assert!(stage.says("Wait until the recycle bin is empty."));
    stage.app().s.jobs.open_bin();
    stage.press(CTRL, Key::Z);
    assert!(there("b2.txt") && there("renamed.txt"));
}

#[test]
fn many_large_photos_do_not_fill_the_memory() {
    let s = Scratch::new("heavy");
    for i in 0..6 {
        let photo = image::RgbImage::from_pixel(3000, 2400, image::Rgb([i * 40, 90, 120]));
        photo.save(s.path().join(format!("{i}.bmp"))).unwrap();
    }
    let mut stage = Stage::new(SIZE, s.path(), |c| c.visual_view = View::List);
    // Made as small as the graphics card here needs it.
    let side = stage.0.ctx.input(|i| i.max_texture_side).min(3000);
    let each = side * (side * 4 / 5) * 4;
    for i in 0..6 {
        stage.select(&format!("{i}.bmp"));
        // A late note about a change can make it load once more.
        stage.wait_for("it is there once, and not on both sides", |app| {
            app.look.weights().1 / 100_000 == each / 100_000
        });
        let kept = stage.app().look.weights().0;
        assert!(kept <= 96 << 20, "{kept} after {i}");
    }
    // Going back to the last one still costs nothing.
    assert!(stage.app().look.weights().0 >= each * 9 / 10);
}

/// What was seen before is kept for going back, up to a limit. So the texts have to count.
#[test]
fn a_table_weighs_as_much_as_its_texts() {
    let s = Scratch::new("weight");
    s.file("a.csv", &[&b"a,b\n1,"[..], &vec![b'x'; 4 << 20], b"\n2\n"].concat());
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.select("a.csv");
    let weight = stage.app().look.weights().1;
    assert!(weight > 4 << 20, "{weight}");
}

#[test]
fn failed_settings_save_can_be_retried_without_another_edit() {
    let scratch = small("save-retry");
    let mut stage = Stage::new(SIZE, scratch.path(), |_| {});
    let blocker = scratch.file("blocked", b"file");
    let path = blocker.join("config.json");
    let app = stage.app();
    app.config_path = Some(path.clone());
    app.s.config.preview = !app.saved.preview;
    app.write_config();
    assert_ne!(app.saved.preview, app.s.config.preview);
    std::fs::remove_file(blocker).unwrap();
    app.write_config();
    assert_eq!(Config::load(&path).preview, app.s.config.preview);
}

#[test]
fn deselecting_the_focused_file_reconciles_preview_and_rename() {
    let scratch = small("deselect");
    for view in [View::List, View::Tiles] {
        let mut stage = Stage::new(SIZE, scratch.path(), |c| c.preview = true);
        stage.app().set_view(view);
        stage.select("b2.txt");
        let row = stage.tab().row_of(&Entry::new("b10.txt", 0).key()).unwrap();
        stage.tab().toggle(row);
        stage.tab().toggle(row);
        stage.settle();
        assert_eq!(stage.app().look.shown_name().as_deref(), Some("b2.txt"));
        assert_eq!(stage.tab().chosen_paths(), [scratch.path().join("b2.txt")]);
        stage.key(Key::F2);
        assert_eq!(stage.app().s.renaming.as_ref().unwrap().path, scratch.path().join("b2.txt"));
    }
}

/// The line "In the folders below" is as high as a row, but it is none.
#[test]
fn a_frame_takes_what_it_touches_on_both_sides_of_the_line() {
    let s = small("frame");
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.type_text("txt");
    assert_eq!(stage.names(), ["b2.txt", "b10.txt", "b3.txt", "deep.txt"]);
    let rows = ["b2.txt", "b10.txt", "b3.txt", "deep.txt"].map(|n| stage.row(n));
    let [first, second, third, last] = rows;
    let x = third.left() + 300.0;
    let line = pos2(x, (second.bottom() + third.top()) / 2.0);
    let below = pos2(x, last.bottom() + 40.0);
    let at = |row: Rect| pos2(x + 50.0, row.center().y);
    for (from, to, touched) in [
        (line, at(third), vec!["b3.txt"]),
        (line, at(second), vec!["b10.txt"]),
        (line, at(first), vec!["b2.txt", "b10.txt"]),
        (line, line + vec2(50.0, 4.0), vec![]),
        (below, at(last), vec!["deep.txt"]),
        (below, at(third), vec!["b3.txt", "deep.txt"]),
        (below, at(second), vec!["b10.txt", "b3.txt", "deep.txt"]),
    ] {
        stage.pull(from, to);
        assert_eq!(stage.chosen(), touched, "from {from:?} to {to:?}");
    }
}

/// A search for "txt" in `small`, with the file furthest down selected.
fn found_and_selected(s: &Scratch) -> Stage {
    let mut stage = Stage::new(SIZE, s.path(), |_| {});
    stage.type_text("txt");
    stage.select("deep.txt");
    assert_eq!(stage.names(), ["b2.txt", "b10.txt", "b3.txt", "deep.txt"]);
    stage
}

/// Whoever presses Delete next means the file that was selected, and no other.
#[test]
fn a_change_in_the_folder_leaves_what_was_found_and_selected_alone() {
    let s = small("stays");
    let mut stage = found_and_selected(&s);
    for i in 1..=4 {
        let before = stage.tab().revision;
        std::fs::write(s.path().join("busy.log"), vec![b'x'; i * 100]).unwrap();
        stage.wait_for("it was noticed", |app| app.tabs[0].revision != before);
        assert_eq!(stage.names(), ["b2.txt", "b10.txt", "b3.txt", "deep.txt"], "change {i}");
        assert_eq!(stage.chosen(), ["deep.txt"], "change {i}");
        assert!(!stage.tab().is_searching(), "it says nothing about the folders below");
    }
}

#[test]
fn looking_again_keeps_what_is_selected() {
    for (name, modifiers, key) in [("refresh", Modifiers::NONE, Key::F5), ("hidden", CTRL, Key::H)]
    {
        let s = small(name);
        let mut stage = found_and_selected(&s);
        std::fs::remove_file(s.path().join(r"dir\b3.txt")).unwrap();
        s.file(r"dir\b4.txt", b"four");
        stage.press(modifiers, key);
        assert_eq!(stage.names(), ["b2.txt", "b10.txt", "b4.txt", "deep.txt"], "{name}");
        assert_eq!(stage.chosen(), ["deep.txt"], "{name}");
    }
}

#[test]
fn nothing_takes_the_place_of_a_found_file_that_was_deleted() {
    let s = small("successor");
    let mut stage = found_and_selected(&s);
    // From the search box to the files.
    stage.key(Key::Tab);
    stage.press(SHIFT, Key::Delete);
    stage.0.get_by_label("Delete for good").click();
    for idle in [false, true] {
        stage.wait_for("it was deleted", |app| app.s.jobs.is_idle() == idle);
    }
    assert!(!s.path().join(r"dir\inner\deep.txt").exists());
    let left = ["b2.txt", "b10.txt", "b3.txt"];
    assert_eq!(stage.names(), left, "at once, however long looking again takes");
    stage.settle();
    assert_eq!(stage.names(), left);
    assert_eq!(stage.chosen(), Vec::<String>::new(), "or the next press would delete that as well");
}
