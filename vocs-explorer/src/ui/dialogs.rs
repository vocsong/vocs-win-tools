//! Questions and settings, in front of everything else.

use super::theme::{self, Palette, glyph};
use super::widgets::{danger, icon, icon_button, primary, segmented, slider, switch};
use super::{Do, Shared};
use crate::model::config::Theme;
use crate::model::rename::{self, Rule};
use crate::sys::ops::Op;
use eframe::egui::{
    self, Context, CornerRadius, Frame, Id, Key, Margin, Modal, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::collections::HashSet;
use std::path::PathBuf;

pub enum Dialog {
    /// Delete for good.
    Erase(Vec<PathBuf>),
    RenameMany(Many),
    /// The recycle bin.
    Bin(super::trash::Look),
    Settings,
    Help,
}

pub struct Many {
    pub items: Vec<PathBuf>,
    /// Names, and whether each is a folder.
    pub names: Vec<(String, bool)>,
    /// The other names in the folder, in lower case.
    pub taken: HashSet<String>,
    pub rule: Rule,
}

pub fn show(ctx: &Context, s: &mut Shared) {
    let Some(mut dialog) = s.dialog.take() else { return };
    let width: f32 = match dialog {
        Dialog::Erase(_) | Dialog::Bin(_) => 400.0,
        Dialog::RenameMany(_) => 620.0,
        Dialog::Settings => 560.0,
        Dialog::Help => 640.0,
    };
    let mut open = true;
    let r = Modal::new(Id::unique("dialog")).show(ctx, |ui| {
        ui.set_width(width.min(ctx.viewport_rect().width() - 60.0));
        Frame::new().inner_margin(Margin::same(10)).show(ui, |ui| match &mut dialog {
            Dialog::Erase(items) => erase(ui, items, s, &mut open),
            Dialog::RenameMany(many) => rename_many(ui, many, s, &mut open),
            Dialog::Bin(look) => super::trash::show(ui, look, s, &mut open),
            Dialog::Settings => settings(ui, s, &mut open),
            Dialog::Help => help(ui, &mut open),
        });
    });
    if open && !r.should_close() && s.dialog.is_none() {
        s.dialog = Some(dialog);
    }
}

fn title(ui: &mut Ui, text: &str, open: &mut bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(text).heading());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(ui, glyph::CLOSE, "Close").clicked() {
                *open = false;
            }
        });
    });
    ui.add_space(8.0);
}

fn erase(ui: &mut Ui, items: &[PathBuf], s: &mut Shared, open: &mut bool) {
    let p = Palette::of(ui.visuals());
    let what = match items {
        [one] => {
            one.file_name().map(|n| format!("\"{}\"", n.to_string_lossy())).unwrap_or_default()
        }
        many => format!("these {} items", many.len()),
    };
    ui.label(
        RichText::new(format!("Delete {what} for good?"))
            .font(egui::FontId::new(16.0, theme::bold())),
    );
    ui.label(
        RichText::new("They do not go to the recycle bin. This cannot be undone.").color(p.dim),
    );
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        if danger(ui, "Delete for good").clicked() {
            s.todo.push(Do::Run(Op::Erase(items.to_vec())));
            *open = false;
        }
        let cancel = ui.button("Cancel");
        if ui.memory(|m| m.focused().is_none()) {
            cancel.request_focus();
        }
        if cancel.clicked() {
            *open = false;
        }
    });
}

