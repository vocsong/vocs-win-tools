//! What happens when someone clicks and types, on the made-up PC. No test here ever says yes to a
//! dialog that would change something.

use super::*;
use crate::model::cleanup::Plan;
use crate::model::fix::Action;
use crate::model::happenings::What;
use crate::sys::act::Watched;
use crate::sys::spots::Spot;
use crate::ui::dialogs::Dialog;
use eframe::egui::Rect;

const NONE: Modifiers = Modifiers::NONE;

fn demo_pc() -> Stage {
    // High enough to have everything on the screen without scrolling.
    Stage::demo((1180.0, 2400.0))
}

/// The title of a finding, and what the head of its card says to a screen reader.
fn finding(s: &mut Stage, id: &str) -> (String, String) {
    let found = s.app().shell.findings().into_iter().find(|f| f.id == id);
    let f = found.unwrap_or_else(|| panic!("no finding {id}"));
    (f.title.clone(), format!("{}: {}", f.severity.label(), f.title))
}

#[test]
fn the_worst_is_open_and_a_click_closes_it() {
    let mut s = demo_pc();
    let first = s.app().shell.findings()[0].clone();
    assert!(s.says("What to do"), "{} is open", first.title);
    let head = format!("{}: {}", first.severity.label(), first.title);
    s.click(&head);
    assert!(!s.says("What to do"));
    s.click(&head);
    assert!(s.says("What to do"));
}

#[test]
fn unreadable_checks_never_get_a_clean_bill_of_health() {
    let mut facts = crate::model::facts::testing::healthy();
    facts.exclusions = Err(crate::sys::Missing::NeedsAdmin);
    let s = Stage::of((1180.0, 2400.0), facts, |_| {});
    assert!(s.says("Some checks are incomplete"));
    assert!(s.says("Security, 1 unknown"));
    assert!(!s.says("Everything looks fine"));
}

#[test]
fn an_area_shows_only_its_own() {
    let mut s = demo_pc();
    let (_, blue) = finding(&mut s, "blue-screens");
    assert!(s.says(&blue) && !s.says("Fine"));
    s.click("Storage, 1 problem");
    assert!(!s.says(&blue));
    assert!(s.mentions("Contoso HDD 4TB (D:) is getting unreliable"));
    assert!(s.says("Fine"), "also says what is fine there");
    s.click("Storage, 1 problem");
    assert!(s.says(&blue), "a second click shows all of them again");
}

#[test]
fn what_is_ignored_is_gone_until_somebody_wants_it_back() {
    let mut s = demo_pc();
    let (title, head) = finding(&mut s, "blue-screens");
    assert!(s.says("4 things need attention"));
    s.click(&format!("Ignore: {title}"));
    assert!(!s.says(&head) && s.says("3 things need attention"));
    s.go(Page::Everything);
    assert!(s.says(&format!("{title} (ignored)")));
    s.go(Page::Settings);
    assert!(s.says(&title));
    s.click("Show again");
    s.go(Page::Overview);
    assert!(s.says(&head) && s.says("4 things need attention"));
}

#[test]
fn what_is_ignored_comes_back_when_it_gets_worse() {
    let mut s = demo_pc();
    let (title, head) = finding(&mut s, "blue-screens");
    s.click(&format!("Ignore: {title}"));
    assert!(!s.says(&head));
    // Three more within a week make it critical.
    let mut worse = demo::facts();
    for days in [1, 2, 3] {
        let dump = String::new();
        worse = worse.happened(days, What::BlueScreen { code: 0xD1, params: [0; 4], dump });
    }
    let config = s.app().shell.config.clone();
    let mut s = Stage::of((1180.0, 2400.0), worse, |app| app.shell.config = config);
    let (_, head) = finding(&mut s, "blue-screens");
    assert!(head.starts_with("Critical: 7 blue screens") && s.says(&head));
}

/// Asks to close the window, as a click on its cross does. Says whether it stays open.
fn stays_open(s: &mut Stage) -> bool {
    let window = s.0.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default();
    window.events.push(egui::ViewportEvent::Close);
    s.0.step();
    let output = &s.0.output().viewport_output[&egui::ViewportId::ROOT];
    output.commands.contains(&ViewportCommand::CancelClose)
}

