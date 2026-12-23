//! Tests that somebody starts, and what they show while they run.

use super::Shell;
use super::findings;
use super::notes::Notes;
use super::theme::{self, Palette, glyph};
use super::widgets::{
    card, chip, glyph_at, heading, line, meter, named, page, primary, segmented, symbol,
    wrap_before,
};
use crate::model::fix::{Action, Fix, Page, Tool, Trial};
use crate::model::format::{bytes, count, duration, plural};
use crate::model::trial::connection::{Connection, Hop, Web};
use crate::model::trial::drive::{DriveTest, speed};
use crate::model::trial::memory::{self, Memory};
use crate::model::trial::processor::{Processor, Thread};
use crate::model::trial::{Running, State, Task, Verdict};
use crate::sys::{LocalTime, drives};
use eframe::egui::{
    Align, Align2, Color32, Context, FontId, Frame, Label, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, accesskit::Role, pos2, vec2,
};

/// The test of one kind that runs, and what the last one left behind.
struct Slot<S> {
    running: Option<Running<S>>,
    last: Option<S>,
    /// Why it could not say anything.
    note: Option<String>,
}

impl<S> Default for Slot<S> {
    fn default() -> Self {
        Self { running: None, last: None, note: None }
    }
}

impl<S: State> Slot<S> {
    fn start(&mut self, task: &Task, ctx: &Context, notes: &mut Notes) {
        let ctx = ctx.clone();
        match Running::start(task, move || ctx.request_repaint()) {
            Ok(running) => *self = Self { running: Some(running), ..Self::default() },
            Err(e) => notes.problem(e),
        }
    }

    /// Keeps the result once there is one.
    fn step(&mut self, trial: Trial, shell: &mut Shell) {
        let Some(verdict) = self.running.as_ref().and_then(|r| r.verdict(trial)) else { return };
        self.last = self.running.take().map(|r| r.state());
        match verdict {
            Verdict::Unknown(why) => self.note = Some(why),
            verdict => shell.doctor.finished(trial, verdict),
        }
    }

    fn state(&self) -> Option<S> {
        self.running.as_ref().map(Running::state).or_else(|| self.last.clone())
    }
}

pub struct Trials {
    /// The one that a button somewhere else asked for.
    pub reveal: Option<Trial>,
    connection: Slot<Connection>,
    memory: Slot<Memory>,
    processor: Slot<Processor>,
    drive: Slot<DriveTest>,
    /// In seconds.
    memory_time: u64,
    processor_time: u64,
    /// Of the volumes there are, and the chosen one.
    letters: Vec<String>,
    letter: usize,
}

impl Default for Trials {
    fn default() -> Self {
        Self {
            reveal: None,
            connection: Slot::default(),
            memory: Slot::default(),
            processor: Slot::default(),
            drive: Slot::default(),
            memory_time: 600,
            processor_time: 600,
            letters: Vec::new(),
            letter: 0,
        }
    }
}

const TIMES: [(u64, &str, &str); 4] = [
    (60, "1 min", "Finds what is plainly broken"),
    (600, "10 min", ""),
    (3600, "1 hour", ""),
    (8 * 3600, "8 hours", "Overnight, for mistakes that are rare. The PC stays awake"),
];

/// What stands at the top of a card.
struct About {
    trial: Trial,
    glyph: &'static str,
    title: &'static str,
    text: &'static str,
}

const CONNECTION: About = About {
    trial: Trial::Connection,
    glyph: glyph::NETWORK,
    title: "Connection",
    text: "Finds out where it breaks: on the way to your router, behind it, at the name server, or \
           at the website. Asks a few well-known servers, and takes a few seconds.",
};
const MEMORY: About = About {
    trial: Trial::Memory,
    glyph: glyph::MEMORY,
    title: "Memory",
    text: "Fills the free memory with patterns and looks whether they are still the same. You can \
           go on working, but the more programs are closed, the more of it is tested.",
};
const PROCESSOR: About = About {
    trial: Trial::Processor,
    glyph: glyph::PROCESSOR,
    title: "Processor",
    text: "Lets every core do sums whose results are known: all at once, which makes it hot, then \
           each one alone, which makes it fast. The PC is slow meanwhile.",
};
const DRIVE: About = About {
    trial: Trial::Drive,
    glyph: glyph::STORAGE,
    title: "Drive",
    text: "Writes a file of up to 1 GB, reads it back, compares it, and deletes it. Shows how fast \
           the drive really is.",
};

