//! The preview: loading it without ever holding up the window, and drawing every kind.

use super::icons::{self, upload, whole};
use super::theme::{self, Palette, glyph};
use super::widgets::{glyph_at, icon, icon_button, line, named, primary, segmented, slider};
use super::{Do, Shared};
use crate::model::entry::Entry;
use crate::model::format::{bytes, clock, count, many, moment};
use crate::model::walk::{self, Cancel, Measured, Weight};
use crate::preview::code::Token;
use crate::preview::rich::{Block, Span};
use crate::preview::text::Text;
use crate::preview::{self, Loaded, View, hex, table::Sheet};
use crate::sys::wic::Pixels;
use eframe::egui::{
    self, Align, Align2, Color32, Context, CursorIcon, FontId, Id, Label, Layout, Margin, Pos2,
    Rect, RichText, ScrollArea, Sense, Stroke, TextureHandle, Ui, UiBuilder, Vec2, WidgetInfo,
    accesskit::Role,
    pos2,
    text::{LayoutJob, TextFormat},
    vec2,
};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn same_file(x: &Entry, y: &Entry) -> bool {
    x.modified == y.modified
        && x.size == y.size
        && x.is_offline() == y.is_offline()
        && x.created == y.created
}

struct Shown {
    path: PathBuf,
    entry: Entry,
    loaded: Loaded,
    state: State,
}

impl Shown {
    fn is(&self, path: &Path, e: &Entry) -> bool {
        self.path == path && same_file(&self.entry, e)
    }

    /// About how much memory it takes up, in bytes.
    fn weight(&self) -> usize {
        let textures: usize = self.state.textures.values().map(|(t, ..)| t.byte_size()).sum();
        let held = match &self.loaded.view {
            View::Picture(p) => p.rgba.len(),
            View::Rich(blocks) => blocks
                .iter()
                .map(|b| if let Block::Picture(p) = b { p.rgba.len() } else { 0 })
                .sum(),
            View::Text(t) => t.text.len() + t.tokens.len() * 8,
            // Every cell is a text of its own.
            View::Tables(sheets) => {
                let rows = sheets.iter().flat_map(|s| &s.rows).map(|r| 24 + r.len() * 32);
                rows.sum::<usize>() + sheets.iter().map(|s| s.letters()).sum::<usize>()
            }
            View::Model(mesh) => mesh.points.len() * 12 + mesh.triangles.len() * 12,
            _ => 0,
        };
        textures + held
    }

    /// Films play on and PDFs keep their file open, so those are closed when one goes elsewhere.
    fn may_stay(&self) -> bool {
        let view = &self.loaded.view;
        let files = matches!(view, View::Media(..) | View::Pdf(_) | View::Font(..) | View::Hex(_));
        !files
            && !self.entry.is_database()
            && !matches!(view, View::Moving(_))
            // Nobody waits for the rest of it, so what is only half added up begins again.
            && !self.state.is_adding_up()
    }
}

/// For how many letters in a line, for the source or not, and the pieces.
type Broken = (usize, bool, Vec<(u32, u32)>);

/// What the viewer has done with it so far.
struct State {
    source: bool,
    sheet: usize,
    zoom: f32,
    pan: Vec2,
    turn: f32,
    tilt: f32,
    /// Pages and pictures by number, with their width in pixels and when they were last seen.
    textures: HashMap<usize, (TextureHandle, u32, u64)>,
    asked: HashMap<usize, u32>,
    /// What the 3D model was last drawn for.
    drawn: Option<([usize; 2], [u32; 3], Color32)>,
    /// Lines of text as they are broken: number of the line, and where the piece begins.
    broken: Option<Broken>,
    heights: Vec<f32>,
    heights_for: f32,
    widths: Option<(usize, Vec<f32>)>,
    began: Instant,
    measured: Option<Arc<Mutex<Sums>>>,
    /// Something in the folder has changed since it was last added up.
    outdated: bool,
    cancel: Cancel,
    sample: Option<u64>,
}

impl State {
    fn new() -> Self {
        Self {
            source: false,
            sheet: 0,
            zoom: 1.0,
            pan: Vec2::ZERO,
            turn: -0.6,
            tilt: 0.45,
            textures: HashMap::new(),
            asked: HashMap::new(),
            drawn: None,
            broken: None,
            heights: Vec::new(),
            heights_for: 0.0,
            widths: None,
            began: Instant::now(),
            measured: None,
            outdated: false,
            cancel: Cancel::default(),
            sample: None,
        }
    }
}

impl State {
    fn is_adding_up(&self) -> bool {
        self.measured.as_ref().is_some_and(|m| m.lock().unwrap().finished.is_none())
    }
}

/// What a folder holds, as far as it is known.
#[derive(Default)]
struct Sums {
    now: Measured,
    /// When it was last added up to the end, and how long that took. `None` while it goes on.
    finished: Option<(Instant, Duration)>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Loading {
    path: PathBuf,
    entry: Entry,
    since: Instant,
    result: Receiver<Loaded>,
}

#[derive(Default)]
pub struct Look {
    wanted: Option<(PathBuf, Entry)>,
    revision: (u64, u64),
    changed: Option<Instant>,
    loading: Option<Loading>,
    shown: Option<Shown>,
    /// Seen lately, so going back and forth between two files costs nothing.
    kept: VecDeque<Shown>,
    /// Start playing as soon as it is there.
    pub play: bool,
}

const KEEP: usize = 10;
/// All of them together, in bytes. A single large photo can take up 50 MB.
const KEEP_BYTES: usize = 96 << 20;

impl Look {
    /// Says what should be shown. Cheap if it is the same as before.
    pub fn want(
        &mut self,
        ctx: &Context,
        wanted: Option<(PathBuf, &Entry)>,
        volume: f32,
        revision: (u64, u64),
    ) {
        // A new WAL or journal can change the visible data without touching the main file.
        if self.revision != revision && wanted.as_ref().is_some_and(|(_, e)| e.is_database()) {
            self.release();
        }
        self.revision = revision;
        // Some folders change all the time. Starting over with each change would never come to an
        // end, so what is there stays, and is brought up to date once in a while.
        if let (Some((path, entry)), Some(shown)) = (&wanted, &mut self.shown)
            && matches!(shown.loaded.view, View::Folder)
            && shown.path == *path
            && shown.entry.created == entry.created
            && entry.is_folder()
            && !entry.is_offline()
            && !same_file(&shown.entry, entry)
        {
            shown.entry = (*entry).clone();
            shown.state.outdated = true;
            self.wanted = Some((path.clone(), shown.entry.clone()));
        }
        let same = match (&self.wanted, &wanted) {
            (Some((a, x)), Some((b, y))) => a == b && same_file(x, y),
            (None, None) => true,
            _ => false,
        };
        let now = Instant::now();
        if !same {
            let hurried = self.changed.is_some_and(|c| now - c < Duration::from_millis(110));
            self.wanted = wanted.map(|(p, e)| (p, e.clone()));
            self.changed = Some(now);
            if let Some(View::Media(player, _)) = self.shown.as_ref().map(|s| &s.loaded.view) {
                player.pause();
            }
            // The previous selection should never appear to be the target of a new action.
            self.loading = None;
            self.put_away();
            if self.wanted.is_none() {
                return;
            }
            // With an arrow key held down, only the file where it stops is loaded.
            if hurried {
                ctx.request_repaint_after(Duration::from_millis(60));
                return;
            }
        }
        let settled = self.changed.is_none_or(|c| !same || now - c > Duration::from_millis(50));
        let Some((path, entry)) = &self.wanted else { return };
        let there = self.shown.as_ref().is_some_and(|s| s.is(path, entry));
        let coming =
            self.loading.as_ref().is_some_and(|l| l.path == *path && same_file(&l.entry, entry));
        if there || coming {
            return;
        }
        if !settled {
            return ctx.request_repaint_after(Duration::from_millis(60));
        }
        if let Some(i) = self.kept.iter().position(|s| s.is(path, entry)) {
            let back = self.kept.remove(i);
            self.put_away();
            self.shown = back;
            self.loading = None;
            return;
        }
        let (path, entry) = (path.clone(), entry.clone());
        let (out, result) = channel();
        let side = ctx.input(|i| i.max_texture_side) as u32;
        let how = preview::How { volume, most: preview::SHARP.min(side) };
        let ctx = ctx.clone();
        self.loading =
            Some(Loading { path: path.clone(), entry: entry.clone(), since: now, result });
        std::thread::spawn(move || {
            let wake: preview::Wake = {
                let ctx = ctx.clone();
                Arc::new(move || ctx.request_repaint())
            };
            // Whatever is wrong with the file, the window lives on.
            let load = std::panic::AssertUnwindSafe(|| preview::load(&path, &entry, how, &wake));
            let loaded = std::panic::catch_unwind(load).unwrap_or_else(|_| Loaded {
                view: View::Card(None, "This file cannot be shown.".into()),
                source: None,
                facts: Vec::new(),
            });
            let _ = out.send(loaded);
            ctx.request_repaint();
        });
    }

