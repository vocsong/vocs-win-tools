//! A table that stays fast with thousands of rows, because only what is visible gets drawn.
//!
//! The header stays put while the rows scroll, and the first column stays in view when scrolling
//! sideways.

use super::theme::{self, Palette, glyph};
use super::widgets::{elide, glyph_at, line};
use eframe::egui::{
    self, Color32, CursorIcon, Id, Painter, Pos2, Rect, Response, ScrollArea, Sense, Stroke, Ui,
    UiBuilder, WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::fmt::Debug;
use std::hash::Hash;

pub const ROW: f32 = 34.0;
const HEADER: f32 = 34.0;
pub const PAD: f32 = 8.0;
const MIN_WIDTH: f32 = 36.0;
/// The first column starts a little further in, clear of the round corners of a marked row.
const LEAD: f32 = 6.0;

#[derive(Clone, Debug)]
pub struct Col<C> {
    pub id: C,
    pub title: &'static str,
    pub help: &'static str,
    pub width: f32,
    pub numeric: bool,
}

impl<C> Col<C> {
    pub fn new(id: C, title: &'static str, width: f32) -> Self {
        Self { id, title, help: "", width, numeric: false }
    }

    pub fn number(mut self) -> Self {
        self.numeric = true;
        self
    }

    pub fn help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }
}

/// Where the rows come from.
pub trait Source {
    type Column: Copy + PartialEq + Hash + Debug;

    /// Stays the same for a row wherever it moves to.
    fn key(&self, row: usize) -> u64;
    fn selected(&self, _row: usize) -> bool {
        false
    }
    /// What a screen reader says.
    fn label(&self, row: usize) -> String;
    fn cell(&mut self, cell: &Cell<'_>, row: usize, column: Self::Column);
}

pub struct Cell<'a> {
    pub ui: &'a Ui,
    pub painter: Painter,
    /// Without padding.
    pub rect: Rect,
    pub p: &'static Palette,
    pub numeric: bool,
    pub id: Id,
}

impl Cell<'_> {
    pub fn inner(&self) -> Rect {
        self.rect.shrink2(vec2(PAD, 0.0))
    }

    pub fn text(&self, text: &str) -> f32 {
        self.colored(text, self.p.text)
    }

    pub fn dim(&self, text: &str) -> f32 {
        self.colored(text, self.p.dim)
    }

    pub fn colored(&self, text: &str, color: Color32) -> f32 {
        line(&self.painter, self.inner(), text, theme::body(), color, self.numeric)
    }

    /// An icon in a status colour, then words in the normal text colour.
    pub fn status(&self, glyph: &str, color: Color32, text: &str) {
        let inner = self.inner();
        glyph_at(&self.painter, pos2(inner.left() + 7.0, inner.center().y), glyph, 12.0, color);
        let rest = inner.with_min_x(inner.left() + 20.0);
        line(&self.painter, rest, text, theme::body(), self.p.text, false);
    }
}

pub struct Table<'a, C> {
    pub id: Id,
    pub columns: &'a mut Vec<Col<C>>,
    pub sort: Option<(C, bool)>,
    pub rows: usize,
    pub scroll_to: Option<usize>,
    /// Headers can be dragged to another place.
    pub movable: bool,
    /// How wide the first column may grow to fill the page.
    pub stretch: f32,
}

pub struct Output<C> {
    pub sort: Option<C>,
    pub clicked: Option<usize>,
    pub double_clicked: Option<usize>,
    pub menu: Option<(usize, Pos2)>,
    pub header_menu: Option<Pos2>,
    /// Columns were resized or moved.
    pub changed: bool,
    pub visible_rows: usize,
    /// The pointer is over the rows.
    pub hovering: bool,
}

impl<C> Default for Output<C> {
    fn default() -> Self {
        Self {
            sort: None,
            clicked: None,
            double_clicked: None,
            menu: None,
            header_menu: None,
            changed: false,
            visible_rows: 0,
            hovering: false,
        }
    }
}