fn rename_many(ui: &mut Ui, many: &mut Many, s: &mut Shared, open: &mut bool) {
    let p = Palette::of(ui.visuals());
    title(ui, &format!("Rename {} items", many.items.len()), open);
    let field = |ui: &mut Ui, label: &str, text: &mut String, hint: &str| {
        ui.horizontal(|ui| {
            let (at, _) = ui.allocate_exact_size(vec2(70.0, 26.0), Sense::hover());
            super::widgets::line(ui.painter(), at, label, theme::body(), p.dim, false);
            let edit = TextEdit::singleline(text)
                .hint_text(RichText::new(hint).color(p.faint))
                .desired_width(ui.available_width() - 20.0)
                .margin(Margin::symmetric(9, 5));
            let r = ui.add(edit);
            ui.ctx().accesskit_node_builder(r.id, |n| n.set_label(label));
        });
    };
    field(ui, "Find", &mut many.rule.find, "Text to replace, if any");
    field(ui, "Replace", &mut many.rule.with, "Nothing");
    field(ui, "Name", &mut many.rule.pattern, "{name}");
    ui.label(
        RichText::new("{name} is the old name. {n} counts, and {n:3} counts 001, 002, 003.")
            .color(p.faint)
            .small(),
    );
    ui.add_space(8.0);
    let new = many.rule.apply(&many.names);
    ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show_rows(
        ui,
        20.0,
        new.len(),
        |ui, rows| {
            for i in rows {
                let (at, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                let half = at.width() / 2.0;
                super::widgets::line(
                    ui.painter(),
                    at.with_max_x(at.left() + half - 10.0),
                    &many.names[i].0,
                    theme::body(),
                    p.dim,
                    false,
                );
                let ink = if new[i] == many.names[i].0 { p.faint } else { p.text };
                super::widgets::line(
                    ui.painter(),
                    at.with_min_x(at.left() + half),
                    &new[i],
                    theme::body(),
                    ink,
                    false,
                );
            }
        },
    );
    ui.add_space(10.0);
    let problem = rename::conflict(&new, &many.taken);
    let changed = new.iter().zip(&many.names).any(|(n, (o, _))| n != o);
    ui.horizontal(|ui| {
        let ready = problem.is_none() && changed;
        let r = ui.add_enabled_ui(ready, |ui| primary(ui, "Rename")).inner;
        if ready && (r.clicked() || ui.input(|i| i.key_pressed(Key::Enter))) {
            let list = many.items.iter().cloned().zip(new.clone()).collect();
            s.todo.push(Do::Run(Op::Rename(list)));
            *open = false;
        }
        if ui.button("Cancel").clicked() {
            *open = false;
        }
        if let Some(why) = problem {
            ui.label(icon(glyph::WARNING).color(p.serious));
            ui.label(why);
        }
    });
}

fn settings(ui: &mut Ui, s: &mut Shared, open: &mut bool) {
    let p = Palette::of(ui.visuals());
    title(ui, "Settings", open);
    let row = |ui: &mut Ui, name: &str, about: &str, add: &mut dyn FnMut(&mut Ui)| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(name);
                if !about.is_empty() {
                    ui.label(RichText::new(about).color(p.dim).small());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| add(ui));
        });
        ui.add_space(6.0);
    };
    row(ui, "Colours", "", &mut |ui| {
        let options = [
            (Theme::System, "Like Windows", ""),
            (Theme::Dark, "Dark", ""),
            (Theme::Light, "Light", ""),
        ];
        segmented(ui, &mut s.config.theme, &options);
    });
    for dark in [true, false] {
        ui.label(
            RichText::new(if dark { "Dark theme" } else { "Light theme" }).color(p.dim).small(),
        );
        ui.horizontal_wrapped(|ui| {
            let chosen = if dark { &mut s.config.dark_theme } else { &mut s.config.light_theme };
            let now = theme::named(chosen, dark).name;
            for t in theme::ALL.iter().filter(|t| t.dark == dark) {
                if swatch(ui, p, t, now == t.name) {
                    t.name.clone_into(chosen);
                }
            }
        });
        ui.add_space(6.0);
    }
    row(ui, "Size", "Also with Ctrl and + or -", &mut |ui| {
        if ui.button("+").clicked() {
            s.todo.push(Do::Zoom(1));
        }
        ui.label(format!("{:.0}%", s.config.zoom * 100.0));
        if ui.button("−").clicked() {
            s.todo.push(Do::Zoom(-1));
        }
    });
    row(ui, "Tiles", "How large they are", &mut |ui| {
        const LEAST: f32 = 90.0;
        const MOST: f32 = 320.0;
        let (at, _) = ui.allocate_exact_size(vec2(170.0, 20.0), Sense::hover());
        if let Some(share) = slider(ui, p, at, (s.config.tile - LEAST) / (MOST - LEAST), "Tiles") {
            s.config.tile = LEAST + share * (MOST - LEAST);
        }
    });
    row(ui, "Show hidden files", "", &mut |ui| {
        let mut on = s.config.hidden_files;
        if switch(ui, &mut on, "Show hidden files").clicked() {
            s.todo.push(Do::Hidden);
        }
    });
    row(ui, "Sidebar", "", &mut |ui| {
        switch(ui, &mut s.config.sidebar, "Sidebar");
    });
    row(ui, "Preview beside the files", "", &mut |ui| {
        switch(ui, &mut s.config.preview, "Preview beside the files");
    });
    ui.add_space(4.0);
    if ui.button("Keyboard shortcuts").clicked() {
        s.dialog = Some(Dialog::Help);
    }
}

