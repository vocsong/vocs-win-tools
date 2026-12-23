//! What happened when: a dot for every day something happened, and the list below it.

use super::Shell;
use super::theme::{self, Palette, glyph};
use super::widgets::{empty, heading, line, named, segmented};
use crate::model::checkup::CheckUp;
use crate::model::timeline::{Lane, Mark, days_ago};
use crate::sys::{DAY, LocalTime};
use eframe::egui::{
    Align2, Button, Color32, Frame, Id, Margin, Rect, RichText, ScrollArea, Sense, Stroke, Ui,
    WidgetInfo, accesskit::Role, pos2, vec2,
};

pub struct Timeline {
    days: i64,
    /// Only this lane is listed.
    lane: Option<Lane>,
    /// Only this day is listed, counted back from the check-up.
    day: Option<i64>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self { days: 30, lane: None, day: None }
    }
}

const LABELS: f32 = 132.0;
const ROW: f32 = 30.0;
const AXIS: f32 = 24.0;

pub fn ink(lane: Lane, p: &Palette) -> Color32 {
    match lane {
        Lane::Crash => p.critical,
        Lane::Program => p.orange,
        Lane::Trouble => p.warning,
        Lane::Installed => p.blue,
        Lane::Restart => p.dim,
        Lane::Yours => p.violet,
    }
}

/// How large a dot is for so many things in a day.
fn size(count: usize) -> f32 {
    match count {
        0 => 0.0,
        1 => 3.5,
        2 => 4.5,
        3..=5 => 5.5,
        6..=20 => 7.0,
        _ => 8.5,
    }
}

/// What was asked for with a click.
enum Asked {
    Day(i64),
    Lane(Lane),
}

struct Chart<'a> {
    marks: &'a [Mark],
    lanes: &'a [Lane],
    now: i64,
    days: i64,
    lane: Option<Lane>,
    day: Option<i64>,
    /// Only to look at. Otherwise a click asks for more about a day or a lane.
    fixed: bool,
}

impl Chart<'_> {
    fn show(&self, ui: &mut Ui) -> Option<Asked> {
        let p = Palette::of(ui.visuals());
        let height = self.lanes.len() as f32 * ROW + AXIS;
        let (place, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let chart = Rect::from_min_max(pos2(place.left() + LABELS, place.top()), place.max);
        let each = chart.width() / self.days as f32;
        // By lane and by how many days ago.
        let mut counts = vec![0usize; self.lanes.len() * self.days as usize];
        for m in self.marks {
            let ago = days_ago(m.at, self.now);
            let lane = self.lanes.iter().position(|l| *l == m.lane);
            if let Some(lane) = lane.filter(|_| (0..self.days).contains(&ago)) {
                counts[lane * self.days as usize + ago as usize] += 1;
            }
        }
        let bottom = place.bottom() - AXIS;
        let x = |ago: i64| chart.right() - (ago as f32 + 0.5) * each;
        // Every week has a line. Its date only stands there if it does not run into the next.
        let every = (56.0 / (each * 7.0)).ceil() as i64;
        let mut asked = None;
        let (sense, role) = match self.fixed {
            true => (Sense::hover(), Role::Label),
            false => (Sense::click(), Role::Button),
        };
        for ago in 0..self.days {
            let column = Rect::from_min_max(
                pos2(x(ago) - each / 2.0, place.top()),
                pos2(x(ago) + each / 2.0, bottom),
            );
            let of_day = |lane: usize| counts[lane * self.days as usize + ago as usize];
            let some = (0..self.lanes.len()).any(|lane| of_day(lane) > 0);
            let date = LocalTime::from_filetime(self.now - ago * DAY);
            let monday = date.is_some_and(|d| (d.day_number() + 3).rem_euclid(7) == 0);
            if monday {
                ui.painter().vline(column.left(), column.y_range(), Stroke::new(1.0, p.grid));
                let text = date.map(|d| d.day()).unwrap_or_default();
                let text =
                    text.split(' ').map(|w| w.get(..3).unwrap_or(w)).collect::<Vec<_>>().join(" ");
                let at = pos2(column.left() + 4.0, bottom + AXIS / 2.0 + 2.0);
                if ago / 7 % every == 0 && column.left() + 44.0 < place.right() {
                    ui.painter().text(at, Align2::LEFT_CENTER, text, theme::small(), p.faint);
                }
            }
            if !some {
                continue;
            }
            let r = ui.interact(column, Id::unique(("day", self.fixed, ago)), sense);
            let on = self.day == Some(ago);
            if on || r.hovered() || r.has_focus() {
                let tint =
                    if on { p.accent.gamma_multiply(0.22) } else { p.text.gamma_multiply(0.07) };
                ui.painter().rect_filled(column, 4.0, tint);
            }
            let title = date.map(|d| d.day()).unwrap_or_default();
            let parts: Vec<String> = self
                .lanes
                .iter()
                .enumerate()
                .filter(|(i, _)| of_day(*i) > 0)
                .map(|(i, lane)| format!("{}: {}", lane.name(), of_day(i)))
                .collect();
            let said = format!("{title}, {}", parts.join(", "));
            r.widget_info(|| WidgetInfo::selected(role, true, on, &said));
            let r = r.on_hover_ui(|ui| self.day_in_short(ui, &title, ago, p));
            if r.clicked() {
                asked = Some(Asked::Day(ago));
            }
        }
        for (i, lane) in self.lanes.iter().enumerate() {
            let y = place.top() + (i as f32 + 0.5) * ROW;
            ui.painter().hline(chart.x_range(), y, Stroke::new(1.0, p.grid));
            let label =
                Rect::from_min_size(pos2(place.left(), y - 12.0), vec2(LABELS - 12.0, 24.0));
            let r = ui.interact(label, Id::unique(("lane", self.fixed, i)), sense);
            let on = self.lane == Some(*lane);
            r.widget_info(|| WidgetInfo::selected(role, true, on, lane.name()));
            if on || !self.fixed && (r.hovered() || r.has_focus()) {
                ui.painter().rect_filled(
                    label,
                    6.0,
                    p.text.gamma_multiply(if on { 0.10 } else { 0.05 }),
                );
            }
            ui.painter().circle_filled(pos2(label.left() + 10.0, y), 4.0, ink(*lane, p));
            let text = label.with_min_x(label.left() + 22.0);
            line(
                ui.painter(),
                text,
                lane.name(),
                theme::small(),
                if on { p.text } else { p.dim },
                false,
            );
            if r.clicked() {
                asked = Some(Asked::Lane(*lane));
            }
            for ago in 0..self.days {
                let count = counts[i * self.days as usize + ago as usize];
                if count > 0 {
                    let radius = size(count).min(each * 0.48).max(2.0);
                    ui.painter().circle_filled(pos2(x(ago), y), radius, ink(*lane, p));
                }
            }
        }
        asked
    }

    fn day_in_short(&self, ui: &mut Ui, title: &str, ago: i64, p: &Palette) {
        ui.label(RichText::new(title).font(theme::strong()));
        let of_day = |m: &&Mark| self.lanes.contains(&m.lane) && days_ago(m.at, self.now) == ago;
        let all: Vec<&Mark> = self.marks.iter().filter(of_day).collect();
        for m in all.iter().take(8) {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.5, ink(m.lane, p));
                let title: String = m.title.chars().take(60).collect();
                ui.label(title);
            });
        }
        if all.len() > 8 {
            ui.label(RichText::new(format!("and {} more", all.len() - 8)).color(p.dim));
        }
    }
}

