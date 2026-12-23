//! Small pieces used everywhere.

use super::theme::{self, Palette};
use eframe::egui::{
    self, Align2, Button, Color32, CornerRadius, Frame, Galley, Margin, Painter, Pos2, Rect,
    Response, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo,
    accesskit::Role,
    pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};
use std::sync::Arc;

pub fn icon(glyph: &str) -> RichText {
    RichText::new(glyph).family(theme::icons()).size(14.0)
}

/// Longest text worth laying out in a single line. Command lines can be thousands of characters.
const LONGEST: usize = 600;

/// One line of text, cut with an ellipsis if it does not fit.
pub fn elide(
    painter: &Painter,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) -> Arc<Galley> {
    let text = match text.char_indices().nth(LONGEST) {
        Some((end, _)) => &text[..end],
        None => text,
    };
    // A line break inside a command line would otherwise start a second, invisible line.
    let text = if text.contains(['\n', '\r', '\t']) {
        text.replace(['\n', '\r', '\t'], " ")
    } else {
        text.to_owned()
    };
    let mut job = LayoutJob::single_section(text, TextFormat::simple(font, color));
    job.wrap = TextWrapping {
        max_width: width.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    painter.layout_job(job)
}

/// Paints one line vertically centred in `rect`. Returns where the text ended.
pub fn line(
    painter: &Painter,
    rect: Rect,
    text: &str,
    font: egui::FontId,
    color: Color32,
    right: bool,
) -> f32 {
    if text.is_empty() || rect.width() < 4.0 {
        return rect.left();
    }
    let galley = elide(painter, text, font, color, rect.width());
    let size = galley.size();
    let x = if right { rect.right() - size.x } else { rect.left() };
    painter.galley(pos2(x, rect.center().y - size.y / 2.0), galley, color);
    x + size.x
}

pub fn glyph_at(painter: &Painter, center: Pos2, glyph: &str, size: f32, color: Color32) {
    painter.text(center, Align2::CENTER_CENTER, glyph, theme::icon_font(size), color);
}

/// What a screen reader calls it. Without this it would read out the code of the icon.
pub fn named(r: Response, role: Role, name: &str) -> Response {
    let enabled = r.enabled();
    r.widget_info(|| WidgetInfo::labeled(role, enabled, name));
    r
}

/// A square button with only an icon. The name is for tooltips and screen readers.
pub fn icon_button(ui: &mut Ui, glyph: &str, name: &str) -> Response {
    // The space beside the text of other buttons would make it wider than that.
    let usual = std::mem::replace(&mut ui.spacing_mut().button_padding, vec2(4.0, 4.0));
    let r = ui.add(Button::new(icon(glyph)).frame_when_inactive(false).min_size(vec2(28.0, 26.0)));
    ui.spacing_mut().button_padding = usual;
    named(r, Role::Button, name).on_hover_text(name)
}

/// The one button on a page that does the main thing.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let p = Palette::of(ui.visuals());
    filled(ui, text, p.accent, p.on_accent)
}

/// The button that ends something.
pub fn danger(ui: &mut Ui, text: &str) -> Response {
    filled(ui, text, Color32::from_rgb(0xc4, 0x2b, 0x2c), Color32::WHITE)
}

fn filled(ui: &mut Ui, text: &str, fill: Color32, ink: Color32) -> Response {
    let r = ui.add(Button::new(RichText::new(text).color(ink)).fill(fill).stroke(Stroke::NONE));
    // Its own fill hides the usual sign that the keyboard is on it.
    if r.has_focus() {
        let ring = Stroke::new(1.5, Palette::of(ui.visuals()).text);
        ui.painter().rect_stroke(r.rect.expand(1.5), 6.0, ring, StrokeKind::Outside);
    }
    r
}

/// Puts the cursor behind the last letter, as if the text had been typed.
pub fn cursor_to_end(ctx: &egui::Context, id: egui::Id, text: &str) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = CCursor::new(text.chars().count());
    state.cursor.set_char_range(Some(CCursorRange::one(end)));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// What to show instead of a blank area.
