//! Small pieces used everywhere.

use super::theme::{self, Palette};
use eframe::egui::{
    self, Align2, Button, Color32, Frame, Galley, Margin, Painter, Pos2, Rect, Response, RichText,
    Sense, Stroke, StrokeKind, Ui, WidgetInfo,
    accesskit::Role,
    pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};
use std::sync::Arc;

/// Longest text worth laying out in a single line.
const LONGEST: usize = 600;

pub fn icon(glyph: &str) -> RichText {
    RichText::new(glyph).family(theme::icons()).size(14.0)
}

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

/// A row of choices where exactly one is active.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str, &str)],
) -> bool {
    let p = Palette::of(ui.visuals());
    let before = *value;
    wrap_before(ui, options.iter().map(|(_, label, _)| *label));
    Frame::new().inner_margin(Margin::same(2)).show(ui, |ui| {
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
                    .stroke(Stroke::NONE);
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

/// A path in little room. The end says most, so the start is what goes.
pub fn path_line(painter: &Painter, rect: Rect, path: &str, font: egui::FontId, color: Color32) {
    let width = |text: &str| painter.layout_no_wrap(text.to_owned(), font.clone(), color).size().x;
    let mut text = path.to_owned();
    if width(path) > rect.width() {
        let steps: Vec<usize> = path.match_indices('\\').map(|(i, _)| i).collect();
        let fits =
            steps.iter().map(|&i| format!("…{}", &path[i..])).find(|t| width(t) <= rect.width());
        text = fits.unwrap_or_else(|| format!("…{}", &path[steps.last().copied().unwrap_or(0)..]));
    }
    line(painter, rect, &text, font, color, true);
}

/// Puts the cursor behind the last letter, or selects everything.
pub fn put_cursor(ctx: &egui::Context, id: egui::Id, text: &str, select: bool) {
    use egui::text::{CCursor, CCursorRange};
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let end = CCursor::new(text.chars().count());
    let start = if select { CCursor::new(0) } else { end };
    state.cursor.set_char_range(Some(CCursorRange::two(start, end)));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}
