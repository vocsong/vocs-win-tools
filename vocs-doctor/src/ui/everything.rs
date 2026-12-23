//! Every check there is and what it came to, also where nothing was found.

use super::chrome::color;
use super::findings::sign;
use super::overview::area_glyph;
use super::theme::{self, Palette, glyph};
use super::widgets::{empty, glyph_at, heading, named, search_box, segmented, symbol};
use super::{Go, Shell};
use crate::model::checks::Checked;
use crate::model::checkup::CheckUp;
use crate::model::finding::{Area, Finding, Outcome};
use eframe::egui::{
    Align, Color32, CursorIcon, Frame, Id, Label, Layout, Margin, RichText, ScrollArea, Sense,
    Stroke, Ui, accesskit::Role, vec2,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Wanted {
    #[default]
    All,
    Found,
    /// Those that could not say anything.
    Silent,
}

impl Wanted {
    fn fits(self, outcome: &Outcome) -> bool {
        match self {
            Self::All => true,
            Self::Found => matches!(outcome, Outcome::Found(_)),
            Self::Silent => matches!(outcome, Outcome::NeedsAdmin | Outcome::Unknown(_)),
        }
    }
}

#[derive(Default)]
pub struct Everything {
    search: String,
    wanted: Wanted,
}

/// Everything that can be searched for in a check.
fn words(c: &Checked) -> String {
    let more = match &c.outcome {
        Outcome::Fine(text) | Outcome::Unknown(text) => text.clone(),
        Outcome::NeedsAdmin => String::new(),
        Outcome::Found(all) => all.iter().map(|f| f.title.as_str()).collect::<Vec<_>>().join(" "),
    };
    format!("{} {} {more}", c.area.name(), c.name).to_lowercase()
}

impl Everything {
    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let Some(last) = shell.doctor.last() else {
            let text = "After the first check-up this page lists everything that was looked at.";
            return empty(ui, glyph::CHECKS, "Nothing has been checked yet", text);
        };
        Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            heading(ui, "All checks", "What was looked at, and what came out of it.");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let id = Id::unique("search checks");
                search_box(ui, id, &mut self.search, "Search the checks", 220.0);
                let label = |name: &str, wanted: Wanted| {
                    let count = last.checked.iter().filter(|c| wanted.fits(&c.outcome)).count();
                    format!("{name}  {count}")
                };
                let labels = [
                    (Wanted::All, label("All", Wanted::All)),
                    (Wanted::Found, label("Found something", Wanted::Found)),
                    (Wanted::Silent, label("Could not tell", Wanted::Silent)),
                ];
                let options = labels.each_ref().map(|(w, text)| (*w, text.as_str(), ""));
                segmented(ui, &mut self.wanted, &options);
            });
            ui.add_space(6.0);
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.list(ui, shell, &last));
        });
    }

    fn list(&self, ui: &mut Ui, shell: &mut Shell, last: &CheckUp) {
        let p = Palette::of(ui.visuals());
        let search = self.search.trim().to_lowercase();
        let fits = |c: &&Checked| {
            let text = words(c);
            self.wanted.fits(&c.outcome) && search.split_whitespace().all(|w| text.contains(w))
        };
        let mut any = false;
        for area in Area::ALL {
            let checks: Vec<&Checked> =
                last.checked.iter().filter(|c| c.area == area).filter(fits).collect();
            if checks.is_empty() {
                continue;
            }
            any = true;
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                symbol(ui, area_glyph(area), 14.0, p.dim);
                ui.label(RichText::new(area.name()).font(theme::strong()));
            });
            for c in checks {
                self.check(ui, shell, c, p);
            }
        }
        if !any {
            empty(ui, glyph::SEARCH, "No check fits", "Try another word, or show all of them.");
        }
    }

    fn check(&self, ui: &mut Ui, shell: &mut Shell, c: &Checked, p: &Palette) {
        match &c.outcome {
            Outcome::Fine(text) => row(ui, glyph::CHECK, p.good, &c.name, text),
            Outcome::Unknown(text) => row(ui, glyph::UNKNOWN, p.faint, &c.name, text),
            Outcome::NeedsAdmin => {
                let text = "Only an administrator can see this.";
                row(ui, glyph::SHIELD, p.accent, &c.name, text);
            }
            Outcome::Found(all) => {
                for (i, f) in all.iter().enumerate() {
                    // The name stands there once, however much was found.
                    let name = if i == 0 { &c.name } else { "" };
                    let ink = color(Some(f.severity), p);
                    line(ui, sign(f.severity), ink, name, |ui| found(ui, shell, f, p));
                }
            }
        }
    }
}

/// The title of a finding, which leads to it.
fn found(ui: &mut Ui, shell: &mut Shell, f: &Finding, p: &Palette) {
    if shell.config.ignores(&f.id) {
        let text = format!("{} (ignored)", f.title);
        ui.add(Label::new(RichText::new(text).color(p.dim)).wrap());
        return;
    }
    let r = ui.add(Label::new(&f.title).wrap().sense(Sense::click()));
    if r.hovered() || r.has_focus() {
        let below = r.rect.bottom() - 1.0;
        ui.painter().hline(r.rect.x_range(), below, Stroke::new(1.0, p.dim));
    }
    let r = named(r, Role::Link, &f.title).on_hover_cursor(CursorIcon::PointingHand);
    if r.on_hover_text("Show this finding").clicked() {
        shell.go = Some(Go::Finding(f.id.clone()));
    }
}

/// A check with a sign in front of it and what it said behind it.
pub fn row(ui: &mut Ui, glyph: &str, ink: Color32, name: &str, text: &str) {
    let p = Palette::of(ui.visuals());
    line(ui, glyph, ink, name, |ui| {
        ui.add(Label::new(RichText::new(text).color(p.dim)).wrap());
    });
}

fn line(ui: &mut Ui, glyph: &str, ink: Color32, name: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (place, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        glyph_at(ui.painter(), place.center(), glyph, 13.0, ink);
        let width = (ui.available_width() * 0.36).clamp(120.0, 290.0);
        ui.allocate_ui_with_layout(vec2(width, 18.0), Layout::top_down(Align::LEFT), |ui| {
            ui.set_width(width);
            ui.add(Label::new(name).wrap());
        });
        ui.vertical(|ui| add(ui));
    });
}
