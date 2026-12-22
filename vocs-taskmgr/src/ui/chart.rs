//! Live charts. Pointing at one shows the values at that moment and who was busy then.

use super::theme::{self, Palette};
use crate::model::format::{bits, bytes};
use crate::model::history::{History, Metric, Point};
use crate::sys::LocalTime;
use crate::sys::process::ProcKey;
use eframe::egui::{
    self, Align2, Color32, Mesh, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind,
    Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::time::{Duration, Instant};

pub type Value<'a> = Box<dyn Fn(&Point) -> f32 + 'a>;

pub struct Series<'a> {
    pub name: &'a str,
    pub color: Color32,
    pub value: Value<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unit {
    Percent,
    /// Bytes per second.
    Bytes,
    /// Bytes per second, shown as bits because that is how network speed is sold.
    Bits,
}

impl Unit {
    pub fn format(self, v: f32) -> String {
        match self {
            Self::Percent if v < 10.0 => format!("{v:.1}%"),
            Self::Percent => format!("{v:.0}%"),
            Self::Bytes => format!("{}/s", bytes(v.max(0.0) as u64)),
            Self::Bits => bits(v as f64 * 8.0),
        }
    }

    /// A round number at or above `max`, so the axis has labels people can read.
    fn ceiling(self, max: f32) -> f32 {
        match self {
            Self::Percent => 100.0,
            Self::Bytes => round_up(max.max(100.0 * 1024.0) as f64, 1024.0) as f32,
            Self::Bits => (round_up((max as f64 * 8.0).max(1e6), 1000.0) / 8.0) as f32,
        }
    }
}

/// The next 1, 2, 4 or 5 followed by zeros, counted in units of `base`.
fn round_up(value: f64, base: f64) -> f64 {
    let mut unit = 1.0;
    while value > unit * 1000.0 {
        unit *= base;
    }
    for step in [1.0, 2.0, 4.0, 10.0, 20.0, 40.0, 100.0, 200.0, 400.0, 1000.0] {
        if value <= step * unit {
            return step * unit;
        }
    }
    1000.0 * unit
}

/// Which moment the pointer is on, shared so every chart marks the same time.
#[derive(Default)]
pub struct Cursor {
    pub at: Option<Instant>,
    next: Option<Instant>,
}

impl Cursor {
    /// Call once per frame, before drawing any chart.
    pub fn begin(&mut self) {
        self.at = self.next.take();
    }
}

pub struct Chart<'a> {
    pub height: f32,
    pub span: Duration,
    pub unit: Unit,
    pub series: Vec<Series<'a>>,
    /// Lists the busiest processes of that moment in the tooltip.
    pub metric: Option<Metric>,
}

/// Points this far apart (in typical steps) mean the PC slept or sampling was paused.
const GAP: f32 = 6.0;

