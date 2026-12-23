//! Preferences. Everything applies at once and is saved by itself.

use super::App;
use super::theme::{self, Palette, glyph};
use super::widgets::{self, icon_button, segmented, switch};
use crate::model::config::Theme;
use crate::model::manager::{Job, OWN};
use crate::model::state::Auto;
use eframe::egui::{
    Align, Color32, FontId, Key, Label, Layout, Modifiers, Pos2, Rect, Response, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};

pub(super) fn show(app: &mut App, ui: &mut Ui, p: &Palette) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        let back = icon_button(ui, glyph::BACK, "Back").clicked();
        if back || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            app.settings = false;
        }
        ui.label(RichText::new("Settings").font(FontId::new(20.0, theme::bold())));
    });
    ui.add_space(14.0);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| rows(app, ui, p));
}

fn rows(app: &mut App, ui: &mut Ui, p: &Palette) {
    ui.spacing_mut().item_spacing.y = 16.0;
    let own = app.manager.state().here.get(OWN).cloned().unwrap_or_default();
    let mut tell = own.auto == Auto::On;
    let text = "Looks a few times a day in the background, and shows a note if there is something \
                new. Nothing is installed by itself.";
    row(ui, "Tell me about updates", text, |ui| {
        ui.add_enabled_ui(own.installed.is_some(), |ui| {
            if switch(ui, &mut tell, "Tell me about updates").changed() {
                app.manager.ask(Job::Auto(OWN.into(), tell));
            }
        });
    });
    let folder = app.manager.places().folder.display().to_string();
    row(ui, "Where the tools are", &folder, |_| {});
    let c = &mut app.config;
    row(ui, "Colours", "", |ui| {
        let options = [
            (Theme::System, "Like Windows", ""),
            (Theme::Dark, "Dark", ""),
            (Theme::Light, "Light", ""),
        ];
        segmented(ui, &mut c.theme, &options);
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        for t in &theme::ALL {
            let chosen = theme::named(if t.dark { &c.dark_theme } else { &c.light_theme }, t.dark);
            let on = std::ptr::eq(chosen, t) && t.dark == ui.visuals().dark_mode;
            if swatch(ui, t, on, p).clicked() {
                let (name, mode) = match t.dark {
                    true => (&mut c.dark_theme, Theme::Dark),
                    false => (&mut c.light_theme, Theme::Light),
                };
                t.name.clone_into(name);
                c.theme = mode;
            }
        }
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
                ui.label(title);
                if !text.is_empty() {
                    let text = RichText::new(text).font(theme::small()).color(p.dim);
                    ui.add(Label::new(text).wrap());
                }
            });
        });
    });
}

/// The window in the colours of a theme, with its name below.
fn swatch(ui: &mut Ui, t: &Palette, chosen: bool, p: &Palette) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(97.0, 66.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, t.name));
    let painter = ui.painter();
    let bar = |at: Pos2, width: f32, color: Color32| {
        painter.rect_filled(Rect::from_min_size(at, vec2(width, 4.0)), 2.0, color);
    };
    let window = rect.with_max_y(rect.top() + 46.0).shrink(1.0);
    painter.rect_filled(window, 7.0, t.surface);
    bar(window.min + vec2(9.0, 9.0), 30.0, t.dim);
    let row = Rect::from_min_size(window.min + vec2(5.0, 19.0), vec2(window.width() - 10.0, 11.0));
    painter.rect_filled(row, 3.0, t.selected);
    bar(row.min + vec2(4.0, 3.5), 34.0, t.accent);
    bar(pos2(row.left() + 4.0, row.bottom() + 5.0), 26.0, t.text);
    let edge = match () {
        () if chosen => Stroke::new(2.0, p.accent),
        () if r.hovered() || r.has_focus() => Stroke::new(1.0, p.text),
        () => Stroke::new(1.0, p.axis),
    };
    painter.rect_stroke(window, 7.0, edge, StrokeKind::Outside);
    let ink = if chosen { p.text } else { p.dim };
    let name = rect.with_min_y(window.bottom() + 3.0);
    widgets::line(painter, name, t.name, theme::small(), ink, false);
    r
}
