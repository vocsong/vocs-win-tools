//! What happens when someone clicks and types. All on the made-up PC, except where noted.
//!
//! The process IDs of that PC may exist on this one. Every action checks when a process started
//! before touching it, but these tests still never confirm one.

use super::*;
use crate::model::rows::Column;

const NONE: Modifiers = Modifiers::NONE;
const LEFT: PointerButton = PointerButton::Primary;
const RIGHT: PointerButton = PointerButton::Secondary;

fn demo_pc() -> Stage {
    Stage::demo((1400.0, 900.0), |_| {})
}

/// Leaves the page as it is and lets the next reading arrive.
fn next_reading(s: &mut Stage, step: u32, edit: impl Fn(&mut crate::model::snapshot::Proc)) {
    let mut snapshot = demo::snapshot(STEPS + step, STEPS);
    snapshot.procs.iter_mut().for_each(edit);
    s.app().shell.engine.show(snapshot, Instant::now());
    s.settle();
}

#[test]
fn typing_anywhere_searches_and_escape_clears() {
    let mut s = demo_pc();
    let before = s.rows();
    s.type_text("postgres");
    assert_eq!(s.app().processes.search, "postgres");
    let found = s.rows();
    assert!(!found.is_empty() && found.iter().all(|r| r.starts_with("postgres.exe")), "{found:?}");
    s.press(NONE, Key::Escape);
    assert_eq!(s.app().processes.search, "");
    assert_eq!(s.rows(), before);

    s.type_text("no such program");
    assert!(s.rows().is_empty() && s.says("Nothing matches"));
}

#[test]
fn typing_on_a_page_without_a_search_looks_for_a_process() {
    let mut s = demo_pc();
    s.app().page = Page::Settings;
    s.settle();
    s.type_text("vite");
    assert_eq!(s.app().page, Page::Processes);
    assert_eq!(s.app().processes.search, "vite");
}

#[test]
fn a_click_opens_the_details_and_escape_closes_them() {
    let mut s = demo_pc();
    assert!(!s.says("Overview"));
    s.tap(s.row("EXCEL.EXE"), LEFT);
    assert!(s.says("Overview") && s.says("Forecast 2026.xlsx - Excel"));
    s.press(NONE, Key::Escape);
    assert!(!s.says("Overview"));
}

/// Otherwise the second click of a double click lands on another row.
#[test]
fn rows_stay_in_place_when_the_details_open() {
    for size in [(1400.0, 900.0), (1100.0, 760.0), (900.0, 600.0), (640.0, 480.0)] {
        for search in ["", "e"] {
            let mut s = Stage::demo(size, |_| {});
            if !search.is_empty() {
                s.type_text(search);
            }
            let at = s.row("node.exe");
            s.tap(at, LEFT);
            assert!(s.says("Hide details") && s.says("Resize panel"), "{size:?}: the details open");
            assert_eq!(s.row("node.exe").y, at.y, "{size:?} searching for {search:?}");
        }
    }
}

#[test]
fn the_toolbar_fits_one_line_down_to_a_small_window() {
    for (search, summary) in [("", "94 processes"), ("e", "94 of 94")] {
        let open = |width: f32| {
            let mut s = Stage::demo((width, 700.0), |_| {});
            s.type_text(search);
            s
        };
        let top = open(1400.0).row("rustc.exe").y;
        for width in [1200.0, 1100.0, 1000.0, 900.0, 640.0] {
            let s = open(width);
            assert_eq!(s.row("rustc.exe").y, top, "{width} wide, searching for {search:?}");
            let labels = s.0.query_all_by(|n| n.value().is_some_and(|v| v.starts_with(summary)));
            assert!(labels.count() > 0 || width < 900.0, "{width} wide: says {summary:?}");
        }
    }
}

