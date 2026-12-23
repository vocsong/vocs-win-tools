//! What takes up room and can go. Somebody ticks what they want to be rid of, and sees at once how
//! much room that gives.

use super::Shell;
use super::theme::{self, Palette, glyph};
use super::widgets::{
    card, chip, elide, glyph_at, heading, icon, line, named, page, primary, symbol,
};
use crate::model::cleanup::{Large, Other, Plan, Row, Scan, Seen, open_programs};
use crate::model::fix::{Action, Fix, Page};
use crate::model::format::{bytes, plural};
use crate::sys::spots::{Group, Spot};
use crate::sys::{LocalTime, is_elevated};
use eframe::egui::accesskit::Toggled;
use eframe::egui::{
    self, Align, Button, Color32, FontId, Id, Label, Layout, Rect, RichText, Sense, Spinner,
    Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, accesskit::Role, pos2, vec2,
};
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

/// Less than this is not worth a line.
const WORTH: u64 = 1 << 20;
/// How many large files are shown at first.
const FEW: usize = 8;
/// How often it looks whether a browser was closed.
const AGAIN: Duration = Duration::from_secs(2);
/// The bar at the bottom.
const BAR: f32 = 58.0;

#[derive(Default)]
pub struct CleanUp {
    /// Looks as soon as somebody comes to the page.
    pub by_itself: bool,
    scan: Option<Scan>,
    ticked: HashSet<Spot>,
    /// Paths of the large files that are ticked.
    files: HashSet<String>,
    /// The places that were ticked by themselves, or not. From then on only somebody's click counts.
    decided: HashSet<Spot>,
    all_files: bool,
    looked: Option<Instant>,
}

/// What is ticked, added up.
#[derive(Default)]
struct Chosen {
    plan: Plan,
    /// How much of it becomes free on the drive with Windows.
    here: u64,
    /// How much only goes to the recycle bin.
    moved: u64,
    /// Nobody knows how much is in one of them.
    unknown: bool,
}

impl Chosen {
    fn count(&self) -> usize {
        self.plan.spots.len() + self.plan.files.len()
    }
}

/// How much it is, as far as anybody knows by now.
fn known(row: &Row) -> u64 {
    row.size.map_or(row.so_far, |m| m.bytes)
}

/// Whether a row is shown. Those that nobody can look into are, as they may be large.
fn is_worth_it(row: &Row) -> bool {
    known(row) >= WORTH || row.size.is_some_and(|m| m.hidden)
}

fn can_be_ticked(row: &Row) -> bool {
    !row.busy && row.size.is_some()
}

impl CleanUp {
    pub fn step(&mut self, shell: &mut Shell, ctx: &egui::Context) {
        if let Some(worked) = shell.cleaned.take() {
            if worked {
                // What was chosen is gone, and the next time nothing goes that nobody chose.
                self.ticked.clear();
                self.files.clear();
                self.decided.extend(Spot::ALL);
            }
            if self.scan.take().is_some() && self.by_itself {
                self.look(ctx);
            }
        }
    }