impl Chart<'_> {
    /// Returns the process that was busiest at the moment that was clicked.
    pub fn show(self, ui: &mut Ui, history: &History, cursor: &mut Cursor) -> Option<ProcKey> {
        let p = Palette::of(ui.visuals());
        let (rect, r) =
            ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::click());
        let points: Vec<&Point> = history.recent(self.span).collect();
        let now = points.last().map_or_else(Instant::now, |p| p.when);
        let top = points
            .iter()
            .flat_map(|x| self.series.iter().map(|s| (s.value)(x)))
            .fold(0.0, f32::max);
        let top = self.unit.ceiling(top);
        let summary = self.summary(&points);
        r.widget_info(|| WidgetInfo::labeled(Role::Image, true, &summary));
        if !ui.is_rect_visible(rect) {
            return None;
        }

        let painter = ui.painter_at(rect);
        let plot = plot_of(rect);
        grid(&painter, plot, p);
        if let Some(last) = points.last() {
            clock(&painter, plot, rect.bottom(), self.span, last.at, p);
        }
        let x_of = |when: Instant| {
            let ago = now.saturating_duration_since(when).as_secs_f32();
            plot.right() - ago / self.span.as_secs_f32() * plot.width()
        };
        let y_of = |v: f32| plot.bottom() - (v / top).clamp(0.0, 1.0) * (plot.height() - 1.0);
        for s in &self.series {
            for run in runs(&points, plot.width() as usize) {
                let path: Vec<Pos2> =
                    run.iter().map(|b| pos2(x_of(b.when), y_of(peak(b, &s.value)))).collect();
                area(&painter, &path, plot.bottom(), s.color);
                painter.add(Shape::line(path, Stroke::new(1.6, s.color)));
            }
        }
        labels(&painter, plot, self.unit, top, p);

        if let Some(pointer) = r.hover_pos().filter(|_| r.contains_pointer()) {
            let ago = (plot.right() - pointer.x) / plot.width() * self.span.as_secs_f32();
            cursor.next = now.checked_sub(Duration::from_secs_f32(ago.max(0.0)));
        }
        let marked = cursor.at.and_then(|t| nearest(&points, t, self.span / 20));
        if let Some(point) = marked {
            let x = x_of(point.when);
            painter.vline(x, plot.y_range(), Stroke::new(1.0, p.dim));
            for s in &self.series {
                let at = pos2(x, y_of((s.value)(point)));
                painter.circle(at, 3.5, s.color, Stroke::new(1.5, p.surface));
            }
            if r.contains_pointer() {
                let clicked = r.clicked();
                r.on_hover_ui_at_pointer(|ui| self.tooltip(ui, point, p));
                if clicked {
                    return point.top(self.metric?).first().map(|t| t.key);
                }
            }
        }
        None
    }

    fn summary(&self, points: &[&Point]) -> String {
        let Some(last) = points.last() else { return "No data yet".into() };
        let parts: Vec<String> = self
            .series
            .iter()
            .map(|s| format!("{} {}", s.name, self.unit.format((s.value)(last))))
            .collect();
        parts.join(", ")
    }

    fn tooltip(&self, ui: &mut Ui, point: &Point, p: &Palette) {
        ui.set_max_width(280.0);
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.spacing_mut().interact_size.y = 17.0;
        let clock = LocalTime::from_filetime(point.at).map(|t| t.clock()).unwrap_or_default();
        ui.label(RichText::new(clock).color(p.dim));
        for s in &self.series {
            key(ui, s.color, s.name, &self.unit.format((s.value)(point)), p);
        }
        let Some(metric) = self.metric else { return };
        let top = point.top(metric);
        if top.is_empty() {
            return;
        }
        ui.add_space(5.0);
        ui.label(RichText::new("Busiest then").color(p.dim));
        for t in top {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(&*t.name);
                if t.count > 1 {
                    ui.label(RichText::new(format!("×{}", t.count)).color(p.dim));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(metric_text(metric, t.value));
                });
            });
        }
        ui.add_space(5.0);
        ui.label(RichText::new("Click to show the first one").font(theme::small()).color(p.faint));
    }
}

/// The part of a chart that holds the lines, above the clock times.
fn plot_of(rect: Rect) -> Rect {
    rect.with_max_y(rect.bottom() - 16.0)
}

/// Load of every processor over time: one row each, brighter where it was busier.
pub fn core_map(
    ui: &mut Ui,
    history: &History,
    span: Duration,
    height: f32,
    names: &[String],
    cursor: &mut Cursor,
) {
    let p = Palette::of(ui.visuals());
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Load of each processor over time"));
    let points: Vec<&Point> = history.recent(span).collect();
    let (Some(last), true) = (points.last(), ui.is_rect_visible(rect)) else { return };
    let rows = last.cores.len().max(1);
    let painter = ui.painter_at(rect);
    let plot = plot_of(rect).with_min_x(rect.left() + 30.0);
    let row = plot.height() / rows as f32;
    let x_of = |when: Instant| {
        let ago = last.when.saturating_duration_since(when).as_secs_f32();
        plot.right() - ago / span.as_secs_f32() * plot.width()
    };
    let mut mesh = Mesh::default();
    for run in runs(&points, (plot.width() / 3.0) as usize) {
        for pair in run.windows(2) {
            let (left, right) = (x_of(pair[0].when), x_of(pair[1].when));
            for core in 0..rows {
                let loads = pair[1].points.iter().filter_map(|x| x.cores.get(core));
                let load = loads.copied().max().unwrap_or(0) as f32 / 100.0;
                let top = plot.top() + core as f32 * row;
                let cell = Rect::from_x_y_ranges(left..=right, top..=top + row - 0.5);
                mesh.add_colored_rect(cell, p.page.lerp_to_gamma(p.cpu, load));
            }
        }
    }
    painter.rect_filled(plot, 0.0, p.page);
    painter.add(Shape::mesh(mesh));
    // As many names as fit without touching.
    let every = (13.0 / row).ceil().max(1.0) as usize;
    for (i, name) in names.iter().enumerate().take(rows).step_by(every) {
        let at = pos2(plot.left() - 5.0, plot.top() + (i as f32 + 0.5) * row);
        painter.text(at, Align2::RIGHT_CENTER, name, egui::FontId::proportional(10.0), p.dim);
    }
    clock(&painter, plot, rect.bottom(), span, last.at, p);

    let hover = r.hover_pos().filter(|at| plot.contains(*at));
    if let Some(pointer) = hover {
        let ago = (plot.right() - pointer.x) / plot.width() * span.as_secs_f32();
        cursor.next = last.when.checked_sub(Duration::from_secs_f32(ago.max(0.0)));
    }
    let Some(point) = cursor.at.and_then(|t| nearest(&points, t, span / 20)) else { return };
    painter.vline(x_of(point.when), plot.y_range(), Stroke::new(1.0, p.dim));
    let Some(pointer) = hover else { return };
    let core = (((pointer.y - plot.top()) / row) as usize).min(rows - 1);
    let load = point.cores.get(core).copied().unwrap_or(0);
    r.on_hover_ui_at_pointer(|ui| {
        let time = LocalTime::from_filetime(point.at).map(|t| t.clock()).unwrap_or_default();
        ui.label(RichText::new(time).color(p.dim));
        let name = names.get(core).map_or("", |n| n);
        ui.label(format!("{name}: {load}%"));
    });
}