#[test]
fn the_window_does_not_close_in_the_middle_of_a_repair() {
    let mut s = demo_pc();
    assert!(!stays_open(&mut s), "nothing is going on");
    let watched = scanning(&mut s);
    s.0.get_by_label("Go on in the background").click();
    s.0.run_steps(4);
    assert!(stays_open(&mut s));
    s.0.run_steps(4);
    assert!(s.says("Go on in the background"), "shows what it is waiting for");
    watched.end(Ok("The quick scan is done".into()));
    s.settle();
    assert!(!stays_open(&mut s));
}

#[test]
fn a_change_is_explained_first_and_no_is_no() {
    let mut s = demo_pc();
    let (_, head) = finding(&mut s, "power-plan");
    s.click(&head);
    s.click("Use the balanced plan…");
    assert!(s.says("Use the power plan \"Balanced\"?"));
    assert!(s.mentions("powercfg.exe /setactive"), "says exactly what it runs");
    s.click("Cancel");
    assert!(s.app().shell.dialog.is_none());
    s.click("Use the balanced plan…");
    s.press(NONE, Key::Escape);
    assert!(s.app().shell.dialog.is_none());
    assert!(s.app().shell.doctor.changes().0.is_empty(), "nothing was done");
}

fn scanning(s: &mut Stage) -> Watched {
    let (dialog, watched) = Dialog::running(Action::QuickScan, &["> MpCmdRun.exe", "Scan 40%"]);
    s.app().shell.dialog = Some(dialog);
    // The first frame only measures it.
    s.0.run_steps(4);
    watched
}

#[test]
fn a_long_scan_goes_on_in_the_background() {
    let mut s = demo_pc();
    let watched = scanning(&mut s);
    s.0.get_by_label("Go on in the background").click();
    // It turns all the time, so there is no end to wait for.
    s.0.run_steps(4);
    assert!(!s.says("Go on in the background") && s.says("Quick scan 40%"));
    s.0.get_by_label("Quick scan 40%").click();
    s.0.run_steps(4);
    assert!(s.says("Go on in the background"), "a click shows it again");
    s.press(NONE, Key::Escape);
    watched.end(Ok("The quick scan is done".into()));
    s.settle();
    assert!(s.says("The quick scan is done"));
    assert!(s.app().shell.dialog.is_none());
    assert_eq!(s.app().shell.doctor.changes().0.len(), 1, "it is written down");
    assert_eq!(s.app().shell.doctor.asked.as_ref().unwrap().get(), 1, "and looks again");
}

#[test]
fn what_went_wrong_stays_until_it_is_read() {
    let mut s = demo_pc();
    let watched = scanning(&mut s);
    s.0.get_by_label("Go on in the background").click();
    s.0.run_steps(4);
    watched.end(Err("The antivirus found something".into()));
    s.settle();
    assert!(s.says("The antivirus found something") && s.says("> MpCmdRun.exe"));
    assert!(s.app().shell.doctor.changes().0.is_empty());
    s.click("Close");
    assert!(s.app().shell.dialog.is_none());
}

#[test]
fn one_thing_after_the_other() {
    let mut s = demo_pc();
    scanning(&mut s);
    s.0.get_by_label("Go on in the background").click();
    s.0.run_steps(4);
    s.app().shell.apply(&Fix::Do(Action::CheckWindows));
    s.0.run_steps(4);
    assert!(s.says("Go on in the background"), "shows what is still running");
    assert!(!s.says("Check the files of Windows?"));
}

#[test]
fn a_finding_leads_to_its_test() {
    let mut s = demo_pc();
    s.app().shell.apply(&Fix::Try(Trial::Drive));
    s.settle();
    s.settle();
    assert_eq!(s.app().page, Page::Tests);
    let start = s.0.get_by_label("Start the test: Drive");
    assert!(start.is_focused(), "Enter starts it");
}

#[test]
fn a_finished_test_is_kept_and_shows_on_the_first_page() {
    let mut s = demo_pc();
    assert!(!s.app().shell.findings().iter().any(|f| f.id == "processor-test"));
    s.app().trials = demo::trials("wrong");
    s.go(Page::Tests);
    assert!(s.mentions("The processor got 3 sums wrong"));
    assert!(s.says("Core 2: 8,573 right, 3 wrong"));
    assert_eq!(s.app().shell.findings()[0].id, "processor-test", "the worst comes first");
    s.go(Page::Overview);
    assert!(s.mentions("The processor got 3 sums wrong"));
}

