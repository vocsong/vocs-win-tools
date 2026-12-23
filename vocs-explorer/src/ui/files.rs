//! The files of a folder, as lines or as tiles.

use super::icons;
use super::tab::{Key, Tab};
use super::theme::{self, Palette, glyph};
use super::widgets::{elide, glyph_at, line};
use super::{Do, Shared, menu};
use crate::model::config::View;
use crate::model::entry::{Entry, Kind};
use crate::model::format::{bytes, when};
use crate::model::query;
use crate::model::sort::By;
use crate::sys::git::Change;
use crate::sys::thumbs::Want;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Key as Press, PointerButton, Pos2, Rect,
    Response, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, WidgetInfo,
    accesskit::Role, pos2, vec2,
};
use std::collections::HashSet;
use std::path::PathBuf;

const ROW: f32 = 28.0;
const HEAD: f32 = 26.0;

/// A file whose name is being changed in place.
pub struct Renaming {
    pub key: Key,
    /// Whatever is selected by the time the new name is there, this is what gets it.
    pub path: PathBuf,
    pub text: String,
    /// The text box still has to get the keyboard.
    pub fresh: bool,
}

pub fn view_of(tab: &Tab, s: &Shared) -> View {
    if tab.is_visual() { s.config.visual_view } else { s.config.view }
}

pub fn show(ui: &mut Ui, tab: &mut Tab, s: &mut Shared) {
    let area = ui.available_rect_before_wrap();
    let p = Palette::of(ui.visuals());
    if let Some(why) = tab.problem.clone() {
        return super::widgets::empty(ui, glyph::WARNING, "This folder cannot be shown", &why);
    }
    let view = view_of(tab, s);
    let mut body = area;
    if view == View::List && tab.len() > 0 {
        head(ui, p, area.with_max_y(area.top() + HEAD), tab, s);
        body.min.y += HEAD;
    }
    // Behind the files: a click there selects nothing, and dragging draws a frame.
    let behind = ui.interact(body, Id::unique(("behind", tab.id)), Sense::click_and_drag());
    if behind.clicked() || behind.secondary_clicked() {
        tab.select_none();
        s.renaming = None;
        ui.ctx().memory_mut(|m| m.stop_text_input());
    }
    behind.context_menu(|ui| menu::folder(ui, tab, s));
    if tab.len() == 0 {
        if !tab.is_loading() && !tab.is_searching() {
            let (title, text) = if tab.query.is_empty() {
                ("Nothing in here", "Drop files here, or press Ctrl+Shift+N for a new folder.")
            } else {
                ("Nothing found", "Neither here nor in the folders below.")
            };
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                super::widgets::empty(ui, glyph::FOLDER, title, text);
            });
        }
        return;
    }
    let mut scroll = ScrollArea::vertical().id_salt(("files", tab.id)).auto_shrink(false);
    if let Some(offset) = tab.jump.take() {
        scroll = scroll.vertical_scroll_offset(offset);
    }
    ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
        ui.set_clip_rect(body);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let out = scroll.show_viewport(ui, |ui, view_port| match view {
            View::List => lines(ui, p, view_port, tab, s, &behind),
            View::Tiles => tiles(ui, p, view_port, tab, s, &behind),
        });
        tab.offset = out.state.clamped_offset().y;
    });
}

/// Widths of the columns from right to left: size, kind, time. Zero if there is no room.
fn widths(all: f32) -> [f32; 3] {
    match all {
        w if w >= 620.0 => [84.0, 92.0, 132.0],
        w if w >= 440.0 => [80.0, 0.0, 128.0],
        w if w >= 300.0 => [76.0, 0.0, 0.0],
        _ => [0.0; 3],
    }
}

struct Places {
    name: Rect,
    time: Rect,
    kind: Rect,
    size: Rect,
}

fn places(row: Rect) -> Places {
    let row = row.shrink2(vec2(12.0, 0.0));
    let [size, kind, time] = widths(row.width());
    let cut = |right: f32, width: f32| row.with_max_x(right).with_min_x(right - width);
    let size_at = cut(row.right(), size);
    let kind_at = cut(size_at.left(), kind);
    let time_at = cut(kind_at.left(), time);
    Places {
        name: row.with_max_x(time_at.left() - 8.0),
        time: time_at,
        kind: kind_at,
        size: size_at,
    }
}

