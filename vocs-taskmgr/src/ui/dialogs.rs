//! Questions and small forms shown over the window.

use super::Shell;
use super::performance::core_names;
use super::theme::{self, Palette, glyph};
use super::widgets::{check, danger, icon, named, primary};
use crate::model::config::Rule;
use crate::model::format::plural;
use crate::model::snapshot::{Proc, Snapshot, Status};
use crate::sys::actions::{self, Action};
use crate::sys::cpu::CpuTopology;
use crate::sys::process::ProcKey;
use eframe::egui::{
    self, Align, Button, Color32, Frame, Id, Key, Label, Layout, Modal, RichText, ScrollArea,
    TextEdit, Ui, accesskit::Role, vec2,
};

pub enum Dialog {
    End(End),
    Start(Start),
    Affinity(Affinity),
    Help,
}

/// One process about to be ended, and what is lost with it.
struct Victim {
    key: ProcKey,
    name: String,
    note: String,
    window: bool,
}

pub struct End {
    title: String,
    victims: Vec<Victim>,
    single: bool,
    dont_ask: bool,
}

impl End {
    // Never rediscover children at execution time. The approved list is also
    // the complete input to an elevated retry, with original creation times.
    fn action(&self) -> Action {
        Action::End(self.victims.iter().map(|v| v.key).collect())
    }
}

#[derive(Default)]
pub struct Start {
    command: String,
    admin: bool,
    error: String,
}

pub struct Affinity {
    key: ProcKey,
    name: String,
    program: String,
    mask: u64,
    all: u64,
    remember: bool,
}

fn note(p: &Proc) -> String {
    let mut parts = Vec::new();
    if p.info.critical {
        parts.push("Windows cannot run without it, so this will be refused".to_owned());
    }
    if let Some(title) = p.titles.first() {
        parts.push(format!("open window: {title}"));
    }
    if !p.services.is_empty() {
        parts.push(format!("runs {}", p.services.join(", ")));
    }
    if !p.ports.is_empty() {
        let ports: Vec<String> = p.ports.iter().take(4).map(|p| p.to_string()).collect();
        parts.push(format!("listening on port {}", ports.join(", ")));
    }
    if parts.is_empty() {
        parts.push(crate::model::cells::hint(p).into_owned());
    }
    parts.join(" · ")
}

/// A process and everything below it, parents first.
fn family(s: &Snapshot, root: ProcKey) -> Vec<ProcKey> {
    let children = s.branches();
    let mut out = vec![root];
    let mut at = 0;
    while at < out.len() {
        for &i in children.get(&out[at]).into_iter().flatten() {
            let key = s.procs[i].key;
            if !out.contains(&key) {
                out.push(key);
            }
        }
        at += 1;
    }
    out
}

impl Shell {
    /// Ends processes, after asking unless the user turned that off for single processes.
    pub fn end(&mut self, keys: &[ProcKey], tree: bool) {
        let s = self.snapshot.clone();
        let all = match keys {
            [root] if tree => family(&s, *root),
            _ => keys.to_vec(),
        };
        let victims: Vec<Victim> = all
            .iter()
            .filter_map(|k| s.get(*k))
            // Elevation retries run in a different process. Exclude the originating UI here.
            .filter(|p| p.status != Status::Exited && p.key.pid != std::process::id())
            .map(|p| Victim {
                key: p.key,
                name: p.name.to_string(),
                note: note(p),
                window: p.is_app(),
            })
            .collect();
        let Some(first) = victims.first() else {
            self.jobs.good("It has already ended");
            return;
        };
        let single = !tree && keys.len() == 1;
        let title = match victims.len() {
            1 => format!("End {}?", first.name),
            n if tree => format!("End {} and {} below it?", first.name, n - 1),
            n => format!("End {}?", plural(n, "process", "processes")),
        };
        // Groups and trees always ask: it is easy to end more than intended.
        if single && !self.config.confirm_end {
            let name = first.name.clone();
            self.jobs.run(name, Action::End(vec![first.key]));
            return;
        }
        self.dialog = Some(Dialog::End(End { title, victims, single, dont_ask: false }));
    }

    pub fn choose_affinity(&mut self, p: &Proc, mask: u64, all: u64) {
        self.dialog = Some(Dialog::Affinity(Affinity {
            key: p.key,
            name: p.name.to_string(),
            program: p.info.path.as_deref().unwrap_or(&p.name).to_owned(),
            mask,
            all,
            remember: false,
        }));
    }