impl Trials {
    pub fn running(&self) -> bool {
        self.connection.running.is_some()
            || self.memory.running.is_some()
            || self.processor.running.is_some()
            || self.drive.running.is_some()
    }

    pub fn step(&mut self, shell: &mut Shell) {
        self.connection.step(Trial::Connection, shell);
        self.memory.step(Trial::Memory, shell);
        self.processor.step(Trial::Processor, shell);
        self.drive.step(Trial::Drive, shell);
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        if self.letters.is_empty() {
            self.letters = drives::letters();
        }
        let busy = self.running();
        let reveal = self.reveal.take();
        page(ui, 1040.0, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let text =
                "These run when you start them, one at a time so that none disturbs another.";
            heading(ui, "Tests", text);
            let mut test = Test { ui, shell, busy, reveal };
            test.show(&CONNECTION, &mut self.connection, connection, |_, _| Task::Connection);
            let time = &mut self.memory_time;
            test.show(&MEMORY, &mut self.memory, memory_map, |ui, shell| {
                segmented(ui, time, &TIMES);
                let whole = Fix::Open(Page::Tool(Tool::MemoryDiagnostic));
                more(ui, shell, &whole, "Tests all of it, but has to restart the PC");
                Task::Memory { seconds: *time }
            });
            let time = &mut self.processor_time;
            test.show(&PROCESSOR, &mut self.processor, cores, |ui, _| {
                segmented(ui, time, &TIMES);
                Task::Processor { seconds: *time }
            });
            let (letters, letter) = (&self.letters, &mut self.letter);
            test.show(&DRIVE, &mut self.drive, speeds, |ui, shell| {
                let options: Vec<(usize, &str, &str)> =
                    letters.iter().enumerate().map(|(i, l)| (i, l.as_str(), "")).collect();
                segmented(ui, letter, &options);
                let letter = letters.get(*letter).cloned().unwrap_or_default();
                let files = Fix::Do(Action::CheckVolume(letter.clone()));
                more(ui, shell, &files, "Looks for errors in how files are kept on it");
                Task::Drive { letter }
            });
            scans(ui, shell);
        });
    }
}

/// A row of buttons below the title of a card. Goes on below if there is not enough room.
fn buttons(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    indent(ui, |ui| {
        ui.horizontal_wrapped(add);
    });
}

/// With as much around it as a row of choices has, so that both are on one line.
fn level<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().inner_margin(Margin::symmetric(0, 2)).show(ui, add).inner
}

/// A quieter button beside the main one.
fn more(ui: &mut Ui, shell: &mut Shell, fix: &Fix, hint: &str) {
    let label = fix.label();
    wrap_before(ui, [label.as_str()].into_iter());
    if level(ui, |ui| ui.button(label)).on_hover_text(hint).clicked() {
        shell.apply(fix);
    }
}

/// What all cards have in common.
struct Test<'a> {
    ui: &'a mut Ui,
    shell: &'a mut Shell,
    /// One of them runs.
    busy: bool,
    reveal: Option<Trial>,
}

impl Test<'_> {
    fn show<S: State>(
        &mut self,
        about: &About,
        slot: &mut Slot<S>,
        picture: fn(&mut Ui, &S, bool),
        options: impl FnOnce(&mut Ui, &mut Shell) -> Task,
    ) {
        let Self { ui, shell, busy, reveal } = self;
        let p = Palette::of(ui.visuals());
        let runs = slot.running.is_some();
        let shown = card(ui, |ui| {
            ui.set_width(ui.available_width());
            head(ui, about.glyph, about.title, about.text);
            ui.add_space(2.0);
            buttons(ui, |ui| {
                if let Some(running) = &slot.running {
                    let state = running.state();
                    let stop = level(ui, |ui| ui.button("Stop"));
                    let name = format!("Stop the test: {}", about.title);
                    if named(stop, Role::Button, &name).clicked() {
                        running.stop();
                    }
                    let share = state.progress();
                    let width = (ui.available_width() - 60.0).clamp(60.0, 420.0);
                    meter(ui, share, p.accent, width, "Progress");
                    ui.label(RichText::new(format!("{:.0}%", share * 100.0)).color(p.dim));
                    return;
                }
                let start =
                    |ui: &mut Ui| ui.add_enabled_ui(!*busy, |ui| primary(ui, "Start")).inner;
                let start = level(ui, start).on_disabled_hover_text("Another test is running");
                let start = named(start, Role::Button, &format!("Start the test: {}", about.title));
                if *reveal == Some(about.trial) {
                    start.request_focus();
                }
                let task = options(ui, shell);
                if start.clicked() {
                    slot.start(&task, ui.ctx(), &mut shell.notes);
                }
            });
            if let Some(state) = slot.state() {
                ui.add_space(6.0);
                indent(ui, |ui| picture(ui, &state, runs));
            }
            if !runs && (slot.note.is_some() || shell.doctor.tested(about.trial).is_some()) {
                indent(ui, |ui| result(ui, shell, about.trial, slot.note.as_deref()));
            }
        });
        if *reveal == Some(about.trial) {
            shown.response.scroll_to_me(Some(Align::Center));
        }
    }
}