fn head(ui: &mut Ui, p: &Palette, rect: Rect, tab: &mut Tab, s: &mut Shared) {
    let at = places(rect);
    let columns = [
        (By::Name, "Name", at.name, false),
        (By::Modified, "Modified", at.time, false),
        (By::Kind, "Kind", at.kind, false),
        (By::Size, "Size", at.size, true),
    ];
    for (by, name, rect, right) in columns {
        if rect.width() < 20.0 {
            continue;
        }
        let r = ui.interact(rect, Id::unique(("head", tab.id, name)), Sense::click());
        let on = tab.sort.by == by;
        r.widget_info(|| WidgetInfo::selected(Role::ColumnHeader, true, on, name));
        let ink = if on || r.hovered() || r.has_focus() { p.text } else { p.faint };
        let text = if by == By::Name { rect.with_min_x(rect.left() + 26.0) } else { rect };
        let end = line(ui.painter(), text, name, theme::small(), ink, right);
        if on {
            let sign = if tab.sort.descending { glyph::DOWN } else { glyph::UP };
            let x = if right { rect.right() - 36.0 } else { end + 10.0 };
            glyph_at(ui.painter(), pos2(x, rect.center().y), sign, 8.0, p.dim);
        }
        if r.clicked() {
            // The newest and the largest are what people look for first.
            let descending =
                if on { !tab.sort.descending } else { matches!(by, By::Modified | By::Size) };
            s.todo.push(Do::Sort(by, descending));
        }
    }
}

fn lines(ui: &mut Ui, p: &Palette, view: Rect, tab: &mut Tab, s: &mut Shared, behind: &Response) {
    tab.columns = 1;
    tab.page = ((view.height() / ROW) as usize).saturating_sub(1).max(1);
    let gap = if tab.here > 0 && tab.len() > tab.here { ROW } else { 0.0 };
    let width = ui.available_width();
    ui.set_height(tab.len() as f32 * ROW + gap + 8.0);
    let top = ui.min_rect().top();
    let left = ui.min_rect().left();
    let here = tab.here;
    let y_of = move |i: usize| i as f32 * ROW + if i >= here { gap } else { 0.0 };
    let place = move |i: usize| Rect::from_min_size(pos2(left, top + y_of(i)), vec2(width, ROW));
    if std::mem::take(&mut tab.reveal)
        && let Some(i) = tab.focus.as_ref().and_then(|f| tab.row_of(f))
    {
        ui.scroll_to_rect_animation(place(i), None, egui::style::ScrollAnimation::none());
    }
    let first = ((view.top() - gap) / ROW).max(0.0) as usize;
    let last = ((view.bottom() / ROW).ceil() as usize + 1).min(tab.len());
    if gap > 0.0 {
        let at = Rect::from_min_size(
            pos2(left + 12.0, top + tab.here as f32 * ROW),
            vec2(width - 24.0, ROW),
        );
        line(ui.painter(), at, "In the folders below", theme::small(), p.faint, false);
    }
    let all: Vec<(usize, Rect)> = (first.min(last)..last).map(|i| (i, place(i))).collect();
    frame(ui, p, tab, behind, pos2(left, top), |r| {
        // The line in between takes up as much room as a row, so this looks at one more.
        let from = ((r.top() - gap) / ROW).max(0.0) as usize;
        let touched = move |i: &usize| y_of(*i) < r.bottom() && y_of(*i) + ROW > r.top();
        (from..(r.bottom() / ROW) as usize + 1).filter(touched)
    });
    for (i, rect) in all {
        let e = tab.item(i).clone();
        let at = places(rect);
        let r = file(ui, tab, s, i, &e, rect.shrink2(vec2(4.0, 1.0)));
        if !ui.is_rect_visible(rect) {
            continue;
        }
        backdrop(ui, p, rect.shrink2(vec2(4.0, 1.0)), tab, &e, &r);
        let painter = &ui.painter().clone();
        let path = tab.path(&e);
        let faded = e.is_hidden() || s.is_cut(&path);
        let sign =
            Rect::from_center_size(pos2(at.name.left() + 8.0, rect.center().y), vec2(16.0, 16.0));
        s.icons.small(painter, sign, &e, || path, p, faded);
        let mut text = at.name.with_min_x(at.name.left() + 26.0);
        if let Some(change) = tab
            .git
            .as_ref()
            .filter(|_| e.below.is_none())
            .and_then(|g| g.changes.get(&e.name.to_lowercase()))
        {
            let (sign, color) = match change {
                Change::New => ("N", p.good),
                Change::Changed => ("M", p.warning),
                Change::Conflict => ("!", p.critical),
            };
            painter.text(
                pos2(text.right() - 4.0, text.center().y),
                Align2::RIGHT_CENTER,
                sign,
                theme::strong(),
                color,
            );
            text.max.x -= 20.0;
        }
        if e.is_offline() {
            glyph_at(
                painter,
                pos2(text.right() - 8.0, text.center().y),
                glyph::CLOUD,
                12.0,
                p.faint,
            );
            text.max.x -= 20.0;
        }
        if s.renaming.as_ref().is_some_and(|r| r.key == e.key()) {
            rename_box(ui, text.expand2(vec2(6.0, -2.0)), &e, s);
        } else {
            let ink = if faded { p.dim } else { p.text };
            let end = name(ui, text, &e, tab, theme::body(), ink, p);
            if let Some(below) = &e.below {
                let rest = text.with_min_x((end + 12.0).min(text.right()));
                line(painter, rest, below, theme::small(), p.faint, false);
            }
        }
        line(painter, at.time, &when(e.modified, s.now), theme::body(), p.dim, false);
        line(painter, at.kind, &e.kind_name(), theme::body(), p.dim, false);
        if !e.is_folder() {
            line(painter, at.size, &bytes(e.size), theme::body(), p.dim, true);
        }
    }
}

