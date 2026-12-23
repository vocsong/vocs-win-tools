//! Asks before anything is changed, and shows how it goes.

use super::Shell;
use super::theme::{self, Palette, glyph};
use super::widgets::{meter, primary, symbol};
use crate::model::fix::Action;
use crate::sys::act::{self, Watched};
use crate::sys::is_elevated;
use eframe::egui::{
    self, Align, Color32, FontId, Frame, Id, Label, Layout, Margin, Modal, RichText, ScrollArea,
    Spinner, Ui, vec2,
};

/// One thing to do, from the question until it is over.
pub struct Dialog {
    action: Action,
    /// What it does in detail. Asked once, as it has to look at folders for that.
    exactly: Vec<String>,
    stage: Stage,
    /// It goes on while somebody looks at the pages.
    hidden: bool,
}

enum Stage {
    /// Waits for a yes. Holds why the last try did not work.
    Asking(Option<String>),
    Running(Watched),
    /// Only for what had something to show. Holds the output.
    Over(Result<String, String>, Vec<String>),
}

/// What somebody clicked on.
enum Answer {
    None,
    Close,
    Start,
    Then(Action),
}

const MARGIN: f32 = 20.0;

impl Dialog {
    fn at(action: Action, stage: Stage) -> Self {
        Self { exactly: action.exactly(), action, stage, hidden: false }
    }

    pub fn ask(action: Action) -> Self {
        Self::at(action, Stage::Asking(None))
    }

    /// One that runs with nothing behind it, and the other end of it.
    #[cfg(test)]
    pub fn running(action: Action, lines: &[&str]) -> (Self, Watched) {
        let watched = Watched::saying(lines);
        (Self::at(action, Stage::Running(watched.clone())), watched)
    }

    #[cfg(test)]
    pub fn over(action: Action, result: Result<String, String>, lines: Vec<String>) -> Self {
        Self::at(action, Stage::Over(result, lines))
    }

    #[cfg(test)]
    pub fn action(&self) -> &Action {
        &self.action
    }

    /// What goes on behind the pages, and how far it is.
    pub fn in_background(&self) -> Option<(String, Option<f32>)> {
        match &self.stage {
            Stage::Running(w) if self.hidden => Some((self.name(), w.percent())),
            _ => None,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self.stage, Stage::Running(_))
    }

    pub fn reveal(&mut self) {
        self.hidden = false;
    }

    /// `Quick scan`, without the dots that say that it asks first.
    fn name(&self) -> String {
        self.action.button().trim_end_matches('…').to_owned()
    }
}

/// Follows what is running, and draws the dialog if one is open.
pub fn show(shell: &mut Shell, ctx: &egui::Context) {
    let Some(mut dialog) = shell.dialog.take() else { return };
    if !dialog.follow(shell) {
        return;
    }
    if !dialog.hidden && !dialog.draw(shell, ctx) {
        return;
    }
    // A button of the dialog may have opened another one.
    shell.dialog.get_or_insert(dialog);
}

impl Dialog {
    /// Says whether there is still something to show.
    fn follow(&mut self, shell: &mut Shell) -> bool {
        let Stage::Running(w) = &self.stage else { return true };
        let Some(result) = w.done() else { return true };
        let lines = w.lines();
        let mut nothing = false;
        if let Action::CleanUp(plan) = &mut self.action {
            // From here on it says what was done, and no longer what was asked for.
            plan.bytes = w.freed();
            plan.files.retain(|f| !std::path::Path::new(&f.path).exists());
            nothing = plan.bytes == 0 && plan.files.is_empty();
            // Also after a no, as some of it may be gone.
            shell.cleaned = Some(result.is_ok());
        }
        if result.is_ok() && !nothing {
            shell.doctor.changed(self.action.clone());
            // What this was about should be gone now.
            shell.doctor.check();
        }
        match result {
            Ok(text) if self.hidden || !self.action.takes_long() => {
                shell.notes.good(text);
                return false;
            }
            Err(text) if !self.action.takes_long() => self.stage = Stage::Asking(Some(text)),
            result => self.stage = Stage::Over(result, lines),
        }
        self.hidden = false;
        true
    }

    /// Says whether it stays open.
    fn draw(&mut self, shell: &mut Shell, ctx: &egui::Context) -> bool {
        let id = Id::unique(("dialog", self.action.title(), std::mem::discriminant(&self.stage)));
        let frame = Frame::popup(&ctx.global_style()).inner_margin(MARGIN);
        let width = match self.stage {
            Stage::Asking(_) => 480.0,
            _ => 640.0,
        };
        let shown = Modal::new(id).frame(frame).show(ctx, |ui| {
            ui.set_width(f32::min(width, ctx.viewport_rect().width() - 4.0 * MARGIN));
            ui.spacing_mut().item_spacing.y = 8.0;
            match &self.stage {
                Stage::Asking(error) => self.question(ui, error.as_deref()),
                Stage::Running(w) => self.progress(ui, w),
                Stage::Over(result, lines) => self.result(ui, result, lines),
            }
        });
        let away = shown.should_close();
        match (shown.inner, &self.stage) {
            (Answer::Start, _) => {
                let wake = ctx.clone();
                let watched = act::start(self.action.clone(), move || wake.request_repaint());
                self.stage = Stage::Running(watched);
                true
            }
            (Answer::Then(action), _) => {
                shell.dialog = Some(Self::ask(action));
                false
            }
            // What is running is not left alone, only put aside.
            (Answer::Close, Stage::Running(_)) => {
                self.hidden = true;
                true
            }
            (_, Stage::Running(_)) => {
                self.hidden = away && self.action.takes_long();
                true
            }
            (Answer::Close, _) => false,
            (Answer::None, _) => !away,
        }
    }