fn head(ui: &mut Ui, glyph: &str, title: &str, text: &str) {
    let p = Palette::of(ui.visuals());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (place, _) = ui.allocate_exact_size(vec2(30.0, 20.0), Sense::hover());
        glyph_at(ui.painter(), pos2(place.left() + 9.0, place.center().y), glyph, 18.0, p.accent);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(title).font(FontId::new(theme::size::TITLE, theme::bold())));
            ui.add(Label::new(RichText::new(text).color(p.dim)).wrap());
        });
    });
}

/// Below the title of a card, not below its icon.
fn indent(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(30.0);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = 8.0;
            add(ui);
        });
    });
}

/// What came out the last time, also if that was before the app was opened.
fn result(ui: &mut Ui, shell: &mut Shell, trial: Trial, note: Option<&str>) {
    let p = Palette::of(ui.visuals());
    if let Some(note) = note {
        said(ui, glyph::UNKNOWN, p.dim, "", note);
        return;
    }
    let Some(tested) = shell.doctor.tested(trial) else { return };
    let when = LocalTime::from_filetime(tested.at);
    let when = when.map(|t| format!("{} at {}", t.day(), t.clock())).unwrap_or_default();
    if let Some(text) = &tested.good {
        return said(ui, glyph::OK, p.good, &when, text);
    }
    let when = format!("Result of {when}");
    ui.label(RichText::new(when).font(theme::small()).color(p.dim));
    if let Some(last) = shell.doctor.last() {
        for f in &tested.findings {
            findings::card(ui, shell, f, true, &last, p.surface);
        }
    }
}

fn said(ui: &mut Ui, sign: &str, ink: Color32, when: &str, text: &str) {
    let p = Palette::of(ui.visuals());
    ui.add_space(2.0);
    ui.horizontal_top(|ui| {
        symbol(ui, sign, 15.0, ink);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(Label::new(text).wrap());
            if !when.is_empty() {
                ui.label(RichText::new(when).font(theme::small()).color(p.dim));
            }
        });
    });
}

/// How a part of the way to a website is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Waiting,
    Good,
    Poor,
    Broken,
    /// Does not answer, which is its right.
    Quiet,
}

impl Way {
    fn ink(self, p: &Palette) -> Color32 {
        match self {
            Self::Waiting => p.faint,
            Self::Quiet => p.dim,
            Self::Good => p.good,
            Self::Poor => p.warning,
            Self::Broken => p.critical,
        }
    }

    fn of(hop: Option<&Hop>, slow: f32, reached: bool, finished: bool) -> Self {
        match hop {
            None if reached => Self::Quiet,
            None if finished => Self::Broken,
            Some(h) if h.answers() => {
                if h.lost() >= 0.05 || h.typical() > slow {
                    Self::Poor
                } else {
                    Self::Good
                }
            }
            // Something behind it works, so it only keeps quiet.
            Some(h) if reached && h.knocks.len() > 2 => Self::Quiet,
            Some(_) if finished => Self::Broken,
            _ => Self::Waiting,
        }
    }
}

fn in_ms(ms: f32) -> String {
    if ms < 10.0 { format!("{ms:.1} ms") } else { format!("{ms:.0} ms") }
}

/// How fast a place answers, and how much gets lost.
fn numbers(hop: Option<&Hop>, way: Way) -> String {
    match (way, hop) {
        (Way::Waiting, _) => "…".into(),
        (Way::Quiet, None) => "Not measured".into(),
        (Way::Quiet, _) => "Keeps quiet".into(),
        (Way::Good | Way::Poor, Some(h)) if h.lost() > 0.0 => {
            format!("{}, {:.0}% lost", in_ms(h.typical()), h.lost() * 100.0)
        }
        (Way::Good | Way::Poor, Some(h)) => in_ms(h.typical()),
        _ => "No answer".into(),
    }
}