/// A small chart of the last two months, for inside a finding.
pub fn strip(ui: &mut Ui, marks: &[Mark], lanes: &[Lane], now: i64) {
    let days = i64::from(crate::model::scan::DAYS);
    Chart { marks, lanes, now, days, lane: None, day: None, fixed: true }.show(ui);
}

impl Timeline {
    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let Some(last) = shell.doctor.last() else {
            let text = "After the first check-up this page shows what happened in the last weeks.";
            return empty(ui, glyph::TIMELINE, "Nothing has been checked yet", text);
        };
        let p = Palette::of(ui.visuals());
        Frame::new().inner_margin(Margin::symmetric(22, 18)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    let text =
                        "What happened, and what was new before it. Larger dots stand for more.";
                    heading(ui, "Timeline", text);
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let spans = [(30, "30 days", ""), (60, "60 days", "")];
                if segmented(ui, &mut self.days, &spans) {
                    self.day = None;
                }
                if self.lane.is_some() || self.day.is_some() {
                    let all = Button::new(RichText::new("Show everything").color(p.accent));
                    if ui.add(all.frame_when_inactive(false)).clicked() {
                        (self.lane, self.day) = (None, None);
                    }
                }
            });
            ui.add_space(8.0);
            let chart = Chart {
                marks: &last.marks,
                lanes: &Lane::ALL,
                now: last.at,
                days: self.days,
                lane: self.lane,
                day: self.day,
                fixed: false,
            };
            match chart.show(ui) {
                Some(Asked::Day(day)) => self.day = (self.day != Some(day)).then_some(day),
                Some(Asked::Lane(lane)) => self.lane = (self.lane != Some(lane)).then_some(lane),
                None => {}
            }
            ui.add_space(10.0);
            self.list(ui, &last, p);
        });
    }

    fn list(&self, ui: &mut Ui, last: &CheckUp, p: &Palette) {
        const LINE: f32 = 26.0;
        let wanted = |m: &&Mark| {
            let ago = days_ago(m.at, last.at);
            // What was done after the check-up belongs to its day.
            let ago = ago.max(0);
            ago < self.days
                && self.lane.is_none_or(|l| l == m.lane)
                && self.day.is_none_or(|d| d == ago)
        };
        let marks: Vec<&Mark> = last.marks.iter().rev().filter(wanted).collect();
        if marks.is_empty() {
            return empty(
                ui,
                glyph::OK,
                "Nothing happened",
                "Not in this time, and not of this kind.",
            );
        }
        ScrollArea::vertical().auto_shrink(false).show_rows(ui, LINE, marks.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for m in &marks[range] {
                let (place, r) =
                    ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::hover());
                let time = LocalTime::from_filetime(m.at).map(|t| t.short()).unwrap_or_default();
                let part = |from: f32, to: f32| {
                    Rect::from_min_max(
                        pos2(place.left() + from, place.top()),
                        pos2((place.left() + to).min(place.right()), place.bottom()),
                    )
                };
                line(ui.painter(), part(0.0, 96.0), time.trim(), theme::small(), p.dim, false);
                let dot = pos2(place.left() + 108.0, place.center().y);
                ui.painter().circle_filled(dot, 3.5, ink(m.lane, p));
                let end = line(
                    ui.painter(),
                    part(122.0, place.width()),
                    &m.title,
                    theme::body(),
                    p.text,
                    false,
                );
                let rest = place.with_min_x(end + 10.0);
                line(ui.painter(), rest, &m.detail, theme::body(), p.dim, false);
                let said = format!("{} {}: {} {}", time.trim(), m.lane.name(), m.title, m.detail);
                named(r, Role::ListItem, said.trim());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_things_make_larger_dots() {
        let sizes: Vec<f32> = [0, 1, 2, 4, 10, 100].into_iter().map(size).collect();
        assert!(sizes.windows(2).all(|w| w[0] < w[1]), "{sizes:?}");
    }
}