fn tiles(ui: &mut Ui, p: &Palette, view: Rect, tab: &mut Tab, s: &mut Shared, behind: &Response) {
    const GAP: f32 = 8.0;
    const WORDS: f32 = 40.0;
    let width = ui.available_width() - 16.0;
    let columns = (((width + GAP) / (s.config.tile + GAP)) as usize).max(1);
    let size = vec2((width + GAP) / columns as f32 - GAP, s.config.tile * 0.8 + WORDS);
    let step = size + vec2(GAP, GAP);
    tab.columns = columns;
    tab.page = ((view.height() / step.y) as usize).max(1) * columns;
    let rows = tab.len().div_ceil(columns);
    ui.set_height(rows as f32 * step.y + 16.0);
    let origin = ui.min_rect().min;
    let start = origin + vec2(8.0, 4.0);
    let place = |i: usize| {
        let at = vec2((i % columns) as f32 * step.x, (i / columns) as f32 * step.y);
        Rect::from_min_size(start + at, size)
    };
    if std::mem::take(&mut tab.reveal)
        && let Some(i) = tab.focus.as_ref().and_then(|f| tab.row_of(f))
    {
        ui.scroll_to_rect_animation(place(i), None, egui::style::ScrollAnimation::none());
    }
    let first = (view.top() / step.y).max(0.0) as usize * columns;
    let last = (((view.bottom() / step.y).ceil() as usize + 1) * columns).min(tab.len());
    let all = tab.len();
    frame(ui, p, tab, behind, origin, |r| {
        let hit = move |i: &usize| place(*i).translate(-origin.to_vec2()).intersects(r);
        let from = (r.top() / step.y).max(0.0) as usize * columns;
        let to = (((r.bottom() / step.y).max(0.0) as usize + 1) * columns).min(all);
        (from..to.max(from)).filter(hit).collect::<Vec<_>>()
    });
    for i in first.min(last)..last {
        let rect = place(i);
        let e = tab.item(i).clone();
        let r = file(ui, tab, s, i, &e, rect);
        if !ui.is_rect_visible(rect) {
            continue;
        }
        backdrop(ui, p, rect, tab, &e, &r);
        let painter = ui.painter();
        let path = tab.path(&e);
        let faded = e.is_hidden() || s.is_cut(&path);
        let picture = rect.with_max_y(rect.bottom() - WORDS).shrink(8.0);
        // In steps, so that changing the size a little does not load everything again.
        let sharp = ((picture.width().max(picture.height()) * ui.ctx().pixels_per_point()) / 64.0)
            .ceil() as u32
            * 64;
        let thumb = if e.is_folder() {
            None
        } else {
            s.icons.picture(ui.ctx(), path, &e, sharp.clamp(64, 512), Want::Any)
        };
        match thumb {
            Some(t) => {
                let tint = Color32::WHITE.gamma_multiply(if faded { 0.45 } else { 1.0 });
                let at = icons::fitted(painter, picture, &t, 6.0, tint);
                if e.kind == Kind::Video {
                    let c = at.center();
                    painter.circle_filled(c, 15.0, Color32::from_black_alpha(140));
                    glyph_at(painter, c + vec2(1.0, 0.0), glyph::PLAY, 13.0, Color32::WHITE);
                }
            }
            None => icons::large_sign(painter, picture, &e, p, faded),
        }
        let text = rect.with_min_y(rect.bottom() - WORDS).shrink2(vec2(8.0, 0.0));
        if s.renaming.as_ref().is_some_and(|r| r.key == e.key()) {
            rename_box(ui, text.with_max_y(text.top() + 24.0), &e, s);
            continue;
        }
        let ink = if faded { p.dim } else { p.text };
        let galley = elide(painter, &e.name, theme::body(), ink, text.width());
        let x = text.center().x - galley.size().x / 2.0;
        painter.galley(pos2(x, text.top()), galley, ink);
        let small = match &e.below {
            Some(below) => below.to_string(),
            None if e.is_folder() => String::new(),
            None => bytes(e.size),
        };
        let galley = elide(painter, &small, theme::small(), p.faint, text.width());
        let x = text.center().x - galley.size().x / 2.0;
        painter.galley(pos2(x, text.top() + 18.0), galley, p.faint);
    }
}