#[test]
fn a_test_that_was_stopped_early_says_nothing() {
    let mut s = demo_pc();
    let stopped = crate::model::trial::Running::still(
        crate::model::trial::processor::Processor { seconds: 4.0, ..demo::processor(false) },
        Some(crate::model::trial::End::Stopped),
    );
    s.app().trials = Trials::given(None, None, Some(stopped), None);
    s.go(Page::Tests);
    assert!(s.says("Stopped before it could say anything."));
    assert!(s.app().shell.doctor.tested(Trial::Processor).is_none());
}

#[test]
fn only_one_test_runs_at_a_time() {
    let mut s = demo_pc();
    s.app().trials = demo::trials("memory");
    s.go(Page::Tests);
    assert!(s.says("Stop the test: Memory"));
    let starts = s.0.query_all_by_label_contains("Start the test: ");
    let starts: Vec<bool> = starts.map(|n| n.accesskit_node().is_disabled()).collect();
    assert_eq!(starts, [true, true, true]);
}

#[test]
fn the_list_of_checks_can_be_searched_and_leads_to_findings() {
    let mut s = demo_pc();
    s.go(Page::Everything);
    let (title, head) = finding(&mut s, "power-plan");
    assert!(s.says("Test mode") && s.says(&title));
    s.click("Search the checks");
    s.0.event(Event::Text("power plan".into()));
    s.settle();
    assert!(!s.says("Test mode") && s.says(&title));
    s.click(&title);
    assert_eq!(s.app().page, Page::Overview);
    assert!(s.says(&head) && s.says("Use the balanced plan…"), "it is open");
}

#[test]
fn a_day_and_a_lane_narrow_the_list() {
    let mut s = demo_pc();
    s.go(Page::Timeline);
    let listed = |s: &Stage| s.0.query_all_by_role(Role::ListItem).count();
    let all = listed(&s);
    s.click("Blue screens");
    assert_eq!(listed(&s), 5, "four of them, and once without a warning");
    s.click("Show everything");
    assert_eq!(listed(&s), all);
    let day = s.0.query_all_by_role(Role::Button).find_map(|n| {
        n.accesskit_node()
            .label()
            .filter(|l| l.contains("Blue screens: 1") && l.contains("Restarts"))
    });
    s.click(&day.expect("the day of the last blue screen"));
    assert_eq!(listed(&s), 2);
    s.click("60 days");
    assert!(listed(&s) > all, "another span shows all days again");
}

#[test]
fn a_report_can_be_copied() {
    let mut s = demo_pc();
    let copied = s.copied(|s| {
        s.click("Share the result");
        s.0.get_by_label("Copy as text").click();
    });
    assert_eq!(copied.len(), 1);
    let (title, _) = finding(&mut s, "blue-screens");
    assert!(copied[0].contains(&title), "{}", copied[0]);
    assert!(!copied[0].contains(r"C:\Users\sam"), "no names of people");
    s.go(Page::Pc);
    let copied = s.copied(|s| s.0.get_by_label("Copy all of it").click());
    assert!(copied[0].contains("Contoso SSD 1TB"));
}

#[test]
fn keys_switch_pages_check_and_resize() {
    let mut s = demo_pc();
    for (key, page) in
        [(Key::Num2, Page::Timeline), (Key::Num4, Page::CleanUp), (Key::Num7, Page::Settings)]
    {
        s.press(CTRL, key);
        assert_eq!(s.app().page, page);
    }
    s.press(NONE, Key::F5);
    assert_eq!(s.app().shell.doctor.asked.as_ref().unwrap().get(), 1);
    s.press(CTRL, Key::Plus);
    assert_eq!(s.app().shell.config.zoom, 1.1);
    s.press(CTRL, Key::Num0);
    assert_eq!(s.app().shell.config.zoom, 1.0);
}

