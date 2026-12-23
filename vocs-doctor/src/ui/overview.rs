//! The first page: how the PC is, and what to do about it.

use super::chrome::color;
use super::findings::{self, fill, remark};
use super::theme::{self, Palette, glyph};
use super::widgets::{chip, empty, glyph_at, icon_button, line, named, page, primary};
use super::{Go, Shell};
use crate::model::checkup::{CheckUp, Tally, verdict};
use crate::model::finding::{Area, Finding, Outcome, Severity, join_some};
use crate::model::format::plural;
use crate::model::report::{self, Mask};
use crate::model::scan::Progress;
use crate::model::timeline::days_ago;
use crate::sys::{self, LocalTime, TICKS_PER_SEC, pick};
use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Id, Label, Layout, Painter, Pos2, Rect, RichText,
    Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

#[derive(Default)]
pub struct Overview {
    /// Only what belongs to this area is shown.
    area: Option<Area>,
    /// The findings that are open.
    open: HashSet<String>,
    /// Whether tips are shown. Until somebody decides, only if there is nothing else.
    tips: Option<bool>,
    /// The check-up whose worst finding was opened by itself.
    greeted: i64,
    /// The finding to scroll to.
    reveal: Option<String>,
    saving: Option<Receiver<Result<String, String>>>,
}

pub fn area_glyph(area: Area) -> &'static str {
    match area {
        Area::Stability => glyph::STABILITY,
        Area::Drivers => glyph::DRIVERS,
        Area::Security => glyph::SHIELD,
        Area::Performance => glyph::SPEED,
        Area::Storage => glyph::STORAGE,
        Area::Network => glyph::NETWORK,
        Area::Windows => glyph::WINDOWS,
    }
}

impl Overview {
    /// Shows this finding, opened.
    pub fn reveal(&mut self, id: &str) {
        (self.area, self.tips) = (None, Some(true));
        self.open.insert(id.to_owned());
        self.reveal = Some(id.to_owned());
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        self.saved(shell);
        let last = shell.doctor.last();
        let progress = shell.doctor.progress();
        let all = shell.findings();
        self.greet(last.as_deref(), &all);
        page(ui, 1040.0, |ui| {
            self.header(ui, shell, last.as_deref(), progress.as_ref(), &all);
            ui.add_space(14.0);
            self.areas(ui, shell, last.as_deref(), progress.is_some());
            ui.add_space(8.0);
            match last {
                Some(last) => self.results(ui, shell, &last, &all),
                None if progress.is_some() => reading(ui, progress.as_ref()),
                None => empty(
                    ui,
                    glyph::HEALTH,
                    "Nothing has been checked yet",
                    "A check-up takes a few seconds. It only looks, and changes nothing.",
                ),
            }
        });
    }

    /// Opens the worst finding of a new check-up, so that nobody has to look for it.
    fn greet(&mut self, last: Option<&CheckUp>, all: &[Finding]) {
        let at = last.map_or(0, |l| l.at);
        if at != self.greeted {
            self.greeted = at;
            if self.open.is_empty()
                && let Some(worst) = all.first().filter(|f| f.is_problem())
            {
                self.open.insert(worst.id.clone());
            }
        }
    }

