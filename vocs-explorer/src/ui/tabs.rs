//! The title bar: the tabs, and the buttons of the window.

use super::theme::{self, Palette, glyph};
use super::widgets::{glyph_at, icon_button, line, named};
use super::{App, Do, frame};
use eframe::egui::{
    Color32, CornerRadius, Id, Rect, Sense, Ui, UiBuilder, ViewportCommand, WidgetInfo,
    accesskit::Role, pos2, vec2,
};
use std::path::Path;

pub const HEIGHT: f32 = 42.0;
const WIDEST: f32 = 230.0;
const NARROWEST: f32 = 72.0;
const BUTTON: f32 = 46.0;
/// How far the lower corners of the active tab reach out to the sides.
const FLARE: f32 = 7.0;
const GAP: f32 = 5.0;
/// Always left free, to have something to move the window by.
const GRIP: f32 = 48.0;

/// The active tab and the line with the path below it. In the dark it takes more to stand out.
pub fn fill(p: &Palette) -> Color32 {
    if p.dark { p.surface.lerp_to_gamma(p.raised, 0.9) } else { p.surface }
}

impl App {
    /// `left` is where the panel below begins.
    pub(super) fn title_bar(&mut self, ui: &mut Ui, p: &Palette, all: Rect, left: f32) {
        let bar = all.with_max_y(all.top() + HEIGHT);
        let mut ours = Vec::new();
        let buttons = bar.with_min_x(bar.right() - 3.0 * BUTTON);
        let maximize = self.window_buttons(ui, p, buttons, &mut ours);
        let name = left - bar.left() > 150.0;
        let icon = pos2(bar.left() + 25.0, bar.center().y);
        if name {
            glyph_at(ui.painter(), icon, glyph::FOLDER_FULL, 15.0, p.accent);
            let text = Rect::from_min_max(pos2(icon.x + 16.0, bar.top()), pos2(left, bar.bottom()));
            line(ui.painter(), text, "vocs explorer", theme::small(), p.dim, false);
        }
        if self.quick {
            let tab = &self.tabs[self.active];
            let title = tab.focused().map_or_else(|| tab.title(), |e| e.name.to_string());
            let text = Rect::from_min_max(
                pos2(left.max(bar.left() + 16.0), bar.top()),
                pos2(buttons.left() - 12.0, bar.bottom()),
            );
            line(ui.painter(), text, &title, theme::strong(), p.text, false);
        } else {
            let room = Rect::from_min_max(
                pos2(left, bar.top()),
                pos2(buttons.left() - GRIP, bar.bottom()),
            );
            self.strip(ui, p, room, left, &mut ours);
        }
        frame::set_zones(ui.ctx(), HEIGHT, ours, maximize);
    }

