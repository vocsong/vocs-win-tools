//! File operations in the background, and the short messages about how they went.

use super::theme::{Palette, glyph};
use super::widgets::{icon, icon_button};
use crate::sys::ops::{Done, How, Op, Owner, Undo};
use eframe::egui::{
    self, Align, Align2, Area, Color32, CornerRadius, Frame, Id, Label, Layout, Margin, Order,
    RichText, Shadow, Stroke, vec2,
};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

struct Running {
    op: Op,
    since: Instant,
    result: Receiver<Result<Done, String>>,
}

struct Toast {
    id: u64,
    good: bool,
    text: String,
    /// What its button takes back.
    undo: Option<u64>,
    until: Instant,
}

pub struct Jobs {
    ctx: egui::Context,
    running: Vec<Running>,
    toasts: Vec<Toast>,
    count: u64,
    /// The newest is last.
    undo: Vec<(u64, Undo)>,
    /// What cannot be taken back while the recycle bin is being emptied.
    parked: Vec<(u64, Undo)>,
    pub owner: Owner,
}

const SHORT: Duration = Duration::from_secs(4);
const LONG: Duration = Duration::from_secs(10);

/// What an operation left behind.
pub struct Finished {
    pub op: Op,
    pub done: Option<Done>,
    pub good: bool,
}

impl Jobs {
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            ctx,
            running: Vec::new(),
            toasts: Vec::new(),
            count: 0,
            undo: Vec::new(),
            parked: Vec::new(),
            owner: Owner::default(),
        }
    }

    pub fn run(&mut self, op: Op) {
        let (out, result) = channel();
        let (work, owner, ctx) = (op.clone(), self.owner, self.ctx.clone());
        std::thread::spawn(move || {
            // A crash in here must not leave the window waiting for ever.
            let result = std::panic::catch_unwind(|| work.run(owner))
                .unwrap_or_else(|_| Err("Something went wrong while doing this.".into()));
            let _ = out.send(result);
            ctx.request_repaint();
        });
        self.running.push(Running { op, since: Instant::now(), result });
    }

    /// Takes back what was done last.
    pub fn undo(&mut self) {
        let newest = |list: &[(u64, Undo)]| list.last().map(|(id, _)| *id);
        if newest(&self.parked) > newest(&self.undo) {
            // What was done last cannot be taken back now, and nobody means the one before it.
            return self.say(false, "Wait until the recycle bin is empty.", None);
        }
        match self.undo.last() {
            Some((id, _)) => self.undo_this(*id),
            None => self.say(true, "There is nothing to undo.", None),
        }
    }

    /// While the recycle bin is being emptied, nothing can come back from it.
    pub fn close_bin(&mut self) {
        let from_bin = |u: &Undo| matches!(u.how, How::Restore(_));
        let (parked, rest) =
            std::mem::take(&mut self.undo).into_iter().partition(|(_, u)| from_bin(u));
        self.undo = rest;
        self.parked = parked;
        let known: Vec<u64> = self.undo.iter().map(|(id, _)| *id).collect();
        self.toasts.retain(|t| t.undo.is_none_or(|id| known.contains(&id)));
    }

    /// What is still in it can come back again.
    pub fn open_bin(&mut self) {
        let there = |u: &Undo| match &u.how {
            How::Restore(list) => list.iter().all(|(bin, _)| bin.symlink_metadata().is_ok()),
            _ => true,
        };
        self.undo.extend(std::mem::take(&mut self.parked).into_iter().filter(|(_, u)| there(u)));
        // The newest is last.
        self.undo.sort_by_key(|(id, _)| *id);
    }

    fn undo_this(&mut self, id: u64) {
        if let Some(i) = self.undo.iter().position(|(n, _)| *n == id) {
            let (_, undo) = self.undo.remove(i);
            self.run(Op::Undo(undo));
        }
        self.toasts.retain(|t| t.undo != Some(id));
    }

    /// Collects finished operations.
    pub fn poll(&mut self) -> Vec<Finished> {
        let mut finished = Vec::new();
        self.running.retain(|r| match r.result.try_recv() {
            Ok(result) => {
                finished.push((r.op.clone(), result));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                finished.push((r.op.clone(), Err("File operation ended unexpectedly.".into())));
                false
            }
        });
        finished
            .into_iter()
            .map(|(op, result)| match result {
                Ok(mut done) => {
                    let (good, message) = op.told(&done);
                    let undo = done.undo.take();
                    if done.limited_undo && undo.is_none() {
                        // Never let Ctrl+Z silently cross an irreversible merge.
                        self.undo.clear();
                        self.parked.clear();
                        self.toasts.retain(|t| t.undo.is_none());
                    }
                    self.undo.iter_mut().for_each(|(_, u)| u.follow(&done.became));
                    // What can be seen anyway needs no message.
                    let plain = matches!(op, Op::NewFolder(_) | Op::NewFile(..))
                        || matches!(&op, Op::Rename(list) if list.len() == 1);
                    self.count += 1;
                    let number = self.count;
                    let id = undo.as_ref().map(|_| number);
                    if !plain || !good {
                        self.say(good, message, id);
                    }
                    self.undo.extend(undo.map(|u| (number, u)));
                    if self.undo.len() > 50 {
                        self.undo.remove(0);
                    }
                    Finished { op, done: Some(done), good }
                }
                Err(why) => {
                    self.say(false, why, None);
                    Finished { op, done: None, good: false }
                }
            })
            .collect()
    }

    /// Running for long enough to be worth mentioning.
    pub fn busy(&self) -> Option<&'static str> {
        let slow = self.running.iter().find(|r| r.since.elapsed() > Duration::from_millis(300));
        if slow.is_none() && !self.running.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(100));
        }
        Some(match slow?.op {
            Op::Copy { .. } => "Copying…",
            Op::Move { .. } => "Moving…",
            Op::Compress { .. } => "Compressing…",
            Op::Extract { .. } => "Extracting…",
            _ => "Working…",
        })
    }

    pub fn is_idle(&self) -> bool {
        self.running.is_empty()
    }

    pub fn problem(&mut self, text: impl Into<String>) {
        self.say(false, text, None);
    }

    pub fn good(&mut self, text: impl Into<String>) {
        self.say(true, text, None);
    }

    fn say(&mut self, good: bool, text: impl Into<String>, undo: Option<u64>) {
        self.count += 1;
        let text = text.into();
        let until = Instant::now() + if undo.is_some() || !good { LONG } else { SHORT };
        // One button at a time, so that nobody has to guess which one belongs to what.
        self.toasts.retain(|t| t.text != text && !(undo.is_some() && t.undo.is_some()));
        self.toasts.push(Toast { id: self.count, good, text, undo, until });
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        self.ctx.request_repaint();
    }

    /// Draws the messages above everything else.
    pub fn show(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        let Some(next) = self.toasts.iter().map(|t| t.until).min() else { return };
        ctx.request_repaint_after(next - now);
        let (mut undo, mut closed, mut hovered) = (None, None, false);
        Area::new(Id::unique("messages"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -44.0))
            .show(ctx, |ui| {
                for t in &self.toasts {
                    let (over, pressed, close) = toast(ui, t);
                    hovered |= over;
                    if pressed {
                        undo = t.undo;
                    }
                    if pressed || close {
                        closed = Some(t.id);
                    }
                }
            });
        if hovered {
            // Reading it, so give it a little longer.
            for t in &mut self.toasts {
                t.until = t.until.max(now + Duration::from_secs(2));
            }
        }
        if let Some(id) = closed {
            self.toasts.retain(|t| t.id != id);
        }
        if let Some(id) = undo {
            self.undo_this(id);
        }
    }
}