    fn question(&self, ui: &mut Ui, error: Option<&str>) -> Answer {
        let p = Palette::of(ui.visuals());
        title(ui, &self.action.title());
        ui.add(Label::new(self.action.explain()).wrap());
        ui.add_space(2.0);
        ui.label(RichText::new("Exactly this").font(theme::small()).color(p.dim));
        // Many files may have been chosen, and the buttons have to stay in view.
        output(ui, &self.exactly, false);
        if self.action.needs_admin() && !is_elevated() {
            sign(ui, glyph::SHIELD, p.accent, "Windows will ask for administrator rights.");
        }
        if self.action.undo().is_some() {
            sign(ui, glyph::OK, p.good, "Can be taken back at any time, in Settings.");
        }
        if let Some(error) = error {
            sign(ui, glyph::WARNING, p.serious, error);
        }
        buttons(ui, |ui| {
            let yes = primary(ui, if self.action.takes_long() { "Start" } else { "Do it" });
            if !ui.memory(|m| m.focused().is_some()) {
                yes.request_focus();
            }
            match (yes.clicked(), ui.button("Cancel").clicked()) {
                (true, _) => Answer::Start,
                (_, true) => Answer::Close,
                _ => Answer::None,
            }
        })
    }

    fn progress(&self, ui: &mut Ui, w: &Watched) -> Answer {
        let p = Palette::of(ui.visuals());
        title(ui, &self.name());
        if !self.action.takes_long() {
            ui.horizontal(|ui| {
                ui.add(Spinner::new().size(16.0).color(p.accent));
                ui.label("One moment…");
            });
            return Answer::None;
        }
        ui.horizontal(|ui| {
            ui.add(Spinner::new().size(16.0).color(p.accent));
            let text = match w.percent() {
                _ if w.is_stopping() => "Stopping…".into(),
                Some(n) => format!("{n:.0}%"),
                None => "Working…".into(),
            };
            ui.label(RichText::new(text).color(p.dim));
            let share = w.percent().unwrap_or(0.0) / 100.0;
            meter(ui, share, p.accent, ui.available_width(), "Progress");
        });
        output(ui, &w.lines(), true);
        buttons(ui, |ui| {
            let aside = ui.button("Go on in the background").clicked();
            ui.add_enabled_ui(!w.is_stopping(), |ui| {
                if ui.button("Stop").clicked() {
                    w.stop();
                }
            });
            if aside { Answer::Close } else { Answer::None }
        })
    }

    fn result(&self, ui: &mut Ui, result: &Result<String, String>, lines: &[String]) -> Answer {
        let p = Palette::of(ui.visuals());
        title(ui, &self.name());
        match result {
            Ok(text) => sign(ui, glyph::OK, p.good, text),
            Err(text) => sign(ui, glyph::WARNING, p.serious, text),
        }
        if !lines.is_empty() {
            output(ui, lines, true);
        }
        // Whether something is damaged only stands in the lines above, in the language of Windows.
        let next = (self.action == Action::CheckWindows).then_some(Action::RepairWindows);
        if next.is_some() {
            ui.label(RichText::new("If it found damage, repair it next.").color(p.dim));
        }
        buttons(ui, |ui| {
            if ui.button("Close").clicked() {
                return Answer::Close;
            }
            if let Some(next) = next
                && ui.button(next.button()).clicked()
            {
                return Answer::Then(next);
            }
            if !lines.is_empty() && ui.button("Copy the output").clicked() {
                ui.ctx().copy_text(lines.join("\r\n"));
            }
            Answer::None
        })
    }
}

fn title(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).font(FontId::new(16.0, theme::bold()))).wrap());
}

fn sign(ui: &mut Ui, glyph: &str, ink: Color32, text: &str) {
    ui.horizontal_top(|ui| {
        symbol(ui, glyph, 15.0, ink);
        ui.add(Label::new(text).wrap());
    });
}

/// For what programs say and are told.
fn console(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui.visuals());
    let edge = Margin::symmetric(10, 8);
    Frame::new().fill(p.page).corner_radius(8).inner_margin(edge).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 3.0;
        add(ui);
    });
}

fn output(ui: &mut Ui, lines: &[String], last_first: bool) {
    let room = (ui.ctx().viewport_rect().height() - 300.0).clamp(80.0, 260.0);
    console(ui, |ui| {
        let area = ScrollArea::vertical().max_height(room).stick_to_bottom(last_first);
        area.auto_shrink([false, true]).show(ui, |ui| {
            for line in lines {
                ui.add(Label::new(RichText::new(line).monospace()).wrap().selectable(true));
            }
        });
    });
}

/// Buttons on the right, the main one first.
fn buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(4.0);
    let row = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), add).inner
}