    fn header(
        &mut self,
        ui: &mut Ui,
        shell: &mut Shell,
        last: Option<&CheckUp>,
        progress: Option<&Progress>,
        all: &[Finding],
    ) {
        let p = Palette::of(ui.visuals());
        ui.horizontal(|ui| {
            let (place, r) = ui.allocate_exact_size(vec2(60.0, 60.0), Sense::hover());
            ring(ui, place, last.is_some(), progress, all, p);
            let said = progress.map_or_else(
                || last.map_or_else(|| "Not checked".into(), |c| verdict(c, all)),
                |g| format!("{} of {}", g.done, g.all),
            );
            r.widget_info(|| WidgetInfo::labeled(Role::Meter, true, &said));
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(last) = last {
                    self.share(ui, shell, last, all);
                }
                ui.add_enabled_ui(progress.is_none(), |ui| {
                    let label = if last.is_some() { "Check again" } else { "Check this PC" };
                    if primary(ui, label).on_hover_text("F5").clicked() {
                        shell.doctor.check();
                    }
                });
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let title = match (last, progress) {
                        (None, Some(_)) => "Having a look".to_owned(),
                        (None, None) => "Hello".into(),
                        (Some(c), _) => verdict(c, all),
                    };
                    ui.add(
                        Label::new(RichText::new(title).font(FontId::new(22.0, theme::bold())))
                            .wrap(),
                    );
                    let below = match (progress, last) {
                        (Some(g), _) => doing(g),
                        (None, Some(last)) => {
                            // So that "just now" does not stay forever.
                            ui.ctx().request_repaint_after(Duration::from_secs(30));
                            format!(
                                "{}. {} in {:.1} s",
                                ago(last.at, sys::now()),
                                plural(last.checked.len(), "check", "checks"),
                                last.took_ms as f32 / 1000.0
                            )
                        }
                        (None, None) => "This app looks at everything Windows will tell.".into(),
                    };
                    ui.add(Label::new(RichText::new(below).color(p.dim)).truncate());
                });
            });
        });
    }

    fn share(&mut self, ui: &mut Ui, shell: &mut Shell, last: &CheckUp, all: &[Finding]) {
        let r = icon_button(ui, glyph::SHARE, "Share the result");
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(260.0);
            let copy = ui.button("Copy as text").on_hover_text(
                "To ask somebody, or an AI. Names of people, PCs and networks are taken out",
            );
            if copy.clicked() {
                ui.ctx().copy_text(report::text(last, all, &Mask::of_this_pc()));
                shell.notes.good("Copied, without names of people, PCs and networks.");
            }
            if ui.button("Save as a web page…").clicked() {
                self.save(ui.ctx(), report::html(last, all, &Mask::of_this_pc()));
            }
        });
    }

    fn save(&mut self, ctx: &egui::Context, page: String) {
        let (send, receive) = channel();
        self.saving = Some(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let Some(path) = pick::save("Check-up.html", "Web page", "html") else { return };
            let result = match std::fs::write(&path, page) {
                Ok(()) => Ok(format!("Saved as {}", path.display())),
                Err(e) => Err(format!("It could not be saved: {e}")),
            };
            let _ = send.send(result);
            ctx.request_repaint();
        });
    }

    fn saved(&mut self, shell: &mut Shell) {
        match self.saving.as_ref().and_then(|r| r.try_recv().ok()) {
            Some(Ok(text)) => shell.notes.good(text),
            Some(Err(text)) => shell.notes.problem(text),
            None => return,
        }
        self.saving = None;
    }

    fn areas(&mut self, ui: &mut Ui, shell: &Shell, last: Option<&CheckUp>, checking: bool) {
        const GAP: f32 = 8.0;
        const HEIGHT: f32 = 62.0;
        let width = ui.available_width();
        let columns = match width {
            w if w >= 760.0 => 7,
            w if w >= 440.0 => 4,
            _ => 2,
        };
        let rows = Area::ALL.len().div_ceil(columns);
        let each = (width - GAP * (columns - 1) as f32) / columns as f32;
        let height = rows as f32 * (HEIGHT + GAP) - GAP;
        let (place, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        for (i, area) in Area::ALL.into_iter().enumerate() {
            let at =
                vec2((i % columns) as f32 * (each + GAP), (i / columns) as f32 * (HEIGHT + GAP));
            let rect = Rect::from_min_size(place.min + at, vec2(each, HEIGHT));
            let tally = last.map(|l| l.tally(area, |f| shell.config.ignores(f)));
            if tile(ui, rect, area, tally, self.area == Some(area), checking) {
                self.area = if self.area == Some(area) { None } else { Some(area) };
            }
        }
    }

    fn results(&mut self, ui: &mut Ui, shell: &mut Shell, last: &CheckUp, all: &[Finding]) {
        let p = Palette::of(ui.visuals());
        ui.spacing_mut().item_spacing.y = 8.0;
        let hidden = last.need_admin();
        if hidden > 0 && !sys::is_elevated() && self.area.is_none() {
            let text = format!(
                "{} and the crash dumps can only be read as administrator.",
                plural(hidden, "check", "checks")
            );
            remark(ui, glyph::SHIELD, p.accent, &text, |ui| {
                if ui.button("Check as administrator").clicked() {
                    shell.go = Some(Go::Administrator);
                }
            });
        }
        if !last.gone.is_empty() && self.area.is_none() {
            let since = ago(last.before, sys::now()).replacen("Checked ", "", 1);
            let gone: Vec<String> = last.gone.iter().map(|t| format!("“{t}”")).collect();
            let text = format!("Solved since the check-up {since}: {}", join_some(&gone, 3));
            remark(ui, glyph::OK, p.good, &text, |_| {});
        }
        let here = |f: &&Finding| self.area.is_none_or(|a| a == f.area);
        let (problems, tips): (Vec<&Finding>, Vec<&Finding>) =
            all.iter().filter(here).partition(|f| f.is_problem());
        let mut toggled = None;
        let reveal = self.reveal.take();
        let mut draw = |ui: &mut Ui, f: &Finding, open: &HashSet<String>| {
            let top = ui.cursor().top();
            if findings::card(ui, shell, f, open.contains(&f.id), last, fill(p)) {
                toggled = Some(f.id.clone());
            }
            if reveal.as_ref() == Some(&f.id) {
                let place = Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
                ui.scroll_to_rect(place, Some(Align::TOP));
            }
        };
        for f in &problems {
            draw(ui, f, &self.open);
        }
        if !tips.is_empty() {
            let shown = self.tips.unwrap_or(problems.is_empty() || self.area.is_some());
            let name = plural(tips.len(), "tip", "tips");
            if fold(ui, &name, shown) {
                self.tips = Some(!shown);
            }
            if shown {
                for f in &tips {
                    draw(ui, f, &self.open);
                }
            }
        }
        if let Some(id) = toggled
            && !self.open.remove(&id)
        {
            self.open.insert(id);
        }
        if let Some(area) = self.area {
            rest(ui, last, area);
        } else if all.is_empty() && last.incomplete() {
            ui.label("No problems found in the completed checks. See All checks for what could not be read.");
        } else if all.is_empty() {
            empty(
                ui,
                glyph::OK,
                "Everything looks fine",
                "No problems found. The page All checks says what was looked at.",
            );
        }
    }
}