pub fn empty(ui: &mut Ui, glyph: &str, title: &str, text: &str) {
    let p = Palette::of(ui.visuals());
    ui.add_space((ui.available_height() * 0.28).min(180.0));
    ui.vertical_centered(|ui| {
        ui.label(icon(glyph).size(34.0).color(p.faint));
        ui.add_space(4.0);
        ui.label(RichText::new(title).font(egui::FontId::new(16.0, theme::bold())));
        ui.set_max_width(460.0);
        ui.label(RichText::new(text).color(p.dim));
    });
}

/// A row of choices where exactly one is active.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, &str)],
) -> bool {
    let p = Palette::of(ui.visuals());
    let before = *value;
    Frame::new()
        .fill(p.page)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // On the right side of a row, things are placed from right to left.
            let backwards = ui.layout().prefer_right_to_left();
            ui.horizontal(|ui| {
                for i in 0..options.len() {
                    let i = if backwards { options.len() - 1 - i } else { i };
                    let (option, label, hint) = &options[i];
                    let on = *value == *option;
                    let text = RichText::new(*label).color(if on { p.text } else { p.dim });
                    let button = Button::new(text)
                        .fill(if on { p.raised } else { Color32::TRANSPARENT })
                        .stroke(if on { Stroke::new(1.0, p.line) } else { Stroke::NONE })
                        .corner_radius(CornerRadius::same(4));
                    let r = ui.add(button);
                    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, *label));
                    let r = if hint.is_empty() { r } else { r.on_hover_text(*hint) };
                    if r.clicked() {
                        *value = *option;
                    }
                }
            });
        });
    *value != before
}

/// An on/off switch.
pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (id, rect) = ui.allocate_space(vec2(34.0, 18.0));
    let mut r = paint_switch(ui, rect, id, *on, name);
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    r
}

pub fn paint_switch(ui: &Ui, rect: Rect, id: egui::Id, on: bool, name: &str) -> Response {
    let p = Palette::of(ui.visuals());
    let r = ui.interact(rect, id, Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::Switch, true, on, name));
    let t = ui.ctx().animate_bool_responsive(r.id, on);
    let track = if on { p.accent } else { p.raised };
    let edge = if r.has_focus() || r.hovered() { p.text } else { p.axis };
    let radius = rect.height() / 2.0;
    ui.painter().rect(rect, radius, track, Stroke::new(1.0, edge), StrokeKind::Inside);
    let x = egui::lerp(rect.left() + radius..=rect.right() - radius, t);
    let knob = if on { p.on_accent } else { p.dim };
    ui.painter().circle_filled(pos2(x, rect.center().y), radius - 3.5, knob);
    r
}

/// Gives a text box the keyboard, with a part of its text selected.
pub fn select(ctx: &egui::Context, id: egui::Id, from: usize, to: usize) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(from), CCursor::new(to))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// A line in a menu.
pub fn entry(ui: &mut Ui, glyph: &str, text: &str, keys: &str) -> bool {
    let p = Palette::of(ui.visuals());
    let button = Button::new((icon(glyph).color(p.dim), text))
        .stroke(Stroke::NONE)
        .fill(Color32::TRANSPARENT)
        .min_size(vec2(ui.available_width(), 27.0))
        .right_text(RichText::new(keys).color(p.faint).size(theme::size::SMALL));
    let clicked = named(ui.add(button), Role::MenuItem, text).clicked();
    if clicked {
        ui.close();
    }
    clicked
}

/// A line to pull at. Returns the new share while it is pulled.
pub fn slider(ui: &mut Ui, p: &Palette, rect: Rect, share: f32, name: &str) -> Option<f32> {
    if rect.width() < 20.0 {
        return None;
    }
    let r = named(
        ui.interact(rect, egui::Id::unique(("slider", name)), Sense::click_and_drag()),
        Role::Slider,
        name,
    );
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
    ui.painter().rect_filled(track, 2.0, p.text.gamma_multiply(0.14));
    let x = track.left() + track.width() * share;
    ui.painter().rect_filled(track.with_max_x(x), 2.0, p.accent);
    if r.hovered() || r.dragged() {
        ui.painter().circle_filled(pos2(x, track.center().y), 6.0, p.accent);
    }
    let at = r.interact_pointer_pos().filter(|_| r.clicked() || r.dragged())?;
    Some(((at.x - track.left()) / track.width()).clamp(0.0, 1.0))
}