    fn look(&mut self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.scan = Some(Scan::start(move || ctx.request_repaint()));
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        if self.scan.is_none() && self.by_itself {
            self.look(ui.ctx());
        }
        let Some(scan) = &self.scan else { return self.ask(ui) };
        if self.looked.is_none_or(|at| at.elapsed() >= AGAIN) {
            scan.look_who_runs();
            self.looked = Some(Instant::now());
        }
        let seen = scan.seen();
        if seen.rows.iter().any(|r| r.busy && is_worth_it(r)) {
            ui.ctx().request_repaint_after(AGAIN);
        }
        self.decide(&seen);
        let chosen = self.chosen(&seen);
        let all = ui.max_rect();
        let (above, below) = all.split_top_bottom_at_y(all.bottom() - BAR);
        ui.scope_builder(UiBuilder::new().max_rect(above), |ui| {
            ui.set_clip_rect(above);
            page(ui, 1040.0, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                self.head(ui, &seen);
                ui.add_space(6.0);
                drive(ui, &seen, &chosen);
                self.list(ui, shell, &seen);
            });
        });
        ui.scope_builder(UiBuilder::new().max_rect(below), |ui| {
            self.bar(ui, shell, &seen, chosen);
        });
    }

    /// Before anybody has looked.
    fn ask(&mut self, ui: &mut Ui) {
        page(ui, 1040.0, |ui| {
            heading(
                ui,
                "Clean up",
                "Finds what takes up room and can go. Looking removes nothing.",
            );
            ui.add_space(6.0);
            if primary(ui, "Look now").clicked() {
                self.look(ui.ctx());
            }
        });
    }

    /// Ticks what is safe to remove, once it is known how much that is.
    fn decide(&mut self, seen: &Seen) {
        for row in seen.rows.iter().filter(|r| !r.busy) {
            let Some(size) = row.size else { continue };
            if self.decided.insert(row.spot)
                && row.spot.group() == Group::Safe
                && size.bytes >= WORTH
            {
                self.ticked.insert(row.spot);
            }
        }
    }

    fn chosen(&self, seen: &Seen) -> Chosen {
        let mut out = Chosen::default();
        for row in seen.rows.iter().filter(|r| is_worth_it(r) && !r.busy) {
            if let Some(size) = row.size.filter(|_| self.ticked.contains(&row.spot)) {
                out.plan.spots.push(row.spot);
                out.plan.bytes += size.bytes;
                out.here += row.here;
                out.unknown |= size.hidden;
            }
        }
        for file in seen.files.iter().flatten().filter(|f| self.files.contains(&f.path)) {
            out.moved += file.bytes;
            out.plan.files.push(file.clone());
        }
        out
    }

    fn head(&mut self, ui: &mut Ui, seen: &Seen) {
        let p = Palette::of(ui.visuals());
        ui.horizontal_top(|ui| {
            let words = (ui.available_width() - 120.0).max(120.0);
            ui.allocate_ui_with_layout(vec2(words, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_width(words);
                heading(ui, "Clean up", "Tick what can go. Nothing is removed before you say so.");
            });
            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                if !seen.done {
                    ui.add(Spinner::new().size(16.0).color(p.accent));
                    let text = match (seen.known(), seen.rows.len()) {
                        (n, all) if n < all => format!("{n} of {all}"),
                        _ => "Still looking".to_owned(),
                    };
                    ui.label(RichText::new(text).color(p.dim));
                } else if ui.button("Look again").clicked() {
                    self.look(ui.ctx());
                }
            });
        });
    }

    fn list(&mut self, ui: &mut Ui, shell: &mut Shell, seen: &Seen) {
        let sizes = seen.rows.iter().map(known);
        let files = seen.files.iter().flatten().map(|f| f.bytes);
        let most = sizes.chain(files).max().unwrap_or(0).max(1);
        for (group, title, text) in [
            (Group::Safe, "Safe to remove", "Windows and programs make again what they need"),
            (
                Group::Download,
                "Has to be downloaded again",
                "Only for programmers. The next build takes longer",
            ),
            (Group::Yours, "Only you know", "Nobody brings this back"),
        ] {
            let mut rows: Vec<&Row> =
                seen.rows.iter().filter(|r| r.spot.group() == group && is_worth_it(r)).collect();
            if rows.is_empty() {
                continue;
            }
            // While sizes still come in, rows must not jump away from under the pointer.
            if seen.known() == seen.rows.len() {
                rows.sort_by_key(|r| std::cmp::Reverse(known(r)));
            }
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                self.group(ui, group, (title, text), &rows);
                for row in rows {
                    self.place(ui, shell, row, most);
                }
            });
        }
        self.large(ui, shell, seen, most);
        others(ui, shell, &seen.others);
        let nothing = !seen.rows.iter().any(is_worth_it)
            && seen.files.as_ref().is_none_or(Vec::is_empty)
            && seen.others.is_empty();
        if seen.done && nothing {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    symbol(ui, glyph::OK, 15.0, Palette::of(ui.visuals()).good);
                    ui.label("There is nothing worth cleaning up.");
                });
            });
        }
    }

    /// The head of a card, with a box for all that is in it.
    fn group(&mut self, ui: &mut Ui, group: Group, words: (&str, &str), rows: &[&Row]) {
        let free: Vec<Spot> = rows.iter().filter(|r| can_be_ticked(r)).map(|r| r.spot).collect();
        let on = free.iter().filter(|s| self.ticked.contains(s)).count();
        let state = match on {
            0 => Tick::Off,
            n if n == free.len() => Tick::On,
            _ => Tick::Some,
        };
        let total: u64 = rows.iter().map(|r| known(r)).sum();
        if title_row(ui, words, Some((state, !free.is_empty())), total) {
            // The others, still being added up or in use, must not tick themselves after a no.
            if state == Tick::On {
                self.decided.extend(Spot::ALL.into_iter().filter(|s| s.group() == group));
            }
            for spot in free {
                match state {
                    Tick::On => self.ticked.remove(&spot),
                    _ => self.ticked.insert(spot),
                };
            }
        }
    }

    fn place(&mut self, ui: &mut Ui, shell: &mut Shell, row: &Row, most: u64) {
        let spot = row.spot;
        let on = self.ticked.contains(&spot) && !row.busy;
        let size = known(row);
        let about = match spot.program() {
            Some((_, name)) if row.busy => format!("{name} is open. Close it first"),
            _ if row.size.is_none() => "Still adding it up".into(),
            _ if size < WORTH => "Only an administrator can see how much it is".into(),
            _ => spot.about().to_owned(),
        };
        let shield = spot.for_everyone() && !is_elevated();
        let folder = match spot {
            Spot::RecycleBin => Some("shell:RecycleBinFolder".to_owned()),
            _ => None,
        };
        let entry = Entry {
            key: spot.name(),
            name: spot.name(),
            about: &about,
            tick: if on { Tick::On } else { Tick::Off },
            enabled: can_be_ticked(row),
            shield,
            hint: shield.then_some("Takes administrator rights"),
            size: (size >= WORTH).then_some(size),
            share: size as f32 / most as f32,
        };
        let (clicked, shown) = entry.show(ui);
        if clicked && !self.ticked.remove(&spot) {
            self.ticked.insert(spot);
        }
        if shown {
            let first = || spot.parts().into_iter().map(|p| p.folder).find(|f| f.is_dir());
            let path = folder.or_else(|| first().map(|f| f.to_string_lossy().into_owned()));
            match path {
                Some(path) => shell.apply(&Fix::Open(Page::Folder(path))),
                None => shell.notes.problem("Windows does not let you look into that folder."),
            }
        }
    }

    fn large(&mut self, ui: &mut Ui, shell: &mut Shell, seen: &Seen, most: u64) {
        let Some(files) = seen.files.as_ref().filter(|f| !f.is_empty()) else { return };
        let p = Palette::of(ui.visuals());
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            let text = "In Downloads, Documents, Videos and the like. They go to the recycle bin";
            let total = files.iter().map(|f| f.bytes).sum();
            title_row(ui, ("Your largest files", text), None, total);
            let shown = if self.all_files { files.len() } else { FEW };
            for file in files.iter().take(shown) {
                self.file(ui, shell, file, most);
            }
            if files.len() > FEW {
                let text = match self.all_files {
                    true => "Show fewer".to_owned(),
                    false => format!("Show all {}", files.len()),
                };
                let more = Button::new(RichText::new(text).color(p.accent));
                if ui.add(more.frame_when_inactive(false)).clicked() {
                    self.all_files = !self.all_files;
                }
            }
        });
    }

    fn file(&mut self, ui: &mut Ui, shell: &mut Shell, file: &Large, most: u64) {
        let path = Path::new(&file.path);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let folder = path.parent().unwrap_or(path).to_string_lossy();
        let since = LocalTime::from_filetime(file.at).map(|t| t.date()).unwrap_or_default();
        let entry = Entry {
            key: &file.path,
            name: &name,
            about: &format!("{since}  ·  {folder}"),
            tick: if self.files.contains(&file.path) { Tick::On } else { Tick::Off },
            enabled: true,
            shield: false,
            hint: Some(&file.path),
            size: Some(file.bytes),
            share: file.bytes as f32 / most as f32,
        };
        let (clicked, shown) = entry.show(ui);
        if clicked && !self.files.remove(&file.path) {
            self.files.insert(file.path.clone());
        }
        if shown {
            shell.apply(&Fix::show(file.path.clone()));
        }
    }

    /// Always in view: what is ticked, and the button that does it.
    fn bar(&mut self, ui: &mut Ui, shell: &mut Shell, seen: &Seen, chosen: Chosen) {
        let p = Palette::of(ui.visuals());
        let area = ui.max_rect();
        ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, p.line));
        let inner = area.shrink2(vec2(22.0, 12.0));
        let layout = Layout::right_to_left(Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(layout), |ui| {
            let count = chosen.count();
            let label = match chosen.plan.bytes {
                0 => "Clean up…".to_owned(),
                n => format!("Clean up {}…", bytes(n)),
            };
            let go = ui.add_enabled_ui(count > 0, |ui| primary(ui, &label)).inner;
            if go.on_disabled_hover_text("Nothing is ticked").clicked() {
                shell.apply(&Fix::Do(Action::CleanUp(chosen.plan.clone())));
            }
            if count > 0 && ui.button("Untick all").clicked() {
                self.ticked.clear();
                self.files.clear();
                // Those still being added up must not tick themselves after this.
                self.decided.extend(Spot::ALL);
            }
            let (text, more) = summary(seen, &chosen);
            let room = ui.available_rect_before_wrap();
            let (top, bottom) = room.split_top_bottom_at_fraction(0.5);
            line(ui.painter(), top, &text, theme::strong(), p.text, false);
            line(ui.painter(), bottom, &more, theme::small(), p.dim, false);
            let said = format!("{text}. {more}");
            named(ui.interact(room, Id::unique("chosen"), Sense::hover()), Role::Label, &said);
        });
    }
}