/// Whether it is hovered, its button was pressed, or it was closed.
fn toast(ui: &mut egui::Ui, t: &Toast) -> (bool, bool, bool) {
    let p = Palette::of(ui.visuals());
    let (sign, color) = if t.good { (glyph::OK, p.good) } else { (glyph::WARNING, p.serious) };
    let (mut pressed, mut closed) = (false, false);
    let shadow =
        Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(90) };
    let r = Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.axis))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .shadow(shadow)
        .show(ui, |ui| {
            ui.set_width(440.0_f32.min(ui.ctx().viewport_rect().width() - 60.0));
            ui.horizontal(|ui| {
                ui.label(icon(sign).color(color).size(16.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    closed = icon_button(ui, glyph::CLOSE, "Dismiss").clicked();
                    if t.undo.is_some() {
                        pressed = ui.button("Undo").clicked();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(&t.text)).wrap());
                    });
                });
            });
        });
    (r.response.contains_pointer(), pressed, closed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{App, Config};
    use egui::{RawInput, ViewportCommand, ViewportEvent, ViewportId};

    #[test]
    fn failed_write_cancels_deferred_close_so_the_error_is_visible() {
        let ctx = egui::Context::default();
        let mut app = App::with_context(&ctx, Config::default(), None, &[]);
        let (send, result) = channel();
        let op = Op::Compress { items: Vec::new(), archive: "test.zip".into() };
        app.s.jobs.running.push(Running { op, since: Instant::now(), result });
        app.closing = true;
        send.send(Err("Cannot complete ZIP".into())).unwrap();
        let output = ctx.run_logic(&RawInput::default(), |ctx| app.step(ctx));
        assert!(!app.closing);
        assert!(
            !output
                .viewport_commands
                .get(&ViewportId::ROOT)
                .is_some_and(|c| c.contains(&ViewportCommand::Close))
        );
        assert!(
            app.s.jobs.toasts.iter().any(|t| !t.good && t.text.contains("Cannot complete ZIP"))
        );
    }

    #[test]
    fn close_waits_for_pending_writes_even_when_minimised() {
        let ctx = egui::Context::default();
        let mut app = App::with_context(&ctx, Config::default(), None, &[]);
        for op in
            [Op::Rename(Vec::new()), Op::Compress { items: Vec::new(), archive: "test.zip".into() }]
        {
            let (send, result) = channel();
            app.s.jobs.running.push(Running { op, since: Instant::now(), result });
            let mut input = RawInput::default();
            input.viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
            let output = ctx.run_logic(&input, |ctx| app.step(ctx));
            let commands = &output.viewport_commands[&ViewportId::ROOT];
            assert!(commands.contains(&ViewportCommand::CancelClose));
            assert!(!commands.contains(&ViewportCommand::Close));
            send.send(Ok(Done::default())).unwrap();
            let output = ctx.run_logic(&RawInput::default(), |ctx| app.step(ctx));
            assert!(output.viewport_commands[&ViewportId::ROOT].contains(&ViewportCommand::Close));
            app.closing = false;
        }
    }
}