impl<'a, C: Copy + PartialEq + Hash + Debug> Table<'a, C> {
    pub fn new(id: &str, columns: &'a mut Vec<Col<C>>, rows: usize) -> Self {
        Self {
            id: Id::unique(id),
            columns,
            sort: None,
            rows,
            scroll_to: None,
            movable: false,
            stretch: 0.0,
        }
    }

    pub fn sort(mut self, column: C, descending: bool) -> Self {
        self.sort = Some((column, descending));
        self
    }

    pub fn show<S: Source<Column = C>>(self, ui: &mut Ui, source: &mut S) -> Output<C> {
        let mut out = Output::default();
        let p = Palette::of(ui.visuals());
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let header = full.with_max_y(full.top() + HEADER);
        let body = full.with_min_y(header.bottom());
        let own = pinned_width(self.columns, full.width());
        let others: f32 = self.columns.iter().skip(1).map(|c| c.width).sum();
        let pinned = own.max((full.width() - others - 12.0).min(self.stretch));
        let total = pinned + others;
        out.visible_rows = (body.height() / ROW).floor() as usize;

        let mut inside = ui.new_child(UiBuilder::new().max_rect(body));
        let mut area = ScrollArea::both().id_salt(self.id).auto_shrink(false);
        if let Some(row) = self.scroll_to {
            let state = egui::scroll_area::State::load(ui.ctx(), scroll_id(&inside, self.id));
            let now = state.map_or(0.0, |s| s.clamped_offset().y);
            if let Some(y) = offset_to_show(row, now, body.height()) {
                area = area.vertical_scroll_offset(y);
            }
        }
        let columns = &*self.columns;
        let shown = area.show_viewport(&mut inside, |ui, view| {
            ui.set_min_size(vec2(total, self.rows as f32 * ROW));
            let origin = ui.min_rect().min;
            let clip = ui.clip_rect();
            let first = (view.min.y / ROW).floor().max(0.0) as usize;
            let last = ((view.max.y / ROW).ceil().max(0.0) as usize).min(self.rows);
            for row in first..last {
                let top = origin.y + row as f32 * ROW;
                let rect = Rect::from_min_size(pos2(clip.left(), top), vec2(clip.width(), ROW));
                let id = self.id.with(source.key(row));
                let r = ui.interact(rect, id, Sense::click());
                let selected = source.selected(row);
                r.widget_info(|| {
                    WidgetInfo::selected(Role::Row, true, selected, source.label(row))
                });
                if selected {
                    mark(ui, rect, p.selected);
                } else if r.contains_pointer() {
                    mark(ui, rect, p.hover);
                }
                note(&r, row, &mut out);
                draw_row(ui, columns, pinned, source, row, rect, origin.x, id, p);
            }
        });
        let scrolled = shown.state.clamped_offset().x;
        // Below the last row there is still table to hover, but nothing to act on.
        out.hovering |= ui.rect_contains_pointer(shown.inner_rect);
        self.header(ui, header, (pinned, pinned > own), scrolled, p, &mut out);
        out
    }