pub fn metric_text(metric: Metric, v: f32) -> String {
    match metric {
        Metric::Cpu | Metric::Gpu => Unit::Percent.format(v),
        Metric::Memory => bytes(v as u64),
        Metric::Disk => Unit::Bytes.format(v),
        Metric::Network => Unit::Bits.format(v),
    }
}

/// A coloured line, the name and the value.
fn key(ui: &mut Ui, color: Color32, name: &str, value: &str, p: &Palette) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(2.0, color));
        ui.label(RichText::new(name).color(p.dim));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(value);
        });
    });
}

/// Names the lines of a chart that has more than one.
pub fn legend(ui: &mut Ui, series: &[(&str, Color32)]) {
    let p = Palette::of(ui.visuals());
    for (name, color) in series {
        let (r, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
        ui.painter().hline(r.x_range(), r.center().y, Stroke::new(2.0, *color));
        ui.label(RichText::new(*name).font(theme::small()).color(p.dim));
    }
}

/// Points that fall on the same pixel, joined so that a short spike is never lost.
struct Bucket<'a> {
    when: Instant,
    points: &'a [&'a Point],
}

fn peak(b: &Bucket<'_>, value: &Value<'_>) -> f32 {
    b.points.iter().map(|p| value(p)).fold(0.0, f32::max)
}

/// Splits at gaps, and thins out to about one point per pixel. Which points go together depends
/// only on when they were taken, so a curve moves along without wobbling.
fn runs<'a>(points: &'a [&'a Point], pixels: usize) -> Vec<Vec<Bucket<'a>>> {
    if points.len() < 2 {
        return Vec::new();
    }
    let mut steps: Vec<Duration> = points.windows(2).map(|w| w[1].when - w[0].when).collect();
    steps.sort_unstable();
    let limit = (steps[steps.len() / 2].as_secs_f32() * GAP).max(3.0);
    let size = points.len().div_ceil(pixels.max(50)) as u64;
    let mut out: Vec<Vec<Bucket<'_>>> = vec![Vec::new()];
    let mut start = 0;
    for i in 1..=points.len() {
        let gap = i < points.len() && (points[i].when - points[i - 1].when).as_secs_f32() > limit;
        let full = i < points.len() && points[i].n / size != points[i - 1].n / size;
        if i == points.len() || gap || full {
            let bucket = &points[start..i];
            if let Some(run) = out.last_mut() {
                run.push(Bucket { when: bucket[bucket.len() - 1].when, points: bucket });
            }
            start = i;
        }
        if gap {
            out.push(Vec::new());
        }
    }
    out.retain(|r| r.len() > 1);
    out
}

fn nearest<'a>(points: &[&'a Point], when: Instant, within: Duration) -> Option<&'a Point> {
    let after = points.partition_point(|p| p.when < when);
    let away = |p: &Point| p.when.max(when) - p.when.min(when);
    [after.checked_sub(1), Some(after)]
        .into_iter()
        .flatten()
        .filter_map(|i| points.get(i).copied())
        .min_by_key(|p| away(p))
        .filter(|p| away(p) <= within.max(Duration::from_secs(2)))
}

