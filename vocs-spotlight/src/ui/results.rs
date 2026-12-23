//! The list, the preview beside it and the line below.

use super::icons::contain;
use super::theme::{self, Palette};
use super::{App, How, curve, size, widgets};
use crate::model::format;
use crate::model::query::{Hit, Target};
use crate::sys;
use eframe::egui::{
    Align, Color32, FontId, Layout, Painter, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, WidgetInfo,
    accesskit::Role,
    pos2,
    text::{LayoutJob, TextFormat, TextWrapping},
    vec2,
};

const ICON: f32 = 26.0;

impl App {
    pub(super) fn results(&mut self, ui: &mut Ui, p: &Palette) {
        let all = ui.max_rect();
        let line = Stroke::new(1.0, p.line);
        ui.painter().hline(all.x_range(), all.top() + size::BAR, line);
        let foot = all.with_min_y(all.bottom() - size::FOOT);
        let mut list = Rect::from_min_max(
            pos2(all.left(), all.top() + size::BAR + size::PAD),
            pos2(all.right(), foot.top() - size::PAD),
        );
        if self.config.preview {
            let side = list.with_min_x(list.right() - size::PREVIEW);
            list.max.x = side.left();
            ui.painter().vline(side.left(), all.top() + size::BAR..=foot.top(), line);
            self.preview(ui, side.shrink2(vec2(18.0, 6.0)), p);
        }
        self.list(ui, list, p);
        curve::fill_below(ui.painter(), all, foot.top(), p.page);
        ui.painter().hline(all.x_range(), foot.top(), line);
        self.foot(ui, foot.shrink2(vec2(18.0, 0.0)), p);
    }