/// The way from this PC to a website, and how each part of it is doing.
fn connection(ui: &mut Ui, c: &Connection, _runs: bool) {
    let p = Palette::of(ui.visuals());
    let outside = c.outside();
    let web = match &c.web {
        None if c.finished => Way::Broken,
        None => Way::Waiting,
        Some(Web::Fine(_)) => Way::Good,
        Some(Web::Changed) => Way::Poor,
        Some(Web::Failed(_)) => Way::Broken,
    };
    let answered = matches!(web, Way::Good | Way::Poor);
    let internet = Way::of(outside, 150.0, answered, c.finished);
    let beyond = answered || outside.is_some_and(Hop::answers);
    let near = if c.wireless { 40.0 } else { 10.0 };
    let router = Way::of(c.router.as_ref(), near, beyond, c.finished);
    let opens = match &c.web {
        Some(Web::Fine(ms)) => format!("Opens in {}", in_ms(*ms)),
        Some(Web::Changed) => "Somebody else answers".into(),
        Some(Web::Failed(_)) => "Does not open".into(),
        None => "…".into(),
    };
    let places = [
        (glyph::PC, "This PC", Way::Good, String::new(), None),
        (glyph::ROUTER, "Router", router, numbers(c.router.as_ref(), router), c.router.as_ref()),
        (glyph::NETWORK, "Internet", internet, numbers(outside, internet), outside),
        (glyph::GLOBE, "Website", web, opens, None),
    ];
    let (area, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 118.0), Sense::hover());
    let mut description = String::from(places[0].1);
    for (_, name, _, text, _) in &places[1..] {
        description.push_str(&format!(". {name}: {text}"));
    }
    named(response, Role::Image, &description);
    let each = area.width() / places.len() as f32;
    let middle = |i: usize| pos2(area.left() + (i as f32 + 0.5) * each, area.top() + 24.0);
    let painter = ui.painter();
    for (i, (_, _, way, ..)) in places.iter().enumerate().skip(1) {
        let (from, to) = (middle(i - 1).x + 26.0, middle(i).x - 26.0);
        let stroke = Stroke::new(2.0, way.ink(p));
        if matches!(way, Way::Good | Way::Poor) {
            painter.hline(from..=to, middle(i).y, stroke);
        } else {
            let mut x = from;
            while x < to {
                painter.hline(x..=(x + 4.0).min(to), middle(i).y, stroke);
                x += 9.0;
            }
        }
    }
    for (i, (sign, name, way, text, hop)) in places.iter().enumerate() {
        let (at, ink) = (middle(i), way.ink(p));
        painter.circle(at, 21.0, ink.gamma_multiply(0.13), Stroke::new(1.5, ink));
        glyph_at(painter, at, sign, 17.0, if *way == Way::Waiting { p.dim } else { p.text });
        let place = |top: f32| Rect::from_center_size(at + vec2(0.0, top), vec2(each - 6.0, 18.0));
        for (top, text, font, ink) in
            [(34.0, *name, theme::strong(), p.text), (51.0, text.as_str(), theme::small(), p.dim)]
        {
            let place = place(top);
            let galley = super::widgets::elide(painter, text, font, ink, place.width());
            let corner = Align2::CENTER_CENTER.align_size_within_rect(galley.size(), place).min;
            painter.galley(corner, galley, ink);
        }
        if let Some(hop) = hop {
            knocks(ui, hop, pos2(at.x, area.bottom()), p);
        }
    }
    servers(ui, c, p);
}

/// Every answer as a small bar, and what got lost in red.
fn knocks(ui: &Ui, hop: &Hop, bottom: eframe::egui::Pos2, p: &Palette) {
    const STEP: f32 = 5.0;
    const TALL: f32 = 22.0;
    let most = hop.knocks.iter().flatten().fold(1.0_f32, |a, b| a.max(*b));
    let left = bottom.x - 10.0 * STEP;
    for (i, knock) in hop.knocks.iter().enumerate() {
        let (height, ink) = match knock {
            Some(ms) => ((ms / most * TALL).max(2.0), p.accent.gamma_multiply(0.8)),
            None => (TALL, p.critical),
        };
        let corner = pos2(left + i as f32 * STEP, bottom.y - height);
        ui.painter().rect_filled(Rect::from_min_size(corner, vec2(3.0, height)), 1.0, ink);
    }
}

