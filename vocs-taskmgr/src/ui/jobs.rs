//! Work that must not hold up the window, and the short messages about how it went.

use super::Go;
use super::theme::{Palette, glyph};
use super::widgets::{icon, icon_button};
use crate::sys::actions::{self, Action, ActionError};
use eframe::egui::{
    self, Align, Align2, Area, Color32, CornerRadius, Frame, Id, Label, Layout, Margin, Order,
    RichText, Shadow, Stroke, vec2,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One piece of work on a thread of its own.
pub struct Task<T>(Arc<Mutex<Option<Option<T>>>>);

impl<T: Send + 'static> Task<T> {
    pub fn spawn(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let slot = Arc::new(Mutex::new(None));
        let (out, ctx) = (slot.clone(), ctx.clone());
        std::thread::spawn(move || {
            // A crash in here must not leave the window waiting forever.
            let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok();
            *out.lock().unwrap() = Some(value);
            ctx.request_repaint();
        });
        Self(slot)
    }

    /// `Some` once it is finished, holding `None` if it crashed.
    pub fn poll(&self) -> Option<Option<T>> {
        self.0.lock().unwrap().take()
    }
}

/// A value that is loaded in the background and stays visible while a newer one is on its way.
pub struct Fetch<T> {
    pub value: Option<T>,
    task: Option<Task<T>>,
    started: Option<Instant>,
}

impl<T> Default for Fetch<T> {
    fn default() -> Self {
        Self { value: None, task: None, started: None }
    }
}

impl<T: Send + 'static> Fetch<T> {
    pub fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) {
        self.started = Some(Instant::now());
        self.task = Some(Task::spawn(ctx, work));
    }

    /// Starts again when the last load is older than `every`, unless one is still running.
    pub fn keep_fresh(
        &mut self,
        ctx: &egui::Context,
        every: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) {
        if self.task.is_none() && self.started.is_none_or(|t| t.elapsed() >= every) {
            self.start(ctx, work);
        }
    }

    /// True when a new value has just arrived.
    pub fn poll(&mut self) -> bool {
        let Some(done) = self.task.as_ref().and_then(Task::poll) else { return false };
        self.task = None;
        if done.is_some() {
            self.value = done;
        }
        true
    }

    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Problem,
}

/// What the button on a message does.
#[derive(Clone)]
pub enum Then {
    Elevate(String, Action),
    ShowFile(PathBuf),
    Go(Go),
}

impl Then {
    fn label(&self) -> &'static str {
        match self {
            Self::Elevate(..) => "Retry as administrator",
            Self::ShowFile(_) => "Show in folder",
            Self::Go(_) => "Show",
        }
    }
}

struct Toast {
    id: u64,
    tone: Tone,
    text: String,
    then: Option<Then>,
    until: Instant,
}

struct Running {
    title: String,
    action: Action,
    elevated: bool,
    task: Task<Result<String, ActionError>>,
}

pub struct Jobs {
    ctx: egui::Context,
    running: Vec<Running>,
    toasts: Vec<Toast>,
    count: u64,
}

const SHORT: Duration = Duration::from_secs(4);
const LONG: Duration = Duration::from_secs(12);
const MOST: usize = 4;

impl Jobs {
    pub fn new(ctx: egui::Context) -> Self {
        Self { ctx, running: Vec::new(), toasts: Vec::new(), count: 0 }
    }

    /// `title` says what the action is about, such as the name of the process.
    pub fn run(&mut self, title: impl Into<String>, action: Action) {
        self.spawn(title.into(), action, false);
    }

    fn spawn(&mut self, title: String, action: Action, elevated: bool) {
        if matches!(action, Action::Dump { .. })
            && self.running.iter().any(|r| matches!(r.action, Action::Dump { .. }))
        {
            self.good("Memory dump queued. Another dump is in progress.");
        }
        let work = action.clone();
        let task =
            Task::spawn(&self.ctx, move || if elevated { work.run_elevated() } else { work.run() });
        self.running.push(Running { title, action, elevated, task });
    }

