//! Preferences, and what can be taken back. Everything applies at once and is saved by itself.

use super::dialogs::Dialog;
use super::theme::{self, Palette};
use super::widgets::{card, heading, line, page, segmented, switch};
use super::{Go, Shell};
use crate::model::config::{Config, Theme};
use crate::model::fix::{Fix, Page};
use crate::sys::{LocalTime, is_elevated};
use eframe::egui::{
    Align, Color32, Label, Layout, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, accesskit::Role, pos2, vec2,
};

pub fn show(ui: &mut Ui, shell: &mut Shell) {
    page(ui, 760.0, |ui| {
        heading(ui, "Settings", "Changes apply at once and are saved.");
        changes(ui, shell);
        ignored(ui, &mut shell.config);
        look(ui, &mut shell.config);
        about(ui, shell);
    });
}

fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(10.0);
    ui.label(RichText::new(title).font(theme::strong()));
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        add(ui);
    });
}

/// What it is and why on the left, the control on the right.
fn row(ui: &mut Ui, title: &str, text: &str, control: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui.visuals());
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            control(ui);
            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(Label::new(title).wrap());
                if !text.is_empty() {
                    let text = RichText::new(text).font(theme::small()).color(p.dim);
                    ui.add(Label::new(text).wrap());
                }
            });
        });
    });
}

/// What was changed with this app and can be put back.
fn changes(ui: &mut Ui, shell: &mut Shell) {
    const MOST: usize = 20;
    let all = shell.doctor.changes();
    let list: Vec<_> = all.undoable().take(MOST).collect();
    if list.is_empty() {
        return;
    }
    section(ui, "Changed with this app", |ui| {
        for (change, back) in list {
            let when = LocalTime::from_filetime(change.at);
            let when = when.map(|t| format!("{} at {}", t.day(), t.clock())).unwrap_or_default();
            row(ui, &change.action.done(), &when, |ui| {
                if ui.button("Undo…").clicked() {
                    shell.dialog = Some(Dialog::ask(back));
                }
            });
        }
    });
}

fn ignored(ui: &mut Ui, c: &mut Config) {
    if c.ignored.is_empty() {
        return;
    }
    section(ui, "Ignored", |ui| {
        let mut again = None;
        for (i, one) in c.ignored.iter().enumerate() {
            row(ui, &one.title, "", |ui| {
                if ui.button("Show again").clicked() {
                    again = Some(i);
                }
            });
        }
        if let Some(i) = again {
            c.ignored.remove(i);
        }
    });
}

fn look(ui: &mut Ui, c: &mut Config) {
    section(ui, "Look", |ui| {
        let text = "Like Windows switches between your dark and your light theme.";
        row(ui, "Colours", text, |ui| {
            let options = [
                (Theme::System, "Like Windows", ""),
                (Theme::Dark, "Dark", ""),
                (Theme::Light, "Light", ""),
            ];
            segmented(ui, &mut c.theme, &options);
        });
        themes(ui, c, true);
        themes(ui, c, false);
        row(ui, "Size", "Also with Ctrl+Plus and Ctrl+Minus.", |ui| {
            // Added from the right.
            if ui.button("+").clicked() {
                c.zoom = zoomed(c.zoom, 1);
            }
            ui.add_sized(vec2(46.0, 20.0), Label::new(format!("{:.0}%", c.zoom * 100.0)));
            if ui.button("−").clicked() {
                c.zoom = zoomed(c.zoom, -1);
            }
        });
    });
}

/// Every dark or every light theme, as a small picture of itself.
fn themes(ui: &mut Ui, c: &mut Config, dark: bool) {
    let p = Palette::of(ui.visuals());
    let title = if dark { "Dark themes" } else { "Light themes" };
    ui.label(RichText::new(title).font(theme::small()).color(p.dim));
    let chosen = theme::named(if dark { &c.dark_theme } else { &c.light_theme }, dark).name;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        for t in theme::ALL.iter().filter(|t| t.dark == dark) {
            if swatch(ui, t, t.name == chosen, p).clicked() {
                let (name, mode) = match dark {
                    true => (&mut c.dark_theme, Theme::Dark),
                    false => (&mut c.light_theme, Theme::Light),
                };
                t.name.clone_into(name);
                c.theme = mode;
            }
        }
    });
}