/// How fast websites are looked up, by those this PC asks and by others.
fn servers(ui: &mut Ui, c: &Connection, p: &Palette) {
    if c.servers.iter().all(|s| s.asked == 0) {
        return;
    }
    let most = c.servers.iter().map(|s| s.typical()).fold(1.0_f32, f32::max);
    ui.add_space(6.0);
    ui.label(RichText::new("Name servers").font(theme::strong()));
    for s in &c.servers {
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(vec2(210.0, 18.0), Sense::hover());
            let name = if s.own { s.name.clone() } else { format!("{} (not used)", s.name) };
            let ink = if s.own { p.text } else { p.dim };
            let end = line(ui.painter(), place, &name, theme::body(), ink, false);
            let rest = place.with_min_x(end + 6.0);
            line(ui.painter(), rest, &s.address, theme::small(), p.dim, false);
            let known = !s.times.is_empty();
            let width = (ui.available_width() - 90.0).clamp(20.0, 300.0);
            let ink = if s.own { p.accent } else { p.axis };
            meter(ui, if known { s.typical() / most } else { 0.0 }, ink, width, &name);
            let text = match known {
                true => in_ms(s.typical()),
                false if s.asked > 0 => "No answer".into(),
                false => "…".into(),
            };
            ui.label(RichText::new(text).color(p.dim));
        });
    }
}

/// How much of the memory is tested, and with what.
fn memory_map(ui: &mut Ui, m: &Memory, runs: bool) {
    let p = Palette::of(ui.visuals());
    if m.bytes == 0 {
        return;
    }
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::hover());
    ui.painter().rect_filled(area, 4.0, p.grid);
    let share = m.bytes as f32 / m.total.max(1) as f32;
    let tested = area.with_max_x(area.left() + area.width() * share.min(1.0));
    let ink = if m.errors > 0 { p.critical } else { p.accent };
    ui.painter().rect_filled(tested, 4.0, ink);
    let text = format!("{} of {}. The rest is in use.", bytes(m.bytes), bytes(m.total));
    ui.label(RichText::new(text).font(theme::small()).color(p.dim));
    let names = memory::patterns();
    let now = names.iter().position(|n| *n == m.pattern).filter(|_| runs);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (i, name) in names.into_iter().enumerate() {
            let on = now == Some(i);
            let past = now.is_none_or(|n| i < n);
            let ink = if on { p.text } else { p.dim };
            let dot = match () {
                () if on => p.accent,
                () if past => p.good,
                () => p.axis,
            };
            chip(ui, name, Some(dot), ink, if on { p.accent } else { p.line });
        }
    });
    let mistakes = match m.errors {
        0 => "no mistakes so far".to_owned(),
        n => plural(n as usize, "mistake", "mistakes"),
    };
    if runs {
        let text = format!("Round {}, {mistakes}, {}", m.rounds + 1, duration(m.seconds));
        ui.label(RichText::new(text).color(if m.errors > 0 { p.critical } else { p.text }));
    }
}

/// Every core, what it has done, and whether it made a mistake.
fn cores(ui: &mut Ui, c: &Processor, runs: bool) {
    let p = Palette::of(ui.visuals());
    // The threads of a core stand together.
    let mut all: Vec<(u16, Thread, bool)> = Vec::new();
    for (i, t) in c.threads.iter().enumerate() {
        let alone = c.alone == Some(i);
        match all.iter_mut().find(|(core, ..)| *core == t.core) {
            Some((_, sum, on)) => {
                (sum.right, sum.wrong) = (sum.right + t.right, sum.wrong + t.wrong);
                *on |= alone;
            }
            None => all.push((t.core, *t, alone)),
        }
    }
    let mixed = all.iter().any(|(_, t, _)| t.efficient) && all.iter().any(|(_, t, _)| !t.efficient);
    for efficient in [false, true] {
        let kind = all.iter().filter(|(_, t, _)| t.efficient == efficient);
        if kind.clone().next().is_none() {
            continue;
        }
        if mixed {
            let name = if efficient { "Economical cores" } else { "Fast cores" };
            ui.label(RichText::new(name).font(theme::small()).color(p.dim));
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (core, t, alone) in kind {
                let (cell, r) = ui.allocate_exact_size(vec2(62.0, 40.0), Sense::hover());
                let works = runs && (*alone || c.alone.is_none());
                let (fill, edge) = match () {
                    () if t.wrong > 0 => (p.critical.gamma_multiply(0.22), p.critical),
                    () if works => (p.accent.gamma_multiply(0.18), p.accent),
                    () => (p.raised, p.line),
                };
                ui.painter().rect(cell, 6.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
                let inner = cell.shrink2(vec2(8.0, 4.0));
                let (top, bottom) = inner.split_top_bottom_at_fraction(0.5);
                line(ui.painter(), top, &core.to_string(), theme::small(), p.dim, false);
                let done = if t.wrong > 0 { format!("{} wrong", t.wrong) } else { count(t.right) };
                line(ui.painter(), bottom, &done, theme::small(), p.text, false);
                let said = format!("Core {core}: {} right, {} wrong", count(t.right), t.wrong);
                named(r, Role::Label, &said).on_hover_text(said);
            }
        });
    }
    if runs {
        let who = c.alone.and_then(|i| c.threads.get(i));
        let who = who.map_or("All cores at once".into(), |t| format!("Core {} alone", t.core));
        let text = format!("{who}, {}", duration(c.seconds));
        ui.label(RichText::new(text).color(p.dim));
    }
}

