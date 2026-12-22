//! The line at the top: back and forward, where one is, and the search box.

use super::tab::{Tab, folder_name};
use super::theme::{self, Palette, glyph};
use super::widgets::{glyph_at, icon, icon_button, line, named};
use super::{Do, Shared};
use crate::model::config::View;
use crate::model::visits;
use crate::sys::list;
use crate::sys::places::typed;
use eframe::egui::{
    self, Area, Frame, Id, Key, Margin, Order, Rect, RichText, Sense, TextEdit, Ui, UiBuilder,
    WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

pub const HEIGHT: f32 = 46.0;
pub const SEARCH: &str = "search";

/// The path while it is being typed.
pub struct Typing {
    text: String,
    fresh: bool,
    offers: Vec<PathBuf>,
    /// Which text the offers are for.
    made_for: Option<String>,
    asked: Option<Receiver<(String, Vec<PathBuf>)>>,
    chosen: Option<usize>,
}

impl Typing {
    pub fn new(folder: Option<&Path>) -> Self {
        Self {
            text: folder.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(),
            fresh: true,
            offers: Vec::new(),
            made_for: None,
            asked: None,
            chosen: None,
        }
    }
}

pub fn show(ui: &mut Ui, p: &Palette, rect: Rect, tab: &mut Tab, s: &mut Shared) {
    let middle = rect.shrink2(vec2(6.0, 9.0));
    ui.scope_builder(UiBuilder::new().max_rect(middle), |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let mut button = |ui: &mut Ui, on, sign, name: &str, what| {
                let r = ui.add_enabled_ui(on, |ui| icon_button(ui, sign, name)).inner;
                if r.clicked() {
                    s.todo.push(what);
                }
            };
            button(ui, tab.can_go_back(), glyph::LEFT, "Back", Do::Back);
            button(ui, tab.can_go_forward(), glyph::FORWARD, "Forward", Do::Forward);
            button(ui, tab.folder.is_some(), glyph::UPWARD, "Up", Do::Up);
        });
    });
    // From the right: more, preview, view, search. The path gets what is left.
    let right = middle.right();
    let buttons = Rect::from_min_max(pos2(right - 92.0, middle.top()), middle.max);
    ui.scope_builder(UiBuilder::new().max_rect(buttons), |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let tiles = super::files::view_of(tab, s) == View::Tiles;
            let (sign, name) =
                if tiles { (glyph::LIST, "Show as list") } else { (glyph::TILES, "Show as tiles") };
            if icon_button(ui, sign, name).clicked() {
                s.todo.push(Do::View);
            }
            let name = if s.config.preview { "Hide preview" } else { "Show preview" };
            if icon_button(ui, glyph::PREVIEW, name).clicked() {
                s.config.preview = !s.config.preview;
            }
            if icon_button(ui, glyph::SETTINGS, "Settings").clicked() {
                s.todo.push(Do::Settings);
            }
        });
    });
    let width = (rect.width() * 0.28).clamp(110.0, 260.0);
    let box_at = Rect::from_min_max(
        pos2(buttons.left() - width - 8.0, middle.top()),
        pos2(buttons.left() - 8.0, middle.bottom()),
    );
    search(ui, p, box_at, tab, s);
    let path = Rect::from_min_max(
        pos2(middle.left() + 100.0, middle.top()),
        pos2(box_at.left() - 10.0, middle.bottom()),
    );
    if s.typing.is_some() {
        path_box(ui, p, path, tab, s);
    } else {
        crumbs(ui, p, path, tab, s);
    }
}

fn search(ui: &mut Ui, p: &Palette, rect: Rect, tab: &mut Tab, s: &mut Shared) {
    let id = Id::unique(SEARCH);
    let edit = TextEdit::singleline(&mut tab.search)
        .id(id)
        .hint_text(RichText::new("Search").color(p.faint))
        .prefix(icon(glyph::SEARCH).size(12.0).color(p.dim))
        .margin(Margin::symmetric(9, 5))
        .desired_width(rect.width());
    let r = ui.put(rect, edit);
    ui.ctx().accesskit_node_builder(r.id, |node| node.set_label("Search"));
    if r.changed() {
        tab.search_changed();
    }
    if r.lost_focus() {
        let (enter, escape) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
        if enter {
            s.todo.push(Do::OpenChosen);
        } else if escape && !tab.search.is_empty() {
            tab.search.clear();
            tab.search_changed();
        }
    }
    let r = if tab.search.is_empty() { r.on_hover_text(HINT) } else { r };
    if !tab.search.is_empty() && !r.has_focus() {
        let at =
            Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(20.0, 20.0));
        let x =
            named(ui.interact(at, id.with("clear"), Sense::click()), Role::Button, "Clear search");
        glyph_at(
            ui.painter(),
            at.center(),
            glyph::CLOSE,
            9.0,
            if x.hovered() { p.text } else { p.dim },
        );
        if x.clicked() {
            tab.search.clear();
            tab.search_changed();
        }
    }
}

