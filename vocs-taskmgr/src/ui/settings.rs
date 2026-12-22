//! Preferences. Everything applies at once and is saved by itself.

use super::theme::{self, Palette, glyph};
use super::widgets::{self, icon_button, segmented, switch};
use super::{Go, Shell, performance};
use crate::model::config::{Config, Theme};
use crate::model::format::bytes;
use crate::sys::actions::{self, Action};
use eframe::egui::{
    Align, Color32, Frame, Label, Layout, Margin, Pos2, Rect, Response, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};

#[derive(Default)]
pub struct Settings {
    /// Read from the registry when the page opens and after every change.
    known: Option<(u64, bool, bool)>,
}

const SPEEDS: [(u64, &str, &str); 5] = [
    (500, "½ s", "Twice a second"),
    (1000, "1 s", "Every second"),
    (2000, "2 s", ""),
    (5000, "5 s", ""),
    (10_000, "10 s", "Least work for the PC"),
];

impl Settings {
    pub fn show(&mut self, ui: &mut Ui, shell: &mut Shell) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
                ui.set_max_width(760.0);
                widgets::heading(ui, "Settings", "Changes apply at once and are saved.");
                ui.add_space(6.0);
                look(ui, &mut shell.config);
                behaviour(ui, &mut shell.config);
                self.windows(ui, shell);
                programs(ui, shell);
                ignored(ui, &mut shell.config);
                about(ui, shell);
            });
        });
    }

    fn windows(&mut self, ui: &mut Ui, shell: &mut Shell) {
        if self.known.is_none_or(|k| k.0 != shell.changes) {
            let replaces = actions::replaces_task_manager();
            self.known = Some((shell.changes, replaces, actions::starts_with_windows()));
        }
        let Some((_, mut replaces, mut starts)) = self.known else { return };
        section(ui, "With Windows", |ui| {
            let text = "Runs quietly in the notification area, so there is always an hour of \
                        history to look back on.";
            row(ui, "Start with Windows", text, |ui| {
                if switch(ui, &mut starts, "Start with Windows").changed() {
                    shell.config.close_to_tray |= starts;
                    shell.jobs.run("", Action::StartWithWindows(starts));
                }
            });
            let text = "Opens this app instead of Windows Task Manager, also from Ctrl+Alt+Del and \
                        the taskbar. Needs administrator rights once.";
            row(ui, "Open with Ctrl+Shift+Esc", text, |ui| {
                if switch(ui, &mut replaces, "Open with Ctrl+Shift+Esc").changed() {
                    shell.jobs.run("", Action::ReplaceTaskManager(replaces));
                }
            });
        });
    }
}

fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).font(theme::strong()));
    widgets::card(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        add(ui);
    });
}

/// What it is and why on the left, the control on the right.
fn row(ui: &mut Ui, title: &str, text: &str, control: impl FnOnce(&mut Ui)) {
    let p = Palette::of(ui.visuals());
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            control(ui);
            ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(title);
                if !text.is_empty() {
                    let text = RichText::new(text).font(theme::small()).color(p.dim);
                    ui.add(Label::new(text).wrap());
                }
            });
        });
    });
}

fn look(ui: &mut Ui, c: &mut Config) {
    section(ui, "Look", |ui| {
        let text = "Like Windows switches between your dark and your light theme.";
        row(ui, "Colours", text, |ui| {
            let options = [
                (Theme::System, "Like Windows", ""),
                (Theme::Dark, "Dark", ""),
                (Theme::Light, "Light", ""),
            ];
            segmented(ui, &mut c.theme, &options);
        });
        themes(ui, c, true);
        themes(ui, c, false);
        row(ui, "Size", "Also with Ctrl+Plus and Ctrl+Minus.", |ui| {
            // Added from the right.
            if ui.button("+").clicked() {
                c.zoom = zoomed(c.zoom, 1);
            }
            ui.add_sized(vec2(46.0, 20.0), Label::new(format!("{:.0}%", c.zoom * 100.0)));
            if ui.button("−").clicked() {
                c.zoom = zoomed(c.zoom, -1);
            }
        });
    });
}

