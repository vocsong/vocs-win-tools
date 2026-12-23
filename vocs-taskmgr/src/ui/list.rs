//! A table over any list of things: search, sort, keyboard and copy work the same on every page.

use super::icons::Icons;
use super::table::{self, Cell, Col, Source, Table};
use super::theme::{self, Palette};
use crate::model::files::Files;
use crate::model::query::contains;
use crate::model::snapshot::Snapshot;
use eframe::egui::{Event, LayerId, Popup, PopupKind, Pos2, Rect, Ui, pos2, vec2};
use std::borrow::Cow;
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::Arc;

/// What cells may need to draw themselves.
pub struct Look<'a> {
    pub icons: &'a mut Icons,
    pub files: &'a Files,
    pub snapshot: &'a Snapshot,
}

impl Look<'_> {
    /// A program icon, then its name.
    pub fn program(&mut self, cell: &Cell<'_>, path: Option<&Arc<str>>, name: &str) {
        let inner = cell.inner();
        self.icon(cell, pos2(inner.left(), inner.center().y - 8.0), path);
        let rest = inner.with_min_x(inner.left() + 24.0);
        let font = super::theme::body();
        super::widgets::line(&cell.painter, rest, name, font, cell.p.text, false);
    }

    pub fn icon(&mut self, cell: &Cell<'_>, at: Pos2, path: Option<&Arc<str>>) {
        let rect = Rect::from_min_size(at, vec2(16.0, 16.0));
        self.icons.paint(&cell.painter, rect, self.files, path, cell.p, false);
    }

    /// The process with this PID, drawn with its icon.
    pub fn process(&mut self, cell: &Cell<'_>, pid: u32, name: &str) {
        let path = self.snapshot.by_pid(pid).and_then(|p| p.info.path.clone());
        self.program(cell, path.as_ref(), name);
    }
}

pub trait Item<C: Copy> {
    /// Stays the same while the thing exists.
    fn key(&self) -> u64;

    fn text(&self, column: C) -> Cow<'_, str>;

    /// Sorts by this instead of the text.
    fn number(&self, _column: C) -> Option<f64> {
        None
    }

    /// Returns true if something inside the cell was pressed.
    fn paint(&self, cell: &Cell<'_>, column: C, _look: &mut Look<'_>) -> bool {
        cell.text(&self.text(column));
        false
    }
}

pub struct List<C> {
    id: &'static str,
    columns: Vec<Col<C>>,
    sort: (C, bool),
    pub search: String,
    pub selected: Option<u64>,
    order: Vec<usize>,
    /// What `order` was made from: version of the data, search text, sort.
    made: Option<(u64, String, (C, bool))>,
    page: usize,
    reveal: bool,
}

pub struct Shown<C> {
    /// Index into the items.
    pub opened: Option<usize>,
    pub menu: Option<(usize, Pos2)>,
    pub pressed: Option<(usize, C)>,
}

impl<C: Copy + PartialEq + Hash + Debug> List<C> {
    pub fn new(id: &'static str, columns: Vec<Col<C>>, sort: C, descending: bool) -> Self {
        Self {
            id,
            columns,
            sort: (sort, descending),
            search: String::new(),
            selected: None,
            order: Vec::new(),
            made: None,
            page: 10,
            reveal: false,
        }
    }

    /// Switch datasets while preserving the filter and sort. Even the same
    /// version can refer to different items (e.g. two processes while paused).
    pub fn change_source(&mut self) {
        self.made = None;
        self.order.clear();
        self.selected = None;
        self.reveal = false;
    }

    /// How many items match the search.
    pub fn matches(&self) -> usize {
        self.order.len()
    }

    fn arrange<T: Item<C>>(&mut self, items: &[T], version: u64) {
        let wanted = (version, self.search.clone(), self.sort);
        if self.made.as_ref() == Some(&wanted) && self.order.iter().all(|&i| i < items.len()) {
            return;
        }
        let words: Vec<String> = self.search.split_whitespace().map(str::to_lowercase).collect();
        self.order = (0..items.len())
            .filter(|&i| {
                words.iter().all(|w| self.columns.iter().any(|c| contains(&items[i].text(c.id), w)))
            })
            .collect();
        sort_by_column(&mut self.order, items, self.sort);
        self.made = Some(wanted);
    }