#[test]
fn ending_asks_first_and_cancel_ends_nothing() {
    let mut s = demo_pc();
    s.press(NONE, Key::Delete);
    assert!(s.app().shell.dialog.is_none(), "nothing is selected");

    s.tap(s.row("EXCEL.EXE"), LEFT);
    s.press(NONE, Key::Delete);
    assert!(s.says("End EXCEL.EXE?"));
    s.click("Cancel");
    assert!(s.app().shell.dialog.is_none() && !s.app().shell.jobs.busy());

    s.press(NONE, Key::Delete);
    s.press(NONE, Key::Escape);
    assert!(s.app().shell.dialog.is_none() && !s.app().shell.jobs.busy());
}

#[test]
fn tree_confirmation_survives_the_single_process_preference() {
    let mut stage = Stage::demo((1400.0, 900.0), |c| c.confirm_end = false);
    let shell = &mut stage.app().shell;
    let root =
        shell.snapshot.alive().find(|p| p.name.eq_ignore_ascii_case("explorer.exe")).unwrap().key;
    shell.end(&[root], true);
    assert!(matches!(shell.dialog, Some(dialogs::Dialog::End(_))));
    assert!(!shell.jobs.busy());
}

#[test]
fn a_whole_group_or_tree_says_how_many_end() {
    let mut s = demo_pc();
    s.tap(s.row("rustc.exe"), LEFT);
    s.press(NONE, Key::Delete);
    assert!(s.says("End 9 processes?"));
    s.click("Cancel");
    s.tap(s.row("cargo.exe"), LEFT);
    s.press(Modifiers::SHIFT, Key::Delete);
    assert!(s.says("End cargo.exe and 9 below it?"));
    s.click("Cancel");
    assert!(!s.app().shell.jobs.busy());
}

#[test]
fn a_dialog_is_as_tall_as_what_it_says() {
    let ask = |s: &mut Stage, program: &str| {
        s.tap(s.row(program), LEFT);
        s.press(NONE, Key::Delete);
        let title = s.0.get_by(|n| {
            n.role() == Role::Label && n.value().is_some_and(|v| v.starts_with("End "))
        });
        let (top, cancel) = (title.rect().top(), s.0.get_by_label("Cancel").rect());
        s.click("Cancel");
        cancel.bottom() - top
    };
    // One process, two of them, and more than fit.
    let programs = ["EXCEL.EXE", "python.exe", "chrome.exe"];
    let first: Vec<f32> = programs.iter().map(|p| ask(&mut demo_pc(), p)).collect();
    assert!(first[0] < first[2] && first[1] < first[2], "{first:?}");
    // The dialog shown before must not make a difference.
    let mut s = demo_pc();
    for (program, height) in programs.iter().zip(&first).rev().chain(programs.iter().zip(&first)) {
        s.press(NONE, Key::F1);
        s.press(NONE, Key::Escape);
        assert_eq!(ask(&mut s, program), *height, "{program} after another dialog");
    }
}

#[test]
fn a_header_sorts_and_a_second_click_turns_it_around() {
    let mut s = demo_pc();
    assert!(s.rows()[0].starts_with("rustc.exe"), "most processor time first");
    s.click_role(Role::ColumnHeader, "Memory");
    assert_eq!(s.app().shell.config.sort, Column::Memory);
    assert!(s.rows()[0].starts_with("vmmemWSL"), "{:?}", s.rows()[0]);
    s.click_role(Role::ColumnHeader, "Memory");
    assert!(!s.rows()[0].starts_with("vmmemWSL"));
    s.click_role(Role::ColumnHeader, "Name");
    assert!(s.rows()[0].starts_with("cargo.exe"), "A to Z: {:?}", s.rows()[0]);
}

#[test]
fn every_grouping_shows_its_own_rows() {
    let mut s = demo_pc();
    for (name, first) in [
        ("Tree", "WindowsTerminal.exe, PID 9000"),
        ("Folders", r"C:\code\engine, 11 processes"),
        ("Users", r"DEMO-PC\sam"),
        ("List", "python.exe, PID 9110"),
        ("Apps", "rustc.exe, 9 processes"),
    ] {
        s.click(name);
        assert!(s.rows()[0].starts_with(first), "{name}: {:?}", s.rows()[0]);
    }
}