    /// Changes what is remembered for a program. An empty rule is forgotten.
    pub fn set_rule(&mut self, program: &str, edit: impl FnOnce(&mut Rule)) {
        let rules = &mut self.config.rules;
        let at = rules.iter().position(|r| r.program.eq_ignore_ascii_case(program));
        let at = at.unwrap_or_else(|| {
            rules.push(Rule { program: program.to_owned(), ..Default::default() });
            rules.len() - 1
        });
        edit(&mut rules[at]);
        if rules[at].is_empty() {
            rules.remove(at);
        }
    }
}

/// Around what a dialog says.
const MARGIN: f32 = 20.0;

/// Draws the open dialog, if any.
pub fn show(shell: &mut Shell, ctx: &egui::Context) {
    let Some(mut dialog) = shell.dialog.take() else { return };
    let (width, name): (f32, &str) = match &dialog {
        Dialog::End(d) => (480.0, &d.title),
        Dialog::Start(_) => (480.0, "start"),
        Dialog::Affinity(_) => (520.0, "affinity"),
        Dialog::Help => (860.0, "help"),
    };
    // The size is remembered by id, so each kind of dialog has its own.
    let id = Id::unique(("dialog", name));
    let frame = Frame::popup(&ctx.global_style()).inner_margin(MARGIN);
    let shown = Modal::new(id).frame(frame).show(ctx, |ui| {
        ui.set_width(width.min(ctx.viewport_rect().width() - 4.0 * MARGIN));
        ui.spacing_mut().item_spacing.y = 8.0;
        match &mut dialog {
            Dialog::End(d) => end(ui, d, shell),
            Dialog::Start(d) => start(ui, d, shell),
            Dialog::Affinity(d) => affinity(ui, d, shell),
            Dialog::Help => help(ui),
        }
    });
    if !(shown.inner || shown.should_close()) && shell.dialog.is_none() {
        shell.dialog = Some(dialog);
    }
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(egui::FontId::new(16.0, theme::bold())));
}

/// Buttons on the right, the main one last to be added but first in reading order.
fn buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(4.0);
    let row = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), add).inner
}

fn end(ui: &mut Ui, d: &mut End, shell: &mut Shell) -> bool {
    let p = Palette::of(ui.visuals());
    title(ui, &d.title);
    let windows = d.victims.iter().filter(|v| v.window).count();
    let warning = if windows > 0 {
        "Anything not saved is lost. Closing the window first lets it save."
    } else {
        "It stops immediately, without a chance to save or clean up."
    };
    ui.label(RichText::new(warning).color(p.dim));
    ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        for v in &d.victims {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&v.name).font(theme::strong()));
                ui.label(RichText::new(v.key.pid.to_string()).color(p.dim));
                ui.add(Label::new(RichText::new(&v.note).color(p.dim)).truncate());
            });
        }
    });
    let single = d.victims.len() == 1;
    if d.single {
        check(ui, true, &mut d.dont_ask, "Don't ask again for single processes");
    }
    let name = d.victims[0].name.clone();
    buttons(ui, |ui| {
        let end = danger(ui, if single { "End process" } else { "End all" });
        if !ui.memory(|m| m.focused().is_some()) {
            end.request_focus();
        }
        if end.clicked() {
            if d.dont_ask {
                shell.config.confirm_end = false;
            }
            shell.jobs.run(if single { name } else { String::new() }, d.action());
            return true;
        }
        if windows > 0 && ui.button("Close windows instead").clicked() {
            for v in d.victims.iter().filter(|v| v.window) {
                shell.jobs.run(v.name.clone(), Action::Close(v.key));
            }
            return true;
        }
        ui.button("Cancel").clicked()
    })
}

fn start(ui: &mut Ui, d: &mut Start, shell: &mut Shell) -> bool {
    let p = Palette::of(ui.visuals());
    title(ui, "Run new task");
    ui.label(RichText::new("A program, folder, document or website.").color(p.dim));
    let id = Id::unique("new task");
    let edit = TextEdit::singleline(&mut d.command)
        .id(id)
        .desired_width(f32::INFINITY)
        .margin(vec2(8.0, 6.0))
        .hint_text("notepad, wt -d C:\\code, https://…");
    let r = ui.add(edit);
    if !r.has_focus() && !r.lost_focus() && ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
    let elevated = shell.engine.machine.elevated;
    if elevated {
        d.admin = true;
    }
    check(ui, !elevated, &mut d.admin, "Run as administrator");
    if !d.error.is_empty() {
        super::widgets::status(ui, glyph::WARNING, &d.error, p.serious);
    }
    let entered = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    buttons(ui, |ui| {
        if primary(ui, "Run").clicked() || entered {
            match actions::start(&d.command, d.admin && !elevated) {
                Ok(message) => {
                    shell.jobs.good(message);
                    return true;
                }
                Err(e) => d.error = e.message,
            }
        }
        ui.button("Cancel").clicked()
    })
}