/// Every dark or every light theme, as a small picture of itself.
fn themes(ui: &mut Ui, c: &mut Config, dark: bool) {
    let p = Palette::of(ui.visuals());
    let title = if dark { "Dark themes" } else { "Light themes" };
    ui.label(RichText::new(title).font(theme::small()).color(p.dim));
    let chosen = theme::named(if dark { &c.dark_theme } else { &c.light_theme }, dark).name;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        for t in theme::ALL.iter().filter(|t| t.dark == dark) {
            if swatch(ui, t, t.name == chosen, p).clicked() {
                let (name, mode) = match dark {
                    true => (&mut c.dark_theme, Theme::Dark),
                    false => (&mut c.light_theme, Theme::Light),
                };
                t.name.clone_into(name);
                c.theme = mode;
            }
        }
    });
}

/// The window in the colours of a theme, with its name below.
fn swatch(ui: &mut Ui, t: &Palette, chosen: bool, p: &Palette) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(92.0, 78.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, t.name));
    let painter = ui.painter();
    let bar = |at: Pos2, width: f32, color: Color32| {
        painter.rect_filled(Rect::from_min_size(at, vec2(width, 4.0)), 2.0, color);
    };
    let window = rect.with_max_y(rect.top() + 56.0).shrink(1.0);
    painter.rect_filled(window, 7.0, t.page);
    let sheet = Rect::from_min_max(window.min + vec2(22.0, 5.0), window.max - vec2(5.0, 5.0));
    painter.rect_filled(sheet, 4.0, t.surface);
    for (i, color) in [t.accent, t.dim, t.dim].into_iter().enumerate() {
        bar(window.min + vec2(6.0, 10.0 + i as f32 * 10.0), 10.0, color);
    }
    for (i, (ink, color)) in
        [(t.text, t.cpu), (t.dim, t.memory), (t.dim, t.disk)].into_iter().enumerate()
    {
        let y = sheet.top() + 8.0 + i as f32 * 12.0;
        bar(pos2(sheet.left() + 6.0, y), 22.0, ink);
        bar(pos2(sheet.right() - 20.0, y), 14.0, color);
    }
    let edge = match () {
        () if chosen => Stroke::new(2.0, p.accent),
        () if r.hovered() || r.has_focus() => Stroke::new(1.0, p.text),
        () => Stroke::new(1.0, p.axis),
    };
    painter.rect_stroke(window, 7.0, edge, StrokeKind::Outside);
    let ink = if chosen { p.text } else { p.dim };
    let name = rect.with_min_y(window.bottom() + 4.0);
    widgets::line(painter, name, t.name, theme::small(), ink, false);
    r
}

/// One step of 10% up or down, within what stays usable.
pub fn zoomed(zoom: f32, step: i32) -> f32 {
    (((zoom * 10.0).round() + step as f32) / 10.0).clamp(0.6, 2.5)
}

fn behaviour(ui: &mut Ui, c: &mut Config) {
    section(ui, "Behaviour", |ui| {
        row(ui, "Refresh", "How often the numbers change. Never slows down the window.", |ui| {
            segmented(ui, &mut c.interval_ms, &SPEEDS);
        });
        row(ui, "Ask before ending a process", "Groups and trees always ask.", |ui| {
            switch(ui, &mut c.confirm_end, "Ask before ending a process");
        });
        row(ui, "Keep above other windows", "", |ui| {
            switch(ui, &mut c.always_on_top, "Keep above other windows");
        });
        let text = "Closing the window leaves a small processor meter in the notification area, \
                    and keeps recording.";
        row(ui, "Keep running when closed", text, |ui| {
            switch(ui, &mut c.close_to_tray, "Keep running when closed");
        });
    });
}

