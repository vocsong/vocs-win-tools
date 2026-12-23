//! What this PC is made of.

use super::Shell;
use super::theme::{self, Palette, glyph};
use super::widgets::{card, empty, fact, heading, page, symbol};
use crate::model::pc::Group;
use eframe::egui::{Align, Label, Layout, RichText, Ui};

fn sign(name: &str) -> &'static str {
    match name {
        "Windows" => glyph::WINDOWS,
        "Processor" => glyph::PROCESSOR,
        "Memory" => glyph::MEMORY,
        "Drives" => glyph::STORAGE,
        "Network" => glyph::NETWORK,
        "Motherboard" => glyph::DRIVERS,
        _ => glyph::PC,
    }
}

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    let Some(last) = shell.doctor.last() else {
        let text = "After the first check-up this page says what this PC is made of.";
        return empty(ui, glyph::PC, "Nothing has been checked yet", text);
    };
    page(ui, 1040.0, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = ui.button("Copy all of it");
                if r.on_hover_text("As text, for somebody who helps you").clicked() {
                    ui.ctx().copy_text(as_text(&last.pc));
                    shell.notes.good("Copied");
                }
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    heading(ui, "This PC", "What it is made of. No serial numbers.");
                });
            });
        });
        ui.add_space(6.0);
        groups(ui, &last.pc);
    });
}

/// Side by side if there is room, each below the shorter column.
fn groups(ui: &mut Ui, all: &[Group]) {
    let count = if ui.available_width() >= 760.0 { 2 } else { 1 };
    ui.columns(count, |columns| {
        let mut lines = vec![0; count];
        for g in all {
            let at = (0..count).min_by_key(|i| lines[*i]).unwrap_or(0);
            lines[at] += 3 + g.rows.len() * if is_tall(g) { 2 } else { 1 };
            group(&mut columns[at], g);
            columns[at].add_space(6.0);
        }
    });
}

/// Names that are too long for a column of their own stand above their values.
fn is_tall(g: &Group) -> bool {
    g.rows.iter().any(|(label, _)| label.chars().count() > 16)
}

fn group(ui: &mut Ui, g: &Group) {
    let p = Palette::of(ui.visuals());
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            symbol(ui, sign(&g.name), 16.0, p.accent);
            ui.label(RichText::new(&g.name).font(theme::strong()));
        });
        ui.add_space(2.0);
        let tall = is_tall(g);
        for (label, value) in &g.rows {
            if tall {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(Label::new(label).wrap().selectable(true));
                ui.add(Label::new(RichText::new(value).color(p.dim)).wrap().selectable(true));
                ui.add_space(6.0);
            } else {
                fact(ui, label, value);
            }
        }
    });
}

fn as_text(all: &[Group]) -> String {
    let mut out = String::new();
    for g in all {
        out += &format!("{}\r\n", g.name);
        for (label, value) in &g.rows {
            out += &format!("  {label}: {value}\r\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_as_plain_lines() {
        let rows = vec![("Size".to_owned(), "32 GB".to_owned())];
        let all = [Group { name: "Memory".into(), rows }];
        assert_eq!(as_text(&all), "Memory\r\n  Size: 32 GB\r\n");
        assert!(!is_tall(&all[0]));
    }
}