/// Groups of processors worth picking with one click.
pub fn presets(cpu: &CpuTopology, all: u64) -> Vec<(&'static str, u64)> {
    let mut out = vec![("All", all)];
    let mask = |pick: &dyn Fn(&crate::sys::cpu::LogicalCpu) -> bool| cpu.mask(pick) as u64 & all;
    if cpu.hybrid() {
        out.push(("Performance cores", mask(&|c| !c.efficient)));
        out.push(("Efficiency cores", mask(&|c| c.efficient)));
    }
    if cpu.logical.iter().any(|c| c.smt_sibling) {
        out.push(("One per core", mask(&|c| !c.smt_sibling)));
    }
    out.retain(|(_, m)| *m != 0);
    out
}

fn affinity(ui: &mut Ui, d: &mut Affinity, shell: &mut Shell) -> bool {
    let p = Palette::of(ui.visuals());
    title(ui, &format!("Processors for {}", d.name));
    let machine = shell.engine.machine.clone();
    let hybrid = machine.cpu.hybrid();
    let kinds = if hybrid { " P cores are fast, E cores save power." } else { "" };
    let text = format!("It will only run on the ones you pick.{kinds}");
    ui.label(RichText::new(text).color(p.dim));
    ui.horizontal_wrapped(|ui| {
        for (name, mask) in presets(&machine.cpu, d.all) {
            if ui.add(Button::new(name).selected(d.mask == mask)).clicked() {
                d.mask = mask;
            }
        }
    });
    let load = shell.snapshot.clone();
    let names = core_names(&machine);
    ui.columns(4, |columns| {
        let usable = machine.cpu.logical.iter().filter(|c| c.group == 0 && c.number < 64);
        for (i, (c, name)) in usable.zip(&names).enumerate() {
            let ui = &mut columns[i % 4];
            let bit = 1u64 << c.number;
            let mut on = d.mask & bit != 0;
            let cpu = if hybrid { "" } else { "CPU " };
            let busy = load.cpu.cores.get(i).map_or(0.0, |l| l.total);
            let label = format!("{cpu}{name} · {busy:.0}%");
            if check(ui, d.all & bit != 0, &mut on, &label).changed() {
                d.mask ^= bit;
            }
        }
    });
    check(ui, true, &mut d.remember, &format!("Do this every time {} starts", d.name));
    buttons(ui, |ui| {
        let apply = ui.add_enabled_ui(d.mask != 0, |ui| primary(ui, "Apply")).inner;
        if apply.clicked() {
            shell.jobs.run(d.name.clone(), Action::SetAffinity(d.key, d.mask));
            if d.remember {
                let mask = (d.mask != d.all).then_some(d.mask);
                shell.set_rule(&d.program, |r| r.affinity = mask);
            }
            return true;
        }
        ui.button("Cancel").clicked()
    })
}

const KEYS: [(&str, &str); 14] = [
    ("Just type", "Search the current page"),
    ("Ctrl+F", "Go to the search box"),
    ("Esc", "Clear the search or selection"),
    ("Arrows, Page Up/Down", "Move through the list"),
    ("Left, Right", "Close or open a group"),
    ("Enter", "Show or hide details"),
    ("Delete", "End the selected processes"),
    ("Shift+Delete", "End the whole process tree"),
    ("Ctrl+C", "Copy the selected rows"),
    ("Ctrl+N", "Run new task"),
    ("Ctrl+1 to Ctrl+9", "Switch page"),
    ("F5", "Refresh now"),
    ("Pause", "Freeze the numbers"),
    ("Ctrl+Plus, Minus, 0", "Bigger, smaller, normal size"),
];

pub const SEARCHES: [(&str, &str); 14] = [
    ("node vite", "Both words, in its name, path, command line or window"),
    ("port:3000", "Who is listening on a port"),
    ("cpu>5", "Using more than 5% of the processor"),
    ("mem>500m", "Using more than 500 MB"),
    ("disk>1m", "Reading or writing more than 1 MB/s"),
    ("gpu>10", "Using the graphics card"),
    ("cwd:project", "Working in a folder with this name"),
    ("cmd:--watch", "Something in the command line"),
    ("age<5m", "Started in the last five minutes"),
    ("is:app", "Has a window"),
    ("is:orphan", "The process that started it is gone"),
    ("is:admin", "Runs with administrator rights"),
    ("is:hung", "Not responding"),
    ("chrome | edge -is:app", "Either word, but not those with a window"),
];

