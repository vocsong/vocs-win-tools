//! What is wrong right now, in words, with something to do about it.

use super::theme::{self, Palette, glyph};
use super::widgets::{self, icon};
use super::{Go, Shell};
use crate::model::format::plural;
use crate::model::insights::{Insight, Remedy, Severity};
use crate::sys::actions::{self, Action};
use eframe::egui::{
    Align, Button, Color32, FontId, Frame, Layout, Margin, RichText, ScrollArea, Ui,
};

pub fn look(severity: Severity, p: &Palette) -> (&'static str, Color32) {
    match severity {
        Severity::Info => (glyph::INSIGHTS, p.accent),
        Severity::Warning => (glyph::WARNING, p.warning),
        Severity::Serious => (glyph::WARNING, p.serious),
        Severity::Critical => (glyph::ERROR, p.critical),
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let p = Palette::of(ui.visuals());
    let found = shell.engine.insights();
    if found.is_empty() {
        let text = "Nothing is stuck, leaking, frozen or running out. This page fills itself when \
                    something needs attention.";
        widgets::empty(ui, glyph::OK, "Everything looks fine", text);
        return;
    }
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        Frame::new().inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
            ui.set_max_width(860.0);
            let problems = found.iter().filter(|i| i.severity > Severity::Info).count();
            let title = match problems {
                0 => "Nothing serious, just a tip".to_owned(),
                n => plural(n, "thing needs attention", "things need attention"),
            };
            widgets::heading(ui, &title, "Checked all the time, from the last hour of history.");
            ui.add_space(6.0);
            for i in found.iter() {
                widgets::card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    card(ui, shell, i, p);
                });
                ui.add_space(4.0);
            }
        });
    });
}

fn card(ui: &mut Ui, shell: &mut Shell, i: &Insight, p: &Palette) {
    let (glyph, color) = look(i.severity, p);
    ui.horizontal(|ui| {
        ui.label(icon(glyph).size(18.0).color(color));
        ui.label(RichText::new(&i.title).font(FontId::new(theme::size::TITLE, theme::bold())));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ignore = ui.add(Button::new(RichText::new("Ignore").color(p.dim)).frame(false));
            if ignore
                .on_hover_text("Never mention this again. Settings can bring it back")
                .clicked()
            {
                shell.config.ignored.push(i.id.clone());
            }
            ui.label(RichText::new(i.severity.label()).font(theme::small()).color(p.dim));
        });
    });
    ui.label(RichText::new(&i.detail).color(p.dim));
    if i.remedies.is_empty() {
        return;
    }
    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        for r in &i.remedies {
            if ui.button(label(r)).clicked() {
                apply(shell, r);
            }
        }
    });
}

fn label(r: &Remedy) -> String {
    match r {
        Remedy::End(keys) if keys.len() == 1 => "End it".into(),
        Remedy::End(keys) => format!("End all {}…", keys.len()),
        Remedy::Close(_) => "Close its window".into(),
        Remedy::Show(_) => "Show it".into(),
        Remedy::Search(_) => "Show the processes".into(),
        Remedy::Settings(_) => "Open Windows Settings".into(),
    }
}

fn apply(shell: &mut Shell, r: &Remedy) {
    match r {
        Remedy::End(keys) => shell.end(keys, false),
        Remedy::Close(key) => {
            let name = shell.snapshot.get(*key).map(|p| p.name.to_string()).unwrap_or_default();
            shell.jobs.run(name, Action::Close(*key));
        }
        Remedy::Show(key) => shell.go = Some(Go::Process(*key)),
        Remedy::Search(text) => shell.go = Some(Go::Search(text.clone())),
        Remedy::Settings(page) => {
            actions::open(page);
        }
    }
}
