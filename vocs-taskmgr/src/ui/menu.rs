//! Everything you can do to a process, for the right-click menu and the details panel.

use super::Shell;
use super::dialogs::{entry, presets};
use super::theme::{Palette, glyph};
use crate::model::cells;
use crate::model::rows::Column;
use crate::model::snapshot::{Proc, Status};
use crate::sys::LocalTime;
use crate::sys::actions::{self, Action, Priority, Tuning};
use crate::sys::process::ProcKey;
use crate::sys::{now_filetime, winlist};
use eframe::egui::containers::menu::SubMenuButton;
use eframe::egui::{Button, Color32, Stroke, Ui, accesskit::Role, vec2};

/// What the menu is about. Read once when it opens, so it stays put while it is open.
#[derive(Clone, Default)]
pub struct Target {
    pub keys: Vec<ProcKey>,
    pub tuning: Option<Tuning>,
}

impl Target {
    pub fn new(keys: Vec<ProcKey>) -> Self {
        let tuning = keys.first().and_then(|k| actions::tuning(*k));
        Self { keys, tuning }
    }
}

fn submenu(ui: &mut Ui, icon: &str, text: &str, add: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui.visuals());
    let button = Button::new((super::widgets::icon(icon).color(p.dim), text))
        .stroke(Stroke::NONE)
        .fill(Color32::TRANSPARENT)
        .min_size(vec2(ui.available_width(), 26.0))
        .right_text(SubMenuButton::arrow_atom(Some(p.dim)));
    let (r, _) = SubMenuButton::from_button(button).ui(ui, |ui| {
        ui.set_width(super::theme::MENU_WIDTH - 30.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
    super::widgets::named(r, Role::MenuItem, text);
}

fn choice(ui: &mut Ui, on: bool, text: &str) -> bool {
    entry(ui, if on { glyph::CHECK } else { "" }, text).clicked()
}

pub fn process(ui: &mut Ui, shell: &mut Shell, target: &Target) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let s = shell.snapshot.clone();
    let procs: Vec<&Proc> = target.keys.iter().filter_map(|k| s.get(*k)).collect();
    match procs[..] {
        [] => {
            ui.label("It has already ended");
        }
        [p] if p.status == Status::Exited => {
            ui.label("It has already ended");
            ui.separator();
            copy(ui, p, s.at);
        }
        [p] => single(ui, shell, p, target),
        _ => several(ui, shell, &procs, target),
    }
}

fn several(ui: &mut Ui, shell: &mut Shell, procs: &[&Proc], target: &Target) {
    if entry(ui, glyph::STOP, &format!("End all {}…", procs.len())).clicked() {
        shell.end(&target.keys, false);
    }
    if procs.iter().any(|p| p.is_app()) && entry(ui, glyph::CLOSE, "Close their windows").clicked()
    {
        for p in procs.iter().filter(|p| p.is_app()) {
            shell.jobs.run(&*p.name, Action::Close(p.key));
        }
    }
    ui.separator();
    let each = |shell: &mut Shell, action: &dyn Fn(ProcKey) -> Action| {
        for p in procs {
            shell.jobs.run(&*p.name, action(p.key));
        }
    };
    submenu(ui, glyph::UP, "Priority", |ui| {
        for level in Priority::CHOICES {
            if choice(ui, false, level.label()) {
                each(shell, &|k| Action::SetPriority(k, level));
            }
        }
    });
    submenu(ui, glyph::LEAF, "Efficiency mode", |ui| {
        if choice(ui, false, "On") {
            each(shell, &|k| Action::SetEfficiency(k, true));
        }
        if choice(ui, false, "Off") {
            each(shell, &|k| Action::SetEfficiency(k, false));
        }
    });
    if entry(ui, glyph::PAUSE, "Suspend").clicked() {
        for p in procs.iter().filter(|p| p.key.pid != std::process::id()) {
            shell.jobs.run(&*p.name, Action::Suspend(p.key));
        }
    }
    if entry(ui, glyph::PLAY, "Resume").clicked() {
        each(shell, &Action::Resume);
    }
    ui.separator();
    if entry(ui, glyph::COPY, "Copy process IDs").clicked() {
        let pids: Vec<String> = procs.iter().map(|p| p.key.pid.to_string()).collect();
        ui.ctx().copy_text(pids.join(" "));
    }
}

fn single(ui: &mut Ui, shell: &mut Shell, p: &Proc, target: &Target) {
    let key = p.key;
    if entry(ui, glyph::STOP, "End process").clicked() {
        shell.end(&[key], false);
    }
    if shell.snapshot.procs.iter().any(|c| shell.snapshot.starter(c) == Some(key))
        && entry(ui, glyph::TREE, "End process and all below it").clicked()
    {
        shell.end(&[key], true);
    }
    if p.is_app() {
        if entry(ui, glyph::CLOSE, "Close window").clicked() {
            shell.jobs.run(&*p.name, Action::Close(key));
        }
        if entry(ui, glyph::OPEN, "Bring to front").clicked()
            && let Some(w) = winlist::app_windows().iter().find(|w| w.pid == key.pid)
        {
            winlist::bring_to_front(w.hwnd);
        }
    }
    if key.pid != std::process::id()
        && entry(ui, glyph::REFRESH, "Restart")
            .on_hover_text("End it and start it again with the same command, in the same folder")
            .clicked()
    {
        shell.jobs.run(&*p.name, Action::Relaunch(key));
    }
    ui.separator();

    if p.status == Status::Suspended {
        if entry(ui, glyph::PLAY, "Resume").clicked() {
            shell.jobs.run(&*p.name, Action::Resume(key));
        }
    } else if key.pid != std::process::id() && entry(ui, glyph::PAUSE, "Suspend").clicked() {
        shell.jobs.run(&*p.name, Action::Suspend(key));
    }
    if let Some(tuning) = &target.tuning {
        tune(ui, shell, p, tuning);
    }
    ui.separator();

    places(ui, shell, p);
    ui.separator();
    copy(ui, p, shell.snapshot.at);
    submenu(ui, glyph::SAVE, "Save memory dump", |ui| {
        for (full, text) in [(false, "Small: threads and stacks"), (true, "Full: all its memory")] {
            if choice(ui, false, text) {
                let path = dump_path(p);
                shell.jobs.run(&*p.name, Action::Dump { key, full, path });
            }
        }
    });
    if entry(ui, glyph::SEARCH, "Search online").clicked() {
        actions::search_online(&p.name);
    }
}

fn tune(ui: &mut Ui, shell: &mut Shell, p: &Proc, t: &Tuning) {
    let key = p.key;
    submenu(ui, glyph::UP, "Priority", |ui| {
        for level in Priority::CHOICES {
            if choice(ui, t.priority == Some(level), level.label()) {
                shell.jobs.run(&*p.name, Action::SetPriority(key, level));
            }
        }
    });
    if t.system_affinity != 0 {
        let machine = shell.engine.machine.clone();
        submenu(ui, glyph::CPU, "Processors", |ui| {
            for (name, mask) in presets(&machine.cpu, t.system_affinity) {
                if choice(ui, t.affinity == mask, name) {
                    shell.jobs.run(&*p.name, Action::SetAffinity(key, mask));
                }
            }
            if choice(ui, false, "Choose…") {
                shell.choose_affinity(p, t.affinity, t.system_affinity);
            }
        });
    }
    if entry(ui, if t.efficiency { glyph::CHECK } else { glyph::LEAF }, "Efficiency mode")
        .on_hover_text("Lower priority and clock speed, for work that can wait")
        .clicked()
    {
        shell.jobs.run(&*p.name, Action::SetEfficiency(key, !t.efficiency));
    }

    let program = p.info.path.as_deref().unwrap_or(&p.name);
    let known = shell.config.rules.iter().find(|r| r.program.eq_ignore_ascii_case(program));
    if let Some(rule) = known {
        let hint = format!("Applied every time it starts: {}", rule.describe());
        if entry(ui, glyph::CLOSE, "Forget saved settings").on_hover_text(hint).clicked() {
            shell.set_rule(program, |r| {
                *r = Default::default();
            });
            shell.jobs.good(format!("{}: settings forgotten", p.name));
        }
        return;
    }
    let mut rule = crate::model::config::Rule {
        program: program.to_owned(),
        priority: t.priority.filter(|x| *x != Priority::Normal && !t.efficiency),
        efficiency: t.efficiency,
        affinity: (t.affinity != t.system_affinity && t.affinity != 0).then_some(t.affinity),
    };
    if rule.is_empty() {
        return;
    }
    let hint = format!("Every time this program starts: {}", rule.describe());
    if entry(ui, glyph::SAVE, "Always use these settings").on_hover_text(hint).clicked() {
        shell.jobs.good(format!("{}: will start with {}", p.name, rule.describe()));
        shell.set_rule(program, |r| std::mem::swap(r, &mut rule));
    }
}

/// Folders, ports and files that belong to a process.
fn places(ui: &mut Ui, shell: &mut Shell, p: &Proc) {
    for port in p.ports.iter().take(3) {
        if entry(ui, glyph::NETWORK, &format!("Open localhost:{port}")).clicked() {
            actions::open(&format!("http://localhost:{port}"));
        }
    }
    if let Some(folder) = p.info.cwd.as_deref() {
        if entry(ui, glyph::TERMINAL, "Terminal in working folder").on_hover_text(folder).clicked()
            && let Err(e) = actions::open_terminal(folder)
        {
            shell.jobs.problem(e.message);
        }
        if entry(ui, glyph::FOLDER, "Open working folder").on_hover_text(folder).clicked() {
            actions::open(folder);
        }
    }
    if let Some(path) = p.info.path.as_deref() {
        if entry(ui, glyph::FOLDER, "Show program file").on_hover_text(path).clicked() {
            actions::show_in_explorer(path);
        }
        if entry(ui, glyph::INFO, "Properties").clicked() {
            actions::show_properties(path);
        }
    }
}

fn copy(ui: &mut Ui, p: &Proc, at: i64) {
    submenu(ui, glyph::COPY, "Copy", |ui| {
        let mut offer = |name: &str, text: &str| {
            if !text.is_empty() && entry(ui, "", name).clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
        };
        offer("Process ID", &p.key.pid.to_string());
        offer("Name", &p.name);
        offer("Command line", p.info.cmdline.as_deref().unwrap_or(""));
        offer("Program path", p.info.path.as_deref().unwrap_or(""));
        offer("Working folder", p.info.cwd.as_deref().unwrap_or(""));
        offer("Everything", &everything(p, at));
    });
}

/// Every column that has something to say, one per line.
pub fn everything(p: &Proc, at: i64) -> String {
    Column::ALL
        .into_iter()
        .map(|c| (c.title(), cells::text(p, &p.usage, c, at)))
        .filter(|(_, text)| !text.is_empty())
        .map(|(title, text)| format!("{title}: {text}"))
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// Next to where Windows Task Manager puts its own.
fn dump_path(p: &Proc) -> std::path::PathBuf {
    let time = LocalTime::from_filetime(now_filetime());
    let time = time.map(|t| t.full().replace([':', '-'], "").replace(' ', "-"));
    let stem = p.name.strip_suffix(".exe").unwrap_or(&p.name);
    // Names come from other programs, so keep only what is safe in a file name.
    let safe: String =
        stem.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let name = format!("{safe}-{}-{}.dmp", p.key.pid, time.unwrap_or_default());
    std::env::temp_dir().join(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::snapshot::testing::proc;

    #[test]
    fn dumps_get_safe_names() {
        let mut p = proc(42, 0, "we:ird/na me.exe");
        p.key.start = 1;
        let path = dump_path(&p);
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.starts_with("we_ird_na_me-42-") && name.ends_with(".dmp"), "{name}");
    }

    #[test]
    fn everything_lists_only_what_is_known() {
        let text = everything(&proc(42, 0, "a.exe"), 0);
        assert!(text.starts_with("Name: a.exe\r\nPID: 42"), "{text}");
        assert!(!text.contains("Command line"), "{text}");
    }
}