/// What the bar at the bottom says, in two lines.
fn summary(seen: &Seen, chosen: &Chosen) -> (String, String) {
    let first = match chosen.count() {
        0 => "Nothing is ticked".to_owned(),
        n => format!("{} ticked", plural(n, "thing", "things")),
    };
    let mut more = Vec::new();
    if chosen.moved > 0 {
        more.push(format!("{} to the recycle bin", bytes(chosen.moved)));
    }
    if chosen.unknown {
        more.push("some of unknown size".to_owned());
    }
    if chosen.plan.spots.iter().any(|s| s.for_everyone()) && !is_elevated() {
        more.push("asks for administrator rights".to_owned());
    }
    let open = open_programs(&seen.rows);
    if more.is_empty() && !open.is_empty() {
        more.push(format!("Close {open} to clean up more"));
    }
    if more.is_empty() {
        more.push("You see all of it once more before it goes".to_owned());
    }
    // Each may come first.
    let more = more.join(", ");
    let (start, rest) = more.split_at(more.chars().next().map_or(0, char::len_utf8));
    (first, start.to_uppercase() + rest)
}

/// How full the drive is, and how full it will be.
fn drive(ui: &mut Ui, seen: &Seen, chosen: &Chosen) {
    let Some(v) = seen.volume.as_ref().filter(|v| v.total > 0) else { return };
    let p = Palette::of(ui.visuals());
    let used = v.total.saturating_sub(v.free);
    let goes = chosen.here.min(used);
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            let big = |text: String| RichText::new(text).font(FontId::new(22.0, theme::bold()));
            ui.label(big(format!("{} free", bytes(v.free))));
            if goes > 0 {
                ui.label(big(format!("→ {}", bytes(v.free + goes))).color(p.good));
            }
            let label = if v.label.is_empty() { "" } else { " · " };
            let text = format!("of {} on {}{label}{}", bytes(v.total), v.letter, v.label);
            ui.label(RichText::new(text).color(p.dim));
        });
        let (bar, r) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
        let x = |n: u64| bar.left() + bar.width() * (n as f64 / v.total as f64) as f32;
        let painter = ui.painter();
        painter.rect_filled(bar, 7.0, p.grid);
        if goes > 0 {
            // Never so thin that nobody sees it.
            let from = x(used - goes).min(x(used) - 3.0).max(bar.left());
            painter.rect_filled(bar.with_max_x(x(used)), 7.0, p.good);
            painter.rect_filled(bar.with_max_x(from), 7.0, p.accent);
            painter.vline(from, bar.y_range(), Stroke::new(2.0, p.surface));
        } else {
            painter.rect_filled(bar.with_max_x(x(used)), 7.0, p.accent);
        }
        let said = format!("{} of {} used", bytes(used), bytes(v.total));
        named(r, Role::Meter, &said);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let stays = format!("Stays {}", bytes(used - goes));
            chip(ui, &stays, Some(p.accent), p.dim, Color32::TRANSPARENT);
            if goes > 0 {
                let text = format!("Goes {}", bytes(goes));
                chip(ui, &text, Some(p.good), p.text, Color32::TRANSPARENT);
            }
            let free = format!("Free {}", bytes(v.free));
            chip(ui, &free, Some(p.axis), p.dim, Color32::TRANSPARENT);
        });
    });
}