    fn put_away(&mut self) {
        if let Some(old) = self.shown.take().filter(Shown::may_stay) {
            self.kept.push_front(old);
            self.kept.truncate(KEEP);
            let mut all = 0;
            let fit = self.kept.iter().take_while(|s| {
                all += s.weight();
                all <= KEEP_BYTES
            });
            let fit = fit.count();
            self.kept.truncate(fit);
        }
    }

    /// Lets go of all files, so that they can be moved, renamed or deleted.
    pub fn release(&mut self) {
        self.loading = None;
        if let Some(Shown { loaded: Loaded { view: View::Pdf(pdf), .. }, .. }) = self.shown.take() {
            pdf.close();
        }
        self.kept.clear();
        self.wanted = None;
    }

    #[cfg(test)]
    pub fn is_settled(&self) -> bool {
        let there =
            |(path, e): &(PathBuf, Entry)| self.shown.as_ref().is_some_and(|s| s.is(path, e));
        self.loading.is_none() && self.wanted.as_ref().is_none_or(there)
    }

    #[cfg(test)]
    pub fn is_measured(&self) -> bool {
        let state = self.shown.as_ref().map(|s| &s.state);
        state.is_some_and(|s| s.measured.is_some() && !s.is_adding_up())
    }

    /// How many folders are being added up right now, whether anyone sees it or not.
    #[cfg(test)]
    pub fn adding_up(&self) -> usize {
        self.shown.iter().chain(&self.kept).filter(|s| s.state.is_adding_up()).count()
    }

    /// Bytes held for going back to what was seen before, and for what is shown.
    #[cfg(test)]
    pub fn weights(&self) -> (usize, usize) {
        let kept = self.kept.iter().map(Shown::weight).sum();
        (kept, self.shown.as_ref().map_or(0, Shown::weight))
    }

    #[cfg(test)]
    pub fn shown_name(&self) -> Option<String> {
        self.shown.as_ref().map(|s| s.entry.name.to_string())
    }