    fn list(&mut self, ui: &mut Ui, room: Rect, p: &Palette) {
        let shown = self.shown.clone();
        let mut clicked = None;
        let mut menu = None;
        ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let area = ScrollArea::vertical().id_salt("results").auto_shrink(false);
            let mut area = area.min_scrolled_height(0.0);
            if std::mem::take(&mut self.reveal) {
                // As little as is needed to see the row.
                let id = ui.make_persistent_id("results at");
                let at: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
                let row = self.selected as f32 * size::ROW;
                // Not the height of this frame, which may still be from before the window grew.
                let high = shown.hits.len().min(size::ROWS) as f32 * size::ROW;
                let to = at.min(row).max(row + size::ROW - high);
                area = area.vertical_scroll_offset(to);
            }
            let out = area.show_rows(ui, size::ROW, shown.hits.len(), |ui, rows| {
                for i in rows {
                    let hit = &shown.hits[i];
                    // A press and release can straddle an answer change. Never reuse an old
                    // interaction ID for the new target occupying the same row.
                    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), size::ROW));
                    let id = ui.make_persistent_id((shown.serial, i, &hit.target));
                    let r = ui.interact(rect, id, Sense::click());
                    let on = i == self.selected;
                    r.widget_info(|| {
                        let said = [&hit.title, &hit.detail, hit.target.kind()].map(str_of);
                        let said = said.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>();
                        WidgetInfo::selected(Role::ListBoxOption, true, on, said.join(", "))
                    });
                    // Only when the mouse moves. It may just lie there while somebody types.
                    if self.current()
                        && r.hovered()
                        && ui.input(|i| i.pointer.delta() != vec2(0.0, 0.0))
                        && !on
                    {
                        self.selected = i;
                        self.armed = None;
                    }
                    self.row(ui.painter(), rect, hit, on, p);
                    // The second half of a double click does not count as another one, or it would
                    // confirm what the first half asked.
                    if r.clicked() && !r.double_clicked() {
                        clicked = Some(i);
                    }
                    if r.secondary_clicked() {
                        menu = Some(i);
                    }
                }
            });
            let id = ui.make_persistent_id("results at");
            ui.data_mut(|d| d.insert_temp(id, out.state.clamped_offset().y));
        });
        if !self.current() {
            return;
        }
        if let Some(i) = clicked {
            if i != self.selected {
                self.armed = None;
            }
            self.selected = i;
            let folder = ui.input(|i| i.modifiers.command);
            self.act(ui.ctx(), if folder { How::Folder } else { How::Open });
        }
        if let Some(i) = menu {
            self.selected = i;
            self.menu(ui);
        }
    }

    fn row(&mut self, painter: &Painter, rect: Rect, hit: &Hit, on: bool, p: &Palette) {
        let rect = rect.shrink2(vec2(size::PAD, 1.0));
        if on {
            curve::fill(painter, rect, curve::ROW, p.selected);
        }
        let middle = rect.center().y;
        let icon =
            Rect::from_center_size(pos2(rect.left() + 12.0 + ICON / 2.0, middle), vec2(ICON, ICON));
        self.icons.paint(painter, icon, &hit.target, p);

        let left = icon.right() + 12.0;
        let right = rect.right() - 14.0;
        // The name gets what it needs, but leaves a third for where it is.
        let side = match &hit.target {
            Target::File { .. } => shortened(&hit.detail),
            _ if hit.detail.is_empty() => hit.target.kind().to_owned(),
            target => format!("{}  ·  {}", hit.detail, target.kind()),
        };
        let room = if side.is_empty() { right - left } else { (right - left) * 0.68 };
        let end = title(painter, pos2(left, middle), hit, room, p);
        let place = Rect::from_min_max(pos2(end + 20.0, rect.top()), pos2(right, rect.bottom()));
        match &hit.target {
            Target::File { .. } => {
                widgets::path_line(painter, place, &side, theme::small(), p.dim);
            }
            _ => {
                widgets::line(painter, place, &side, theme::small(), p.dim, true);
            }
        }
    }

    fn foot(&mut self, ui: &mut Ui, room: Rect, p: &Palette) {
        let painter = ui.painter().clone();
        let say = |text: &str, color: Color32| {
            widgets::line(&painter, room, text, theme::small(), color, false);
        };
        if let Some(problem) = &self.problem {
            return say(problem, p.critical);
        }
        if let Some(error) = &self.save_error {
            return say(error, p.critical);
        }
        if let Some(asks) = self.armed.and_then(|c| c.asks()) {
            return say(asks, p.warning);
        }
        let Some(hit) = self.hit() else { return };
        let has_path = hit.target.path().is_some();
        let main = match &hit.target {
            Target::Answer(_) => "Copy",
            Target::Window { .. } => "Switch to it",
            Target::Command(_) | Target::Run(_) => "Do it",
            _ => "Open",
        };
        let mut hints = vec![("Enter", main)];
        if has_path {
            hints.push(("Ctrl+Enter", "Show in folder"));
        }
        hints.push(match self.config.preview {
            true => ("←", "No preview"),
            false => ("→", "Preview"),
        });
        let path = super::query_path(&self.text);
        hints.push(("Tab", if path { "Complete" } else { self.scope.next(false).name() }));
        let mut x = room.left();
        for (key, does) in hints {
            x = self::key(&painter, pos2(x, room.center().y), key, p) + 7.0;
            let place = Rect::from_min_max(pos2(x, room.top()), room.max);
            x = widgets::line(&painter, place, does, theme::small(), p.dim, false) + 18.0;
        }
        if self.shown.hits.len() > size::ROWS {
            let text = format!("{} of {}", self.selected + 1, self.shown.hits.len());
            let place = Rect::from_min_max(pos2(x, room.top()), room.max);
            widgets::line(&painter, place, &text, theme::small(), p.faint, true);
        }
    }

    fn menu(&mut self, ui: &Ui) {
        let (Some(w), Some(hit)) = (self.window, self.hit().cloned()) else { return };
        let on_disk = hit.target.path().is_some();
        let runs = matches!(hit.target, Target::App { .. })
            || hit.target.path().is_some_and(|p| p.to_lowercase().ends_with(".exe"));
        let id = hit.target.id().filter(|_| !hit.title.is_empty());
        let mut items = vec![(Some("Open"), Some(How::Open))];
        if on_disk {
            items.push((Some("Show in folder"), Some(How::Folder)));
        }
        if runs {
            items.push((Some("Run as administrator"), Some(How::Admin)));
        }
        items.push((None, None));
        items.push((Some(if on_disk { "Copy path" } else { "Copy" }), Some(How::Copy)));
        if id.is_some() {
            items.push((Some("Forget that I picked this"), None));
        }
        let texts: Vec<_> = items.iter().map(|i| i.0).collect();
        match w.menu(&texts).map(|i| items[i].1) {
            Some(Some(how)) => self.act(ui.ctx(), how),
            Some(None) => {
                id.iter().for_each(|id| self.engine.forget(id));
                self.ask();
            }
            None => {}
        }
    }

    /// What is in the selected file, and a few facts.
    fn preview(&mut self, ui: &mut Ui, room: Rect, p: &Palette) {
        let Some(hit) = self.hit().cloned() else { return };
        let ctx = ui.ctx().clone();
        let scale = ctx.pixels_per_point();
        let mut facts: Vec<(&str, String)> = vec![("Kind", hit.target.kind().to_owned())];
        let picture_room = room.with_max_y(room.bottom() - 112.0);
        let mut drawn = false;
        let path = hit.target.path().map(str::to_owned);
        if let Some(path) = &path
            && let Some((peek, picture)) = self.peeker.look(&ctx, path, size::PREVIEW * 1.4)
        {
            if let Some(size) = peek.size {
                facts.push(("Size", format::bytes(size)));
            }
            if let Some(n) = peek.inside {
                facts.push(("Inside", format!("{} things", format::count(n))));
            }
            if let Some(at) = peek.changed {
                facts.push(("Changed", format::ago(sys::now() - at)));
            }
            if let Some(picture) = picture {
                let place = contain(picture_room, picture.resolution(), scale);
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(picture.id(), place, uv, Color32::WHITE);
                let edge = Stroke::new(1.0, p.line);
                ui.painter().rect_stroke(place, 2.0, edge, StrokeKind::Outside);
                drawn = true;
            } else if let Some(text) = &peek.text {
                ui.painter().rect_filled(picture_room, 6.0, p.page);
                let inner = picture_room.shrink(10.0);
                let painter = ui.painter().with_clip_rect(inner);
                let mut job =
                    LayoutJob::simple(text.clone(), FontId::monospace(10.5), p.dim, f32::INFINITY);
                job.wrap.max_rows = 40;
                let words = painter.layout_job(job);
                painter.galley(inner.min, words, p.dim);
                drawn = true;
            }
        }
        if !drawn {
            let at = pos2(room.center().x, picture_room.center().y);
            let icon = Rect::from_center_size(at, vec2(64.0, 64.0));
            self.large.paint(ui.painter(), icon, &hit.target, p);
        }
        let below = room.with_min_y(picture_room.bottom() + 12.0);
        ui.scope_builder(UiBuilder::new().max_rect(below), |ui| {
            ui.set_clip_rect(below);
            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let (row, _) = ui.allocate_exact_size(vec2(below.width(), 20.0), Sense::hover());
                widgets::line(ui.painter(), row, &hit.title, theme::strong(), p.text, false);
                for (what, value) in facts {
                    let (row, _) =
                        ui.allocate_exact_size(vec2(below.width(), 17.0), Sense::hover());
                    widgets::line(ui.painter(), row, what, theme::small(), p.dim, false);
                    let value_room = row.with_min_x(row.left() + 66.0);
                    widgets::line(ui.painter(), value_room, &value, theme::small(), p.text, false);
                }
            });
        });
    }
}

