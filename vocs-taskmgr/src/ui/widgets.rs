//! Small pieces used on every page.

use super::theme::{self, Palette, glyph};
use eframe::egui::{
    self, Align2, Button, Color32, CornerRadius, Frame, Galley, Label, Margin, Painter, Pos2, Rect,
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
    let r = ui.add(Button::new(icon(glyph)).frame_when_inactive(false).min_size(vec2(28.0, 26.0)));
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

/// A box to tick. The one from egui can hardly be seen on these surfaces.
pub fn check(ui: &mut Ui, enabled: bool, on: &mut bool, text: &str) -> Response {
    const BOX: f32 = 16.0;
    const INDENT: f32 = BOX + 8.0;
    let p = Palette::of(ui.visuals());
    let ink = if enabled { p.text } else { p.faint };
    let width = (ui.available_width() - INDENT).max(40.0);
    let words = ui.painter().layout(text.to_owned(), theme::body(), ink, width);
    let size = vec2(INDENT + words.size().x, words.size().y.max(22.0));
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, mut r) = ui.allocate_exact_size(size, sense);
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    let on = *on;
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, on, text));
    let center = pos2(rect.left() + BOX / 2.0, rect.center().y);
    let square = Rect::from_center_size(center, vec2(BOX, BOX));
    let fill = match (on, enabled) {
        (false, _) => p.page,
        (true, true) => p.accent,
        (true, false) => p.faint,
    };
    let edge = match () {
        () if r.has_focus() || r.hovered() => p.text,
        () if on => fill,
        () if enabled => p.dim,
        () => p.faint,
    };
    ui.painter().rect(square, 4.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    if on {
        glyph_at(ui.painter(), center, glyph::CHECK, 11.0, p.on_accent);
    }
    let at = pos2(rect.left() + INDENT, rect.center().y - words.size().y / 2.0);
    ui.painter().galley(at, words, ink);
    r
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let p = Palette::of(ui.visuals());
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
        .show(ui, add)
}

/// Icon plus words in a status colour. Never colour alone.
pub fn status(ui: &mut Ui, glyph: &str, text: &str, color: Color32) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.label(icon(glyph).color(color));
        ui.label(text);
    })
    .response
}

/// A row of choices where exactly one is active.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, &str)],
) -> bool {
    let p = Palette::of(ui.visuals());
    let before = *value;
    wrap_before(ui, options.iter().map(|(_, label, _)| *label));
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

/// Starts a new row if these choices do not fit in what is left of this one. A frame does not know
/// how wide it will be, so without this it would run out of the window.
fn wrap_before<'a>(ui: &mut Ui, labels: impl Iterator<Item = &'a str>) {
    let started = ui.cursor().left() > ui.max_rect().left() + 1.0;
    if !ui.layout().main_wrap() || !started {
        return;
    }
    let around = 2.0 * ui.spacing().button_padding.x + 2.0;
    let text = |label: &str| {
        ui.painter().layout_no_wrap(label.to_owned(), theme::body(), Color32::WHITE).size().x
    };
    let needed: f32 = labels.map(|label| text(label) + around).sum();
    if ui.available_size_before_wrap().x < needed + 6.0 {
        ui.end_row();
    }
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

/// The controls at the top of a page. They take more rows in a narrow window.
pub fn toolbar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let margin = Margin { left: 8, right: 8, top: 8, bottom: 6 };
    let row = |ui: &mut Ui| {
        // A text that does not fit goes to the next row as a whole.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.horizontal_wrapped(add).inner
    };
    Frame::new().inner_margin(margin).show(ui, row).inner
}

pub fn search_box(
    ui: &mut Ui,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
) -> Response {
    let p = Palette::of(ui.visuals());
    let edit = TextEdit::singleline(text)
        .id(id)
        .hint_text(RichText::new(hint).color(p.faint))
        .prefix(icon(glyph::SEARCH).color(p.dim))
        .desired_width(width)
        .margin(Margin::symmetric(8, 5));
    let mut r = ui.add(edit);
    ui.ctx().accesskit_node_builder(r.id, |node| node.set_label(hint));
    // Escape first empties the box, then leaves it.
    if r.lost_focus() && !text.is_empty() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        text.clear();
        r.mark_changed();
        r.request_focus();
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

pub fn heading(ui: &mut Ui, title: &str, text: &str) {
    let p = Palette::of(ui.visuals());
    ui.label(RichText::new(title).heading());
    if !text.is_empty() {
        ui.label(RichText::new(text).color(p.dim));
    }
}

/// A label with its value underneath each other's column. Long values wrap and can be selected.
pub fn fact(ui: &mut Ui, label: &str, value: &str) {
    if value.is_empty() {
        return;
    }
    let p = Palette::of(ui.visuals());
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(112.0, 18.0), Sense::hover());
        line(ui.painter(), rect, label, theme::body(), p.dim, false);
        ui.add(Label::new(value).wrap().selectable(true));
    });
}

/// A thin horizontal meter with a text alternative.
pub fn meter(ui: &mut Ui, share: f32, color: Color32, width: f32, name: &str) -> Response {
    let p = Palette::of(ui.visuals());
    let (rect, r) = ui.allocate_exact_size(vec2(width, 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, p.grid);
    let share = share.clamp(0.0, 1.0);
    if share > 0.0 {
        let filled = Rect::from_min_size(rect.min, vec2((rect.width() * share).max(4.0), 6.0));
        ui.painter().rect_filled(filled, 3.0, color);
    }
    let label = format!("{name}: {:.0}%", share * 100.0);
    r.widget_info(|| WidgetInfo::labeled(Role::Meter, true, &label));
    r
}