fn area(painter: &Painter, path: &[Pos2], bottom: f32, color: Color32) {
    let mut mesh = Mesh::default();
    let (near, far) = (color.gamma_multiply(0.20), color.gamma_multiply(0.03));
    for (i, point) in path.iter().enumerate() {
        mesh.colored_vertex(*point, near);
        mesh.colored_vertex(pos2(point.x, bottom), far);
        if i > 0 {
            let n = i as u32 * 2;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Heights of the horizontal lines, as shares of the plot.
fn levels(plot: Rect) -> impl Iterator<Item = f32> {
    let lines = if plot.height() > 110.0 { 4 } else { 2 };
    (0..=lines).map(move |i| i as f32 / lines as f32)
}

fn height_of(painter: &Painter, plot: Rect, share: f32) -> f32 {
    let y = egui::lerp(plot.bottom()..=plot.top(), share);
    painter.round_to_pixel_center(y.clamp(plot.top() + 0.5, plot.bottom() - 0.5))
}

fn grid(painter: &Painter, plot: Rect, p: &Palette) {
    for share in levels(plot) {
        let color = if share == 0.0 { p.axis } else { p.grid };
        painter.hline(plot.x_range(), height_of(painter, plot, share), Stroke::new(1.0, color));
    }
}

/// The values of the horizontal lines, on top of the data but readable whatever it does.
fn labels(painter: &Painter, plot: Rect, unit: Unit, top: f32, p: &Palette) {
    for share in levels(plot).filter(|share| *share > 0.0) {
        let text = unit.format(top * share).replace(".0%", "%");
        let galley = painter.layout_no_wrap(text, theme::small(), p.dim);
        let at = pos2(plot.left() + 2.0, height_of(painter, plot, share) + 1.0);
        let behind = Rect::from_min_size(at, galley.size()).expand2(vec2(2.0, 0.0));
        painter.rect_filled(behind, 2.0, p.surface.gamma_multiply(0.75));
        painter.galley(at, galley, p.dim);
    }
}

/// Clock times at round moments, under a chart that ends at `last`.
fn clock(painter: &Painter, plot: Rect, bottom: f32, span: Duration, last: i64, p: &Palette) {
    let font = theme::small();
    let seconds = span.as_secs() as i64;
    let step = [10, 15, 30, 60, 120, 300, 600, 900, 1200, 1800]
        .into_iter()
        .find(|s| plot.width() * *s as f32 / seconds as f32 >= 74.0)
        .unwrap_or(3600);
    let now = last / 10_000_000;
    let mut t = now - now.rem_euclid(step);
    while now - t < seconds {
        let x = plot.right() - (now - t) as f32 / seconds as f32 * plot.width();
        if x > plot.left() + 26.0 && x < plot.right() - 22.0 {
            let Some(clock) = LocalTime::from_filetime(t * 10_000_000) else { break };
            let text = if step < 60 {
                clock.clock()
            } else {
                format!("{:02}:{:02}", clock.hour, clock.minute)
            };
            painter.text(pos2(x, bottom), Align2::CENTER_BOTTOM, text, font.clone(), p.faint);
        }
        t -= step;
    }
}

/// A tiny chart without axes. `max` is the value at the top edge.
pub fn sparkline(
    painter: &Painter,
    rect: Rect,
    values: impl ExactSizeIterator<Item = f32>,
    slots: usize,
    max: f32,
    color: Color32,
) {
    let n = values.len();
    if n < 2 || slots < 2 || max <= 0.0 {
        return;
    }
    let step = rect.width() / (slots - 1) as f32;
    let start = rect.right() - (n - 1) as f32 * step;
    let path: Vec<Pos2> = values
        .enumerate()
        .map(|(i, v)| {
            let y = rect.bottom() - (v / max).clamp(0.0, 1.0) * rect.height();
            pos2(start + i as f32 * step, y)
        })
        .collect();
    area(painter, &path, rect.bottom(), color);
    painter.add(Shape::line(path, Stroke::new(1.2, color)));
}

pub struct Part<'a> {
    pub name: &'a str,
    pub size: u64,
    /// None for what is left empty.
    pub color: Option<Color32>,
    pub help: &'a str,
}

/// One bar split into the parts of a whole, with every part named underneath.
pub fn composition(ui: &mut Ui, parts: &[Part<'_>], total: u64) {
    let p = Palette::of(ui.visuals());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, p.grid);
    let mut x = rect.left();
    for (i, part) in parts.iter().enumerate() {
        let width = rect.width() * part.size as f32 / total.max(1) as f32;
        let piece = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
        x += width;
        if width < 1.0 {
            continue;
        }
        // Two pixels of background between neighbours keep them apart without relying on colour.
        let shown = piece.with_max_x((piece.right() - 2.0).max(piece.left() + 1.0));
        if let Some(color) = part.color {
            painter.rect_filled(shown, 3.0, color);
        }
        let id = ui.scope_id().with(("part", i));
        ui.interact(piece, id, Sense::hover()).on_hover_ui_at_pointer(|ui| {
            ui.label(format!("{}: {}", part.name, bytes(part.size)));
            ui.label(RichText::new(part.help).color(p.dim));
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for part in parts {
            let (r, _) = ui.allocate_exact_size(vec2(9.0, 14.0), Sense::hover());
            let dot = Rect::from_center_size(r.center(), vec2(8.0, 8.0));
            match part.color {
                Some(color) => ui.painter().rect_filled(dot, 2.0, color),
                None => {
                    let edge = Stroke::new(1.0, p.dim);
                    ui.painter().rect_stroke(dot, 2.0, edge, StrokeKind::Inside)
                }
            };
            ui.label(RichText::new(part.name).font(theme::small()).color(p.dim))
                .on_hover_text(part.help);
            ui.label(RichText::new(bytes(part.size)).font(theme::small()));
            ui.add_space(8.0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::snapshot::Snapshot;

    fn history(times: &[f32], cpu: &[f32]) -> History {
        let mut h = History::default();
        let start = Instant::now();
        for (t, c) in times.iter().zip(cpu) {
            let mut s = Snapshot::default();
            s.cpu.total = *c;
            h.push(&s, start + Duration::from_secs_f32(*t));
        }
        h
    }

    #[test]
    fn axis_ends_on_round_numbers() {
        assert_eq!(round_up(1.0, 1024.0), 1.0);
        assert_eq!(round_up(3.0 * 1024.0 * 1024.0, 1024.0), 4.0 * 1024.0 * 1024.0);
        assert_eq!(round_up(90e6, 1000.0), 100e6);
        assert_eq!(round_up(1e9, 1000.0), 1e9);
        assert_eq!(Unit::Percent.ceiling(3.0), 100.0);
        assert!(Unit::Bytes.ceiling(0.0) > 0.0, "an idle disk still needs an axis");
        for v in [1.0, 999.0, 1000.0, 1023.0, 5e5, 7.7e8, 3e12] {
            assert!(round_up(v, 1024.0) >= v, "{v}");
        }
    }

    #[test]
    fn a_pause_breaks_the_line() {
        let h = history(&[0.0, 1.0, 2.0, 60.0, 61.0, 62.0], &[1.0; 6]);
        let points: Vec<&Point> = h.points.iter().collect();
        let lengths: Vec<usize> = runs(&points, 500).iter().map(Vec::len).collect();
        assert_eq!(lengths, [3, 3]);
    }

    #[test]
    fn thinning_out_keeps_the_spike() {
        let times: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        let mut cpu = vec![5.0; 1000];
        cpu[333] = 97.0;
        let h = history(&times, &cpu);
        let points: Vec<&Point> = h.points.iter().collect();
        let value: Value<'_> = Box::new(|p| p.cpu);
        let run = &runs(&points, 100)[0];
        assert!(run.len() <= 101, "{}", run.len());
        assert_eq!(run.iter().map(|b| peak(b, &value)).fold(0.0, f32::max), 97.0);
    }

    #[test]
    fn a_curve_keeps_its_shape_while_it_moves() {
        let times: Vec<f32> = (0..1000).map(|i| i as f32).collect();
        let cpu: Vec<f32> = (0..1000).map(|i| (i * 37 % 100) as f32).collect();
        let h = history(&times, &cpu);
        let points: Vec<&Point> = h.points.iter().collect();
        let value: Value<'_> = Box::new(|p| p.cpu);
        let peaks = |points: &[&Point]| -> Vec<f32> {
            runs(points, 100)[0].iter().map(|b| peak(b, &value)).collect()
        };
        // One second later, everything but the ends looks the same.
        let (before, after) = (peaks(&points[..990]), peaks(&points[1..991]));
        assert_eq!(before[1..98], after[1..98]);
    }

    #[test]
    fn the_cursor_picks_the_closest_moment() {
        let h = history(&[0.0, 1.0, 2.0, 30.0], &[1.0, 2.0, 3.0, 4.0]);
        let points: Vec<&Point> = h.points.iter().collect();
        let start = points[0].when;
        let at = |s: f32| nearest(&points, start + Duration::from_secs_f32(s), Duration::ZERO);
        assert_eq!(at(1.4).unwrap().cpu, 2.0);
        assert_eq!(at(1.6).unwrap().cpu, 3.0);
        assert!(at(15.0).is_none(), "nothing was recorded then");
    }
}