    fn poll(&mut self, ctx: &Context) {
        let Some(l) = &self.loading else { return };
        if let Ok(loaded) = l.result.try_recv() {
            let l = self.loading.take().expect("just seen");
            self.put_away();
            if let View::Media(player, _) = &loaded.view
                && std::mem::take(&mut self.play)
            {
                player.toggle();
            }
            self.shown = Some(Shown { path: l.path, entry: l.entry, loaded, state: State::new() });
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    pub fn play_or_pause(&mut self, on: bool) {
        match self.shown.as_ref().map(|s| &s.loaded.view) {
            Some(View::Media(player, _)) => {
                if player.is_playing() != on {
                    player.toggle();
                }
            }
            _ => self.play = on,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, rect: Rect, s: &mut Shared, full: bool) {
        let ctx = ui.ctx().clone();
        let p = Palette::of(ui.visuals());
        self.poll(&ctx);
        let late =
            self.loading.as_ref().is_some_and(|l| l.since.elapsed() > Duration::from_millis(250));
        if late || self.shown.is_none() {
            if self.wanted.is_none() {
                let text = "Select a file to look at it.\nSpace shows it in the whole window.";
                let at = rect.center();
                let galley = ui.painter().layout_job({
                    let mut job =
                        LayoutJob::simple(text.into(), theme::body(), p.faint, rect.width() - 40.0);
                    job.halign = Align::Center;
                    job
                });
                ui.painter().galley(at - vec2(0.0, galley.size().y / 2.0), galley, p.faint);
            } else if late {
                ui.put(
                    Rect::from_center_size(rect.center(), vec2(24.0, 24.0)),
                    egui::Spinner::new().color(p.faint),
                );
            }
            return;
        }
        let Some(shown) = &mut self.shown else { return };
        let top = rect.with_max_y(rect.top() + 48.0);
        header(ui, p, top, shown, s, full);
        let facts = facts_height(shown, rect);
        let body = Rect::from_min_max(top.left_bottom(), pos2(rect.right(), rect.bottom() - facts));
        // Everything below remembers its scroll position for this one file.
        let id = Id::unique(("look", &shown.path));
        ui.push_id(id, |ui| {
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                ui.set_clip_rect(body);
                draw(ui, p, body, shown, s, full);
            });
        });
        if facts > 0.0 {
            let at = Rect::from_min_max(pos2(rect.left(), body.bottom()), rect.max);
            show_facts(ui, p, at, shown);
        }
    }
}

fn header(ui: &mut Ui, p: &Palette, rect: Rect, shown: &mut Shown, s: &mut Shared, full: bool) {
    let inner = rect.shrink2(vec2(14.0, 6.0));
    let mut right = inner.right();
    let mut button = |ui: &mut Ui, sign: &str, name: &str| {
        let at = Rect::from_min_max(
            pos2(right - 28.0, inner.top() + 4.0),
            pos2(right, inner.bottom() - 4.0),
        );
        right -= 32.0;
        ui.scope_builder(UiBuilder::new().max_rect(at), |ui| icon_button(ui, sign, name))
            .inner
            .clicked()
    };
    if button(
        ui,
        if full { glyph::CLOSE } else { glyph::EXPAND },
        if full { "Close" } else { "Whole window" },
    ) {
        s.todo.push(Do::QuickLook);
    }
    if shown.loaded.source.is_some() {
        let name = if shown.state.source { "Show the result" } else { "Show the source" };
        if button(ui, glyph::CODE, name) {
            shown.state.source = !shown.state.source;
            shown.state.broken = None;
        }
    }
    let words = inner.with_max_x(right - 4.0);
    let e = &shown.entry;
    line(
        ui.painter(),
        words.with_max_y(words.top() + 19.0),
        &e.name,
        theme::strong(),
        p.text,
        false,
    );
    let mut about = moment(e.modified);
    if !e.is_folder() {
        about = format!("{} · {about}", bytes(e.size));
    }
    line(ui.painter(), words.with_min_y(words.top() + 18.0), &about, theme::small(), p.dim, false);
}

const FACT: f32 = 19.0;

fn facts_height(shown: &Shown, rect: Rect) -> f32 {
    if shown.loaded.facts.is_empty() || matches!(shown.loaded.view, View::Card(..) | View::Link(_))
    {
        return 0.0;
    }
    let columns = if rect.width() > 420.0 { 2 } else { 1 };
    let most = ((rect.height() * 0.3) / FACT) as usize;
    let rows = shown.loaded.facts.len().div_ceil(columns).min(most.max(1));
    rows as f32 * FACT + 16.0
}

fn show_facts(ui: &mut Ui, p: &Palette, rect: Rect, shown: &Shown) {
    ui.painter().hline(
        rect.left() + 14.0..=rect.right() - 14.0,
        rect.top(),
        Stroke::new(1.0, p.line),
    );
    let inner = rect.shrink2(vec2(14.0, 8.0));
    let columns = if rect.width() > 420.0 { 2 } else { 1 };
    let rows = (inner.height() / FACT).round().max(1.0) as usize;
    let width = inner.width() / columns as f32;
    for (i, (name, value)) in shown.loaded.facts.iter().take(rows * columns).enumerate() {
        let at = inner.min + vec2((i / rows) as f32 * width, (i % rows) as f32 * FACT);
        let at = Rect::from_min_size(at, vec2(width - 10.0, FACT));
        fact(ui, p, at, name, value);
    }
}

fn fact(ui: &mut Ui, p: &Palette, at: Rect, name: &str, value: &str) {
    line(ui.painter(), at.with_max_x(at.left() + 84.0), name, theme::small(), p.faint, false);
    let rest = at.with_min_x(at.left() + 88.0);
    line(ui.painter(), rest, value, theme::small(), p.text, false);
    let r = ui.interact(rest, Id::unique(("fact", name)), Sense::click());
    let said = format!("{name}: {value}");
    r.widget_info(|| WidgetInfo::labeled(Role::Label, true, &said));
    let r = r.on_hover_text(format!("{value}\n\nClick to copy"));
    if r.clicked() {
        ui.ctx().copy_text(value.to_owned());
    }
}

fn draw(ui: &mut Ui, p: &Palette, rect: Rect, shown: &mut Shown, s: &mut Shared, full: bool) {
    let state = &mut shown.state;
    if state.source
        && let Some(source) = &shown.loaded.source
    {
        return text(ui, p, rect, source, state);
    }
    match &mut shown.loaded.view {
        View::Text(t) => text(ui, p, rect, t, state),
        View::Rich(blocks) => rich(ui, p, rect, blocks, state, full),
        View::Tables(sheets) => tables(ui, p, rect, sheets, state),
        View::Picture(pixels) => {
            let texture = keep(ui.ctx(), state, 0, pixels);
            // The graphics card has it now. A second copy would only take up memory.
            if !pixels.rgba.is_empty() {
                *pixels = Arc::new(Pixels { size: pixels.size, rgba: Vec::new() });
            }
            picture(ui, p, rect, &texture, state);
        }
        View::Moving(frames) => {
            let all: Duration = frames.iter().map(|(_, d)| *d).sum();
            let mut left = Duration::from_nanos(
                (state.began.elapsed().as_nanos() % all.as_nanos().max(1)) as u64,
            );
            let mut now = 0;
            for (i, (_, d)) in frames.iter().enumerate() {
                now = i;
                if left < *d {
                    ui.ctx().request_repaint_after(*d - left);
                    break;
                }
                left -= *d;
            }
            let texture = keep(ui.ctx(), state, now, &frames[now].0);
            picture(ui, p, rect, &texture, state);
        }
        View::Pdf(pdf) => pages(ui, p, rect, pdf, state),
        View::Media(player, cover) => {
            let cover = cover.as_ref().map(|c| keep(ui.ctx(), state, 1, c));
            media(ui, p, rect, player, cover, state, s);
        }
        View::Archive(items) => archive(ui, p, rect, items),
        View::Model(mesh) => model(ui, p, rect, mesh, state),
        View::Font(data, index) => font(ui, p, rect, data, *index, state),
        View::Hex(hex) => hexes(ui, p, rect, hex),
        View::Card(pixels, text) => {
            let texture = pixels.as_ref().map(|c| keep(ui.ctx(), state, 0, c));
            card(ui, p, rect, texture, text, &shown.entry, &shown.loaded.facts);
        }
        View::Link(target) => {
            card(ui, p, rect, None, "", &shown.entry, &shown.loaded.facts);
            let at = Rect::from_center_size(rect.center() + vec2(0.0, 90.0), vec2(120.0, 30.0));
            ui.scope_builder(UiBuilder::new().max_rect(at), |ui| {
                ui.vertical_centered(|ui| {
                    if primary(ui, "Go there").clicked() {
                        s.todo.push(Do::Open(target.clone()));
                    }
                });
            });
        }
        View::Folder => folder(ui, p, rect, &shown.path, state, s),
    }
}

/// The texture for a picture, made only once.
fn keep(ctx: &Context, state: &mut State, i: usize, pixels: &Pixels) -> TextureHandle {
    let now = ctx.cumulative_frame_nr();
    let (t, _, used) = state
        .textures
        .entry(i)
        .or_insert_with(|| (upload(ctx, "look", pixels), pixels.size[0] as u32, now));
    *used = now;
    t.clone()
}

// ---- Pictures ----

fn picture(ui: &mut Ui, p: &Palette, rect: Rect, t: &TextureHandle, state: &mut State) {
    let r = ui.interact(rect, Id::unique("picture"), Sense::click_and_drag());
    r.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Picture"));
    let inner = rect.shrink(12.0);
    let ppp = ui.ctx().pixels_per_point();
    let size = t.resolution_vec2() / ppp;
    let fit = (inner.width() / size.x).min(inner.height() / size.y);
    // Tiny icons get larger, but stay sharp instead of filling everything with a blur.
    let fit =
        if fit > 1.0 { fit.min(if size.x.max(size.y) < 64.0 { 4.0 } else { 1.0 }) } else { fit };
    if r.hovered() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
        let by = (scroll * 0.004).exp() * pinch;
        if by != 1.0 {
            let before = state.zoom;
            state.zoom = (state.zoom * by).clamp(1.0, 60.0 / fit.max(0.01));
            // What is under the mouse stays there.
            if let Some(at) = r.hover_pos() {
                let from = at - rect.center() - state.pan;
                state.pan -= from * (state.zoom / before - 1.0);
            }
        }
    }
    if r.double_clicked() {
        // Every pixel as it is, or all of it.
        state.zoom = if state.zoom > 1.01 { 1.0 } else { (1.0 / fit).max(1.0) };
        state.pan = Vec2::ZERO;
    }
    if r.dragged() {
        state.pan += r.drag_delta();
    }
    let shown = size * fit * state.zoom;
    let room = ((shown - inner.size()) / 2.0).max(Vec2::ZERO);
    state.pan = state.pan.clamp(-room, room);
    if state.zoom > 1.01 {
        ui.ctx().set_cursor_icon(if r.dragged() {
            CursorIcon::Grabbing
        } else if r.hovered() {
            CursorIcon::Grab
        } else {
            CursorIcon::Default
        });
    }
    let at = Rect::from_center_size(rect.center() + state.pan, shown);
    ui.painter().image(t.id(), at, whole(), Color32::WHITE);
    if state.zoom > 1.01 {
        let text = format!("{:.0}%", fit * state.zoom * 100.0);
        badge(ui, p, rect, &text);
    }
}

fn badge(ui: &Ui, p: &Palette, rect: Rect, text: &str) {
    let galley = ui.painter().layout_no_wrap(text.into(), theme::small(), p.text);
    let size = galley.size() + vec2(16.0, 8.0);
    let at = Rect::from_min_size(rect.right_bottom() - size - vec2(12.0, 12.0), size);
    ui.painter().rect_filled(at, 7.0, p.raised.gamma_multiply(0.92));
    ui.painter().galley(at.min + vec2(8.0, 4.0), galley, p.text);
}

// ---- Text ----

pub fn ink(token: Token, p: &Palette) -> Color32 {
    match token {
        Token::Plain => p.text,
        Token::Comment => p.faint.lerp_to_gamma(p.dim, 0.5),
        Token::Text | Token::Added => p.green.lerp_to_gamma(p.text, 0.15),
        Token::Number | Token::Constant => p.orange.lerp_to_gamma(p.text, 0.15),
        Token::Keyword => p.purple.lerp_to_gamma(p.text, 0.15),
        Token::Function | Token::Name => p.blue.lerp_to_gamma(p.text, 0.2),
        Token::Type => p.warning.lerp_to_gamma(p.text, 0.35),
        Token::Removed => p.critical,
    }
}

const LINE: f32 = 17.0;

/// Where to break lines that are longer than `columns` letters.
fn breaks(t: &Text, columns: usize, words: bool) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(t.lines.len());
    for (i, r) in t.lines.iter().enumerate() {
        out.push((i as u32, r.start));
        // Bytes are never fewer than letters.
        if (r.end - r.start) as usize <= columns {
            continue;
        }
        let line = t.line(i);
        let (mut n, mut space, mut start) = (0, None, 0);
        for (at, c) in line.char_indices() {
            let wide = if c as u32 >= 0x1100 { 2 } else { 1 };
            if n + wide > columns {
                let cut = space.filter(|&s| words && s > start).unwrap_or(at);
                out.push((i as u32, r.start + cut as u32));
                n = line[cut..at].chars().count();
                start = cut;
                space = None;
            }
            n += wide;
            if c == ' ' {
                space = Some(at + 1);
            }
        }
    }
    out
}