    fn strip(&mut self, ui: &mut Ui, p: &Palette, room: Rect, panel: f32, ours: &mut Vec<Rect>) {
        let count = self.tabs.len();
        let for_tabs = (room.width() - 36.0).max(NARROWEST);
        let width = (for_tabs / count as f32).clamp(NARROWEST, WIDEST);
        // With more than fit, those around the active one are shown.
        let fit = ((for_tabs / width + 0.01) as usize).clamp(1, count);
        let first = (self.active + 1).saturating_sub(fit).min(count - fit);
        let (mut close, mut active) = (None, None);
        for (place, i) in (first..first + fit).enumerate() {
            let tab = &self.tabs[i];
            let on = i == self.active;
            let at = Rect::from_min_max(
                pos2(room.left() + place as f32 * width, room.top() + 7.0),
                pos2(room.left() + (place + 1) as f32 * width - GAP, room.bottom()),
            );
            ours.push(at);
            let r = ui.interact(at, Id::unique(("tab", tab.id)), Sense::click());
            let title = tab.title();
            r.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, &title));
            let cross = Id::unique(("close", tab.id));
            // Also while the mouse is on the cross. Only the uppermost of the two counts as hovered,
            // so the cross would go away as soon as one gets to it.
            let lit = r.contains_pointer() || r.has_focus() || ui.memory(|m| m.has_focus(cross));
            background(ui, p, at, on, place == 0 && at.left() <= panel, lit);
            let ink = match on {
                true => p.text,
                false if lit => p.text,
                false => p.dim.lerp_to_gamma(p.text, 0.25),
            };
            let sign = sign(tab.folder.as_deref());
            let middle = at.center().y + if on { 1.0 } else { -1.0 };
            let tint = if on { p.accent } else { ink };
            glyph_at(ui.painter(), pos2(at.left() + 18.0, middle), sign, 13.0, tint);
            let closable = count > 1 && (on || lit);
            let end = at.right() - if closable { 28.0 } else { 10.0 };
            let text =
                Rect::from_min_max(pos2(at.left() + 32.0, middle - 10.0), pos2(end, middle + 10.0));
            let font = if on { theme::strong() } else { theme::body() };
            line(ui.painter(), text, &title, font, ink, false);
            if closable {
                let x = Rect::from_center_size(pos2(at.right() - 16.0, middle), vec2(20.0, 20.0));
                let c = ui.interact(x, cross, Sense::click());
                let c = named(c, Role::Button, "Close tab");
                if c.hovered() || c.has_focus() {
                    ui.painter().rect_filled(x, 6.0, p.text.gamma_multiply(0.12));
                }
                let ink = if c.hovered() { p.text } else { p.dim };
                glyph_at(ui.painter(), x.center(), glyph::CLOSE, 8.0, ink);
                if c.clicked() {
                    close = Some(i);
                }
            }
            if let Some(folder) = &tab.folder {
                self.s.drops.push((at, folder.clone()));
            }
            if r.clicked() {
                active = Some(i);
            }
            if r.middle_clicked() {
                close = Some(i);
            }
            if let Some(folder) = &tab.folder {
                r.on_hover_text(folder.to_string_lossy());
            }
        }
        let after = room.left() + fit as f32 * width + 2.0;
        let at = Rect::from_min_size(pos2(after, room.center().y - 13.0), vec2(30.0, 28.0));
        ours.push(at);
        let add = |ui: &mut Ui| icon_button(ui, glyph::ADD, "New tab");
        if ui.scope_builder(UiBuilder::new().max_rect(at), add).inner.clicked() {
            self.s.todo.push(Do::NewTab(self.tabs[self.active].folder.clone()));
        }
        if let Some(i) = active {
            self.switch(i);
        }
        if let Some(i) = close {
            self.close_tab(i);
        }
    }

    /// Returns where the one is that maximises.
    fn window_buttons(&mut self, ui: &mut Ui, p: &Palette, at: Rect, ours: &mut Vec<Rect>) -> Rect {
        let place = |i: f32| {
            Rect::from_min_size(at.min + vec2(i * BUTTON, 0.0), vec2(BUTTON, HEIGHT - 6.0))
        };
        let maximized = ui.input(|i| i.viewport().maximized) == Some(true);
        let button = |ui: &mut Ui, at: Rect, sign, name: &str, hot: bool, fill: Color32| {
            let r = named(ui.interact(at, Id::unique(name), Sense::click()), Role::Button, name);
            let hot = hot || r.hovered() || r.has_focus();
            if hot {
                ui.painter().rect_filled(at, 0.0, fill);
            }
            let red = hot && name == "Close";
            let ink = if red { Color32::WHITE } else { p.text.gamma_multiply(0.85) };
            glyph_at(ui.painter(), at.center(), sign, 10.0, ink);
            r
        };
        let grey = |part: f32| p.text.gamma_multiply(part);
        if button(ui, place(0.0), glyph::MINIMIZE, "Minimise", false, grey(0.09)).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let (hot, down) = frame::maximize_button();
        let (sign, name) =
            if maximized { (glyph::RESTORE, "Restore") } else { (glyph::MAXIMIZE, "Maximise") };
        // Windows handles the mouse here. A click only comes from the keyboard or a screen reader.
        let fill = grey(if down { 0.05 } else { 0.09 });
        if button(ui, place(1.0), sign, name, hot, fill).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        }
        let red = Color32::from_rgb(0xc4, 0x2b, 0x1c);
        if button(ui, place(2.0), glyph::CLOSE_WINDOW, "Close", false, red).clicked() {
            self.closing = true;
        }
        ours.extend([place(0.0), place(2.0)]);
        place(1.0)
    }
}

/// The active tab is one piece with the panel below. The others lie beside it.
fn background(ui: &Ui, p: &Palette, at: Rect, on: bool, at_edge: bool, lit: bool) {
    let painter = ui.painter();
    if !on {
        let rest = Rect::from_min_max(at.min + vec2(0.0, 1.0), at.max - vec2(0.0, 5.0));
        let part = if lit { 0.11 } else { 0.05 };
        painter.rect_filled(rest, 8.0, p.text.gamma_multiply(part));
        return;
    }
    let round = CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 };
    let fill = fill(p);
    painter.rect_filled(at, round, fill);
    for (x, middle) in [(at.left() - FLARE, at.left() - FLARE), (at.right(), at.right() + FLARE)] {
        // Straight down at the edge of the panel, which has no round corner there.
        if at_edge && x < at.left() {
            continue;
        }
        let corner = Rect::from_min_size(pos2(x, at.bottom() - FLARE), vec2(FLARE, FLARE));
        painter.rect_filled(corner, 0.0, fill);
        let inside = painter.with_clip_rect(corner.intersect(ui.clip_rect()));
        inside.circle_filled(pos2(middle, corner.top()), FLARE, p.page);
    }
}

fn sign(folder: Option<&Path>) -> &'static str {
    match folder {
        None => glyph::HOME,
        Some(f) if f.parent().is_none() => glyph::DRIVE,
        Some(_) => glyph::FOLDER_FULL,
    }
}