const HINT: &str = "Just start typing. Also works:\n\
    ext:pdf   kind:picture   size:>10mb\n\
    date:today   date:2026-03   *.log\n\
    text:\"inside the file\"   -without";

fn crumbs(ui: &mut Ui, p: &Palette, rect: Rect, tab: &Tab, s: &mut Shared) {
    // A click beside the folders starts typing.
    let behind = ui.interact(rect, Id::unique("path"), Sense::click());
    let said = tab.folder.as_ref().map_or("Home".into(), |f| f.to_string_lossy().into_owned());
    behind.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Path: {said}")));
    if behind.hovered() {
        ui.painter().rect_filled(rect, 7.0, p.text.gamma_multiply(0.04));
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    if behind.clicked() {
        s.todo.push(Do::TypePath);
    }
    let mut parts: Vec<(String, Option<PathBuf>)> = vec![("Home".into(), None)];
    if let Some(folder) = &tab.folder {
        let mut above: Vec<&Path> =
            folder.ancestors().filter(|a| !a.as_os_str().is_empty()).collect();
        above.reverse();
        parts.extend(above.into_iter().map(|a| (folder_name(a), Some(a.to_owned()))));
    }
    let last = parts.len() - 1;
    let wide = |text: &str, font| {
        ui.painter().layout_no_wrap(text.to_owned(), font, p.text).size().x.min(220.0) + 14.0
    };
    let widths: Vec<f32> = parts
        .iter()
        .enumerate()
        .map(|(i, (name, _))| match i {
            0 => 26.0,
            i if i == last => wide(name, theme::strong()),
            _ => wide(name, theme::body()),
        })
        .collect();
    // Without room for all, the ones next to the start are left out.
    const STEP: f32 = 12.0;
    let mut first = 1.min(last);
    let needed = |first: usize| widths[0] + widths[first..].iter().map(|w| w + STEP).sum::<f32>();
    while first < last && needed(first) > rect.width() {
        first += 1;
    }
    let mut x = rect.left() + 2.0;
    for (i, (name, to)) in parts.iter().enumerate() {
        if i > 0 && i < first {
            continue;
        }
        if i > 0 {
            let at = pos2(x + STEP / 2.0 - 1.0, rect.center().y);
            let sign = if i == first && first > 1 { glyph::MORE } else { glyph::RIGHT };
            glyph_at(ui.painter(), at, sign, 8.0, p.faint);
            x += STEP;
        }
        let at = Rect::from_min_size(
            pos2(x, rect.top() + 2.0),
            vec2(widths[i].min(rect.right() - x), rect.height() - 4.0),
        );
        if at.width() < 12.0 {
            break;
        }
        let r = named(ui.interact(at, Id::unique(("crumb", i)), Sense::click()), Role::Link, name);
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(at, 6.0, p.text.gamma_multiply(0.07));
        }
        let ink = if i == last { p.text } else { p.dim };
        if i == 0 {
            glyph_at(ui.painter(), at.center(), glyph::HOME, 13.0, ink);
        } else {
            let font = if i == last { theme::strong() } else { theme::body() };
            line(ui.painter(), at.shrink2(vec2(7.0, 0.0)), name, font, ink, false);
        }
        if let Some(to) = to {
            s.drops.push((at, to.clone()));
        }
        if r.clicked() {
            s.todo.push(Do::Go(to.clone()));
        } else if r.middle_clicked() {
            s.todo.push(Do::NewTab(to.clone()));
        }
        x += widths[i];
    }
}