fn text(ui: &mut Ui, p: &Palette, rect: Rect, t: &Text, state: &mut State) {
    let font = FontId::monospace(theme::size::SMALL);
    let letter =
        ui.painter().layout_no_wrap("0000000000".into(), font.clone(), p.text).size().x / 10.0;
    // Prose needs no numbers.
    let numbers =
        t.language.is_some() || t.lines.len() > 1 && !state.source && t.encoding.is_empty();
    let digits = t.lines.len().to_string().len().max(3);
    let gutter = if numbers { letter * (digits as f32 + 2.0) + 6.0 } else { 14.0 };
    let columns = (((rect.width() - gutter - 16.0) / letter) as usize).max(10);
    let words = t.language.is_none();
    if state.broken.as_ref().is_none_or(|(c, s, _)| (*c, *s) != (columns, state.source)) {
        state.broken = Some((columns, state.source, breaks(t, columns, words)));
    }
    let rows = &state.broken.as_ref().expect("made just now").2;
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, view| {
        ui.set_height(rows.len() as f32 * LINE + 16.0);
        let origin = ui.min_rect().min + vec2(0.0, 4.0);
        let first = (view.top() / LINE).max(0.0) as usize;
        let last = ((view.bottom() / LINE) as usize + 2).min(rows.len());
        for i in first.min(last)..last {
            let (number, start) = rows[i];
            let line_at = &t.lines[number as usize];
            let end =
                rows.get(i + 1).filter(|(n, _)| *n == number).map_or(line_at.end, |(_, e)| *e);
            let y = origin.y + i as f32 * LINE;
            if numbers && start == line_at.start {
                let at = pos2(origin.x + gutter - 12.0, y + LINE / 2.0);
                ui.painter().text(
                    at,
                    Align2::RIGHT_CENTER,
                    number + 1,
                    font.clone(),
                    p.faint.gamma_multiply(0.7),
                );
            }
            if start == end {
                continue;
            }
            let mut job = LayoutJob::default();
            for (r, token) in t.pieces(start..end) {
                let piece = t.text[r].replace('\t', "    ");
                job.append(&piece, 0.0, TextFormat::simple(font.clone(), ink(token, p)));
            }
            job.wrap.max_width = f32::INFINITY;
            let at =
                Rect::from_min_size(pos2(origin.x + gutter, y), vec2(rect.width() - gutter, LINE));
            // A label of its own for every line, so that text can be selected and copied.
            ui.scope_builder(UiBuilder::new().max_rect(at).id_salt(i), |ui| {
                ui.add(Label::new(job).extend().selectable(true));
            });
        }
    });
}

// ---- Documents ----

fn job(spans: &[Span], font: FontId, ink: Color32, p: &Palette, width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    for s in spans {
        let mut f = TextFormat::simple(font.clone(), ink);
        if s.bold {
            f.font_id.family = theme::bold();
            f.color = p.text;
        }
        if s.code {
            f.font_id = FontId::monospace(font.size - 1.0);
            f.background = p.text.gamma_multiply(0.08);
        }
        f.italics = s.italic;
        if s.strike {
            f.strikethrough = Stroke::new(1.0, ink);
        }
        if s.link.is_some() {
            f.color = p.accent;
        }
        job.append(&s.text, 0.0, f);
    }
    job.wrap.max_width = width;
    job
}

/// Text that can be selected, and whose links work.
fn words(ui: &mut Ui, p: &Palette, spans: &[Span], font: FontId, ink: Color32) {
    let width = ui.available_width();
    let job = job(spans, font, ink, p, width);
    let links = spans.iter().any(|s| s.link.is_some());
    let r = ui.add(Label::new(job.clone()).selectable(true).wrap());
    if !links {
        return;
    }
    let Some(at) = r.hover_pos().filter(|_| r.contains_pointer()) else { return };
    let galley = ui.painter().layout_job(job);
    let mut n = galley.cursor_from_pos(at - r.rect.min).index.0;
    for s in spans {
        let letters = s.text.chars().count();
        if n < letters {
            if let Some(link) = &s.link {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                let r = r.on_hover_text(&**link);
                // Only pages. Anything else could start a program.
                let page = link.starts_with("https://") || link.starts_with("http://");
                if page && r.ctx.input(|i| i.pointer.primary_clicked()) {
                    r.ctx.open_url(egui::OpenUrl::new_tab(&**link));
                }
            }
            return;
        }
        n -= letters;
    }
}

fn rich(ui: &mut Ui, p: &Palette, rect: Rect, blocks: &[Block], state: &mut State, full: bool) {
    // Lines longer than this are hard to read.
    let width = (rect.width() - 36.0).min(if full { 780.0 } else { 720.0 });
    if state.heights_for != width || state.heights.len() != blocks.len() {
        state.heights = blocks.iter().map(|b| guess(b, width)).collect();
        state.heights_for = width;
    }
    let left = (rect.width() - width) / 2.0;
    let heights = &mut state.heights;
    let textures = &mut state.textures;
    ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, view| {
        let all: f32 = heights.iter().sum();
        ui.set_height(all + 40.0);
        let origin = ui.min_rect().min;
        let mut y = 8.0;
        for (i, b) in blocks.iter().enumerate() {
            let height = heights[i];
            // Only what is seen is drawn, however long the book is.
            if y + height < view.top() - 50.0 {
                y += height;
                continue;
            }
            if y > view.bottom() + 50.0 {
                break;
            }
            let at = Rect::from_min_size(origin + vec2(left, y), vec2(width, height.max(10.0)));
            let out = ui.scope_builder(UiBuilder::new().max_rect(at).id_salt(i), |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                block(ui, p, b, i, textures);
            });
            let real = out.response.rect.height() + space(b);
            if (real - height).abs() > 0.5 {
                heights[i] = real;
                ui.ctx().request_repaint();
            }
            y += real;
        }
    });
}

fn space(b: &Block) -> f32 {
    match b {
        Block::Item(..) => 5.0,
        Block::Heading(..) => 8.0,
        _ => 11.0,
    }
}

fn guess(b: &Block, width: f32) -> f32 {
    let lines = |spans: &[Span]| {
        let letters: usize = spans.iter().map(|s| s.text.len()).sum();
        (letters as f32 * 6.4 / width).ceil().max(1.0) * 18.0
    };
    space(b)
        + match b {
            Block::Heading(_, s) => lines(s) * 1.7,
            Block::Paragraph(s) | Block::Item(_, _, s) | Block::Quote(s) => lines(s),
            Block::Code(_, t) => t.lines().count() as f32 * LINE + 20.0,
            Block::Table(rows) => rows.len() as f32 * 26.0,
            Block::Picture(px) => px.size[1] as f32 * (width / px.size[0].max(1) as f32).min(1.0),
            Block::Rule => 8.0,
            Block::Note(t) => t.lines().count() as f32 * 16.0,
        }
}