    /// `version` must change whenever the items do.
    pub fn show<T: Item<C>>(
        &mut self,
        ui: &mut Ui,
        items: &[T],
        version: u64,
        look: &mut Look<'_>,
    ) -> Shown<C> {
        self.arrange(items, version);
        let mut shown = Shown { opened: None, menu: None, pressed: None };
        let at = self.order.iter().position(|&i| Some(items[i].key()) == self.selected);
        if let Some(to) = table::navigate(ui, at, self.order.len(), self.page) {
            self.selected = Some(items[self.order[to]].key());
            self.reveal = true;
        }
        let at = self.order.iter().position(|&i| Some(items[i].key()) == self.selected);
        let quiet = !ui.ctx().egui_wants_keyboard_input();
        if let Some(at) = at.filter(|_| quiet) {
            let index = self.order[at];
            if ui.input(|i| i.key_pressed(eframe::egui::Key::Enter)) {
                shown.opened = Some(index);
            }
            if ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) {
                ui.ctx().copy_text(self.line(&items[index]));
            }
        }

        let columns = self.columns.iter().map(|c| c.id).collect();
        let mut table =
            Table::new(self.id, &mut self.columns, self.order.len()).sort(self.sort.0, self.sort.1);
        table.scroll_to = at.filter(|_| std::mem::take(&mut self.reveal));
        let mut rows = Items {
            items,
            order: &self.order,
            selected: self.selected,
            columns,
            look,
            pressed: None,
        };
        let out = table.show(ui, &mut rows);
        shown.pressed = rows.pressed;
        self.page = out.visible_rows;
        if let Some(column) = out.sort {
            let descending = if self.sort.0 == column {
                !self.sort.1
            } else {
                // Biggest first for numbers, A to Z for text.
                items.first().is_some_and(|i| i.number(column).is_some())
            };
            self.sort = (column, descending);
        }
        let index = |row: Option<usize>| row.and_then(|r| self.order.get(r).copied());
        if let Some(i) = index(out.clicked).or(index(out.menu.map(|m| m.0))) {
            self.selected = Some(items[i].key());
        }
        shown.opened = shown.opened.or(index(out.double_clicked));
        shown.menu = out.menu.and_then(|(row, at)| Some((index(Some(row))?, at)));
        shown
    }

    /// One item as tab-separated text, for the clipboard.
    pub fn line<T: Item<C>>(&self, item: &T) -> String {
        let cells: Vec<_> = self.columns.iter().map(|c| item.text(c.id)).collect();
        cells.join("\t")
    }
}

fn sort_by_column<T: Item<C>, C: Copy>(order: &mut [usize], items: &[T], sort: (C, bool)) {
    let (column, descending) = sort;
    // Made once per item, as building the text of a cell can be slow.
    let mut keys: Vec<(Option<f64>, String, usize)> = order
        .iter()
        .map(|&i| match items[i].number(column) {
            Some(n) => (Some(n), String::new(), i),
            None => (None, items[i].text(column).to_lowercase(), i),
        })
        .collect();
    keys.sort_by(|a, b| {
        let order = match (a.0, b.0) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            // Rows with nothing to show go last whichever way the column is sorted.
            _ => match (a.1.is_empty(), b.1.is_empty()) {
                (false, false) => a.1.cmp(&b.1),
                (x, y) => return x.cmp(&y).then(a.2.cmp(&b.2)),
            },
        };
        let order = if descending { order.reverse() } else { order };
        order.then(a.2.cmp(&b.2))
    });
    for (slot, key) in order.iter_mut().zip(keys) {
        *slot = key.2;
    }
}

struct Items<'a, 'b, T, C> {
    items: &'a [T],
    order: &'a [usize],
    selected: Option<u64>,
    columns: Vec<C>,
    look: &'a mut Look<'b>,
    pressed: Option<(usize, C)>,
}

impl<T: Item<C>, C: Copy + PartialEq + Hash + Debug> Source for Items<'_, '_, T, C> {
    type Column = C;

    fn key(&self, row: usize) -> u64 {
        self.items[self.order[row]].key()
    }