fn swatch(ui: &mut Ui, p: &Palette, t: &Palette, on: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(66.0, 58.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, t.name));
    let card = rect.with_max_y(rect.top() + 38.0);
    let edge = if on {
        Stroke::new(2.0, p.accent)
    } else {
        Stroke::new(1.0, if r.hovered() { p.dim } else { p.line })
    };
    ui.painter().rect(card, CornerRadius::same(7), t.page, edge, StrokeKind::Inside);
    let sheet = egui::Rect::from_min_max(card.min + vec2(16.0, 5.0), card.max - vec2(5.0, 5.0));
    ui.painter().rect_filled(sheet, 3.0, t.surface);
    for (i, color) in [t.blue, t.purple, t.green].into_iter().enumerate() {
        let y = sheet.top() + 7.0 + i as f32 * 7.0;
        ui.painter().circle_filled(pos2(sheet.left() + 7.0, y), 1.8, color);
        ui.painter().hline(
            sheet.left() + 12.0..=sheet.right() - 6.0,
            y,
            Stroke::new(2.0, if i == 0 { t.text } else { t.dim }),
        );
    }
    let words = rect.with_min_y(card.bottom() + 3.0);
    super::widgets::line(
        ui.painter(),
        words,
        t.name,
        theme::small(),
        if on { p.text } else { p.dim },
        false,
    );
    r.clicked()
}

const KEYS: &[(&str, &str)] = &[
    ("Just type", "Search here and in all folders below"),
    ("Tab or ↓", "From the search to the files that were found"),
    ("Space", "Look at a file in the whole window"),
    ("Enter", "Open"),
    ("Alt+↑ or Backspace", "One folder up"),
    ("Alt+← and Alt+→", "Back and forward"),
    ("Ctrl+L", "Type a path, or part of the name of a folder you were in"),
    ("Ctrl+T, Ctrl+W, Ctrl+Tab", "New tab, close it, go to the next"),
    ("Ctrl+C, Ctrl+X, Ctrl+V", "Copy, cut, paste. Also with other programs"),
    ("Ctrl+Z", "Undo copying, moving, renaming and deleting"),
    ("F2", "Rename. With several files, all at once"),
    ("Del, Shift+Del", "To the recycle bin, or gone for good"),
    ("Ctrl+Shift+N", "New folder"),
    ("Ctrl+Shift+C", "Copy the path"),
    ("Ctrl+D", "Pin this folder to the sidebar"),
    ("Ctrl+1, Ctrl+2", "Show as list or as tiles"),
    ("Ctrl+P, Ctrl+B", "Preview and sidebar on or off"),
    ("Ctrl+H", "Hidden files on or off"),
    ("Ctrl+`", "Terminal in this folder"),
    ("Alt+Enter", "Properties"),
    ("F5", "Read the folder again"),
];

fn help(ui: &mut Ui, open: &mut bool) {
    let p = Palette::of(ui.visuals());
    title(ui, "Keyboard shortcuts", open);
    let room = ui.ctx().viewport_rect().height() - 180.0;
    ScrollArea::vertical().max_height(room).min_scrolled_height(room.min(500.0)).show(ui, |ui| {
        for (keys, what) in KEYS {
            let (at, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            super::widgets::line(
                ui.painter(),
                at.with_max_x(at.left() + 190.0),
                keys,
                theme::strong(),
                p.text,
                false,
            );
            super::widgets::line(
                ui.painter(),
                at.with_min_x(at.left() + 200.0),
                what,
                theme::body(),
                p.dim,
                false,
            );
        }
    });
}