#[test]
fn arrow_keys_walk_open_and_close() {
    // Only rows in view can be counted.
    let mut s = Stage::demo((1400.0, 1300.0), |_| {});
    let closed = s.rows().len();
    s.press(NONE, Key::ArrowDown);
    assert!(s.says("9 processes"), "the details follow");
    s.press(NONE, Key::ArrowRight);
    let rows = s.rows();
    assert_eq!(rows.len(), closed + 9);
    assert!(rows[1].starts_with("rustc.exe, PID"), "{}", rows[1]);
    s.press(NONE, Key::ArrowDown);
    // The first press goes up to the group, the second closes it.
    s.press(NONE, Key::ArrowLeft);
    s.press(NONE, Key::ArrowLeft);
    assert_eq!(s.rows().len(), closed);
}

#[test]
fn rows_hold_still_under_the_pointer() {
    let names = |s: &Stage| -> Vec<String> {
        s.rows().iter().map(|r| r.split(", CPU").next().unwrap_or_default().to_owned()).collect()
    };
    let busy_lsass = |p: &mut crate::model::snapshot::Proc| {
        if &*p.name == "lsass.exe" {
            p.usage.cpu = 80.0;
            p.usage.cpu_smooth = 80.0;
        }
    };
    let mut s = demo_pc();
    let before = names(&s);
    let place = s.row("chrome.exe");
    s.0.hover_at(place - vec2(3.0, 0.0));
    s.0.step();
    s.0.hover_at(place);
    s.settle();
    next_reading(&mut s, 1, busy_lsass);
    assert_eq!(names(&s), before, "about to be clicked, so nothing moves");

    s.0.hover_at(pos2(700.0, 20.0));
    s.settle();
    next_reading(&mut s, 2, busy_lsass);
    assert!(names(&s)[0].starts_with("lsass.exe"), "{:?}", names(&s));
}

#[test]
fn the_right_click_menu_acts_on_that_row() {
    let mut s = demo_pc();
    s.tap(s.row("EXCEL.EXE"), RIGHT);
    for entry in ["End process", "Close window", "Bring to front", "Suspend", "Copy"] {
        assert!(s.says(entry), "{entry} is missing");
    }
    let copied = s.copied(|s| {
        s.click("Copy");
        s.0.get_by_label("Process ID").click();
    });
    assert_eq!(copied, ["9950"]);
    assert!(!s.says("End process"), "choosing something closes the menu");
}

#[test]
fn copying_rows_gives_a_table() {
    let mut s = demo_pc();
    s.tap(s.row("EXCEL.EXE"), LEFT);
    let copied = s.copied(|s| s.0.event(Event::Copy));
    let lines: Vec<&str> = copied[0].lines().collect();
    assert_eq!(lines.len(), 2, "titles and one row");
    assert!(lines[0].starts_with("Name\tCPU\tMemory"), "{}", lines[0]);
    assert!(lines[1].starts_with("EXCEL.EXE\t3."), "{}", lines[1]);
}

#[test]
fn columns_come_and_go() {
    let mut s = demo_pc();
    let has = |s: &Stage, title: &str| {
        s.0.query_all_by_role(Role::ColumnHeader)
            .any(|n| n.accesskit_node().label().as_deref() == Some(title))
    };
    assert!(!has(&s, "Threads"));
    s.click("More");
    s.click("Choose columns");
    s.click_role(Role::CheckBox, "Threads");
    assert!(has(&s, "Threads"));
    s.click_role(Role::CheckBox, "Threads");
    assert!(!has(&s, "Threads"));
    s.click_role(Role::CheckBox, "Memory");
    assert!(!has(&s, "Memory"));
    s.click("Reset");
    assert!(has(&s, "Memory"));
}

