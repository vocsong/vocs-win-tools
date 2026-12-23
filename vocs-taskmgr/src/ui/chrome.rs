//! What surrounds every page: the pages on the left and the state of the PC on top.

use super::theme::{self, Palette, glyph};
use super::widgets::{glyph_at, line};
use super::{App, Go, Page};
use crate::model::format::{bits, bytes, ghz, rate};
use crate::model::history::Metric;
use crate::model::insights::Severity;
use crate::model::snapshot::Snapshot;
use eframe::egui::{
    Color32, FontId, Id, Rect, Response, Sense, Ui, UiBuilder, Vec2, WidgetInfo, accesskit::Role,
    pos2, vec2,
};

/// Below this the pages are only icons.
const WIDE: f32 = 900.0;
/// Below this everything around the page moves closer together.
const TALL: f32 = 620.0;
/// Pages above the gap are about right now, those below about how the PC is set up.
const FIRST: usize = 4;

/// One of the five numbers on top.
struct Meter {
    metric: Metric,
    name: &'static str,
    value: String,
    note: String,
    /// Of the whole, from 0 to 1.
    share: f32,
    color: Color32,
}

fn meters(s: &Snapshot, p: &Palette) -> [Meter; 5] {
    let (read, write) = s.disk_totals();
    let net = (s.net_in + s.net_out) * 8.0;
    let temperature = s.gpus.iter().filter_map(|g| g.sensors.temperature).fold(0.0, f32::max);
    let percent = |metric, name, share: f32, note, color| Meter {
        metric,
        name,
        value: format!("{share:.0}%"),
        note,
        share: share / 100.0,
        color,
    };
    let free = format!("{} free", bytes(s.memory.available));
    let warm = if temperature > 0.0 { format!("{temperature:.0} °C") } else { String::new() };
    [
        percent(Metric::Cpu, "CPU", s.cpu.total, ghz(s.cpu.mhz), p.cpu),
        percent(Metric::Memory, "Memory", s.memory.used_percent(), free, p.memory),
        percent(Metric::Disk, "Disk", s.disk_active(), rate(read + write), p.disk),
        Meter {
            metric: Metric::Network,
            name: "Network",
            value: bits(net),
            note: format!("{} down, {} up", bits(s.net_in * 8.0), bits(s.net_out * 8.0)),
            share: traffic(net),
            color: p.network,
        },
        percent(Metric::Gpu, "GPU", s.gpu_usage(), warm, p.gpu),
    ]
}

/// There is no "all of it" for a network. This is empty at 0.1 Mbps and full at 1 Gbps, with
/// every tenfold the same step.
fn traffic(bits_per_second: f64) -> f32 {
    ((bits_per_second.max(1e5) / 1e5).log10() / 4.0).min(1.0) as f32
}

impl App {
    pub(super) fn chrome(&mut self, ui: &mut Ui, p: &'static Palette) {
        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0.0, p.page);
        let words = all.width() >= WIDE;
        let low = all.height() < TALL;
        let left = all.left() + if words { 204.0 } else { 56.0 };
        self.sidebar(ui, p, all.with_max_x(left), words, low);