#[test]
fn a_change_can_be_taken_back_in_the_settings() {
    let mut s = demo_pc();
    s.app().shell.doctor.changed(Action::Trim(true));
    s.go(Page::Settings);
    assert!(s.says("TRIM is on"));
    s.click("Undo…");
    assert!(s.says("Switch TRIM off again?"));
    s.click("Cancel");
    s.click_role(Role::RadioButton, "Nord");
    assert_eq!(s.app().shell.config.dark_theme, "Nord");
}

#[test]
fn only_an_administrator_sees_everything() {
    let mut s = Stage::of((1180.0, 2400.0), demo::without_admin(), |_| {});
    // Tests may run as administrator, and then there is nothing to ask for.
    if !crate::sys::is_elevated() {
        assert!(s.mentions("can only be read as administrator"));
    }
    s.go(Page::Everything);
    assert!(s.says("Only an administrator can see this."));
}

fn cleaning() -> Stage {
    let mut s = demo_pc();
    s.go(Page::CleanUp);
    s
}

/// The single things that are ticked, in the order of the page.
fn ticked(s: &Stage) -> Vec<String> {
    let boxes = s.0.query_all_by_role(Role::CheckBox).map(|n| n.accesskit_node());
    let on = boxes.filter(|n| n.toggled() == Some(egui::accesskit::Toggled::True));
    let groups = ["Safe to remove", "Has to be downloaded again", "Only you know"];
    on.filter_map(|n| n.label()).filter(|l| !groups.iter().any(|g| l.starts_with(g))).collect()
}

/// Everything that the open dialog would remove.
fn asked(s: &mut Stage) -> String {
    let dialog = s.app().shell.dialog.as_ref().expect("a dialog is open");
    dialog.action().exactly().join("\n")
}

#[test]
fn only_what_is_safe_is_ticked_at_first() {
    let mut s = cleaning();
    let safe = [
        "Temporary files, 21.0 GB",
        "Downloaded updates, 6.00 GB",
        "Cache of the graphics driver, 3.00 GB",
        "Cache of Chrome, 1.27 GB",
    ];
    assert_eq!(ticked(&s), safe);
    assert!(s.says("Clean up 31.3 GB…") && s.says("61.0 GB free") && s.says("→ 92.3 GB"));
    s.click("Clean up 31.3 GB…");
    let all = asked(&mut s);
    for no in ["Edge", "npm", "Recycle", "iso", r"C:\Windows\Temp"] {
        assert!(!all.contains(no), "{no} in {all}");
    }
}

#[test]
fn every_tick_shows_at_once_what_it_gives() {
    let mut s = cleaning();
    s.click("Cache of npm, 7.00 GB");
    assert!(s.says("Clean up 38.3 GB…") && s.says("→ 99.3 GB") && s.says("Goes 38.3 GB"));
    s.click("Temporary files, 21.0 GB");
    assert!(s.says("Clean up 17.3 GB…"));
    // The box of a group ticks the rest of it, and then takes all of it away.
    s.click("Safe to remove, 32.1 GB");
    assert!(s.says("Clean up 38.3 GB…"));
    s.click("Safe to remove, 32.1 GB");
    assert_eq!(ticked(&s), ["Cache of npm, 7.00 GB"]);
    s.click("Untick all");
    assert!(ticked(&s).is_empty() && s.mentions("Nothing is ticked") && !s.mentions("→"));
    s.click("Clean up…");
    assert!(s.app().shell.dialog.is_none(), "there is nothing to do");
}

#[test]
fn what_an_open_browser_needs_cannot_be_ticked() {
    let mut s = cleaning();
    let row = s.0.get_by_label("Cache of Edge, 900 MB").accesskit_node();
    assert_eq!(row.description().as_deref(), Some("Edge is open. Close it first"));
    s.click("Cache of Edge, 900 MB");
    assert_eq!(ticked(&s).len(), 4);
    assert!(s.says("Clean up 31.3 GB…"));
}

#[test]
fn large_files_only_go_to_the_recycle_bin() {
    let mut s = cleaning();
    s.click("Untick all");
    assert!(!s.mentions("Holiday 9.mp4"));
    s.click("Show all 11");
    assert!(s.mentions("Holiday 9.mp4"));
    s.click("windows-11.iso, 6.15 GB");
    assert!(s.mentions("6.15 GB to the recycle bin") && !s.mentions("→"), "no room yet");
    s.click("Clean up…");
    let all = asked(&mut s);
    assert!(all.contains(r"C:\Users\sam\Downloads\windows-11.iso"), "{all}");
    assert_eq!(all.lines().count(), 1, "{all}");
    s.click("Cancel");
    assert!(s.app().shell.dialog.is_none() && s.app().shell.doctor.changes().0.is_empty());
}