fn others(ui: &mut Ui, shell: &mut Shell, others: &[Other]) {
    if others.is_empty() {
        return;
    }
    let p = Palette::of(ui.visuals());
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        let total = others.iter().map(|o| o.bytes).sum();
        let text = "Not removed from here, but this is how it goes";
        title_row(ui, ("Also large", text), None, total);
        for o in others {
            ui.add_space(4.0);
            ui.horizontal_top(|ui| {
                let words = (ui.available_width() - 250.0).max(120.0);
                ui.allocate_ui_with_layout(vec2(words, 0.0), Layout::top_down(Align::LEFT), |ui| {
                    ui.set_width(words);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.add(Label::new(o.name).wrap());
                    let how = RichText::new(&o.how).font(theme::small()).color(p.dim);
                    ui.add(Label::new(how).wrap());
                });
                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    // In line with the other numbers.
                    ui.add_space(END);
                    ui.label(RichText::new(bytes(o.bytes)).font(theme::strong()));
                    let label = match &o.fix {
                        // It may as well be a folder.
                        Fix::Open(Page::File(_)) => "Show it".into(),
                        fix => fix.label(),
                    };
                    let r = ui.button(&label);
                    if named(r, Role::Button, &format!("{label}: {}", o.name)).clicked() {
                        shell.apply(&o.fix);
                    }
                });
            });
        }
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tick {
    Off,
    /// Some of those that belong to it.
    Some,
    On,
}

