//! What surrounds every page: the list of pages on the left.

use super::theme::{self, Palette};
use super::widgets::{glyph_at, line};
use super::{App, Page};
use crate::model::finding::Severity;
use eframe::egui::{
    Color32, Id, Rect, Sense, Spinner, Ui, UiBuilder, WidgetInfo, accesskit::Role, pos2, vec2,
};

/// Below this the pages are only icons.
const WIDE: f32 = 860.0;

impl App {
    pub(super) fn chrome(&mut self, ui: &mut Ui, p: &'static Palette) {
        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0.0, p.page);
        let words = all.width() >= WIDE;
        let left = all.left() + if words { 196.0 } else { 56.0 };
        self.sidebar(ui, p, all.with_max_x(left), words);

        // The page itself lies on a sheet with round corners.
        let sheet = Rect::from_min_max(pos2(left, all.top() + 8.0), all.max - vec2(8.0, 8.0));
        ui.painter().rect_filled(sheet, 12.0, p.surface);
        let inner = sheet.shrink2(vec2(4.0, 4.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.set_clip_rect(inner);
            self.content(ui);
        });
    }

    fn sidebar(&mut self, ui: &mut Ui, p: &Palette, area: Rect, words: bool) {
        let area = Rect::from_min_max(area.min + vec2(8.0, 12.0), area.max - vec2(8.0, 10.0));
        let findings = self.shell.findings();
        let problems = findings.iter().filter(|f| f.is_problem()).count();
        let worst = findings.first().map(|f| f.severity);
        // In a low window they move closer together, so that all of them stay in view.
        let each = ((area.height() - 12.0) / Page::ALL.len() as f32).min(36.0);
        let size = vec2(area.width(), (each - 2.0).max(16.0));
        let mut y = area.top();
        let mut chosen = None;
        for page in Page::ALL {
            let at = match page {
                Page::Settings => pos2(area.left(), area.bottom() - size.y),
                _ => pos2(area.left(), y),
            };
            y += each;
            let badge = match page {
                Page::Overview if problems > 0 => Badge::Count(problems, color(worst, p)),
                Page::Tests if self.trials.running() => Badge::Dot(p.accent),
                _ => Badge::None,
            };
            let entry = Entry { page, on: self.page == page, badge, words };
            if entry.show(ui, p, Rect::from_min_size(at, size)) {
                chosen = Some(page);
            }
        }
        if let Some(page) = chosen {
            self.page = page;
        }
        if let Some(dialog) = &mut self.shell.dialog
            && let Some((name, percent)) = dialog.in_background()
        {
            let at = pos2(area.left(), area.bottom() - 2.0 * each);
            if in_background(ui, p, Rect::from_min_size(at, size), &name, percent, words) {
                dialog.reveal();
            }
        }
    }
}

/// Something that goes on while somebody looks at the pages. A click shows it again.
fn in_background(
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    name: &str,
    percent: Option<f32>,
    words: bool,
) -> bool {
    let r = ui.interact(rect, Id::unique("in background"), Sense::click());
    let how_far = percent.map(|n| format!("{n:.0}%")).unwrap_or_default();
    let said = format!("{name} {how_far}");
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, said.trim()));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 8.0, p.text.gamma_multiply(0.05));
    }
    let x = if words { rect.left() + 20.0 } else { rect.center().x };
    let place = Rect::from_center_size(pos2(x, rect.center().y), vec2(16.0, 16.0));
    Spinner::new().color(p.accent).paint_at(ui, place);
    if words {
        let text = rect.with_min_x(rect.left() + 40.0).with_max_x(rect.right() - 44.0);
        line(ui.painter(), text, name, theme::body(), p.text, false);
        let right = rect.shrink2(vec2(12.0, 0.0));
        line(ui.painter(), right, &how_far, theme::small(), p.dim, true);
    }
    r.on_hover_text("Runs in the background. Click to see it").clicked()
}

pub fn color(severity: Option<Severity>, p: &Palette) -> Color32 {
    match severity {
        None => p.good,
        Some(Severity::Tip) => p.accent,
        Some(Severity::Warning) => p.warning,
        Some(Severity::Serious) => p.serious,
        Some(Severity::Critical) => p.critical,
    }
}

enum Badge {
    None,
    Count(usize, Color32),
    /// Something is going on there.
    Dot(Color32),
}

/// A line in the sidebar.
struct Entry {
    page: Page,
    on: bool,
    badge: Badge,
    /// Otherwise there is only room for the icon.
    words: bool,
}

impl Entry {
    fn show(self, ui: &mut Ui, p: &Palette, rect: Rect) -> bool {
        let Self { page, on, badge, words } = self;
        let name = page.name();
        let r = ui.interact(rect, Id::unique(("page", name)), Sense::click());
        r.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, name));
        if on || r.hovered() || r.has_focus() {
            let tint = p.text.gamma_multiply(if on { 0.09 } else { 0.05 });
            ui.painter().rect_filled(rect, 8.0, tint);
        }
        let x = if words { rect.left() + 20.0 } else { rect.center().x };
        let size = (rect.height() - 4.0).min(16.0);
        let middle = pos2(x, rect.center().y);
        glyph_at(ui.painter(), middle, page.glyph(), size, if on { p.accent } else { p.dim });
        if words {
            let font = if on { theme::strong() } else { theme::body() };
            let ink = if on { p.text } else { p.dim };
            line(ui.painter(), rect.with_min_x(rect.left() + 40.0), name, font, ink, false);
        }
        match badge {
            Badge::Count(n, color) if words => {
                let text = n.min(99).to_string();
                line(
                    ui.painter(),
                    rect.shrink2(vec2(12.0, 0.0)),
                    &text,
                    theme::strong(),
                    color,
                    true,
                );
            }
            Badge::Dot(color) if words => {
                let at = pos2(rect.right() - 16.0, rect.center().y);
                ui.painter().circle_filled(at, 3.5, color);
            }
            Badge::Count(_, color) | Badge::Dot(color) => {
                ui.painter().circle_filled(middle + vec2(9.0, -7.0), 3.5, color);
            }
            Badge::None => {}
        }
        let r = if words { r } else { r.on_hover_text(name) };
        r.clicked()
    }
}