#[test]
fn keys_lead_everywhere() {
    let mut s = demo_pc();
    for (i, page) in Page::ALL.into_iter().enumerate() {
        s.press(CTRL, Key::from_name(&(i + 1).to_string()).expect("a digit"));
        assert_eq!(s.app().page, page);
    }
    s.press(NONE, Key::F1);
    assert!(s.says("Searching processes"));
    s.press(NONE, Key::Escape);
    assert!(!s.says("Searching processes"));

    s.press(CTRL, Key::N);
    assert!(s.says("Run new task"));
    s.press(NONE, Key::Escape);
    assert!(!s.says("Run new task"));

    for paused in [true, false] {
        s.press(NONE, Key::Pause);
        assert_eq!(s.app().shell.engine.settings().paused, paused);
    }

    s.press(CTRL, Key::Plus);
    assert!(s.app().shell.config.zoom > 1.0);
    s.press(CTRL, Key::Num0);
    assert_eq!(s.app().shell.config.zoom, 1.0);
}

#[test]
fn an_insight_leads_to_its_processes() {
    let mut s = demo_pc();
    s.app().page = Page::Insights;
    s.settle();
    assert!(s.says("2 things need attention"));
    s.0.query_all_by_label("Show the processes").next().expect("a remedy").click();
    s.settle();
    assert_eq!(s.app().page, Page::Processes);
    let rows = s.rows();
    assert!(!rows.is_empty() && rows.iter().all(|r| r.starts_with("rustc.exe")), "{rows:?}");
}

#[test]
fn a_spike_in_a_chart_leads_to_its_cause() {
    let mut s = demo_pc();
    s.app().page = Page::Performance;
    s.settle();
    let chart = s.0.query_all_by_role(Role::Image).map(|n| n.rect()).find(|r| r.width() > 300.0);
    let at = chart.expect("the first chart").center();
    s.0.hover_at(at);
    s.settle();
    s.tap(at, LEFT);
    assert_eq!(s.app().page, Page::Processes);
    assert!(s.says("Overview"), "and it is selected");
}

#[test]
fn settings_work_at_once_and_are_saved() {
    let path = std::env::temp_dir().join(format!("vtm-ui-config-{}.json", std::process::id()));
    let mut s = Stage::demo_saving_to(Some(path.clone()), (1000.0, 800.0), |_| {});
    s.app().page = Page::Settings;
    s.settle();
    assert!(s.0.ctx.global_style().visuals.dark_mode);
    s.click("Light");
    s.click("5 s");
    s.click_role(Role::Switch, "Ask before ending a process");
    assert!(!s.0.ctx.global_style().visuals.dark_mode);
    assert_eq!(s.app().shell.engine.settings().interval, Duration::from_secs(5));
    wait(&mut s, 1.4);
    let saved = Config::load(&path);
    let _ = std::fs::remove_file(&path);
    assert_eq!(saved.theme, Theme::Light);
    assert_eq!(saved.interval_ms, 5_000);
    assert!(!saved.confirm_end);
    assert_eq!(saved.page, "Settings", "opens where it was left");
}

#[test]
fn every_theme_can_be_chosen_in_the_settings() {
    let mut s = Stage::demo((1000.0, 800.0), |_| {});
    s.app().page = Page::Settings;
    s.settle();
    for t in &theme::ALL {
        s.click_role(Role::RadioButton, t.name);
        let visuals = &s.0.ctx.global_style().visuals;
        assert_eq!(Palette::of(visuals).name, t.name);
    }
    // Both choices stay, so that "Like Windows" can switch between them.
    let c = s.app().shell.config.clone();
    assert_eq!((&*c.dark_theme, &*c.light_theme), ("Forest", "Dawn"));
    s.click("Dark");
    assert_eq!(Palette::of(&s.0.ctx.global_style().visuals).name, "Forest");
}

#[test]
fn a_small_window_keeps_every_page_in_reach() {
    let mut s = Stage::demo((640.0, 360.0), |_| {});
    let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 360.0));
    for page in Page::ALL {
        s.click_role(Role::Tab, page.name());
        assert_eq!(s.app().page, page);
        let tab = s.0.get_by_role_and_label(Role::Tab, page.name()).rect();
        assert!(window.contains_rect(tab), "{page:?} is at {tab:?}");
    }
}