fn help(ui: &mut Ui) -> bool {
    let p = Palette::of(ui.visuals());
    ScrollArea::vertical().max_height(ui.ctx().viewport_rect().height() - 140.0).show(ui, |ui| {
        ui.columns(2, |columns| {
            let [left, right] = columns else { return };
            for (ui, heading, rows) in
                [(left, "Keyboard", &KEYS[..]), (right, "Searching processes", &SEARCHES[..])]
            {
                title(ui, heading);
                ui.add_space(2.0);
                for (what, meaning) in rows {
                    ui.horizontal_top(|ui| {
                        let middle = Layout::left_to_right(Align::Center);
                        ui.allocate_ui_with_layout(vec2(158.0, 18.0), middle, |ui| {
                            ui.set_min_size(vec2(158.0, 18.0));
                            ui.label(RichText::new(*what).monospace().color(p.text));
                        });
                        ui.add(Label::new(RichText::new(*meaning).color(p.dim)).wrap());
                    });
                }
            }
        });
    });
    buttons(ui, |ui| ui.button("Close").clicked())
}

/// A menu entry with an icon in front.
pub fn entry(ui: &mut Ui, glyph: &str, text: &str) -> egui::Response {
    let p = Palette::of(ui.visuals());
    let row = Button::new((icon(glyph).color(p.dim), text))
        .stroke(egui::Stroke::NONE)
        .fill(Color32::TRANSPARENT)
        .min_size(vec2(ui.available_width(), 26.0));
    named(ui.add(row), Role::MenuItem, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::query::Query;
    use crate::model::snapshot::testing::{proc, snapshot};

    #[test]
    fn a_family_is_everything_below() {
        let s = snapshot(vec![
            proc(1, 0, "shell.exe"),
            proc(2, 1, "node.exe"),
            proc(3, 2, "esbuild.exe"),
            proc(4, 0, "other.exe"),
        ]);
        let pids: Vec<u32> = family(&s, s.procs[0].key).iter().map(|k| k.pid).collect();
        assert_eq!(pids, [1, 2, 3]);
    }

    /// Ending the desktop with everything opened from it would end the whole session.
    #[test]
    fn the_desktop_has_no_family() {
        let s = snapshot(vec![proc(1, 0, "explorer.exe"), proc(2, 1, "code.exe")]);
        assert_eq!(family(&s, s.procs[0].key).len(), 1);
    }

    #[test]
    fn confirmation_freezes_the_exact_visible_keys() {
        let mut s = snapshot(vec![
            proc(1, 0, "explorer.exe"),
            proc(2, 1, "code.exe"),
            proc(3, 2, "helper.exe"),
        ]);
        let root = s.procs[0].key;
        let victims = family(&s, root)
            .into_iter()
            .map(|key| Victim { key, name: String::new(), note: String::new(), window: false })
            .collect();
        let dialog = End { title: String::new(), victims, single: false, dont_ask: false };
        s.procs.push(proc(4, 1, "late.exe"));
        assert_eq!(dialog.action(), Action::End(vec![root]));
    }

    #[test]
    fn a_family_ends_even_if_parents_go_in_circles() {
        let mut s = snapshot(vec![proc(1, 2, "a.exe"), proc(2, 1, "b.exe")]);
        s.procs[0].parent = Some(s.procs[1].key);
        assert_eq!(family(&s, s.procs[0].key).len(), 2);
    }

    #[test]
    fn every_example_search_is_understood() {
        for (text, _) in SEARCHES {
            assert_eq!(Query::parse(text).problem, None, "{text}");
        }
    }

    #[test]
    fn presets_cover_a_hybrid_processor() {
        use crate::sys::cpu::LogicalCpu;
        let logical = |number, efficient, smt_sibling| LogicalCpu {
            number,
            efficient,
            smt_sibling,
            ..Default::default()
        };
        let cpu = CpuTopology {
            performance_cores: 1,
            efficient_cores: 1,
            logical: vec![
                logical(0, false, false),
                logical(1, false, true),
                logical(2, true, false),
            ],
            ..Default::default()
        };
        let named: Vec<(&str, u64)> = presets(&cpu, 0b111);
        assert_eq!(
            named,
            [
                ("All", 0b111),
                ("Performance cores", 0b011),
                ("Efficiency cores", 0b100),
                ("One per core", 0b101)
            ]
        );
    }
}