/// The name, with what was searched for in another colour. Returns where it ends.
fn name(ui: &Ui, rect: Rect, e: &Entry, tab: &Tab, font: FontId, ink: Color32, p: &Palette) -> f32 {
    use egui::text::{LayoutJob, TextFormat, TextWrapping};
    let hits: Vec<(usize, usize)> =
        tab.query.words().filter_map(|w| Some((query::find(&e.name, w)?, w.len()))).collect();
    if hits.is_empty() {
        return line(ui.painter(), rect, &e.name, font, ink, false);
    }
    let mut job = LayoutJob::default();
    let mut at = 0;
    let mut hits = hits;
    hits.sort_unstable();
    let mut add = |from: usize, to: usize, color| {
        if let Some(text) = e.name.get(from..to).filter(|t| !t.is_empty()) {
            job.append(text, 0.0, TextFormat::simple(font.clone(), color));
            return true;
        }
        from == to
    };
    for (from, length) in hits {
        let to = from + length;
        // Letters whose capitals are longer in bytes cannot be marked this simply.
        if from < at || !e.name.is_char_boundary(to.min(e.name.len())) || to > e.name.len() {
            continue;
        }
        add(at, from, ink);
        add(from, to, p.accent);
        at = to;
    }
    add(at, e.name.len(), ink);
    job.wrap = TextWrapping {
        max_width: rect.width().max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    ui.painter().galley(pos2(rect.left(), rect.center().y - size.y / 2.0), galley, ink);
    rect.left() + size.x
}

fn backdrop(ui: &Ui, p: &Palette, rect: Rect, tab: &Tab, e: &Entry, r: &Response) {
    let on = tab.is_selected(e);
    if on {
        ui.painter().rect_filled(rect, 6.0, p.selected);
    } else if r.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.text.gamma_multiply(0.05));
    }
    let focused = tab.focus.as_ref().is_some_and(|(b, n)| *n == e.name && *b == e.below);
    if focused && !on {
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, p.axis), StrokeKind::Inside);
    }
}

/// What happens to one file: clicks, double clicks, its menu, dragging it and dropping onto it.
fn file(ui: &mut Ui, tab: &mut Tab, s: &mut Shared, i: usize, e: &Entry, rect: Rect) -> Response {
    let r =
        ui.interact(rect, Id::unique(("file", tab.id, &e.below, &e.name)), Sense::click_and_drag());
    let on = tab.is_selected(e);
    r.widget_info(|| WidgetInfo::selected(Role::Row, true, on, &*e.name));
    if e.is_folder() {
        s.drops.push((rect, tab.path(e)));
    }
    let keys = ui.input(|i| i.modifiers);
    if r.double_clicked() && !keys.any() {
        s.todo.push(Do::Open(tab.path(e)));
    } else if r.clicked() {
        s.renaming = None;
        ui.ctx().memory_mut(|m| m.stop_text_input());
        match keys {
            k if k.shift => tab.select_to(i),
            k if k.command => tab.toggle(i),
            _ => tab.select_only(i),
        }
    }
    if r.middle_clicked() && e.is_folder() {
        s.todo.push(Do::NewTab(Some(tab.path(e))));
    }
    if r.secondary_clicked() && !on {
        tab.select_only(i);
    }
    if r.drag_started_by(PointerButton::Primary) {
        if !on {
            tab.select_only(i);
        }
        s.todo.push(Do::Drag(tab.chosen_paths()));
    }
    if r.context_menu_opened() || r.secondary_clicked() {
        r.context_menu(|ui| menu::files(ui, tab, s));
    }
    r
}