/// The box of a row. It is painted, as the whole row can be clicked.
fn tick(ui: &Ui, middle: egui::Pos2, state: Tick, enabled: bool, lit: bool) {
    let p = Palette::of(ui.visuals());
    let place = Rect::from_center_size(middle, vec2(18.0, 18.0));
    let painter = ui.painter();
    if state == Tick::Off || !enabled {
        let edge = if lit && enabled { p.text } else { p.axis };
        painter.rect_stroke(place, 5.0, Stroke::new(1.5, edge), StrokeKind::Inside);
        return;
    }
    painter.rect_filled(place, 5.0, p.accent);
    let sign = if state == Tick::On { glyph::CHECK } else { glyph::SOME };
    glyph_at(painter, middle, sign, 12.0, p.on_accent);
}

/// Where the text of a row begins, behind its box.
const TEXT: f32 = 30.0;
/// The button at the end of a row.
const END: f32 = 32.0;

/// The head of a card. Says whether its box was clicked, if it has one.
fn title_row(
    ui: &mut Ui,
    (title, text): (&str, &str),
    state: Option<(Tick, bool)>,
    total: u64,
) -> bool {
    let p = Palette::of(ui.visuals());
    let sense = if state.is_some() { Sense::click() } else { Sense::hover() };
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 40.0));
    let r = ui.interact(rect, Id::unique(("clean up", title)), sense);
    let mut left = rect.left();
    let lit = r.hovered() || r.has_focus();
    if let Some((state, enabled)) = state {
        tick(ui, pos2(rect.left() + 9.0, rect.center().y), state, enabled, lit);
        focus(ui, &r, rect);
        left += TEXT;
    }
    let size = if total < WORTH { "Unknown".to_owned() } else { bytes(total) };
    let font = FontId::new(theme::size::TITLE, theme::bold());
    let width = elide(ui.painter(), &size, font.clone(), p.text, 120.0).size().x;
    let numbers = rect.with_max_x(rect.right() - END).with_min_x(left);
    line(ui.painter(), numbers, &size, font.clone(), p.text, true);
    let words = numbers.with_max_x(numbers.right() - width - 12.0);
    let (top, bottom) = words.split_top_bottom_at_fraction(0.54);
    line(ui.painter(), top, title, font, p.text, false);
    line(ui.painter(), bottom, text, theme::small(), p.dim, false);
    let on = matches!(state, Some((Tick::On, _)));
    let said = format!("{title}, {size}");
    match state {
        Some((_, enabled)) => {
            r.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, on, &said));
            if matches!(state, Some((Tick::Some, _))) {
                let some = |node: &mut egui::accesskit::Node| node.set_toggled(Toggled::Mixed);
                ui.ctx().accesskit_node_builder(r.id, some);
            }
            r.clicked() && enabled
        }
        None => {
            named(r, Role::Label, &said);
            false
        }
    }
}

fn focus(ui: &Ui, r: &egui::Response, rect: Rect) {
    if r.has_focus() {
        let ring = Stroke::new(1.0, Palette::of(ui.visuals()).accent);
        ui.painter().rect_stroke(rect.expand2(vec2(6.0, 0.0)), 8.0, ring, StrokeKind::Inside);
    }
}

