//! Short messages about how something went, at the bottom of the window.

use super::theme::{Palette, glyph};
use super::widgets::{icon_button, symbol};
use eframe::egui::{
    self, Align, Align2, Area, Color32, CornerRadius, Frame, Id, Label, Layout, Margin, Order,
    RichText, Shadow, Stroke, vec2,
};
use std::time::{Duration, Instant};

struct Note {
    id: u64,
    good: bool,
    text: String,
    until: Instant,
}

#[derive(Default)]
pub struct Notes {
    notes: Vec<Note>,
    count: u64,
}

impl Notes {
    pub fn good(&mut self, text: impl Into<String>) {
        self.add(true, text.into(), Duration::from_secs(4));
    }

    pub fn problem(&mut self, text: impl Into<String>) {
        self.add(false, text.into(), Duration::from_secs(12));
    }

    fn add(&mut self, good: bool, text: String, time: Duration) {
        const MOST: usize = 4;
        self.count += 1;
        // The same message twice in a row is one message.
        self.notes.retain(|n| n.text != text);
        self.notes.push(Note { id: self.count, good, text, until: Instant::now() + time });
        if self.notes.len() > MOST {
            self.notes.remove(0);
        }
    }

    pub fn show(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.notes.retain(|n| n.until > now);
        let Some(next) = self.notes.iter().map(|n| n.until).min() else { return };
        ctx.request_repaint_after(next - now);
        let (mut closed, mut hovered) = (None, false);
        Area::new(Id::unique("notes"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -28.0))
            .show(ctx, |ui| {
                for n in &self.notes {
                    let (over, close) = note(ui, n);
                    hovered |= over;
                    if close {
                        closed = Some(n.id);
                    }
                }
            });
        if hovered {
            // Reading it, so give it a little longer.
            for n in &mut self.notes {
                n.until = n.until.max(now + Duration::from_secs(2));
            }
        }
        if let Some(id) = closed {
            self.notes.retain(|n| n.id != id);
        }
    }
}

/// Returns whether the pointer is on it, and whether it was closed.
fn note(ui: &mut egui::Ui, n: &Note) -> (bool, bool) {
    let p = Palette::of(ui.visuals());
    let (glyph, color) = if n.good { (glyph::OK, p.good) } else { (glyph::WARNING, p.serious) };
    let mut closed = false;
    let shadow =
        Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(90) };
    let r = Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.axis))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .shadow(shadow)
        .show(ui, |ui| {
            ui.set_width(520.0_f32.min(ui.ctx().viewport_rect().width() - 60.0));
            ui.horizontal(|ui| {
                symbol(ui, glyph, 16.0, color);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    closed = icon_button(ui, super::theme::glyph::CLOSE, "Dismiss").clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(&n.text)).wrap());
                    });
                });
            });
        });
    (r.response.contains_pointer(), closed)
}
