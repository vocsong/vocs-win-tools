//! "The file is open in another program." This page says which one.

use super::jobs::Task;
use super::theme::{self, Palette, glyph};
use super::widgets::{self, icon, primary};
use super::{Go, Shell};
use crate::model::format::{count, plural};
use crate::model::snapshot::{Proc, Snapshot, Status};
use crate::sys::locks::{self, LockHit, Progress};
use crate::sys::pick;
use eframe::egui::{
    self, Frame, Id, Key, Label, Margin, ProgressBar, Rect, RichText, ScrollArea, Sense, TextEdit,
    Ui, vec2,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

type Found = Result<Vec<LockHit>, String>;

#[derive(Default)]
pub struct Locks {
    path: String,
    /// The path the results are about.
    asked: String,
    task: Option<(Task<Found>, Arc<Progress>)>,
    found: Option<Found>,
    picking: Option<Task<Option<PathBuf>>>,
    /// Actions finished when this was looked up.
    changes: u64,
}

impl Locks {
    pub fn look_up(&mut self, ctx: &egui::Context, path: &str) {
        self.path = path.trim().trim_matches('"').to_owned();
        if let Some((_, progress)) = &self.task {
            progress.cancel.store(true, Ordering::Relaxed);
        }
        self.asked.clone_from(&self.path);
        self.found = None;
        let progress = Arc::new(Progress::default());
        let (path, shared) = (self.path.clone(), progress.clone());
        self.task = Some((Task::spawn(ctx, move || locks::find(&path, &shared)), progress));
    }

    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let ctx = ui.ctx().clone();
        if let Some(path) = self.picking.as_ref().and_then(Task::poll) {
            self.picking = None;
            if let Some(path) = path.flatten() {
                self.look_up(&ctx, &path.to_string_lossy());
            }
        }
        if let Some(done) = self.task.as_ref().and_then(|t| t.0.poll()) {
            self.task = None;
            self.found = Some(done.unwrap_or_else(|| Err("The search failed.".into())));
            self.changes = shell.changes;
        }
        // Something was ended from here, so the answer has probably changed.
        if self.found.is_some() && self.changes != shell.changes {
            self.changes = shell.changes;
            let path = self.asked.clone();
            self.look_up(&ctx, &path);
        }
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
                ui.set_max_width(860.0);
                self.form(ui, &ctx);
                ui.add_space(10.0);
                self.results(ui, shell);
            });
            if self.task.is_none() && self.found.is_none() {
                let text = "When Windows says that something is open in another program, this \
                            finds the program. Also for a whole drive that will not eject.";
                widgets::empty(ui, glyph::LOCK, "Drop a file, folder or drive here", text);
            }
        });
    }

    fn form(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        widgets::heading(
            ui,
            "What is using this file?",
            "Drop it anywhere on this window, or enter its path.",
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let edit = TextEdit::singleline(&mut self.path)
                .id(Id::unique("lock path"))
                .hint_text(r"C:\code\project\node_modules")
                .margin(vec2(8.0, 6.0))
                .desired_width((ui.available_width() - 290.0).max(160.0));
            let r = ui.add(edit);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let ready = !self.path.trim().is_empty();
            let find = ui.add_enabled_ui(ready, |ui| primary(ui, "Find")).inner;
            if find.clicked() || (enter && ready) {
                let path = self.path.clone();
                self.look_up(ctx, &path);
            }
            for (text, folder) in [("File…", false), ("Folder…", true)] {
                if ui.button(text).clicked() {
                    self.picking = Some(Task::spawn(ctx, move || pick::path(folder)));
                }
            }
        });
    }

    fn results(&mut self, ui: &mut Ui, shell: &mut Shell) {
        let p = Palette::of(ui.visuals());
        if let Some((_, progress)) = &self.task {
            let done = progress.done.load(Ordering::Relaxed);
            let total = progress.total.load(Ordering::Relaxed);
            let share = done as f32 / total.max(1) as f32;
            let (done, total) = (count(done as u64), count(total as u64));
            ui.label(
                RichText::new(format!("Looking at {done} of {total} open files…")).color(p.dim),
            );
            ui.add(ProgressBar::new(share).desired_width(420.0).desired_height(6.0));
            if ui.button("Stop").clicked() {
                progress.cancel.store(true, Ordering::Relaxed);
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            return;
        }
        match &self.found {
            None => {}
            Some(Err(e)) => {
                widgets::status(ui, glyph::WARNING, e, p.serious);
            }
            Some(Ok(hits)) if hits.is_empty() => {
                widgets::status(ui, glyph::OK, "Nothing is using it.", p.good);
                if !shell.engine.machine.elevated {
                    let text = "For folders, programs that run as administrator are only seen when \
                                this app does too.";
                    ui.label(RichText::new(text).color(p.dim));
                }
            }
            Some(Ok(hits)) => {
                let title =
                    format!("{} using it", plural(hits.len(), "program is", "programs are"));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).font(theme::strong()));
                    let s = shell.snapshot.clone();
                    let keys: Vec<_> =
                        hits.iter().filter_map(|h| holder(&s, h)).map(|p| p.key).collect();
                    if keys.len() == hits.len() && keys.len() > 1 && ui.button("End all…").clicked()
                    {
                        shell.end(&keys, false);
                    }
                });
                for hit in hits {
                    widgets::card(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self::hit(ui, shell, hit, p);
                    });
                }
            }
        }
    }
}

fn holder<'a>(s: &'a Snapshot, hit: &LockHit) -> Option<&'a Proc> {
    s.get(hit.key?).filter(|p| p.status != Status::Exited)
}

fn hit(ui: &mut Ui, shell: &mut Shell, hit: &LockHit, p: &'static Palette) {
    let s = shell.snapshot.clone();
    let process = holder(&s, hit);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
        let rect = Rect::from_min_size(rect.min, vec2(16.0, 16.0));
        let path = process.and_then(|p| p.info.path.as_ref());
        shell.icons.paint(ui.painter(), rect, &shell.engine.files, path, p, false);
        ui.label(RichText::new(&hit.name).font(theme::strong()));
        ui.label(RichText::new(format!("PID {}", hit.pid)).color(p.dim));
        if let Some(process) = process {
            if ui.button("Show").clicked() {
                shell.go = Some(Go::Process(process.key));
            }
            if ui.button((icon(glyph::STOP).color(p.critical), "End")).clicked() {
                shell.end(&[process.key], false);
            }
        } else {
            ui.label(RichText::new("Process changed or unavailable. Search again.").color(p.dim));
        }
    });
    for item in hit.items.iter().take(12) {
        let text = RichText::new(item).font(theme::small()).color(p.dim);
        ui.add(Label::new(text).truncate());
    }
    if hit.items.len() > 12 {
        let more = format!("and {} more", hit.items.len() - 12);
        ui.label(RichText::new(more).font(theme::small()).color(p.dim));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::snapshot::testing::{proc, snapshot};

    #[test]
    fn lock_actions_never_follow_a_reused_pid() {
        let old = proc(44, 0, "old.exe");
        let mut hit =
            LockHit { pid: 44, key: Some(old.key), name: old.name.to_string(), items: vec![] };
        let mut replacement = proc(44, 0, "new.exe");
        replacement.key.start += 1;
        let mut s = snapshot(vec![old, replacement]);
        assert_eq!(holder(&s, &hit).unwrap().key, hit.key.unwrap());
        s.procs[0].status = Status::Exited;
        assert!(holder(&s, &hit).is_none());
        s.procs.remove(0);
        assert!(holder(&s, &hit).is_none());
        hit.key = None;
        assert!(holder(&s, &hit).is_none());
    }
}