    /// Collects finished actions. True if one of them changed something.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        let mut finished = Vec::new();
        self.running.retain(|r| match r.task.poll() {
            Some(result) => {
                finished.push((r.title.clone(), r.action.clone(), r.elevated, result));
                false
            }
            None => true,
        });
        for (title, action, elevated, result) in finished {
            match result {
                Some(Ok(message)) => {
                    changed = true;
                    let then = match action {
                        Action::Dump { path, .. } => Some(Then::ShowFile(path)),
                        _ => None,
                    };
                    self.add(Tone::Good, join(&title, &message), then);
                }
                Some(Err(e)) => {
                    let retry = e.needs_admin && !elevated && !crate::sys::is_elevated();
                    let then = retry.then(|| Then::Elevate(title.clone(), action));
                    self.add(Tone::Problem, join(&title, &e.message), then);
                }
                None => self.problem(join(&title, "Something went wrong while doing this.")),
            }
        }
        changed
    }

    pub fn busy(&self) -> bool {
        !self.running.is_empty()
    }

    pub fn good(&mut self, text: impl Into<String>) {
        self.add(Tone::Good, text.into(), None);
    }

    pub fn problem(&mut self, text: impl Into<String>) {
        self.add(Tone::Problem, text.into(), None);
    }

    pub fn add(&mut self, tone: Tone, text: String, then: Option<Then>) {
        self.count += 1;
        let long = tone == Tone::Problem || then.is_some();
        let until = Instant::now() + if long { LONG } else { SHORT };
        // The same message twice in a row is one message.
        self.toasts.retain(|t| t.text != text);
        self.toasts.push(Toast { id: self.count, tone, text, then, until });
        if self.toasts.len() > MOST {
            self.toasts.remove(0);
        }
        self.ctx.request_repaint();
    }

    /// Draws the messages above everything else. Returns where a button wants to go.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Go> {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        let next = self.toasts.iter().map(|t| t.until).min()?;
        ctx.request_repaint_after(next - now);

        let mut pressed = None;
        let mut closed = None;
        let mut hovered = false;
        Area::new(Id::unique("messages"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -40.0))
            .show(ctx, |ui| {
                for t in &self.toasts {
                    let r = toast(ui, t);
                    hovered |= r.0;
                    if r.1 {
                        pressed.clone_from(&t.then);
                    }
                    if r.1 || r.2 {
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
        match pressed? {
            Then::Elevate(title, action) => self.spawn(title, action, true),
            Then::ShowFile(path) => actions::show_in_explorer(&path.to_string_lossy()),
            Then::Go(go) => return Some(go),
        }
        None
    }
}

fn join(title: &str, message: &str) -> String {
    if title.is_empty() { message.to_owned() } else { format!("{title}: {message}") }
}

/// Returns whether it is hovered, its button was pressed, or it was closed.
fn toast(ui: &mut egui::Ui, t: &Toast) -> (bool, bool, bool) {
    let p = Palette::of(ui.visuals());
    let (glyph, color) = match t.tone {
        Tone::Good => (glyph::OK, p.good),
        Tone::Problem => (glyph::WARNING, p.serious),
    };
    let (mut pressed, mut closed) = (false, false);
    let shadow =
        Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(90) };
    let r = Frame::new()
        .fill(p.raised)
        .stroke(Stroke::new(1.0, p.axis))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .shadow(shadow)
        .show(ui, |ui| {
            ui.set_width(520.0_f32.min(ui.ctx().viewport_rect().width() - 60.0));
            ui.horizontal(|ui| {
                ui.label(icon(glyph).color(color).size(16.0));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    closed = icon_button(ui, super::theme::glyph::CLOSE, "Dismiss").clicked();
                    if let Some(then) = &t.then {
                        pressed = ui.button(then.label()).clicked();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(&t.text)).wrap());
                    });
                });
            });
        });
    (r.response.contains_pointer(), pressed, closed)
}