#[test]
fn a_place_nobody_can_look_into_is_offered_but_not_ticked() {
    let mut s = cleaning();
    s.click("Untick all");
    s.click("Temporary files of Windows, Unknown");
    assert!(s.mentions("Some of unknown size"));
    s.click("Clean up…");
    assert!(s.app().shell.dialog.is_some());
}

#[test]
fn after_cleaning_up_nothing_is_ticked_any_more_and_it_is_written_down() {
    let mut s = cleaning();
    let plan = Plan { spots: vec![Spot::RecycleBin], bytes: 9 << 30, ..Plan::default() };
    let (dialog, watched) = Dialog::running(Action::CleanUp(plan), &["40% Recycle bin"]);
    s.app().shell.dialog = Some(dialog);
    s.0.run_steps(4);
    assert!(stays_open(&mut s), "the window waits for it");
    watched.end_with(5 << 30, Ok("Freed 5.00 GB".into()));
    s.settle();
    assert!(s.mentions("Freed 5.00 GB"));
    let Action::CleanUp(done) = &s.app().shell.doctor.changes().0[0].action else {
        panic!("it is written down")
    };
    assert_eq!(done.bytes, 5 << 30, "what it really gave");
    assert!(!s.app().cleanup.has_looked(), "what it knew is old");
}

#[test]
fn what_is_still_added_up_never_ticks_itself_after_a_no() {
    for no in ["Untick all", "Safe to remove, 25.1 GB"] {
        let mut s = demo_pc();
        s.app().cleanup = demo::cleanup("looking");
        s.app().page = Page::CleanUp;
        // It turns all the time, so there is no end to wait for.
        s.0.run_steps(4);
        let row = s.0.get_by_label("Temporary files, 14.0 GB").accesskit_node();
        assert!(row.is_disabled());
        assert_eq!(row.description().as_deref(), Some("Still adding it up"));
        s.0.get_by_label("Temporary files, 14.0 GB").click();
        s.0.run_steps(4);
        assert_eq!(ticked(&s).len(), 3, "nobody knows yet how much that is");
        // The box of a group ticks the rest first.
        while !ticked(&s).is_empty() {
            s.0.get_by_label(no).click();
            s.0.run_steps(4);
        }
        s.app().cleanup.now_sees(demo::seen());
        s.settle();
        assert!(ticked(&s).is_empty(), "after {no}: {:?}", ticked(&s));
        s.click("Temporary files, 21.0 GB");
        assert_eq!(ticked(&s).len(), 1);
    }
}

#[test]
fn a_click_never_ends_on_another_row() {
    let mut s = demo_pc();
    s.app().cleanup = demo::cleanup("looking");
    s.app().page = Page::CleanUp;
    s.0.run_steps(4);
    let at = s.0.get_by_label("Downloaded updates, 6.00 GB").rect().center();
    let press = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: NONE,
    };
    s.0.hover_at(at);
    s.0.event(press(true));
    s.0.run_steps(2);
    // The rows are sorted now, and another one is under the pointer.
    s.app().cleanup.now_sees(demo::seen());
    s.0.run_steps(2);
    let there = s.0.get_by_label("Downloaded updates, 6.00 GB").rect();
    assert!(!there.contains(at), "it has moved");
    // At most the row where it began may change.
    let others = |s: &Stage| {
        let all = ticked(s).into_iter();
        all.filter(|l| !l.starts_with("Downloaded")).collect::<Vec<_>>()
    };
    let before = others(&s);
    s.0.event(press(false));
    s.settle();
    assert_eq!(others(&s), before);
}

#[test]
fn a_group_says_that_only_some_of_it_is_ticked() {
    let mut s = cleaning();
    let state = |s: &Stage| s.0.get_by_label("Safe to remove, 32.1 GB").accesskit_node().toggled();
    assert_eq!(state(&s), Some(egui::accesskit::Toggled::Mixed));
    s.click("Untick all");
    assert_eq!(state(&s), Some(egui::accesskit::Toggled::False));
}