/// A frame pulled around files with the mouse. `inside` tells which ones it touches.
fn frame<I: IntoIterator<Item = usize>>(
    ui: &Ui,
    p: &Palette,
    tab: &mut Tab,
    behind: &Response,
    origin: Pos2,
    inside: impl FnOnce(Rect) -> I,
) {
    if behind.drag_started_by(PointerButton::Primary)
        && let Some(at) = ui.input(|i| i.pointer.press_origin())
    {
        let keep =
            if ui.input(|i| i.modifiers.command) { tab.selected.clone() } else { HashSet::new() };
        tab.frame = Some((at - origin.to_vec2(), keep));
    }
    if !behind.dragged() {
        tab.frame = None;
        return;
    }
    let Some((from, keep)) = tab.frame.clone() else { return };
    let Some(now) = ui.input(|i| i.pointer.interact_pos()) else { return };
    let r = Rect::from_two_pos(from, now - origin.to_vec2());
    let shown = r.translate(origin.to_vec2());
    let count = tab.len();
    tab.selected = keep;
    for i in inside(r).into_iter().filter(|i| *i < count) {
        let key = tab.item(i).key();
        tab.selected.insert(key);
    }
    tab.reconcile_focus();
    let painter =
        ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("frame")));
    let painter = painter.with_clip_rect(ui.clip_rect());
    painter.rect(
        shown,
        3.0,
        p.accent.gamma_multiply(0.12),
        Stroke::new(1.0, p.accent),
        StrokeKind::Inside,
    );
    // Goes on when the mouse leaves at the top or the bottom.
    let clip = ui.clip_rect();
    let beyond = (now.y - clip.bottom()).max(0.0) + (now.y - clip.top()).min(0.0);
    if beyond != 0.0 {
        ui.scroll_with_delta(vec2(0.0, -beyond * 0.3));
        ui.ctx().request_repaint();
    }
}

fn rename_box(ui: &mut Ui, rect: Rect, e: &Entry, s: &mut Shared) {
    let Some(r) = &mut s.renaming else { return };
    let id = Id::unique("rename");
    let edit = TextEdit::singleline(&mut r.text)
        .id(id)
        .margin(egui::Margin::symmetric(6, 2))
        .desired_width(rect.width());
    let field = ui.put(rect, edit);
    if std::mem::take(&mut r.fresh) {
        // Without the ending, which hardly anyone wants to change.
        let ending = if e.is_folder() { 0 } else { e.extension().chars().count() + 1 };
        let all = r.text.chars().count();
        let end = if ending > 1 && ending < all { all - ending } else { all };
        super::widgets::select(ui.ctx(), id, 0, end);
        return;
    }
    if !field.lost_focus() {
        return;
    }
    let (text, path) = (r.text.trim().to_owned(), r.path.clone());
    s.renaming = None;
    if !ui.input(|i| i.key_pressed(Press::Escape)) && !text.is_empty() && *text != *e.name {
        s.todo.push(Do::RenameTo(path, text));
    }
}

/// What the mouse would do with files that are pulled over the window.
pub fn mark_drop(ui: &Ui, p: &Palette, rect: Rect, text: &str) {
    let painter =
        ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
    painter.rect(
        rect,
        6.0,
        p.accent.gamma_multiply(0.12),
        Stroke::new(1.5, p.accent),
        StrokeKind::Inside,
    );
    let screen = ui.ctx().viewport_rect();
    let galley = painter.layout_no_wrap(text.to_owned(), theme::strong(), p.on_accent);
    let size = galley.size() + vec2(24.0, 12.0);
    let at = Rect::from_center_size(pos2(screen.center().x, screen.bottom() - 60.0), size);
    painter.rect_filled(at, 8.0, p.accent);
    painter.galley(at.min + vec2(12.0, 6.0), galley, p.on_accent);
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
}
