//! One finding as a card: what is wrong in two lines, and everything else when it is opened.

use super::Shell;
use super::chrome::color;
use super::theme::{self, Palette, glyph};
use super::timeline;
use super::widgets::{glyph_at, named, primary, symbol};
use crate::model::checkup::CheckUp;
use crate::model::finding::{Evidence, Finding, Severity};
use crate::model::fix::Fix;
use crate::model::timeline::Lane;
use eframe::egui::{
    Align, Align2, Button, Color32, FontId, Frame, Id, Label, Layout, Margin, RichText, Sense,
    Stroke, Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};

pub fn sign(severity: Severity) -> &'static str {
    match severity {
        Severity::Tip => glyph::TIP,
        Severity::Warning | Severity::Serious => glyph::WARNING,
        Severity::Critical => glyph::ERROR,
    }
}

pub fn fill(p: &Palette) -> Color32 {
    p.raised.lerp_to_gamma(p.surface, 0.45)
}

/// Around the text of a card, and how far the text stands to the right of its icon.
const MARGIN: Margin = Margin::symmetric(16, 13);
const INDENT: f32 = 30.0;

/// Draws the card. Says whether its head was clicked, which opens or closes it.
pub fn card(
    ui: &mut Ui,
    shell: &mut Shell,
    f: &Finding,
    open: bool,
    last: &CheckUp,
    back: Color32,
) -> bool {
    let mut clicked = false;
    Frame::new().fill(back).corner_radius(10).inner_margin(MARGIN).show(ui, |ui| {
        ui.set_width(ui.available_width());
        clicked = head(ui, f, open, last.new.contains(&f.id));
        if open {
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                ui.add_space(INDENT);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    body(ui, shell, f, last);
                });
            });
        }
    });
    clicked
}

fn head(ui: &mut Ui, f: &Finding, open: bool, new: bool) -> bool {
    let p = Palette::of(ui.visuals());
    let shown = ui.scope(|ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (place, _) = ui.allocate_exact_size(vec2(INDENT, 20.0), Sense::hover());
            let at = pos2(place.left() + 9.0, place.center().y);
            glyph_at(ui.painter(), at, sign(f.severity), 18.0, color(Some(f.severity), p));
            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                let (place, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
                let arrow = if open { glyph::DOWN } else { glyph::RIGHT };
                glyph_at(ui.painter(), place.center(), arrow, 11.0, p.dim);
                let note = |ui: &mut Ui, text: &str, ink| {
                    ui.add_space(1.0);
                    ui.label(RichText::new(text).font(theme::small()).color(ink));
                };
                if ui.available_width() > 420.0 {
                    note(ui, f.area.name(), p.dim);
                }
                if new {
                    note(ui, "New", p.accent);
                }
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let title = RichText::new(&f.title).font(FontId::new(14.0, theme::bold()));
                    ui.add(Label::new(title).wrap().selectable(false));
                    let detail = RichText::new(&f.detail).color(p.dim);
                    ui.add(Label::new(detail).wrap().selectable(false));
                });
            });
        });
    });
    let r = ui.interact(shown.response.rect, Id::unique(("finding", &f.id)), Sense::click());
    let said = format!("{}: {}", f.severity.label(), f.title);
    r.widget_info(|| WidgetInfo::selected(Role::DisclosureTriangle, true, open, &said));
    if r.has_focus() {
        let ring = Stroke::new(1.0, p.accent);
        let place = r.rect.expand(5.0);
        ui.painter().rect_stroke(place, 6.0, ring, eframe::egui::StrokeKind::Outside);
    }
    r.clicked()
}

fn caption(ui: &mut Ui, text: &str) {
    let p = Palette::of(ui.visuals());
    ui.add_space(8.0);
    ui.label(RichText::new(text).font(FontId::new(theme::size::SMALL, theme::bold())).color(p.dim));
}

fn body(ui: &mut Ui, shell: &mut Shell, f: &Finding, last: &CheckUp) {
    let p = Palette::of(ui.visuals());
    if !f.clues.is_empty() {
        caption(ui, "Why");
        for clue in &f.clues {
            bullet(
                ui,
                |ui, at| {
                    ui.painter().circle_filled(at, 2.5, p.dim);
                },
                clue,
            );
        }
    }
    if f.id == "blue-screens" {
        ui.add_space(6.0);
        let lanes = [Lane::Crash, Lane::Program, Lane::Installed];
        timeline::strip(ui, &last.marks, &lanes, last.at);
    }
    if !f.evidence.is_empty() {
        caption(ui, "What was seen");
        for e in &f.evidence {
            evidence(ui, shell, e);
        }
    }
    if !f.steps.is_empty() {
        caption(ui, "What to do");
        for (i, step) in f.steps.iter().enumerate() {
            let number = (i + 1).to_string();
            bullet(
                ui,
                |ui, at| {
                    ui.painter().circle_filled(at, 8.5, p.accent.gamma_multiply(0.16));
                    let font = FontId::new(11.0, theme::bold());
                    ui.painter().text(at, Align2::CENTER_CENTER, &number, font, p.accent);
                },
                step,
            );
        }
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        for (i, fix) in f.fixes.iter().enumerate() {
            // The first one that does something is what most people should press.
            let main = i == 0 && !matches!(fix, Fix::Open(_));
            let label = fix.label();
            let r = if main { primary(ui, &label) } else { ui.button(&label) };
            if r.clicked() {
                shell.apply(fix);
            }
        }
        let quiet = Button::new(RichText::new("Ignore").color(p.dim)).frame_when_inactive(false);
        let r = ui.add(quiet).on_hover_text("Never mention this again. Settings can bring it back");
        if named(r, Role::Button, &format!("Ignore: {}", f.title)).clicked() {
            shell.ignore(f);
        }
    });
}

/// A paragraph with a sign in front of its first line.
fn bullet(ui: &mut Ui, draw: impl FnOnce(&mut Ui, eframe::egui::Pos2), text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (place, _) = ui.allocate_exact_size(vec2(17.0, 18.0), Sense::hover());
        draw(ui, place.center());
        ui.add(Label::new(text).wrap());
    });
}

fn evidence(ui: &mut Ui, shell: &mut Shell, e: &Evidence) {
    let p = Palette::of(ui.visuals());
    let top = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), top, Stroke::new(1.0, p.line));
    ui.add_space(2.0);
    ui.horizontal_top(|ui| {
        let label = (ui.available_width() * 0.34).clamp(110.0, 250.0);
        ui.allocate_ui_with_layout(vec2(label, 18.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_width(label);
            ui.add(Label::new(RichText::new(e.label.trim()).color(p.dim)).wrap());
        });
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            if let Some(fix) = &e.fix {
                let label = fix.label();
                let small = Button::new(RichText::new(&label).font(theme::small()).color(p.accent))
                    .frame_when_inactive(false)
                    .min_size(vec2(0.0, 20.0));
                let r = named(ui.add(small), Role::Button, &format!("{label} {}", e.label));
                if r.clicked() {
                    shell.apply(fix);
                }
            }
            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                ui.add(Label::new(&e.value).wrap().selectable(true));
            });
        });
    });
}

/// A quiet line with an icon, for something worth knowing that is no finding.
pub fn remark(ui: &mut Ui, sign: &str, ink: Color32, text: &str, add: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui.visuals());
    let edge = Margin::symmetric(16, 9);
    Frame::new().fill(ink.gamma_multiply(0.10)).corner_radius(10).inner_margin(edge).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                symbol(ui, sign, 16.0, ink);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    add(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(text).color(p.text)).wrap());
                    });
                });
            });
        },
    );
}