/// The one test here that looks at a process of this PC: the test itself.
#[test]
fn every_details_tab_loads_for_a_real_process() {
    let mut s = Stage::real((1400.0, 900.0), Config::default());
    let until = Instant::now() + Duration::from_secs(20);
    let own = loop {
        if let Some(p) = s.app().shell.snapshot.by_pid(std::process::id()) {
            break p.key;
        }
        assert!(Instant::now() < until, "no first reading");
        wait(&mut s, 0.1);
    };
    s.app().shell.go = Some(Go::Process(own));
    s.settle();
    for (tab, expected) in [
        ("Threads", "sampler"),
        ("Modules", "ntdll.dll"),
        ("Handles", r"\KnownDlls"),
        ("Env", "SystemRoot"),
    ] {
        s.click(tab);
        let until = Instant::now() + Duration::from_secs(20);
        while s.0.query_by_role_and_label(Role::TextInput, "Filter").is_none() {
            assert!(Instant::now() < until, "{tab} never loaded");
            wait(&mut s, 0.1);
        }
        // Rows further down are not drawn, so look for exactly this one.
        s.0.get_by_role_and_label(Role::TextInput, "Filter").focus();
        s.settle();
        s.type_text(expected);
        let expected = expected.to_lowercase();
        while !s.rows().iter().any(|r| r.to_lowercase().contains(&expected)) {
            assert!(Instant::now() < until, "{tab} never showed {expected}: {:?}", s.rows());
            wait(&mut s, 0.1);
        }
    }
}

#[test]
fn a_closed_card_opens_to_everything_it_knows() {
    let mut s = Stage::demo((1400.0, 1400.0), |_| {});
    s.app().page = Page::Performance;
    s.settle();
    assert!(!s.says("Base speed"));
    s.0.query_all_by_label("Details").next().expect("the first card").click();
    s.settle();
    assert!(s.says("Base speed") && s.says("Logical"));
    s.click("Less");
    assert!(!s.says("Base speed"));
}

#[test]
fn the_numbers_on_top_lead_to_the_hardware() {
    let mut s = demo_pc();
    let number = |s: &Stage, name: &str| {
        let is = |n: &egui_kittest::Node<'_>| {
            n.accesskit_node().label().is_some_and(|l| l.starts_with(name))
        };
        s.0.query_all_by_role(Role::Button).find(is).map(|n| n.rect().center())
    };
    let at = number(&s, "Memory 70%").expect("the memory");
    s.tap(at, LEFT);
    assert_eq!(s.app().page, Page::Performance);
}

#[test]
fn frozen_numbers_say_so_on_every_page() {
    let mut s = demo_pc();
    s.click("More");
    s.click("Freeze the numbers");
    assert!(s.app().shell.engine.settings().paused);
    s.app().page = Page::Settings;
    s.settle();
    s.click("Frozen. Go on");
    assert!(!s.app().shell.engine.settings().paused);
    assert!(!s.says("Frozen. Go on"));
}

/// Everything opened from the Start menu would otherwise hang below explorer.exe.
#[test]
fn the_tree_starts_with_what_was_opened() {
    let mut s = demo_pc();
    s.click("Tree");
    s.type_text("name:windowsterminal");
    let rows = s.rows();
    assert!(rows.len() == 1 && rows[0].starts_with("WindowsTerminal.exe"), "{rows:#?}");
}

#[test]
fn a_failed_save_is_retried_on_exit_without_another_edit() {
    let dir = std::env::temp_dir().join(format!("vtm-save-retry-{}", std::process::id()));
    let path = dir.join("config.json");
    std::fs::write(&dir, "block creating the parent folder").unwrap();
    let mut stage = Stage::demo_saving_to(Some(path.clone()), (1100.0, 720.0), |_| {});
    let app = stage.app();
    app.shell.config.confirm_end = false;
    app.write_config();
    assert!(app.saved.confirm_end);
    assert!(app.save_due.unwrap() > Instant::now());
    std::fs::remove_file(&dir).unwrap();
    app.write_config();
    assert_eq!(Config::load(&path), app.shell.config);
    std::fs::remove_dir_all(dir).unwrap();
}