fn block(
    ui: &mut Ui,
    p: &Palette,
    b: &Block,
    i: usize,
    textures: &mut HashMap<usize, (TextureHandle, u32, u64)>,
) {
    let read = FontId::proportional(14.0);
    let width = ui.available_width();
    match b {
        Block::Heading(level, s) => {
            let size = [24.0, 20.0, 17.0, 15.0, 14.0, 14.0][usize::from((*level).clamp(1, 6)) - 1];
            if i > 0 {
                ui.add_space(10.0);
            }
            words(ui, p, s, FontId::new(size, theme::bold()), p.text);
        }
        Block::Paragraph(s) => words(ui, p, s, read, p.text),
        Block::Item(depth, marker, s) => {
            ui.horizontal_top(|ui| {
                ui.add_space(f32::from(*depth) * 20.0 + 4.0);
                ui.add_sized(
                    vec2(18.0, 18.0),
                    Label::new(RichText::new(marker).font(read.clone()).color(p.dim)),
                );
                ui.vertical(|ui| words(ui, p, s, read, p.text));
            });
        }
        Block::Quote(s) => {
            let top = ui.cursor().top();
            ui.horizontal_top(|ui| {
                ui.add_space(14.0);
                ui.vertical(|ui| words(ui, p, s, read, p.dim));
            });
            let bar = Rect::from_min_max(
                pos2(ui.max_rect().left(), top),
                pos2(ui.max_rect().left() + 3.0, ui.min_rect().bottom()),
            );
            ui.painter().rect_filled(bar, 1.5, p.axis);
        }
        Block::Code(language, text) => {
            egui::Frame::new().fill(p.page).corner_radius(8).inner_margin(Margin::same(10)).show(
                ui,
                |ui| {
                    ui.set_width(width - 20.0);
                    let font = FontId::monospace(theme::size::SMALL);
                    let t = Text::with(text.clone(), crate::preview::code::language(language, ""));
                    let mut job = LayoutJob::default();
                    for (r, token) in t.pieces(0..t.text.len() as u32) {
                        let piece = t.text[r].replace('\t', "    ");
                        job.append(&piece, 0.0, TextFormat::simple(font.clone(), ink(token, p)));
                    }
                    job.wrap.max_width = width - 20.0;
                    ui.add(Label::new(job).selectable(true));
                },
            );
        }
        Block::Table(rows) => {
            let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            let each = width / columns as f32;
            for (r, row) in rows.iter().enumerate() {
                let cells = ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for cell in row {
                        ui.allocate_ui_with_layout(
                            vec2(each, 20.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(each);
                                egui::Frame::new().inner_margin(Margin::symmetric(6, 4)).show(
                                    ui,
                                    |ui| {
                                        let font =
                                            if r == 0 { theme::strong() } else { theme::body() };
                                        words(ui, p, cell, font, p.text);
                                    },
                                );
                            },
                        );
                    }
                });
                let y = cells.response.rect.bottom();
                ui.painter().hline(
                    ui.max_rect().left()..=ui.max_rect().right(),
                    y,
                    Stroke::new(1.0, p.line),
                );
            }
        }
        Block::Picture(pixels) => {
            let now = ui.ctx().cumulative_frame_nr();
            let (t, ..) =
                textures.entry(i).or_insert_with(|| (upload(ui.ctx(), "in text", pixels), 0, now));
            let size = t.resolution_vec2();
            let size = size * (width / size.x).min(1.0);
            let (at, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().image(t.id(), at, whole(), Color32::WHITE);
        }
        Block::Rule => {
            let (at, _) = ui.allocate_exact_size(vec2(width, 8.0), Sense::hover());
            ui.painter().hline(at.x_range(), at.center().y, Stroke::new(1.0, p.line));
        }
        Block::Note(t) => {
            let font = if t.contains('\n') {
                FontId::monospace(theme::size::SMALL)
            } else {
                theme::small()
            };
            ui.add(Label::new(RichText::new(t).font(font).color(p.dim)).selectable(true).wrap());
        }
    }
}

// ---- Tables ----

fn tables(ui: &mut Ui, p: &Palette, rect: Rect, sheets: &[Sheet], state: &mut State) {
    let mut rect = rect;
    if sheets.len() > 1 {
        let bar = rect.with_max_y(rect.top() + 32.0);
        rect.min.y = bar.bottom();
        ui.scope_builder(UiBuilder::new().max_rect(bar.shrink2(vec2(10.0, 0.0))), |ui| {
            ScrollArea::horizontal().id_salt("sheets").show(ui, |ui| {
                let names: Vec<(usize, &str, &str)> =
                    sheets.iter().enumerate().map(|(i, s)| (i, s.name.as_str(), "")).collect();
                ui.horizontal(|ui| segmented(ui, &mut state.sheet, &names));
            });
        });
    }
    let i = state.sheet.min(sheets.len() - 1);
    let sheet = &sheets[i];
    const HIGH: f32 = 24.0;
    let digits = sheet.rows.len().to_string().len() as f32 * 7.0 + 18.0;
    if state.widths.as_ref().is_none_or(|(s, _)| *s != i) {
        let letters = |t: &str| t.lines().next().unwrap_or_default().chars().count().clamp(3, 46);
        let widths = (0..sheet.columns.len())
            .map(|c| {
                let some = 0..sheet.rows.len().min(200);
                let longest = some.map(|r| letters(sheet.cell(r, c))).max().unwrap_or(3);
                longest.max(letters(&sheet.columns[c])) as f32 * 7.0 + 20.0
            })
            .collect();
        state.widths = Some((i, widths));
    }
    let widths = &state.widths.as_ref().expect("made just now").1;
    let whole: f32 = widths.iter().sum::<f32>() + digits;
    let more = sheet
        .total
        .map(|t| format!("The first {} of {} rows", count(sheet.rows.len() as u64), count(t)));
    if more.is_some() {
        rect.max.y -= 24.0;
    }
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(rect);
        ScrollArea::both().id_salt(("sheet", i)).auto_shrink(false).show_viewport(
            ui,
            |ui, view| {
                ui.set_width(whole.max(ui.available_width()));
                ui.set_height((sheet.rows.len() + 1) as f32 * HIGH + 12.0);
                let origin = ui.min_rect().min;
                let first = (view.top() / HIGH).max(0.0) as usize;
                let last = ((view.bottom() / HIGH) as usize + 1).min(sheet.rows.len());
                let painter = ui.painter();
                let cells = |y: f32,
                             number: Option<usize>,
                             text: &dyn Fn(usize) -> String,
                             ink: Color32,
                             font: FontId| {
                    if let Some(n) = number {
                        let at = Rect::from_min_size(pos2(origin.x, y), vec2(digits - 8.0, HIGH));
                        line(painter, at, &(n + 1).to_string(), theme::small(), p.faint, true);
                    }
                    let mut x = origin.x + digits;
                    for (c, w) in widths.iter().enumerate() {
                        let at =
                            Rect::from_min_size(pos2(x, y), vec2(*w, HIGH)).shrink2(vec2(8.0, 0.0));
                        x += w;
                        if at.right() < rect.left() || at.left() > rect.right() {
                            continue;
                        }
                        line(painter, at, &text(c), font.clone(), ink, sheet.numbers[c]);
                    }
                };
                for r in first..last {
                    let y = origin.y + (r + 1) as f32 * HIGH;
                    if r % 2 == 1 {
                        let band =
                            Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), HIGH));
                        painter.rect_filled(band, 0.0, p.text.gamma_multiply(0.025));
                    }
                    cells(y, Some(r), &|c| sheet.cell(r, c).to_owned(), p.text, theme::body());
                }
                // The header stays where it is.
                let top = rect.top();
                painter.rect_filled(rect.with_max_y(top + HIGH), 0.0, p.surface);
                painter.hline(rect.x_range(), top + HIGH, Stroke::new(1.0, p.line));
                let title = |c: usize| match sheet.columns[c].as_str() {
                    "" => letters_of(c),
                    name => name.to_owned(),
                };
                cells(top, None, &title, p.dim, theme::strong());
                // A click copies the cell.
                let r =
                    ui.interact(rect.with_min_y(top + HIGH), Id::unique("cells"), Sense::click());
                if let Some(at) = r.interact_pointer_pos().filter(|_| r.clicked()) {
                    let row = ((at.y - origin.y) / HIGH) as usize;
                    let mut x = origin.x + digits;
                    let column = widths.iter().position(|w| {
                        x += w;
                        at.x < x
                    });
                    let row = row.wrapping_sub(1);
                    if let Some(column) = column.filter(|_| row < sheet.rows.len()) {
                        ui.ctx().copy_text(sheet.cell(row, column).to_owned());
                        ui.ctx().data_mut(|d| d.insert_temp(Id::unique("copied"), ()));
                    }
                }
            },
        );
    });
    if let Some(more) = more {
        let at = Rect::from_min_max(rect.left_bottom(), rect.right_bottom() + vec2(0.0, 24.0));
        line(ui.painter(), at.shrink2(vec2(14.0, 0.0)), &more, theme::small(), p.dim, false);
    }
}

/// A, B, … Z, AA, as in every spreadsheet.
fn letters_of(mut c: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    out.iter().rev().map(|&b| char::from(b)).collect()
}

// ---- PDF ----

/// Graphics cards have a limit, which a page as long as a scroll would break.
fn page_width(wanted: u32, [w, h]: [f32; 2]) -> u32 {
    wanted.min((8192.0 * w / h) as u32).max(1)
}