/// Something with a box in front of it.
struct Entry<'a> {
    /// Nothing else has it. Rows move while more is found, and a click that began on one of them
    /// must not end on another.
    key: &'a str,
    name: &'a str,
    about: &'a str,
    tick: Tick,
    enabled: bool,
    /// It takes administrator rights.
    shield: bool,
    /// What the row itself does not say, or has no room for.
    hint: Option<&'a str>,
    /// Nothing if nobody knows.
    size: Option<u64>,
    /// Compared with the largest on the page.
    share: f32,
}

impl Entry<'_> {
    /// Says whether it was clicked, and whether somebody wants to see it in its folder.
    fn show(self, ui: &mut Ui) -> (bool, bool) {
        let p = Palette::of(ui.visuals());
        let id = Id::unique(("clean up", self.key));
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 42.0));
        let r = ui.interact(rect, id, Sense::click());
        let lit = (r.hovered() || r.has_focus()) && self.enabled;
        if lit {
            let tint = p.text.gamma_multiply(0.05);
            ui.painter().rect_filled(rect.expand2(vec2(6.0, 0.0)), 8.0, tint);
        }
        focus(ui, &r, rect);
        tick(ui, pos2(rect.left() + 9.0, rect.center().y), self.tick, self.enabled, lit);
        let size = self.size.map_or("Unknown".to_owned(), bytes);
        let said = format!("{}, {size}", self.name);
        let on = self.tick == Tick::On;
        r.widget_info(|| WidgetInfo::selected(Role::CheckBox, self.enabled, on, &said));
        // Among other things, why it cannot be ticked.
        ui.ctx().accesskit_node_builder(r.id, |node| node.set_description(self.about));

        // From the right: the button, the number, how it compares, the shield.
        let mut right = rect.right() - END;
        let ink = if self.enabled { p.text } else { p.dim };
        let number = Rect::from_x_y_ranges(right - 72.0..=right, rect.y_range());
        let font = if self.size.is_some() { theme::strong() } else { theme::small() };
        line(ui.painter(), number, &size, font, ink, true);
        right = number.left() - 10.0;
        if rect.width() > 560.0 && self.size.is_some() {
            let y = rect.center().y;
            let track = Rect::from_x_y_ranges(right - 110.0..=right, y - 3.0..=y + 3.0);
            ui.painter().rect_filled(track, 3.0, p.grid);
            let long = (track.width() * self.share.clamp(0.0, 1.0)).max(4.0);
            let fill = if on { p.good } else { p.axis };
            ui.painter().rect_filled(track.with_max_x(track.left() + long), 3.0, fill);
            right = track.left() - 10.0;
        }
        if self.shield {
            glyph_at(ui.painter(), pos2(right - 8.0, rect.center().y), glyph::SHIELD, 14.0, p.dim);
            right -= 24.0;
        }
        let words = Rect::from_x_y_ranges(rect.left() + TEXT..=right, rect.y_range());
        let (top, bottom) = words.shrink2(vec2(0.0, 3.0)).split_top_bottom_at_fraction(0.5);
        line(ui.painter(), top, self.name, theme::body(), ink, false);
        line(ui.painter(), bottom, self.about, theme::small(), p.dim, false);

        let place =
            Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), vec2(28.0, 26.0));
        let button = Button::new(icon(glyph::FOLDER).color(p.dim)).frame_when_inactive(false);
        let name = format!("Show in its folder: {}", self.name);
        let own = UiBuilder::new().scope_id(id.with("folder")).max_rect(place);
        let middle = Layout::centered_and_justified(egui::Direction::TopDown);
        let open = ui.new_child(own.layout(middle)).add(button);
        let open = named(open, Role::Button, &name);
        let shown = open.on_hover_text("Show in its folder").clicked();
        let r = match self.hint {
            Some(hint) => r.on_hover_text(hint),
            None => r,
        };
        (r.clicked() && self.enabled, shown)
    }
}

#[cfg(test)]
impl CleanUp {
    /// A page that has seen this already, and never looks at the real PC.
    pub fn given(seen: Seen) -> Self {
        Self { scan: Some(Scan::still(seen)), ..Self::default() }
    }

    /// The same page, once more is known.
    pub fn now_sees(&mut self, seen: Seen) {
        self.scan = Some(Scan::still(seen));
    }

    pub fn has_looked(&self) -> bool {
        self.scan.is_some()
    }
}