/// What was fine in an area, below what was not.
fn rest(ui: &mut Ui, last: &CheckUp, area: Area) {
    let p = Palette::of(ui.visuals());
    let fine: Vec<(&str, &str)> = last
        .checked
        .iter()
        .filter(|c| c.area == area)
        .filter_map(|c| match &c.outcome {
            Outcome::Fine(text) => Some((c.name.as_str(), text.as_str())),
            _ => None,
        })
        .collect();
    if fine.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Fine").font(theme::strong()).color(p.dim));
    for (name, text) in fine {
        super::everything::row(ui, glyph::CHECK, p.good, name, text);
    }
}

/// `Checked just now`, `Checked 5 minutes ago`, `Checked yesterday at 14:03`.
fn ago(at: i64, now: i64) -> String {
    let minutes = (now - at) / (60 * TICKS_PER_SEC);
    let Some(time) = LocalTime::from_filetime(at) else { return "Checked".into() };
    match (minutes, days_ago(at, now)) {
        (..1, _) => "Checked just now".into(),
        (1, _) => "Checked a minute ago".into(),
        (n @ ..60, _) => format!("Checked {n} minutes ago"),
        (_, 0) => format!("Checked today at {}", time.clock()),
        (_, 1) => format!("Checked yesterday at {}", time.clock()),
        _ => format!("Checked on {} at {}", time.day(), time.clock()),
    }
}

/// What is still being read, while there is nothing else to show. It gets shorter and shorter.
fn reading(ui: &mut Ui, progress: Option<&Progress>) {
    let p = Palette::of(ui.visuals());
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for what in progress.iter().flat_map(|g| &g.waiting_for) {
            chip(ui, what, None, p.dim, p.line);
        }
    });
}

fn doing(g: &Progress) -> String {
    match g.waiting_for.last() {
        None => "Putting it together…".into(),
        Some(what) => format!("Reading {what}…"),
    }
}

/// A line that shows or hides what follows. Says whether it was clicked.
fn fold(ui: &mut Ui, name: &str, open: bool) -> bool {
    let p = Palette::of(ui.visuals());
    let arrow = if open { glyph::DOWN } else { glyph::RIGHT };
    ui.add_space(2.0);
    let text = RichText::new(name).font(theme::strong()).color(p.dim);
    let sign = super::widgets::icon(arrow).size(10.0).color(p.dim);
    let r = ui.add(Button::new((sign, text)).frame_when_inactive(false));
    let r = named(r, Role::DisclosureTriangle, name);
    r.clicked()
}

