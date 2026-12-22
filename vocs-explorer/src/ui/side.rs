//! The places on the left: own folders, pinned ones, and drives.

use super::tab::folder_name;
use super::theme::{self, Palette, glyph};
use super::widgets::{entry, glyph_at, line, named};
use super::{Do, Shared};
use crate::model::format::bytes;
use crate::sys::places::{self, Drive, Known};
use eframe::egui::{
    Context, Id, Rect, ScrollArea, Sense, Ui, UiBuilder, accesskit::Role, pos2, vec2,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub struct Side {
    known: Vec<(Known, PathBuf)>,
    pub drives: Vec<Drive>,
    asked: Option<Receiver<Vec<Drive>>>,
    at: Option<Instant>,
    /// Made up, so the real drives never take its place.
    fixed: bool,
}

impl Side {
    pub fn new() -> Self {
        Self {
            known: places::known_folders(),
            drives: Vec::new(),
            asked: None,
            at: None,
            fixed: false,
        }
    }

    /// Made up, for pictures and tests.
    #[cfg(test)]
    pub fn given(known: Vec<(Known, PathBuf)>, drives: Vec<Drive>) -> Self {
        Self { known, drives, asked: None, at: Some(Instant::now()), fixed: true }
    }

    /// Something was copied or deleted, or the user is back from elsewhere.
    pub fn look_again(&mut self) {
        self.at = self.at.map(|at| at.min(Instant::now() - Duration::from_secs(61)));
    }

    /// Drives come and go, and fill up.
    pub fn poll(&mut self, ctx: &Context) {
        const EVERY: Duration = Duration::from_secs(60);
        if self.fixed {
            return;
        }
        if let Some(drives) = self.asked.as_ref().and_then(|a| a.try_recv().ok()) {
            self.drives = drives;
            self.asked = None;
        }
        let due = self.at.is_none_or(|at| Instant::now().saturating_duration_since(at) > EVERY);
        let watching = self.at.is_none() || ctx.input(|i| i.focused);
        if due && watching && self.asked.is_none() {
            self.at = Some(Instant::now());
            let (out, asked) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = out.send(places::drives());
                ctx.request_repaint();
            });
            self.asked = Some(asked);
        }
        if watching {
            ctx.request_repaint_after(EVERY);
        }
    }

    pub fn show(&self, ui: &mut Ui, p: &Palette, rect: Rect, now: Option<&Path>, s: &mut Shared) {
        ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
            ui.set_clip_rect(rect);
            ScrollArea::vertical().id_salt("places").auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for (what, path) in &self.known {
                    let (sign, name) = match what {
                        Known::Home => (glyph::HOME, folder_name(path)),
                        Known::Desktop => (glyph::DESKTOP, "Desktop".into()),
                        Known::Downloads => (glyph::DOWNLOADS, "Downloads".into()),
                        Known::Documents => (glyph::DOCUMENTS, "Documents".into()),
                        Known::Pictures => (glyph::PICTURES, "Pictures".into()),
                        Known::Videos => (glyph::VIDEOS, "Videos".into()),
                        Known::Music => (glyph::MUSIC, "Music".into()),
                    };
                    place(ui, p, sign, &name, path, now, None, false, s);
                }
                if !s.config.pinned.is_empty() {
                    ui.add_space(12.0);
                    for path in s.config.pinned.clone() {
                        place(ui, p, glyph::FOLDER, &folder_name(&path), &path, now, None, true, s);
                    }
                }
                ui.add_space(12.0);
                for d in &self.drives {
                    // Only the drive itself, not every folder on it.
                    place(ui, p, glyph::DRIVE, &d.name(), &d.root, now, Some(d), false, s);
                }
                ui.add_space(12.0);
                let size = vec2(ui.available_width(), 30.0);
                let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                let r = named(r, Role::Button, "Recycle bin");
                if r.hovered() || r.has_focus() {
                    ui.painter().rect_filled(rect, 8.0, p.text.gamma_multiply(0.05));
                }
                let middle = rect.center().y;
                glyph_at(
                    ui.painter(),
                    pos2(rect.left() + 18.0, middle),
                    glyph::DELETE,
                    14.0,
                    p.dim,
                );
                let text = rect.with_min_x(rect.left() + 36.0);
                line(ui.painter(), text, "Recycle bin", theme::body(), p.dim, false);
                if r.on_hover_text("See how much is in it, and empty it").clicked() {
                    s.todo.push(Do::Bin);
                }
            });
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn place(
    ui: &mut Ui,
    p: &Palette,
    sign: &str,
    name: &str,
    path: &Path,
    now: Option<&Path>,
    drive: Option<&Drive>,
    pinned: bool,
    s: &mut Shared,
) {
    let height = if drive.is_some() { 38.0 } else { 30.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let on = now == Some(path);
    let r = named(r, Role::Link, name);
    if on || r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 8.0, p.text.gamma_multiply(if on { 0.09 } else { 0.05 }));
    }
    let words = rect.with_max_y(rect.top() + 30.0);
    glyph_at(
        ui.painter(),
        pos2(rect.left() + 18.0, words.center().y),
        sign,
        14.0,
        if on { p.accent } else { p.dim },
    );
    let text = Rect::from_min_max(
        pos2(rect.left() + 36.0, words.top()),
        pos2(rect.right() - 8.0, words.bottom()),
    );
    line(
        ui.painter(),
        text,
        name,
        if on { theme::strong() } else { theme::body() },
        if on { p.text } else { p.dim },
        false,
    );
    s.drops.push((rect, path.to_owned()));
    let r = match drive {
        Some(d) => {
            let bar = Rect::from_min_size(
                pos2(text.left(), rect.bottom() - 9.0),
                vec2(text.width(), 3.0),
            );
            usage(ui, p, bar, d);
            r.on_hover_text(format!("{} free of {}", bytes(d.free), bytes(d.total)))
        }
        None => r,
    };
    if r.clicked() {
        s.todo.push(Do::Go(Some(path.to_owned())));
    } else if r.middle_clicked() {
        s.todo.push(Do::NewTab(Some(path.to_owned())));
    }
    r.context_menu(|ui| {
        ui.set_width(210.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        if entry(ui, glyph::ADD, "Open in new tab", "") {
            s.todo.push(Do::NewTab(Some(path.to_owned())));
        }
        if entry(ui, glyph::CODE, "Terminal here", "") {
            s.todo.push(Do::Terminal(path.to_owned()));
        }
        if pinned && entry(ui, glyph::CLOSE, "Remove from sidebar", "") {
            s.todo.push(Do::Unpin(path.to_owned()));
        }
        if entry(ui, "", "Properties", "") {
            s.todo.push(Do::PropertiesOf(path.to_owned()));
        }
    });
}