/// The three numbers of a drive.
fn speeds(ui: &mut Ui, d: &DriveTest, runs: bool) {
    let p = Palette::of(ui.visuals());
    if d.problem.is_some() || d.fault.is_some() {
        return;
    }
    let known = |n: f64, text: String| if n > 0.0 { text } else { "–".to_owned() };
    let numbers = [
        ("Reading", known(d.read, speed(d.read))),
        ("Writing", known(d.write, speed(d.write))),
        ("Answers in", known(d.answer, format!("{:.2} ms", d.answer))),
    ];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 34.0;
        for (name, number) in numbers {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(number).font(FontId::new(22.0, theme::bold())));
                ui.label(RichText::new(name).font(theme::small()).color(p.dim));
            });
        }
    });
    let what = if d.model.is_empty() { &d.letter } else { &d.model };
    let text = if runs { format!("{what}: {}…", d.step) } else { what.clone() };
    ui.label(RichText::new(text).color(p.dim));
}

/// What Windows itself can look through.
fn scans(ui: &mut Ui, shell: &mut Shell) {
    let cards = [
        (
            glyph::SHIELD,
            "Malware",
            "Lets the antivirus of Windows look through this PC. The full scan reads every file, \
             which can take hours.",
            [Action::QuickScan, Action::FullScan, Action::UpdateSignatures].as_slice(),
        ),
        (
            glyph::WINDOWS,
            "The files of Windows",
            "Compares them with the originals. Worth it when Windows itself behaves strangely, or \
             updates fail.",
            [Action::CheckWindows, Action::RepairWindows].as_slice(),
        ),
    ];
    for (sign, title, text, actions) in cards {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            head(ui, sign, title, text);
            ui.add_space(2.0);
            buttons(ui, |ui| {
                for action in actions {
                    if ui.button(action.button()).clicked() {
                        shell.apply(&Fix::Do(action.clone()));
                    }
                }
            });
        });
    }
}

#[cfg(test)]
impl Trials {
    /// Tests in the middle of their work, or done, with nothing behind them.
    pub fn given(
        connection: Option<Running<Connection>>,
        memory: Option<Running<Memory>>,
        processor: Option<Running<Processor>>,
        drive: Option<Running<DriveTest>>,
    ) -> Self {
        fn slot<S: State>(running: Option<Running<S>>) -> Slot<S> {
            Slot { running, ..Slot::default() }
        }
        Self {
            connection: slot(connection),
            memory: slot(memory),
            processor: slot(processor),
            drive: slot(drive),
            letters: vec!["C:".into(), "D:".into()],
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hop(knocks: &[Option<f32>]) -> Hop {
        Hop { address: "x".into(), knocks: knocks.into() }
    }

    #[test]
    fn a_way_is_as_good_as_its_answers() {
        let good = hop(&[Some(1.0); 20]);
        assert_eq!(Way::of(Some(&good), 10.0, false, false), Way::Good);
        assert_eq!(Way::of(Some(&good), 0.5, false, false), Way::Poor, "slow");
        let mut lossy = good.clone();
        lossy.knocks[3] = None;
        assert_eq!(Way::of(Some(&lossy), 10.0, false, true), Way::Poor);
        assert_eq!(numbers(Some(&lossy), Way::Poor), "1.0 ms, 5% lost");
        let silent = hop(&[None; 20]);
        assert_eq!(Way::of(Some(&silent), 10.0, true, true), Way::Quiet);
        assert_eq!(Way::of(Some(&silent), 10.0, false, true), Way::Broken);
        assert_eq!(Way::of(Some(&hop(&[])), 10.0, false, false), Way::Waiting);
        assert_eq!(Way::of(None, 10.0, false, true), Way::Broken);
    }
}