fn path_box(ui: &mut Ui, p: &Palette, rect: Rect, tab: &Tab, s: &mut Shared) {
    let Some(mut t) = s.typing.take() else { return };
    let id = Id::unique("type path");
    let (up, down, tabbed) = ui.input_mut(|i| {
        let none = egui::Modifiers::NONE;
        (
            i.consume_key(none, Key::ArrowUp),
            i.consume_key(none, Key::ArrowDown),
            i.consume_key(none, Key::Tab),
        )
    });
    let edit = TextEdit::singleline(&mut t.text)
        .id(id)
        .hint_text(
            RichText::new("A path, or part of the name of a folder you were in").color(p.faint),
        )
        .margin(Margin::symmetric(9, 5))
        .lock_focus(true)
        .desired_width(rect.width());
    let r = ui.put(rect, edit);
    ui.ctx().accesskit_node_builder(r.id, |node| node.set_label("Path"));
    if std::mem::take(&mut t.fresh) {
        super::widgets::select(ui.ctx(), id, 0, t.text.chars().count());
        t.made_for = Some(t.text.clone());
        t.offers = visits::find(&s.config.visits, "", s.now)
            .into_iter()
            .filter(|v| Some(*v) != tab.folder.as_deref())
            .take(8)
            .map(Path::to_owned)
            .collect();
        s.typing = Some(t);
        return;
    }
    let from = tab.folder.clone().unwrap_or_else(|| "C:\\".into());
    offers(ui, &mut t, &from, s);
    let count = t.offers.len();
    if down && count > 0 {
        t.chosen = Some(t.chosen.map_or(0, |c| (c + 1) % count));
    }
    if up && count > 0 {
        t.chosen = Some(t.chosen.map_or(count - 1, |c| (c + count - 1) % count));
    }
    if tabbed && let Some(offer) = t.offers.get(t.chosen.unwrap_or(0)) {
        t.text = format!("{}\\", offer.to_string_lossy().trim_end_matches('\\'));
        super::widgets::cursor_to_end(ui.ctx(), id, &t.text);
    }
    let mut go = None;
    if !t.offers.is_empty() {
        Area::new(Id::unique("offers"))
            .order(Order::Foreground)
            .fixed_pos(rect.left_bottom() + vec2(0.0, 4.0))
            .show(ui.ctx(), |ui| {
                Frame::menu(ui.style()).show(ui, |ui| {
                    ui.set_width(rect.width() - 14.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, offer) in t.offers.iter().enumerate() {
                        let (at, r) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 27.0), Sense::click());
                        let r = named(r, Role::ListBoxOption, &offer.to_string_lossy());
                        if t.chosen == Some(i) || r.hovered() {
                            ui.painter().rect_filled(
                                at,
                                6.0,
                                if t.chosen == Some(i) { p.selected } else { p.hover },
                            );
                        }
                        let inner = at.shrink2(vec2(8.0, 0.0));
                        let end = line(
                            ui.painter(),
                            inner,
                            &folder_name(offer),
                            theme::body(),
                            p.text,
                            false,
                        );
                        let rest = inner.with_min_x((end + 12.0).min(inner.right()));
                        let above = offer
                            .parent()
                            .map(|a| a.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        line(ui.painter(), rest, &above, theme::small(), p.faint, false);
                        // On the way down, as the text box loses the keyboard on the way up.
                        if r.is_pointer_button_down_on() {
                            go = Some(offer.clone());
                        }
                    }
                });
            });
    }
    if go.is_none() && r.lost_focus() {
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            let path = typed(&t.text, &from);
            go = match (t.chosen.and_then(|c| t.offers.get(c)), path) {
                (Some(offer), _) => Some(offer.clone()),
                // Asking for something on the network can take long, so that is left to `Open`.
                (None, Some(path))
                    if path.to_string_lossy().starts_with(r"\\") || path.exists() =>
                {
                    Some(path)
                }
                _ if t.offers.is_empty() => {
                    s.jobs.problem(format!("There is no {}", t.text.trim()));
                    None
                }
                _ => t.offers.first().cloned(),
            };
        } else {
            // Clicked elsewhere, or escape.
            return;
        }
        if go.is_none() {
            return;
        }
    }
    match go {
        Some(path) => s.todo.push(Do::Open(path)),
        None => s.typing = Some(t),
    }
}

/// Folders that begin with what is typed, or that were visited before.
fn offers(ui: &Ui, t: &mut Typing, from: &Path, s: &Shared) {
    if let Some((text, found)) = t.asked.as_ref().and_then(|a| a.try_recv().ok()) {
        t.asked = None;
        if text == t.text {
            t.offers = found;
        }
    }
    if t.made_for.as_ref() == Some(&t.text) {
        return;
    }
    t.made_for = Some(t.text.clone());
    t.chosen = None;
    if !t.text.contains(['\\', '/', ':']) {
        t.offers = visits::find(&s.config.visits, &t.text, s.now)
            .into_iter()
            .take(8)
            .map(Path::to_owned)
            .collect();
        return;
    }
    let text = t.text.clone();
    let inside = text.ends_with(['\\', '/']);
    let Some(path) = typed(&text, from) else { return };
    let (out, asked) = channel();
    let ctx = ui.ctx().clone();
    std::thread::spawn(move || {
        let (folder, start) = if inside {
            (path.as_path(), String::new())
        } else {
            let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase());
            (path.parent().unwrap_or(&path), name.unwrap_or_default())
        };
        let mut found: Vec<_> = list::read(folder)
            .unwrap_or_default()
            .into_iter()
            .filter(|e| {
                e.is_folder()
                    && e.name.to_lowercase().starts_with(&start)
                    && (!e.is_hidden() || !start.is_empty())
            })
            .collect();
        found.sort_by_key(|e| crate::model::sort::key(&e.name));
        found.truncate(10);
        let _ = out.send((text, found.iter().map(|e| e.path(folder)).collect()));
        ctx.request_repaint();
    });
    t.asked = Some(asked);
}