/// The sign for how the PC is, or how far the check is.
fn ring(
    ui: &Ui,
    place: Rect,
    known: bool,
    progress: Option<&Progress>,
    all: &[Finding],
    p: &Palette,
) {
    let (center, radius) = (place.center(), 26.0);
    let painter = ui.painter();
    if let Some(g) = progress {
        painter.circle_stroke(center, radius, Stroke::new(5.0, p.text.gamma_multiply(0.09)));
        let share = if g.all == 0 { 0.0 } else { g.done as f32 / g.all as f32 };
        let share = ui.ctx().animate_value_with_time(Id::unique("ring"), share, 0.25);
        arc(painter, center, radius, share, Stroke::new(5.0, p.accent));
        let text = format!("{:.0}%", share * 100.0);
        painter.text(center, Align2::CENTER_CENTER, text, theme::strong(), p.text);
        return;
    }
    let worst = all.first().map(|f| f.severity).filter(|_| known);
    let (ink, sign) = match worst {
        _ if !known => (p.axis, glyph::HEALTH),
        None => (p.good, glyph::CHECK),
        Some(Severity::Tip) => (p.good, glyph::CHECK),
        Some(s) => (color(Some(s), p), findings::sign(s)),
    };
    painter.circle_filled(center, radius + 2.0, ink.gamma_multiply(0.14));
    painter.circle_stroke(center, radius, Stroke::new(2.5, ink));
    glyph_at(painter, center, sign, 24.0, ink);
}

/// A part of a circle, clockwise from the top.
fn arc(painter: &Painter, center: Pos2, radius: f32, share: f32, stroke: Stroke) {
    if share <= 0.0 {
        return;
    }
    let turn = std::f32::consts::TAU * share.min(1.0);
    let steps = (share * 72.0).ceil().max(2.0) as usize;
    let at = |i: usize| {
        let angle = turn * i as f32 / steps as f32 - std::f32::consts::FRAC_PI_2;
        center + radius * vec2(angle.cos(), angle.sin())
    };
    let points: Vec<Pos2> = (0..=steps).map(at).collect();
    // Round ends.
    for end in [points[0], points[steps]] {
        painter.circle_filled(end, stroke.width / 2.0, stroke.color);
    }
    painter.line(points, stroke);
}

fn tile(ui: &Ui, rect: Rect, area: Area, tally: Option<Tally>, on: bool, checking: bool) -> bool {
    let p = Palette::of(ui.visuals());
    let r = ui.interact(rect, Id::unique(("area", area)), Sense::click());
    let (text, ink) = match tally {
        None if checking => ("Checking…".to_owned(), p.dim),
        None => ("Not checked".into(), p.dim),
        Some(t) if t.problems > 0 => (plural(t.problems, "problem", "problems"), color(t.worst, p)),
        Some(t) if t.tips > 0 => (plural(t.tips, "tip", "tips"), p.accent),
        Some(t) if t.unknown > 0 => (format!("{} unknown", t.unknown), p.dim),
        Some(_) => ("Fine".into(), p.good),
    };
    let said = format!("{}, {text}", area.name());
    r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &said));
    let back = if on { p.selected } else { fill(p) };
    let back = if r.hovered() && !on { back.lerp_to_gamma(p.text, 0.04) } else { back };
    ui.painter().rect_filled(rect, 10.0, back);
    if on || r.has_focus() {
        ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0, p.accent), StrokeKind::Inside);
    }
    let inner = rect.shrink2(vec2(12.0, 0.0));
    let first =
        Rect::from_min_size(pos2(inner.left(), rect.top() + 10.0), vec2(inner.width(), 20.0));
    glyph_at(
        ui.painter(),
        pos2(first.left() + 7.0, first.center().y),
        area_glyph(area),
        14.0,
        p.dim,
    );
    line(
        ui.painter(),
        first.with_min_x(first.left() + 22.0),
        area.name(),
        theme::strong(),
        p.text,
        false,
    );
    let second = first.translate(vec2(0.0, 22.0));
    let dot: Color32 = if tally.is_some() { ink } else { Color32::TRANSPARENT };
    ui.painter().circle_filled(pos2(second.left() + 7.0, second.center().y), 3.5, dot);
    let ink = if tally.is_some_and(|t| t.problems > 0) { p.text } else { p.dim };
    line(ui.painter(), second.with_min_x(second.left() + 22.0), &text, theme::small(), ink, false);
    r.on_hover_text("Show only this").clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::from_local;

    #[test]
    fn times_in_words() {
        let now = from_local(2026, 12, 23, 15, 0).unwrap();
        let at = |d, h, m| ago(from_local(2026, 12, d, h, m).unwrap(), now);
        assert_eq!(at(23, 15, 0), "Checked just now");
        assert_eq!(at(23, 14, 59), "Checked a minute ago");
        assert_eq!(at(23, 14, 20), "Checked 40 minutes ago");
        assert_eq!(at(23, 9, 5), "Checked today at 09:05");
        assert_eq!(at(22, 23, 59), "Checked yesterday at 23:59");
        assert_eq!(at(3, 8, 0), "Checked on 3 December at 08:00");
    }
}