fn pages(ui: &mut Ui, p: &Palette, rect: Rect, pdf: &crate::sys::pdf::Pdf, state: &mut State) {
    let ctx = ui.ctx().clone();
    let now = ctx.cumulative_frame_nr();
    while let Some(page) = pdf.next() {
        state.asked.remove(&page.index);
        if let Some(pixels) = page.pixels {
            state.textures.insert(page.index, (upload(&ctx, "page", &pixels), page.width, now));
        }
    }
    // Ctrl and the wheel make the pages larger.
    if ui.rect_contains_pointer(rect) {
        let pinch = ui.input(|i| i.zoom_delta());
        state.zoom = (state.zoom * pinch).clamp(0.4, 5.0);
    }
    const GAP: f32 = 10.0;
    let width =
        ((rect.width() - 28.0) * state.zoom).min(if state.zoom > 1.0 { f32::MAX } else { 900.0 });
    let tops: Vec<f32> = pdf
        .pages
        .iter()
        .scan(8.0, |y, [w, h]| {
            let top = *y;
            *y += width * h / w + GAP;
            Some(top)
        })
        .collect();
    let height = |i: usize| width * pdf.pages[i][1] / pdf.pages[i][0];
    let all = tops.last().map_or(0.0, |t| t + height(tops.len() - 1) + GAP);
    let mut middle = 0;
    // Shadows at the edges look like dirt on white paper.
    ui.spacing_mut().scroll.fade.strength = 0.0;
    ScrollArea::both().auto_shrink(false).show_viewport(ui, |ui, view| {
        ui.set_width((width + 28.0).max(ui.available_width()));
        ui.set_height(all);
        let origin = ui.min_rect().min;
        let left = ((ui.min_rect().width() - width) / 2.0).max(14.0);
        let first = tops.partition_point(|t| *t < view.top()).saturating_sub(1);
        middle = tops.partition_point(|t| *t < view.center().y).max(1);
        // The width in steps, so that pulling the edge does not draw every page anew each time.
        let ppp = ctx.pixels_per_point();
        let sharp = ((width * ppp / 200.0).ceil() as u32 * 200).clamp(200, 5000);
        for (i, top) in tops.iter().enumerate().skip(first) {
            if *top > view.bottom() {
                break;
            }
            let at = Rect::from_min_size(origin + vec2(left, *top), vec2(width, height(i)));
            ui.painter().rect_filled(at, 2.0, Color32::WHITE);
            let have = state.textures.get_mut(&i).map(|(t, w, used)| {
                *used = now;
                ui.painter().image(t.id(), at, whole(), Color32::WHITE);
                *w
            });
            let sharp = page_width(sharp, pdf.pages[i]);
            if have != Some(sharp) && state.asked.get(&i) != Some(&sharp) {
                state.asked.insert(i, sharp);
                pdf.ask(i, sharp);
            }
            let r = ui.interact(at, Id::unique(("page", i)), Sense::hover());
            r.widget_info(|| WidgetInfo::labeled(Role::Image, true, format!("Page {}", i + 1)));
        }
    });
    if state.textures.len() > 14 {
        state.textures.retain(|_, (.., used)| *used + 30 > now);
    }
    if pdf.pages.len() > 1 {
        badge(ui, p, rect, &format!("{middle} / {}", pdf.pages.len()));
    }
}

// ---- Films and music ----

fn media(
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    player: &mut crate::sys::media::Player,
    cover: Option<TextureHandle>,
    state: &mut State,
    s: &mut Shared,
) {
    if let Some(why) = player.error() {
        let at = Rect::from_center_size(rect.center(), vec2(rect.width() - 40.0, 100.0));
        ui.scope_builder(UiBuilder::new().max_rect(at), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(icon(glyph::VIDEOS).size(34.0).color(p.faint));
                ui.add_space(6.0);
                ui.label(RichText::new(why).color(p.dim));
            });
        });
        return;
    }
    let ctx = ui.ctx().clone();
    if let Some(pixels) = player.frame() {
        let image = egui::ColorImage::from_rgba_premultiplied(pixels.size, &pixels.rgba);
        match state.textures.get_mut(&0) {
            // Drawing into the same texture is much faster than making a new one every time.
            Some((t, ..)) if t.resolution() == pixels.size => {
                t.set(image, egui::TextureOptions::LINEAR)
            }
            _ => {
                let t = ctx.load_texture("film", image, egui::TextureOptions::LINEAR);
                state.textures.insert(0, (t, 0, 0));
            }
        }
    } else if player.has_video() && !state.textures.contains_key(&0) {
        ctx.request_repaint_after(Duration::from_millis(15));
    }
    let playing = player.is_playing();
    if playing {
        // Drawing at the pace of the screen makes films smooth. A clock needs far less.
        if player.has_video() {
            ctx.request_repaint()
        } else {
            ctx.request_repaint_after(Duration::from_millis(200))
        }
    }
    const BAR: f32 = 44.0;
    let stage = rect.with_max_y(rect.bottom() - BAR).shrink(12.0);
    let r = ui.interact(stage, Id::unique("stage"), Sense::click());
    let r = named(r, Role::Button, if playing { "Pause" } else { "Play" });
    let picture = state.textures.get(&0).map(|(t, ..)| t.clone()).or(cover);
    let middle = match picture {
        Some(t) => {
            let size = t.resolution_vec2();
            let most = if player.has_video() {
                stage.size()
            } else {
                stage.size().min(vec2(320.0, 320.0))
            };
            let size = size * (most.x / size.x).min(most.y / size.y);
            let at = Rect::from_center_size(stage.center(), size);
            ui.painter().image(t.id(), at, whole(), Color32::WHITE);
            at.center()
        }
        None => {
            ui.painter().circle_filled(stage.center(), 70.0, p.raised);
            if playing {
                glyph_at(ui.painter(), stage.center(), glyph::MUSIC, 44.0, p.accent);
            }
            stage.center()
        }
    };
    if !playing {
        ui.painter().circle_filled(middle, 28.0, Color32::from_black_alpha(150));
        glyph_at(ui.painter(), middle + vec2(2.0, 0.0), glyph::PLAY, 22.0, Color32::WHITE);
    }
    if r.clicked() {
        player.toggle();
    }
    // Play, time, how far it is, and how loud.
    let bar = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.bottom() - BAR),
        pos2(rect.right() - 12.0, rect.bottom() - 6.0),
    );
    let (time, all) = (player.time(), player.duration());
    let sign = Rect::from_min_size(bar.min, vec2(30.0, bar.height()));
    let b = named(
        ui.interact(sign, Id::unique("play"), Sense::click()),
        Role::Button,
        if playing { "Pause now" } else { "Play now" },
    );
    glyph_at(
        ui.painter(),
        sign.center(),
        if playing { glyph::PAUSE } else { glyph::PLAY },
        15.0,
        if b.hovered() { p.accent } else { p.text },
    );
    if b.clicked() {
        player.toggle();
    }
    let said = format!("{} / {}", clock(time), clock(all));
    let words = Rect::from_min_size(pos2(sign.right() + 4.0, bar.top()), vec2(88.0, bar.height()));
    line(ui.painter(), words, &said, theme::small(), p.dim, false);
    let loud = Rect::from_min_max(pos2(bar.right() - 90.0, bar.top()), bar.max);
    let track = Rect::from_min_max(
        pos2(words.right() + 4.0, bar.top()),
        pos2(loud.left() - 12.0, bar.bottom()),
    );
    if let Some(share) = slider(ui, p, track, (time / all.max(0.001)) as f32, "Position") {
        player.seek(f64::from(share) * all);
        ctx.request_repaint();
    }
    let sign = Rect::from_min_size(loud.min, vec2(24.0, loud.height()));
    let b = named(
        ui.interact(sign, Id::unique("mute"), Sense::click()),
        Role::Button,
        "Sound on or off",
    );
    glyph_at(
        ui.painter(),
        sign.center(),
        if s.config.volume > 0.0 { glyph::VOLUME } else { glyph::MUTE },
        14.0,
        p.dim,
    );
    if b.clicked() {
        s.config.volume = if s.config.volume > 0.0 { 0.0 } else { 0.8 };
        player.set_volume(s.config.volume);
    }
    if let Some(v) = slider(ui, p, loud.with_min_x(sign.right() + 4.0), s.config.volume, "Volume") {
        s.config.volume = v;
        player.set_volume(v);
    }
}

// ---- The rest ----