    fn header(
        self,
        ui: &mut Ui,
        rect: Rect,
        (pinned, stretched): (f32, bool),
        scrolled: f32,
        p: &Palette,
        out: &mut Output<C>,
    ) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, p.surface);
        let background = ui.interact(rect, self.id.with("header"), Sense::click());
        if background.secondary_clicked() {
            out.header_menu = background.interact_pointer_pos();
        }
        let mut edges = Vec::with_capacity(self.columns.len());
        let mut x = rect.left() + pinned - scrolled;
        edges.push((x - pinned, x));
        for c in self.columns.iter().skip(1) {
            edges.push((x, x + c.width));
            x += c.width;
        }
        // The first column does not scroll sideways.
        if let Some(first) = edges.first_mut() {
            *first = (rect.left(), rect.left() + pinned);
        }
        let mut moved = None;
        let mut resized = None;
        for (i, c) in self.columns.iter().enumerate().rev() {
            let (left, right) = edges[i];
            let cell = Rect::from_x_y_ranges(left..=right, rect.y_range());
            let clip = if i == 0 { rect } else { rect.with_min_x(rect.left() + pinned) };
            if !clip.intersects(cell) {
                continue;
            }
            let visible = cell.intersect(clip);
            let sense =
                if self.movable && i > 0 { Sense::click_and_drag() } else { Sense::click() };
            let r = ui.interact(visible, self.id.with(("title", c.id)), sense);
            r.widget_info(|| WidgetInfo::labeled(Role::ColumnHeader, true, c.title));
            let sorted = self.sort.filter(|(id, _)| *id == c.id);
            let painter = ui.painter_at(visible);
            if i == 0 {
                painter.rect_filled(visible, 0.0, p.surface);
            }
            if r.hovered() || r.dragged() {
                painter.rect_filled(visible, 0.0, p.hover);
            }
            let color = if sorted.is_some() { p.text } else { p.dim };
            let lead = if i == 0 { LEAD } else { 0.0 };
            let inner = cell.with_min_x(cell.left() + lead).shrink2(vec2(PAD, 0.0));
            let title = elide(&painter, c.title, theme::small(), color, inner.width());
            let size = title.size();
            // The arrow is on the open side, so numbers and their title still line up.
            let (x, beside) = if c.numeric {
                (inner.right() - size.x, inner.right() - size.x - 9.0)
            } else {
                (inner.left(), inner.left() + size.x + 9.0)
            };
            painter.galley(pos2(x, cell.center().y - size.y / 2.0), title, color);
            if let Some((_, descending)) = sorted {
                let arrow = if descending { glyph::DOWN } else { glyph::UP };
                glyph_at(&painter, pos2(beside, cell.center().y), arrow, 8.0, p.text);
            }
            if r.clicked() {
                out.sort = Some(c.id);
            }
            if r.secondary_clicked() {
                out.header_menu = r.interact_pointer_pos();
            }
            if let Some(pointer) =
                r.interact_pointer_pos().filter(|_| r.dragged() || r.drag_stopped())
            {
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                let to = edges
                    .iter()
                    .position(|(a, b)| pointer.x < (a + b) / 2.0)
                    .unwrap_or(edges.len())
                    .max(1);
                let x = edges.get(to).map_or(edges[edges.len() - 1].1, |e| e.0);
                ui.painter().vline(x, rect.y_range(), Stroke::new(2.0, p.accent));
                if r.drag_stopped() {
                    moved = Some((i, to));
                }
            }
            let shown_help = if c.help.is_empty() { None } else { Some(c.help) };
            if let Some(help) = shown_help.filter(|_| !r.dragged()) {
                r.on_hover_text(help);
            }

            // A column that fills the page has no width of its own to drag.
            let fixed = i == 0 && stretched;
            if !fixed && right > clip.left() + 2.0 && right < rect.right() + 4.0 {
                let grip = Rect::from_x_y_ranges(right - 4.0..=right + 4.0, rect.y_range());
                let g = ui
                    .interact(grip, self.id.with(("grip", c.id)), Sense::click_and_drag())
                    .on_hover_and_drag_cursor(CursorIcon::ResizeHorizontal);
                let active = g.hovered() || g.dragged();
                if active {
                    let stroke = Stroke::new(1.0, p.accent);
                    ui.painter().vline(right - 0.5, rect.y_range().shrink(6.0), stroke);
                }
                if g.dragged()
                    && let Some(pointer) = g.interact_pointer_pos()
                {
                    resized = Some((i, (pointer.x - left).max(MIN_WIDTH)));
                }
            }
        }
        painter.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, p.line));
        if let Some((i, width)) = resized
            && self.columns[i].width != width
        {
            self.columns[i].width = width;
            out.changed = true;
        }
        if let Some((from, to)) = moved
            && from != to
            && from + 1 != to
        {
            let c = self.columns.remove(from);
            self.columns.insert(if to > from { to - 1 } else { to }, c);
            out.changed = true;
        }
    }
}