fn str_of<T: AsRef<str> + ?Sized>(text: &T) -> &str {
    text.as_ref()
}

/// The name, with what was typed in bold. Returns where it ends.
fn title(painter: &Painter, at: Pos2, hit: &Hit, room: f32, p: &Palette) -> f32 {
    let big = matches!(hit.target, Target::Answer(_));
    let size = if big { 18.0 } else { 14.5 };
    let plain = TextFormat::simple(FontId::proportional(size), p.text);
    let bold = TextFormat::simple(FontId::new(size, theme::bold()), p.text);
    let mut job = LayoutJob {
        wrap: TextWrapping {
            max_width: room.max(1.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        },
        ..LayoutJob::default()
    };
    let mut marks = hit.marks.iter().copied().peekable();
    let mut run = String::new();
    let mut in_bold = big;
    for (i, c) in hit.title.chars().take(300).enumerate() {
        let marked = big || marks.next_if_eq(&(i as u32)).is_some();
        if marked != in_bold && !run.is_empty() {
            job.append(&run, 0.0, if in_bold { bold.clone() } else { plain.clone() });
            run.clear();
        }
        in_bold = marked;
        run.push(if c.is_control() { ' ' } else { c });
    }
    job.append(&run, 0.0, if in_bold { bold } else { plain });
    let words = painter.layout_job(job);
    let size = words.size();
    painter.galley(pos2(at.x, at.y - size.y / 2.0), words, p.text);
    at.x + size.x
}

/// A key as it looks on a keyboard. Returns its right edge.
fn key(painter: &Painter, at: Pos2, name: &str, p: &Palette) -> f32 {
    let text = painter.layout_no_wrap(name.to_owned(), FontId::proportional(11.0), p.text);
    let cap = Rect::from_min_size(pos2(at.x, at.y - 9.0), vec2(text.size().x + 12.0, 18.0));
    painter.rect_filled(cap, 5.0, p.raised);
    painter.galley(cap.center() - text.size() / 2.0, text, p.text);
    cap.right()
}

/// `~` for the own folder, as everybody knows where that is.
fn shortened(path: &str) -> String {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    match path.strip_prefix(home.as_str()) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('\\')) => {
            format!("~{rest}")
        }
        _ => path.to_owned(),
    }
}