    fn selected(&self, row: usize) -> bool {
        self.selected == Some(self.key(row))
    }

    fn label(&self, row: usize) -> String {
        let item = &self.items[self.order[row]];
        let cells = self.columns.iter().map(|c| item.text(*c)).filter(|t| !t.is_empty());
        cells.collect::<Vec<_>>().join(", ")
    }

    fn cell(&mut self, cell: &Cell<'_>, row: usize, column: C) {
        let index = self.order[row];
        if self.items[index].paint(cell, column, self.look) {
            self.pressed = Some((index, column));
        }
    }
}

/// A menu opened by right-clicking something that may have moved or scrolled away since.
#[derive(Default)]
pub struct MenuAt {
    at: Option<Pos2>,
    count: u64,
}

impl MenuAt {
    pub fn open(&mut self, at: Pos2) {
        self.at = Some(at);
        self.count += 1;
    }

    pub fn is_open(&self) -> bool {
        self.at.is_some()
    }

    pub fn show(&mut self, ui: &Ui, add: impl FnOnce(&mut Ui)) {
        let Some(at) = self.at else { return };
        let mut open = true;
        // A new ID each time, so a second right-click moves the menu instead of closing it.
        let id = ui.scope_id().with(("menu", self.count));
        Popup::new(id, ui.ctx().clone(), at, LayerId::background())
            .kind(PopupKind::Menu)
            .open_bool(&mut open)
            .show(|ui| {
                let p = Palette::of(ui.visuals());
                ui.style_mut().visuals.widgets.inactive.weak_bg_fill = p.raised;
                ui.style_mut().visuals.widgets.inactive.bg_stroke.width = 0.0;
                ui.set_width(theme::MENU_WIDTH);
                add(ui);
            });
        if !open {
            self.at = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Item<char> for (&str, f64) {
        fn key(&self) -> u64 {
            self.1 as u64
        }
        fn text(&self, column: char) -> Cow<'_, str> {
            if column == 'n' { self.1.to_string().into() } else { self.0.into() }
        }
        fn number(&self, column: char) -> Option<f64> {
            (column == 'n').then_some(self.1)
        }
    }

    #[test]
    fn sorts_numbers_as_numbers_and_blanks_last() {
        let items = [("b", 10.0), ("", 9.0), ("A", 100.0), ("c", 1.0)];
        let sorted = |sort| {
            let mut order = vec![0, 1, 2, 3];
            sort_by_column(&mut order, &items, sort);
            order
        };
        assert_eq!(sorted(('n', false)), [3, 1, 0, 2]);
        assert_eq!(sorted(('n', true)), [2, 0, 1, 3]);
        assert_eq!(sorted(('t', false)), [2, 0, 3, 1]);
        assert_eq!(sorted(('t', true)), [3, 0, 2, 1]);
    }

    #[test]
    fn a_new_source_invalidates_filtered_indices_while_paused() {
        let mut list = List::new("test", vec![Col::new('t', "Text", 80.0)], 't', false);
        list.search = "open".into();
        let mut rows = [("closed", 0.0); 6];
        rows[5] = ("open", 42.0);
        list.arrange(&rows, 1);
        assert_eq!(list.order, [5]);
        list.selected = Some(42);
        list.change_source();
        list.arrange(&[("open", 1.0)], 1);
        assert_eq!(list.order, [0]);
        assert!(list.selected.is_none());
        list.change_source();
        list.arrange(&[("closed", 1.0)], 1);
        assert!(list.order.is_empty());
    }

    #[test]
    fn every_word_has_to_match_somewhere() {
        let items = [("web server", 3000.0), ("web worker", 1.0), ("database", 3000.0)];
        let columns = vec![Col::new('t', "Text", 80.0), Col::new('n', "Number", 80.0)];
        let mut list = List::new("test", columns, 't', false);
        list.search = "3000 WEB".into();
        list.arrange(&items, 1);
        assert_eq!(list.order, [0]);
        list.search.clear();
        list.arrange(&items, 1);
        assert_eq!(list.matches(), 3);
        assert_eq!(list.line(&items[0]), "web server\t3000");
    }
}
