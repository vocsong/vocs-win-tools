//! Emptying the recycle bin: what is in it, the question, and how far it is.

use super::theme::{self, Palette, glyph};
use super::widgets::{danger, icon};
use super::{Do, Shared};
use crate::model::format::{bytes, count, many};
use crate::sys::bin::{self, Bin, Contents, Tally};
use eframe::egui::{self, Context, Rect, RichText, Sense, Ui, WidgetInfo, accesskit::Role, vec2};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

/// Where the bins are. Tests give made-up ones.
pub type Find = Arc<dyn Fn() -> Vec<Bin> + Send + Sync>;

/// Counting what is in there, for as long as someone looks.
pub struct Look {
    tally: Arc<Tally>,
    /// Exactly what the question is about.
    contents: Receiver<Contents>,
}

impl Look {
    pub fn new(ctx: &Context, find: Find) -> Self {
        let tally = Arc::new(Tally::default());
        let (count, ctx) = (tally.clone(), ctx.clone());
        let (out, contents) = channel();
        std::thread::spawn(move || {
            let look = std::panic::AssertUnwindSafe(|| bin::count(find(), &count));
            if let Ok(contents) = std::panic::catch_unwind(look) {
                let _ = out.send(contents);
            }
            // Also when it crashed, or the question would never end.
            count.done.store(true, Relaxed);
            ctx.request_repaint();
        });
        Self { tally, contents }
    }

    /// What was counted, and how many files that is. Only once.
    pub fn take(&self) -> Option<(Contents, u64)> {
        let contents = self.contents.recv_timeout(Duration::from_secs(1)).ok()?;
        Some((contents, self.tally.now().0))
    }
}

impl Drop for Look {
    fn drop(&mut self) {
        self.tally.cancel.cancel();
    }
}

/// Goes on when the window with the question is closed.
pub struct Emptying {
    tally: Arc<Tally>,
    /// How much there was when it began.
    files: u64,
    since: Instant,
}

impl Emptying {
    pub fn start(ctx: &Context, contents: Contents, files: u64) -> Self {
        let tally = Arc::new(Tally::default());
        let (work, ctx) = (tally.clone(), ctx.clone());
        std::thread::spawn(move || {
            // A crash in here must not leave the window waiting for ever.
            let run = std::panic::AssertUnwindSafe(|| bin::empty(&contents, &work));
            if std::panic::catch_unwind(run).is_err() {
                work.left.fetch_add(1, Relaxed);
                work.done.store(true, Relaxed);
            }
            ctx.request_repaint();
        });
        Self { tally, files, since: Instant::now() }
    }

    fn share(&self) -> f32 {
        (self.tally.now().0 as f32 / self.files.max(1) as f32).min(1.0)
    }

    /// For the line at the bottom.
    pub fn told(&self) -> String {
        format!("Emptying the recycle bin, {:.0}%", self.share() * 100.0)
    }

    /// Once it is over: whether all went well, and what to say.
    pub fn finished(&self) -> Option<(bool, String)> {
        if !self.tally.is_done() {
            return None;
        }
        let (files, size) = self.tally.now();
        let gone = format!("{}, {}", many(files, "file", "files"), bytes(size));
        let left = self.tally.left.load(Relaxed);
        Some(match left {
            _ if self.tally.cancel.is_cancelled() => {
                (true, format!("Stopped after {gone}. The rest is still in the recycle bin."))
            }
            0 => (true, format!("Emptied the recycle bin: {gone}")),
            1 => (
                false,
                format!("Deleted {gone}. One item could not be deleted and is still there."),
            ),
            n => (
                false,
                format!(
                    "Deleted {gone}. {} items could not be deleted and are still there.",
                    count(n)
                ),
            ),
        })
    }
}

fn big(text: impl Into<String>) -> RichText {
    RichText::new(text).font(egui::FontId::new(16.0, theme::bold()))
}

pub fn show(ui: &mut Ui, look: &Look, s: &mut Shared, open: &mut bool) {
    let p = Palette::of(ui.visuals());
    ui.ctx().request_repaint_after(Duration::from_millis(60));
    if let Some(e) = &s.emptying {
        progress(ui, p, e, open);
        return;
    }
    let (files, size) = look.tally.now();
    let ready = look.tally.is_done();
    let items = look.tally.items.load(Relaxed);
    if ready && items == 0 {
        let unread = look.tally.left.load(Relaxed) > 0;
        ui.label(big(if unread {
            "The recycle bin cannot be read"
        } else {
            "The recycle bin is empty"
        }));
        ui.add_space(12.0);
        if ui.button("Close").clicked() {
            *open = false;
        }
        return;
    }
    ui.label(big(if ready { "Empty the recycle bin?" } else { "Looking into the recycle bin…" }));
    ui.label(many(items, "recycled item", "recycled items"));
    ui.label(format!("{}, {}", many(files, "file", "files"), bytes(size)));
    ui.label(
        RichText::new("From all drives with a recycle bin. This cannot be undone.").color(p.dim),
    );
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        // Not before it is known what it is about.
        if ui.add_enabled_ui(ready, |ui| danger(ui, "Empty for good")).inner.clicked() {
            s.todo.push(Do::EmptyBin);
        }
        let cancel = ui.button("Cancel");
        if ui.memory(|m| m.focused().is_none()) {
            cancel.request_focus();
        }
        if cancel.clicked() {
            *open = false;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button("Look inside")
                .on_hover_text("Opens it in Explorer, where files can be put back")
                .clicked()
            {
                s.todo.push(Do::ShowBin);
                *open = false;
            }
        });
    });
}

fn progress(ui: &mut Ui, p: &Palette, e: &Emptying, open: &mut bool) {
    let (files, size) = e.tally.now();
    ui.horizontal(|ui| {
        ui.label(icon(glyph::DELETE).size(16.0).color(p.dim));
        ui.label(big("Emptying the recycle bin"));
    });
    ui.add_space(6.0);
    let (bar, r) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, e.told()));
    ui.painter().rect_filled(bar, 3.0, p.text.gamma_multiply(0.09));
    let full = Rect::from_min_size(bar.min, vec2((bar.width() * e.share()).max(6.0), 6.0));
    ui.painter().rect_filled(full, 3.0, p.accent);
    ui.add_space(4.0);
    ui.label(format!("{} of {}, {}", count(files), many(e.files, "file", "files"), bytes(size)));
    let seconds = e.since.elapsed().as_secs_f64();
    let speed = files as f64 / seconds.max(0.1);
    let about = if e.tally.cancel.is_cancelled() {
        "Stopping…".to_owned()
    } else if seconds < 1.0 || speed < 1.0 {
        "Just begun".to_owned()
    } else {
        let left = e.files.saturating_sub(files) as f64 / speed;
        format!(
            "{} files a second, {} left",
            count(speed as u64),
            crate::model::format::clock(left.ceil())
        )
    };
    ui.label(RichText::new(about).color(p.dim));
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if ui.button("Hide").on_hover_text("It goes on in the background").clicked() {
            *open = false;
        }
        if ui.button("Stop").clicked() {
            e.tally.cancel.cancel();
        }
    });
}