fn archive(ui: &mut Ui, p: &Palette, rect: Rect, items: &[preview::archive::Item]) {
    const HIGH: f32 = 24.0;
    ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, view| {
        ui.set_height(items.len() as f32 * HIGH + 12.0);
        let origin = ui.min_rect().min;
        let first = (view.top() / HIGH).max(0.0) as usize;
        let last = ((view.bottom() / HIGH) as usize + 1).min(items.len());
        for (i, item) in items.iter().enumerate().take(last).skip(first) {
            let row = Rect::from_min_size(
                pos2(origin.x + 14.0, origin.y + i as f32 * HIGH),
                vec2(rect.width() - 28.0, HIGH),
            );
            let left = row.left() + f32::from(item.depth.min(12)) * 16.0;
            glyph_at(
                ui.painter(),
                pos2(left + 7.0, row.center().y),
                icons::glyph_of(item.kind),
                13.0,
                icons::color_of(item.kind, p),
            );
            let name = Rect::from_min_max(
                pos2(left + 22.0, row.top()),
                pos2(row.right() - 76.0, row.bottom()),
            );
            line(ui.painter(), name, &item.name, theme::body(), p.text, false);
            line(
                ui.painter(),
                row.with_min_x(row.right() - 72.0),
                &bytes(item.size),
                theme::small(),
                p.dim,
                true,
            );
            let r = ui.interact(row, Id::unique(("inside", i)), Sense::hover());
            r.widget_info(|| WidgetInfo::labeled(Role::Row, true, &item.name));
        }
    });
}

fn model(ui: &mut Ui, p: &Palette, rect: Rect, mesh: &preview::model::Mesh, state: &mut State) {
    let r = ui.interact(rect, Id::unique("model"), Sense::click_and_drag());
    r.widget_info(|| WidgetInfo::labeled(Role::Image, true, "3D model"));
    if r.dragged() {
        let d = r.drag_delta();
        state.turn += d.x * 0.01;
        state.tilt = (state.tilt + d.y * 0.01).clamp(-1.57, 1.57);
    }
    if r.hovered() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
        state.zoom = (state.zoom * (scroll * 0.003).exp() * pinch).clamp(0.3, 20.0);
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    if r.double_clicked() {
        (state.turn, state.tilt, state.zoom) = (-0.6, 0.45, 1.0);
    }
    // While it turns, half the pixels are enough and keep it smooth.
    let moving = r.dragged() && mesh.triangles.len() > 150_000;
    let ppp = ui.ctx().pixels_per_point() * if moving { 0.5 } else { 1.0 };
    let size =
        [(rect.width() * ppp) as usize, (rect.height() * ppp) as usize].map(|n| n.clamp(16, 2600));
    // Shadows only make it darker, so begin with something light.
    let ink = p.blue.lerp_to_gamma(Color32::WHITE, if p.dark { 0.35 } else { 0.55 });
    let key = (size, [state.turn, state.tilt, state.zoom].map(f32::to_bits), ink);
    if state.drawn != Some(key) {
        let pixels =
            mesh.draw(size, state.turn, state.tilt, state.zoom, [ink.r(), ink.g(), ink.b()]);
        let image = egui::ColorImage::from_rgba_premultiplied(pixels.size, &pixels.rgba);
        let t = ui.ctx().load_texture("model", image, egui::TextureOptions::LINEAR);
        state.textures.insert(0, (t, 0, 0));
        state.drawn = Some(key);
    }
    if let Some((t, ..)) = state.textures.get(&0) {
        ui.painter().image(t.id(), rect, whole(), Color32::WHITE);
    }
}

fn font(ui: &mut Ui, p: &Palette, rect: Rect, data: &[u8], index: u32, state: &mut State) {
    let now = ui.ctx().cumulative_pass_nr();
    let Some(at) = state.sample else {
        theme::try_on(ui.ctx(), data, index);
        state.sample = Some(now);
        ui.ctx().request_repaint();
        return;
    };
    // The new font is only there from the next frame on.
    if now <= at {
        return ui.ctx().request_repaint();
    }
    let sample = |size: f32| FontId::new(size, theme::sample());
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        egui::Frame::new().inner_margin(Margin::symmetric(16, 8)).show(ui, |ui| {
            ui.set_width(rect.width() - 32.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            let text = |ui: &mut Ui, t: &str, size: f32| {
                ui.add(Label::new(RichText::new(t).font(sample(size)).color(p.text)).wrap());
            };
            text(ui, "Aa Bb Cc", 64.0);
            text(ui, "ABCDEFGHIJKLMNOPQRSTUVWXYZ\nabcdefghijklmnopqrstuvwxyz\n0123456789 .,:;!? & @ # % ( ) € $ £", 22.0);
            text(ui, "ÄÖÜ äöü ß é è ñ ç å ø  Ελληνικά  Кириллица  漢字 かな", 18.0);
            for size in [12.0, 14.0, 18.0, 24.0, 36.0, 48.0] {
                ui.label(RichText::new(format!("{size:.0}")).color(p.faint).small());
                text(ui, "The quick brown fox jumps over the lazy dog", size);
            }
        });
    });
}

fn hexes(ui: &mut Ui, p: &Palette, rect: Rect, hex: &mut hex::Hex) {
    let font = FontId::monospace(theme::size::SMALL);
    // Positions lose their exactness in endless lists, so the scroll bar of huge files moves in
    // steps of many rows.
    const MOST: f32 = 4_000_000.0;
    // The bytes, a gap and the letters beside them.
    let wide = if rect.width() > 540.0 { hex::WIDTH } else { hex::WIDTH / 2 };
    let rows = hex.rows(wide);
    let all = (rows as f32 * LINE).min(MOST);
    let huge = rows as f32 * LINE > MOST;
    ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, view| {
        ui.set_height(all + 12.0);
        let seen = (rect.height() / LINE) as usize + 2;
        let first = if huge {
            let share = f64::from(view.top()) / f64::from((all - rect.height()).max(1.0));
            (share.clamp(0.0, 1.0) * rows.saturating_sub(seen - 3) as f64) as usize
        } else {
            (view.top() / LINE).max(0.0) as usize
        };
        let x = ui.min_rect().left() + 14.0;
        let top = if huge { rect.top() } else { ui.min_rect().top() + first as f32 * LINE };
        for i in 0..seen.min(rows - first.min(rows)) {
            let (numbers, letters) = hex::line(hex.row(first + i, wide));
            let y = top + i as f32 * LINE + 2.0;
            let put = |x: f32, text: String, ink| {
                ui.painter().text(pos2(x, y), Align2::LEFT_TOP, text, font.clone(), ink);
            };
            put(x, format!("{:08x}", (first + i) * wide), p.faint);
            put(x + 72.0, numbers, p.text);
            put(x + 72.0 + wide as f32 * 20.4 + 22.0, letters, p.green);
        }
    });
}