/// The window in the colours of a theme, with its name below.
fn swatch(ui: &mut Ui, t: &Palette, chosen: bool, p: &Palette) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(92.0, 78.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, t.name));
    let painter = ui.painter();
    let bar = |at: Pos2, width: f32, color: Color32| {
        painter.rect_filled(Rect::from_min_size(at, vec2(width, 4.0)), 2.0, color);
    };
    let window = rect.with_max_y(rect.top() + 56.0).shrink(1.0);
    painter.rect_filled(window, 7.0, t.page);
    let sheet = Rect::from_min_max(window.min + vec2(22.0, 5.0), window.max - vec2(5.0, 5.0));
    painter.rect_filled(sheet, 4.0, t.surface);
    for (i, color) in [t.accent, t.dim, t.dim].into_iter().enumerate() {
        bar(window.min + vec2(6.0, 10.0 + i as f32 * 10.0), 10.0, color);
    }
    for (i, (ink, color)) in
        [(t.text, t.critical), (t.dim, t.warning), (t.dim, t.good)].into_iter().enumerate()
    {
        let y = sheet.top() + 8.0 + i as f32 * 12.0;
        painter.circle_filled(pos2(sheet.left() + 8.0, y + 2.0), 2.5, color);
        bar(pos2(sheet.left() + 15.0, y), 34.0, ink);
    }
    let edge = match () {
        () if chosen => Stroke::new(2.0, p.accent),
        () if r.hovered() || r.has_focus() => Stroke::new(1.0, p.text),
        () => Stroke::new(1.0, p.axis),
    };
    painter.rect_stroke(window, 7.0, edge, StrokeKind::Outside);
    let ink = if chosen { p.text } else { p.dim };
    let name = rect.with_min_y(window.bottom() + 4.0);
    line(painter, name, t.name, theme::small(), ink, false);
    r
}

/// One step of 10% up or down, within what stays usable.
pub fn zoomed(zoom: f32, step: i32) -> f32 {
    (((zoom * 10.0).round() + step as f32) / 10.0).clamp(0.6, 2.5)
}

fn about(ui: &mut Ui, shell: &mut Shell) {
    section(ui, "This app", |ui| {
        let text = "Takes a few seconds, and only looks.";
        row(ui, "Check this PC when the app opens", text, |ui| {
            switch(ui, &mut shell.config.check_on_open, "Check this PC when the app opens");
        });
        if is_elevated() {
            row(ui, "Runs as administrator", "Every check can see what it needs.", |_| {});
        } else {
            let text = "Then it can also read crash dumps, and what the antivirus leaves out.";
            row(ui, "Administrator rights", text, |ui| {
                if ui.button("Check as administrator").clicked() {
                    shell.go = Some(Go::Administrator);
                }
            });
        }
        let version = concat!("vocs doctor ", env!("CARGO_PKG_VERSION"));
        let text = "Everything stays on this PC. It only sends something for the test of the \
                    connection, when you start it.";
        row(ui, version, text, |_| {});
        if let Some(home) = shell.home.clone() {
            let path = home.to_string_lossy().into_owned();
            row(ui, "Results and settings", &path, |ui| {
                if ui.button("Open the folder").clicked() {
                    shell.apply(&Fix::Open(Page::Folder(path.clone())));
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_moves_in_even_steps_and_stops() {
        assert_eq!(zoomed(1.0, 1), 1.1);
        assert_eq!(zoomed(1.13, -1), 1.0);
        assert_eq!(zoomed(2.5, 1), 2.5);
        assert_eq!(zoomed(0.6, -1), 0.6);
    }
}