        let band = if low { 44.0 } else { 74.0 };
        let top = Rect::from_min_max(pos2(left, all.top()), pos2(all.right(), all.top() + band));
        if let Some(error) = self.shell.engine.sample_error() {
            ui.scope_builder(UiBuilder::new().max_rect(top.shrink(6.0)), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(p.critical, format!("Data may be stale. {error}"));
                    if ui.button("Retry").clicked() {
                        self.shell.engine.refresh();
                    }
                });
            });
        } else {
            self.numbers(ui, p, top.shrink2(vec2(20.0, 0.0)), low);
        }

        // The page itself lies on a sheet with round corners.
        let sheet = Rect::from_min_max(top.left_bottom(), all.max - vec2(8.0, 8.0));
        ui.painter().rect_filled(sheet, 12.0, p.surface);
        let inner = sheet.shrink2(vec2(6.0, 4.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(inner);
            self.content(ui);
        });
    }

    fn sidebar(&mut self, ui: &mut Ui, p: &Palette, area: Rect, words: bool, low: bool) {
        let area = Rect::from_min_max(
            area.min + vec2(8.0, if low { 6.0 } else { 14.0 }),
            area.max - vec2(8.0, 10.0),
        );
        let found = self.shell.engine.insights();
        let problems = found.iter().filter(|i| i.severity > Severity::Info).count();
        let paused = self.shell.engine.settings().paused;
        let gap = if low { 4.0 } else { 16.0 };
        // In a low window they move closer together, so that all of them stay in view.
        let lines = Page::ALL.len() + usize::from(paused);
        let each = ((area.height() - gap * 2.0) / lines as f32).min(36.0);
        let size = vec2(area.width(), (each - 2.0).max(16.0));

        let mut y = area.top();
        let mut chosen = None;
        for (i, page) in Page::ALL.into_iter().filter(|p| *p != Page::Settings).enumerate() {
            y += if i == FIRST { gap } else { 0.0 };
            let entry = Entry {
                glyph: page.glyph(),
                name: page.name(),
                on: self.page == page,
                problems: if page == Page::Insights { problems } else { 0 },
                words,
            };
            if entry.show(ui, p, Rect::from_min_size(pos2(area.left(), y), size), Role::Tab) {
                chosen = Some(page);
            }
            y += each;
        }
        let last = Rect::from_min_size(area.left_bottom() - vec2(0.0, size.y), size);
        let (glyph, name) = (Page::Settings.glyph(), Page::Settings.name());
        let on = self.page == Page::Settings;
        if (Entry { glyph, name, on, problems: 0, words }).show(ui, p, last, Role::Tab) {
            chosen = Some(Page::Settings);
        }
        if let Some(page) = chosen {
            self.page = page;
        }
        if paused {
            let above = last.translate(vec2(0.0, -each));
            ui.painter().rect_filled(above, 8.0, p.warning.gamma_multiply(0.16));
            let name = "Frozen. Go on";
            let entry = Entry { glyph: glyph::PLAY, name, on: false, problems: 0, words };
            if entry.show(ui, p, above, Role::Button) {
                self.shell.engine.change(|s| s.paused = false);
            }
        }
    }

    fn numbers(&mut self, ui: &mut Ui, p: &Palette, area: Rect, low: bool) {
        let each = area.width() / 5.0;
        let snapshot = self.shell.snapshot.clone();
        for (i, m) in meters(&snapshot, p).into_iter().enumerate() {
            let width = each - if each > 150.0 { 24.0 } else { 12.0 };
            let place = pos2(area.left() + i as f32 * each, area.top());
            let place = Rect::from_min_size(place, vec2(width, area.height()));
            let r = ui.interact(place, Id::unique(("number", i)), Sense::click());
            let said = format!("{} {}, {}", m.name, m.value, m.note);
            r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &said));
            let ink = if r.hovered() || r.has_focus() { p.accent } else { p.text };
            let row = |top: f32, height: f32| {
                Rect::from_min_size(place.min + vec2(0.0, top), vec2(width, height))
            };
            let bar = if low {
                let font = FontId::new(theme::size::TITLE, theme::bold());
                let value = ui.painter().layout_no_wrap(m.value.clone(), font.clone(), ink);
                let left = row(8.0, 20.0).with_max_x(place.right() - value.size().x - 4.0);
                line(ui.painter(), left, m.name, theme::small(), p.dim, false);
                line(ui.painter(), row(8.0, 20.0), &m.value, font, ink, true);
                row(32.0, 3.0)
            } else {
                line(ui.painter(), row(10.0, 16.0), m.name, theme::small(), p.dim, false);
                let font = FontId::new(22.0, theme::bold());
                line(ui.painter(), row(26.0, 28.0), &m.value, font, ink, false);
                row(58.0, 3.0)
            };
            ui.painter().rect_filled(bar, 1.5, p.text.gamma_multiply(0.09));
            let full = (bar.width() * m.share.clamp(0.0, 1.0)).max(3.0);
            ui.painter().rect_filled(bar.with_max_x(bar.left() + full), 1.5, m.color);
            let r = if m.note.is_empty() { r } else { r.on_hover_text(m.note) };
            if r.clicked() {
                self.shell.go = Some(Go::Hardware(m.metric));
            }
        }
    }
}

/// A line in the sidebar.
struct Entry {
    glyph: &'static str,
    name: &'static str,
    on: bool,
    problems: usize,
    /// Otherwise there is only room for the icon.
    words: bool,
}

impl Entry {
    fn show(self, ui: &mut Ui, p: &Palette, rect: Rect, role: Role) -> bool {
        let Self { glyph, name, on, problems, words } = self;
        let r: Response = ui.interact(rect, Id::unique(("entry", name)), Sense::click());
        r.widget_info(|| match role {
            Role::Tab => WidgetInfo::selected(role, true, on, name),
            _ => WidgetInfo::labeled(role, true, name),
        });
        if on || r.hovered() || r.has_focus() {
            let tint = p.text.gamma_multiply(if on { 0.09 } else { 0.05 });
            ui.painter().rect_filled(rect, 8.0, tint);
        }
        let x = if words { rect.left() + 20.0 } else { rect.center().x };
        let size = (rect.height() - 4.0).min(15.0);
        let middle = pos2(x, rect.center().y);
        glyph_at(ui.painter(), middle, glyph, size, if on { p.accent } else { p.dim });
        if words {
            let font = if on { theme::strong() } else { theme::body() };
            let ink = if on { p.text } else { p.dim };
            line(ui.painter(), rect.with_min_x(rect.left() + 40.0), name, font, ink, false);
        }
        if problems > 0 && words {
            let text = problems.min(99).to_string();
            let place = rect.shrink2(Vec2::new(12.0, 0.0));
            line(ui.painter(), place, &text, theme::strong(), p.serious, true);
        } else if problems > 0 {
            ui.painter().circle_filled(middle + vec2(9.0, -7.0), 3.5, p.serious);
        }
        let r = if words { r } else { r.on_hover_text(name) };
        r.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_takes_equal_steps() {
        assert_eq!(traffic(0.0), 0.0);
        assert!((traffic(1e7) - 0.5).abs() < 0.001);
        assert_eq!(traffic(1e9), 1.0);
        assert_eq!(traffic(1e11), 1.0);
    }
}