fn card(
    ui: &mut Ui,
    p: &Palette,
    rect: Rect,
    t: Option<TextureHandle>,
    text: &str,
    e: &Entry,
    facts: &[(&'static str, String)],
) {
    let rows = facts.len() as f32 * 22.0;
    let about = if text.is_empty() { 0.0 } else { 40.0 };
    let room = (rect.height() - rows - about - 60.0).max(60.0);
    let most = match &t {
        // A picture of the contents may be large, an icon should not.
        Some(t) if t.resolution()[0].max(t.resolution()[1]) > 256 => room,
        _ => room.min(140.0),
    };
    let size = vec2(rect.width() - 40.0, most);
    let top = rect.top() + ((rect.height() - most - rows - about) / 2.0 - 20.0).max(12.0);
    let at = Rect::from_min_size(pos2(rect.left() + 20.0, top), size);
    match &t {
        Some(t) => {
            icons::fitted(ui.painter(), at, t, 6.0, Color32::WHITE);
        }
        None => icons::large_sign(ui.painter(), at, e, p, false),
    }
    let mut y = at.bottom() + 16.0;
    if !text.is_empty() {
        let galley = ui.painter().layout(text.into(), theme::body(), p.dim, rect.width() - 40.0);
        let x = rect.center().x - galley.size().x / 2.0;
        y += galley.size().y + 12.0;
        ui.painter().galley(pos2(x, at.bottom() + 12.0), galley, p.dim);
    }
    let width = (rect.width() - 40.0).min(460.0);
    for (name, value) in facts {
        let row = Rect::from_min_size(pos2(rect.center().x - width / 2.0, y), vec2(width, 20.0));
        fact(ui, p, row, name, value);
        y += 22.0;
    }
}

/// What it takes up here, and what is left out of that because it was not downloaded.
fn weight(w: Weight, here: &str) -> String {
    let disk = bytes(w.disk);
    match w.cloud {
        0 => format!("{disk}{here}"),
        cloud => format!("{disk}{here}, {} more in the cloud", bytes(cloud)),
    }
}

/// Adds up a folder in the background. If that was done before, the old sums stay in view until
/// all of the new ones are there.
fn add_up(ctx: &Context, path: &Path, sums: &Arc<Mutex<Sums>>, cancel: &Cancel) {
    let first = sums.lock().unwrap().finished.take().is_none();
    let (ctx, path, sums, cancel) = (ctx.clone(), path.to_owned(), sums.clone(), cancel.clone());
    std::thread::spawn(move || {
        let begin = Instant::now();
        walk::measure(&path, &cancel, |m| {
            if !first && !m.done {
                return;
            }
            let mut sums = sums.lock().unwrap();
            sums.finished = m.done.then(|| (Instant::now(), begin.elapsed()));
            sums.now = m;
            ctx.request_repaint();
        });
    });
}

/// How long a folder that changes is left alone after it was added up. What took long is done less
/// often, so that this never needs more than a small part of the time.
fn pause(took: Duration) -> Duration {
    (took * 20).max(Duration::from_secs(2))
}

/// Adds up what has not been, or what has changed since, and says what is known by now.
fn sums(ctx: &Context, path: &Path, state: &mut State) -> Measured {
    let Some(sums) = &state.measured else {
        let sums = Arc::default();
        add_up(ctx, path, &sums, &state.cancel);
        state.measured = Some(sums);
        return Measured::default();
    };
    let finished = sums.lock().unwrap().finished;
    if state.outdated
        && let Some((at, took)) = finished
    {
        let left = pause(took).saturating_sub(at.elapsed());
        if left.is_zero() {
            state.outdated = false;
            add_up(ctx, path, sums, &state.cancel);
        } else {
            ctx.request_repaint_after(left);
        }
    }
    sums.lock().unwrap().now.clone()
}

fn folder(ui: &mut Ui, p: &Palette, rect: Rect, path: &Path, state: &mut State, s: &mut Shared) {
    let m = sums(ui.ctx(), path, state);
    let inner = rect.shrink2(vec2(14.0, 4.0));
    let sum = format!("{}{}", bytes(m.weight.disk), if m.done { "" } else { "…" });
    let top = inner.with_max_y(inner.top() + 30.0);
    let end = line(ui.painter(), top, &sum, FontId::new(22.0, theme::bold()), p.text, false);
    // A little lower, to stand on the same line as the large number.
    let beside = top.with_min_x(end + 8.0).translate(vec2(0.0, 4.0));
    let rest = match bytes(m.weight.cloud) {
        _ if m.weight.cloud == 0 => "on disk".into(),
        cloud if beside.width() > 210.0 => format!("on disk, {cloud} more in the cloud"),
        cloud => format!("on disk, {cloud} in cloud"),
    };
    line(ui.painter(), beside, &rest, theme::body(), p.dim, false);
    let r = ui.interact(top, Id::unique("weight"), Sense::hover());
    named(r, Role::Label, &weight(m.weight, " on disk"));
    let about = format!(
        "{}{} in {}",
        if m.partial { "Partial · " } else { "" },
        many(m.files, "file", "files"),
        many(m.folders, "folder", "folders")
    );
    line(
        ui.painter(),
        Rect::from_min_size(inner.min + vec2(0.0, 30.0), vec2(inner.width(), 18.0)),
        &about,
        theme::small(),
        p.dim,
        false,
    );
    // What kinds of files take up the space on this PC, in one bar.
    let bar = Rect::from_min_size(inner.min + vec2(0.0, 58.0), vec2(inner.width(), 8.0));
    ui.painter().rect_filled(bar, 4.0, p.text.gamma_multiply(0.06));
    let mut x = bar.left();
    let mut legend = Vec::new();
    for (kind, size) in m.kinds.iter().filter(|(_, n)| *n > 0).take(6) {
        let w = bar.width() * (*size as f32 / m.weight.disk.max(1) as f32);
        let color = icons::color_of(*kind, p);
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(x, bar.top()), vec2((w - 1.0).max(1.0), 8.0)),
            2.0,
            color,
        );
        x += w;
        legend.push((kind.name(), color, *size));
    }
    let mut at = Pos2::new(inner.left(), bar.bottom() + 8.0);
    for (name, color, size) in legend {
        let words = format!("{name} {}", bytes(size));
        let galley = ui.painter().layout_no_wrap(words, theme::small(), p.dim);
        if at.x + galley.size().x + 14.0 > inner.right() {
            break;
        }
        ui.painter().circle_filled(at + vec2(4.0, 8.0), 3.5, color);
        let w = galley.size().x;
        ui.painter().galley(at + vec2(12.0, 0.0), galley, p.dim);
        at.x += w + 26.0;
    }
    let list = Rect::from_min_max(pos2(rect.left(), at.y + 26.0), rect.max);
    const HIGH: f32 = 28.0;
    let largest = m.children.first().map_or(1, |(_, w)| w.disk).max(1);
    ui.scope_builder(UiBuilder::new().max_rect(list), |ui| {
        ui.set_clip_rect(list);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            HIGH,
            m.children.len(),
            |ui, rows| {
                for (e, w) in &m.children[rows] {
                    let (row, r) =
                        ui.allocate_exact_size(vec2(ui.available_width(), HIGH), Sense::click());
                    let r = named(r, Role::Row, &format!("{} {}", e.name, weight(*w, "")));
                    let row = row.shrink2(vec2(10.0, 1.0));
                    let share = row.width() * (w.disk as f32 / largest as f32);
                    ui.painter().rect_filled(
                        row.with_max_x(row.left() + share),
                        5.0,
                        p.accent.gamma_multiply(0.13),
                    );
                    if r.hovered() {
                        ui.painter().rect_filled(row, 5.0, p.text.gamma_multiply(0.05));
                    }
                    glyph_at(
                        ui.painter(),
                        pos2(row.left() + 14.0, row.center().y),
                        icons::glyph_of(e.kind),
                        14.0,
                        icons::color_of(e.kind, p),
                    );
                    let mut name = Rect::from_min_max(
                        pos2(row.left() + 30.0, row.top()),
                        pos2(row.right() - 80.0, row.bottom()),
                    );
                    // The name is worth more than this where there is little room.
                    if w.cloud > 0 && row.width() > 260.0 {
                        let cloud = name.with_min_x(name.right() - 60.0);
                        line(ui.painter(), cloud, &bytes(w.cloud), theme::small(), p.faint, true);
                        let sign = pos2(cloud.left() - 8.0, row.center().y);
                        glyph_at(ui.painter(), sign, glyph::CLOUD, 12.0, p.faint);
                        name.max.x = cloud.left() - 22.0;
                    }
                    line(ui.painter(), name, &e.name, theme::body(), p.text, false);
                    line(
                        ui.painter(),
                        row.with_max_x(row.right() - 8.0),
                        &bytes(w.disk),
                        theme::small(),
                        p.dim,
                        true,
                    );
                    if r.clicked() {
                        let to = path.join(&*e.name);
                        s.todo.push(if e.is_folder() { Do::Go(Some(to)) } else { Do::Reveal(to) });
                    }
                }
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_break_between_words_or_anywhere() {
        let t = Text::with("one two three\n漢字漢字\n".into(), None);
        let at = |words| breaks(&t, 8, words);
        assert_eq!(at(true), [(0, 0), (0, 8), (1, 14)]);
        assert_eq!(breaks(&t, 4, false)[..3], [(0, 0), (0, 4), (0, 8)]);
        assert_eq!(breaks(&t, 4, false).last(), Some(&(1, 14 + 6)), "wide letters take two places");
    }

    #[test]
    fn endless_pages_fit_into_a_texture() {
        assert_eq!(page_width(1000, [600.0, 800.0]), 1000);
        assert!(page_width(5000, [200.0, 20_000.0]) * 100 <= 8192);
    }

    #[test]
    fn columns_are_named_like_in_a_spreadsheet() {
        assert_eq!([0, 25, 26, 701, 702].map(letters_of), ["A", "Z", "AA", "ZZ", "AAA"]);
    }
}