/// Behind the row under the pointer and the selected ones.
fn mark(ui: &Ui, row: Rect, color: Color32) {
    ui.painter().rect_filled(row.shrink2(vec2(4.0, 1.0)), 7.0, color);
}

fn note<C>(r: &Response, row: usize, out: &mut Output<C>) {
    if r.double_clicked() {
        out.double_clicked = Some(row);
    }
    if r.clicked() {
        out.clicked = Some(row);
    }
    if r.secondary_clicked() {
        out.menu = r.interact_pointer_pos().map(|pos| (row, pos));
    }
}

#[expect(clippy::too_many_arguments)]
fn draw_row<S: Source>(
    ui: &Ui,
    columns: &[Col<S::Column>],
    pinned: f32,
    source: &mut S,
    row: usize,
    rect: Rect,
    left: f32,
    id: Id,
    p: &'static Palette,
) {
    let mut x = left;
    for (i, c) in columns.iter().enumerate() {
        let start = if i == 0 { rect.left() } else { x };
        let width = if i == 0 { pinned } else { c.width };
        x += width;
        let cell = Rect::from_x_y_ranges(start..=start + width, rect.y_range());
        let clip = if i == 0 { rect } else { rect.with_min_x(rect.left() + pinned) };
        let visible = cell.intersect(clip);
        if !visible.is_positive() || !ui.is_rect_visible(visible) {
            continue;
        }
        let lead = if i == 0 { LEAD } else { 0.0 };
        let cell = Cell {
            ui,
            painter: ui.painter_at(visible),
            rect: cell.with_min_x(cell.left() + lead),
            p,
            numeric: c.numeric,
            id: id.with(c.id),
        };
        source.cell(&cell, row, c.id);
    }
}

/// The first column stays in view, so in a narrow table it leaves half of it to the others.
fn pinned_width<C>(columns: &[Col<C>], view: f32) -> f32 {
    columns.first().map_or(0.0, |c| c.width.min((view / 2.0).max(130.0)))
}

fn scroll_id(ui: &Ui, salt: Id) -> Id {
    ui.make_persistent_id(salt)
}

/// The smallest scroll that brings a row into view, or `None` if it already is.
fn offset_to_show(row: usize, offset: f32, height: f32) -> Option<f32> {
    let (top, bottom) = (row as f32 * ROW, (row + 1) as f32 * ROW);
    if top < offset {
        Some(top)
    } else if bottom > offset + height {
        Some(bottom - height + 4.0)
    } else {
        None
    }
}

/// Moves a selection with the keyboard. Returns the new row.
pub fn navigate(ui: &Ui, at: Option<usize>, rows: usize, page: usize) -> Option<usize> {
    if rows == 0 || ui.ctx().egui_wants_keyboard_input() || egui::Popup::is_any_open(ui.ctx()) {
        return None;
    }
    let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
    let last = rows - 1;
    let page = page.saturating_sub(1).max(1);
    let to = if pressed(egui::Key::ArrowDown) {
        at.map_or(0, |i| i + 1)
    } else if pressed(egui::Key::ArrowUp) {
        at.map_or(last, |i| i.saturating_sub(1))
    } else if pressed(egui::Key::PageDown) {
        at.unwrap_or(0) + page
    } else if pressed(egui::Key::PageUp) {
        at.unwrap_or(0).saturating_sub(page)
    } else if pressed(egui::Key::Home) {
        0
    } else if pressed(egui::Key::End) {
        last
    } else {
        return None;
    };
    Some(to.min(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolls_only_as_far_as_needed() {
        let height = ROW * 10.0;
        assert_eq!(offset_to_show(5, 0.0, height), None);
        assert_eq!(offset_to_show(2, ROW * 4.0, height), Some(ROW * 2.0));
        assert_eq!(offset_to_show(10, 0.0, height), Some(ROW + 4.0));
    }
}