#[test]
fn a_no_to_windows_keeps_what_was_ticked() {
    let mut s = cleaning();
    let before = ticked(&s);
    let plan = Plan { spots: vec![Spot::Updates], bytes: 6 << 30, ..Plan::default() };
    let (dialog, watched) = Dialog::running(Action::CleanUp(plan), &[]);
    s.app().shell.dialog = Some(dialog);
    s.0.run_steps(4);
    watched.end(Err("You said no to administrator rights, so nothing was changed.".into()));
    s.settle();
    s.click("Close");
    assert!(s.app().shell.doctor.changes().0.is_empty());
    s.app().cleanup.now_sees(demo::seen());
    s.settle();
    assert_eq!(ticked(&s), before);
}

#[test]
fn the_question_fits_into_the_smallest_window() {
    let mut s = Stage::demo((560.0, 400.0));
    s.go(Page::CleanUp);
    s.click("Clean up 31.3 GB…");
    for button in ["Start", "Cancel"] {
        let at = s.0.get_by_label(button).rect();
        assert!(at.top() > 0.0 && at.bottom() < 400.0, "{button} at {at:?}");
    }
    s.press(NONE, Key::Escape);
    assert!(s.app().shell.dialog.is_none());
}

#[test]
fn a_full_drive_leads_to_the_page() {
    let mut s = demo_pc();
    s.app().shell.apply(&Fix::CleanUp);
    s.settle();
    s.settle();
    assert_eq!(s.app().page, Page::CleanUp);
}

#[test]
fn a_clean_pc_is_told_so() {
    let mut s = demo_pc();
    s.app().cleanup = demo::cleanup("clean");
    s.go(Page::CleanUp);
    assert!(s.says("There is nothing worth cleaning up."));
}

#[test]
fn nothing_runs_out_of_the_window() {
    for (width, height) in [(560.0, 420.0), (700.0, 900.0), (1000.0, 700.0), (1180.0, 2400.0)] {
        let mut s = Stage::demo((width, height));
        for which in ["", "connection", "memory", "processor", "wrong", "drive"] {
            s.app().trials = demo::trials(which);
            let pages = if which.is_empty() { &Page::ALL[..] } else { &[Page::Tests][..] };
            for page in pages {
                s.go(*page);
                let out = s.0.query_all_by(|n| {
                    matches!(
                        n.role(),
                        Role::Button
                            | Role::Label
                            | Role::Link
                            | Role::RadioButton
                            | Role::CheckBox
                    )
                });
                let out: Vec<(String, Rect)> = out
                    .map(|n| {
                        let n = (n.accesskit_node(), n.rect());
                        (n.0.label().or(n.0.value()).unwrap_or_default(), n.1)
                    })
                    .filter(|(_, r)| r.is_finite() && (r.right() > width || r.left() < 0.0))
                    .collect();
                assert!(out.is_empty(), "{page:?} {which} at {width}: {out:?}");
            }
        }
    }
}

#[test]
fn a_screen_reader_can_read_the_connection_measurements() {
    let mut s = demo_pc();
    s.app().trials = demo::trials("connection");
    s.go(Page::Tests);
    for measurement in ["Router: 0.7 ms", "Internet: 24 ms, 15% lost", "Website: Opens in 96 ms"] {
        assert!(s.mentions(measurement), "missing {measurement}");
    }
}

#[test]
fn everything_that_can_be_clicked_has_a_name() {
    let mut s = Stage::of((1180.0, 2400.0), demo::without_admin(), |_| {});
    for page in Page::ALL {
        s.go(page);
        let nameless = s.0.query_all_by(|n| {
            matches!(
                n.role(),
                Role::Button
                    | Role::Link
                    | Role::RadioButton
                    | Role::Switch
                    | Role::Tab
                    | Role::CheckBox
            ) && n.label().is_none_or(|l| l.trim().is_empty())
        });
        let nameless: Vec<Rect> = nameless.map(|n| n.rect()).collect();
        assert!(nameless.is_empty(), "{page:?}: {nameless:?}");
    }
}