pub fn usage(ui: &Ui, p: &Palette, bar: Rect, d: &Drive) {
    ui.painter().rect_filled(bar, 1.5, p.text.gamma_multiply(0.09));
    let color = match d.used_share() {
        u if u > 0.95 => p.critical,
        u if u > 0.88 => p.warning,
        _ => p.accent,
    };
    let full = bar.with_max_x(bar.left() + (bar.width() * d.used_share()).max(3.0));
    ui.painter().rect_filled(full, 1.5, color);
}

/// The start page: drives, and the folders used most.
pub fn home(ui: &mut Ui, p: &Palette, side: &Side, s: &mut Shared) {
    let known: Vec<&PathBuf> = side.known.iter().map(|(_, p)| p).collect();
    let often: Vec<PathBuf> = crate::model::visits::find(&s.config.visits, "", s.now)
        .into_iter()
        .filter(|v| !known.iter().any(|k| k.as_path() == *v) && v.parent().is_some())
        .take(12)
        .map(Path::to_owned)
        .collect();
    ScrollArea::vertical().id_salt("home").auto_shrink(false).show(ui, |ui| {
        let width = ui.available_width() - 32.0;
        ui.add_space(14.0);
        let title = |ui: &mut Ui, text: &str| {
            let (rect, _) = ui.allocate_exact_size(vec2(width + 16.0, 28.0), Sense::hover());
            line(
                ui.painter(),
                rect.with_min_x(rect.left() + 16.0),
                text,
                theme::strong(),
                p.text,
                false,
            );
        };
        let grid = |ui: &mut Ui, count: usize, least: f32, height: f32| -> Vec<Rect> {
            let columns = ((width / least) as usize).clamp(1, 4);
            let each = width / columns as f32;
            let rows = count.div_ceil(columns);
            let (all, _) =
                ui.allocate_exact_size(vec2(width + 16.0, rows as f32 * height), Sense::hover());
            (0..count)
                .map(|i| {
                    let at = pos2(
                        all.left() + 16.0 + (i % columns) as f32 * each,
                        all.top() + (i / columns) as f32 * height,
                    );
                    Rect::from_min_size(at, vec2(each - 10.0, height - 10.0))
                })
                .collect()
        };
        let card = |ui: &mut Ui, rect: Rect, name: &str, path: &Path, s: &mut Shared| {
            let r = named(
                ui.interact(rect, Id::unique(("home", path)), Sense::click()),
                Role::Link,
                name,
            );
            let fill = p.raised.lerp_to_gamma(p.surface, if r.hovered() { 0.0 } else { 0.45 });
            ui.painter().rect_filled(rect, 10.0, fill);
            s.drops.push((rect, path.to_owned()));
            if r.clicked() {
                s.todo.push(Do::Go(Some(path.to_owned())));
            } else if r.middle_clicked() {
                s.todo.push(Do::NewTab(Some(path.to_owned())));
            }
        };
        title(ui, "Drives");
        for (rect, d) in grid(ui, side.drives.len(), 230.0, 82.0).into_iter().zip(&side.drives) {
            card(ui, rect, &d.name(), &d.root, s);
            let inner = rect.shrink2(vec2(14.0, 10.0));
            line(
                ui.painter(),
                inner.with_max_y(inner.top() + 20.0),
                &d.name(),
                theme::strong(),
                p.text,
                false,
            );
            let free = format!("{} free of {}", bytes(d.free), bytes(d.total));
            line(
                ui.painter(),
                inner.with_min_y(inner.top() + 20.0).with_max_y(inner.top() + 38.0),
                &free,
                theme::small(),
                p.dim,
                false,
            );
            usage(
                ui,
                p,
                Rect::from_min_size(inner.left_bottom() - vec2(0.0, 4.0), vec2(inner.width(), 4.0)),
                d,
            );
        }
        if !often.is_empty() {
            ui.add_space(12.0);
            title(ui, "Used often");
            for (rect, path) in grid(ui, often.len(), 230.0, 62.0).into_iter().zip(&often) {
                card(ui, rect, &folder_name(path), path, s);
                let inner = rect.shrink2(vec2(14.0, 8.0));
                line(
                    ui.painter(),
                    inner.with_max_y(inner.center().y),
                    &folder_name(path),
                    theme::body(),
                    p.text,
                    false,
                );
                let above =
                    path.parent().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
                line(
                    ui.painter(),
                    inner.with_min_y(inner.center().y),
                    &above,
                    theme::small(),
                    p.faint,
                    false,
                );
            }
        }
    });
}