fn programs(ui: &mut Ui, shell: &mut Shell) {
    if shell.config.rules.is_empty() {
        return;
    }
    section(ui, "Applied every time a program starts", |ui| {
        let mut forget = None;
        for (i, r) in shell.config.rules.iter().enumerate() {
            let name = r.program.rsplit('\\').next().unwrap_or(&r.program);
            row(ui, name, &format!("{} · {}", r.describe(), r.program), |ui| {
                if icon_button(ui, glyph::DELETE, "Forget this").clicked() {
                    forget = Some(i);
                }
            });
        }
        if let Some(i) = forget {
            shell.config.rules.remove(i);
        }
    });
}

fn ignored(ui: &mut Ui, c: &mut Config) {
    if c.ignored.is_empty() {
        return;
    }
    section(ui, "Ignored insights", |ui| {
        let mut back = None;
        for (i, id) in c.ignored.iter().enumerate() {
            row(ui, id, "", |ui| {
                if ui.button("Show again").clicked() {
                    back = Some(i);
                }
            });
        }
        if let Some(i) = back {
            c.ignored.remove(i);
        }
    });
}

fn about(ui: &mut Ui, shell: &mut Shell) {
    section(ui, "About", |ui| {
        let version = concat!("vocs task manager ", env!("CARGO_PKG_VERSION"));
        let recorded = performance::recorded(&shell.engine.history());
        row(ui, version, &format!("Recorded {recorded}. Kept in memory only."), |ui| {
            if ui.button("Keyboard and search help").clicked() {
                shell.dialog = Some(super::dialogs::Dialog::Help);
            }
        });
        if let Some(own) = shell.snapshot.by_pid(std::process::id()) {
            let u = &own.usage;
            let read = shell.snapshot.cost.total as f32 / 1000.0;
            let text = format!(
                "{:.1}% of the processor and {} of memory. Reading the PC took {read:.0} ms.",
                u.cpu_smooth,
                bytes(u.memory)
            );
            row(ui, "What watching costs", &text, |_| {});
        }
        if shell.engine.machine.elevated {
            row(ui, "Runs as administrator", "Sees and controls everything.", |_| {});
        } else {
            let text = "To see and control services and other people's programs too.";
            row(ui, "Administrator rights", text, |ui| {
                if ui.button("Run as administrator").clicked() {
                    shell.go = Some(Go::Administrator);
                }
            });
        }
        let m = shell.engine.machine.clone();
        let text = format!("{} · {} · {}", m.cpu.name, m.hardware.system, m.os);
        row(ui, &m.host, &text, |ui| {
            if ui.button("Copy PC summary").clicked() {
                ui.ctx().copy_text(summary(shell));
                shell.jobs.good("Copied");
            }
        });
        if let Some(path) = &shell.config_path {
            let path = path.to_string_lossy();
            row(ui, "Settings file", &path, |ui| {
                if ui.button("Show").clicked() {
                    actions::show_in_explorer(&path);
                }
            });
        }
    });
}

/// The facts people ask for when helping with a PC. No names, addresses or serial numbers.
fn summary(shell: &Shell) -> String {
    use crate::model::format::bytes;
    let (m, s) = (&shell.engine.machine, &shell.snapshot);
    let mut out = vec![
        format!("Windows: {}", m.os),
        format!("PC: {}", m.hardware.system),
        format!("Board: {}, BIOS {}", m.hardware.board, m.hardware.bios),
        format!("Processor: {} ({} threads)", m.cpu.name, m.logical()),
        format!("Memory: {}", bytes(s.memory.total)),
    ];
    for x in &m.hardware.modules {
        out.push(format!("  {}: {} {} {}", x.slot, bytes(x.bytes), x.maker, x.part));
    }
    for g in &s.gpus {
        out.push(format!("Graphics: {} (driver {})", g.info.name, g.info.driver));
    }
    for d in &s.disks {
        out.push(format!("Disk: {} {} ({})", bytes(d.info.bytes), d.info.model, d.info.bus));
    }
    out.join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_moves_in_even_steps_and_stops() {
        assert_eq!(zoomed(1.0, 1), 1.1);
        assert_eq!(zoomed(1.13, -1), 1.0);
        assert_eq!(zoomed(2.5, 1), 2.5);
        assert_eq!(zoomed(0.6, -1), 0.6);
    }
}
