//! Preferences. Everything applies at once and is saved by itself.

use super::theme::{self, Palette, glyph};
use super::widgets::{self, icon_button, segmented, switch};
use super::{App, size};
use crate::model::config::{Config, Hotkey, Theme, Web};
use crate::model::format::count;
use crate::sys::launch;
use eframe::egui::{
    Align, Color32, Frame, Label, Layout, Margin, Pos2, Rect, Response, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, accesskit::Role, pos2, vec2,
};

#[derive(Default)]
pub struct Settings {
    /// Read from the registry when the page opens.
    starts: Option<bool>,
    /// Where vocs-explorer is, if anywhere.
    explorer: Option<Option<String>>,
    /// The folder names as they are being typed.
    skip: Option<String>,
    problem: Option<String>,
}

/// Whether to go back.
pub(super) fn show(app: &mut App, ui: &mut Ui) -> bool {
    let p = Palette::of(ui.visuals());
    let mut back = false;
    let head = Rect::from_min_size(ui.max_rect().min, vec2(ui.max_rect().width(), size::BAR));
    ui.scope_builder(
        eframe::egui::UiBuilder::new().max_rect(head.shrink2(vec2(14.0, 0.0))),
        |ui| {
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                back = icon_button(ui, glyph::BACK, "Back (Esc)").clicked();
                ui.label(
                    RichText::new("Settings").font(eframe::egui::FontId::new(17.0, theme::bold())),
                );
            });
        },
    );
    ui.painter().hline(head.x_range(), head.bottom(), Stroke::new(1.0, p.line));
    let rest =
        ui.max_rect().with_min_y(head.bottom() + 1.0).with_max_y(ui.max_rect().bottom() - 10.0);
    ui.scope_builder(eframe::egui::UiBuilder::new().max_rect(rest), |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            Frame::new().inner_margin(Margin::symmetric(24, 14)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 14.0;
                general(app, ui);
                look(ui, &mut app.config);
                files(app, ui);
            });
        });
    });
    if back {
        app.settings = Settings::default();
    }
    back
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

fn general(app: &mut App, ui: &mut Ui) {
    let p = Palette::of(ui.visuals());
    let text = "Windows uses Win+Space to switch keyboard layouts. Alt+Shift still does that.";
    row(ui, "Open with", text, |ui| {
        let options = [Hotkey::WinSpace, Hotkey::AltSpace, Hotkey::CtrlSpace];
        if segmented(ui, &mut app.config.hotkey, &options.map(|h| (h, h.name(), "")))
            && let Some(hook) = &app.hook
        {
            hook.listen_for(app.config.hotkey);
        }
    });
    let mut starts = *app.settings.starts.get_or_insert_with(launch::starts_with_windows);
    row(ui, "Start with Windows", "Waits quietly until you call it.", |ui| {
        if switch(ui, &mut starts, "Start with Windows").changed() {
            app.settings.problem = launch::start_with_windows(starts).err();
            app.settings.starts = None;
        }
    });
    if let Some(problem) = &app.settings.problem {
        ui.label(RichText::new(problem).color(p.critical));
    }
    let text = "Only when you choose it. Until then, it sees nothing of what you type.";
    row(ui, "Search the web with", text, |ui| {
        let options = [Web::Google, Web::Bing, Web::DuckDuckGo];
        if segmented(ui, &mut app.config.web, &options.map(|w| (w, w.name(), ""))) {
            app.engine.configure(&app.config);
        }
    });
    let known = app.known_explorers();
    let find = || launch::find_explorer(known);
    if let Some(path) = app.settings.explorer.get_or_insert_with(find) {
        row(ui, "Open folders in vocs-explorer", path, |ui| {
            switch(ui, &mut app.config.use_explorer, "Open folders in vocs-explorer");
        });
    }
    row(ui, "Preview", "Shows what is in a file. Also with → and ←.", |ui| {
        switch(ui, &mut app.config.preview, "Preview");
    });
}

fn look(ui: &mut Ui, c: &mut Config) {
    row(ui, "Colours", "", |ui| {
        let options = [
            (Theme::System, "Like Windows", ""),
            (Theme::Dark, "Dark", ""),
            (Theme::Light, "Light", ""),
        ];
        segmented(ui, &mut c.theme, &options);
    });
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        let p = Palette::of(ui.visuals());
        for t in &theme::ALL {
            let chosen = theme::named(if t.dark { &c.dark_theme } else { &c.light_theme }, t.dark);
            let on = std::ptr::eq(chosen, t) && t.dark == ui.visuals().dark_mode;
            if swatch(ui, t, on, p).clicked() {
                let (name, mode) = match t.dark {
                    true => (&mut c.dark_theme, Theme::Dark),
                    false => (&mut c.light_theme, Theme::Light),
                };
                t.name.clone_into(name);
                c.theme = mode;
            }
        }
    });
    row(ui, "Glass", "Shows what was behind the window when it opened.", |ui| {
        switch(ui, &mut c.glass, "Glass");
    });
    row(ui, "Size", "", |ui| {
        // Added from the right.
        if ui.button("+").clicked() {
            c.zoom = zoomed(c.zoom, 1);
        }
        ui.add_sized(vec2(46.0, 20.0), Label::new(format!("{:.0}%", c.zoom * 100.0)));
        if ui.button("−").clicked() {
            c.zoom = zoomed(c.zoom, -1);
        }
    });
}

/// One step of 10% up or down, within what stays usable.
fn zoomed(zoom: f32, step: i32) -> f32 {
    (((zoom * 10.0).round() + step as f32) / 10.0).clamp(0.7, 2.0)
}

/// The window in the colours of a theme, with its name below.
fn swatch(ui: &mut Ui, t: &Palette, chosen: bool, p: &Palette) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(97.0, 66.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, t.name));
    let painter = ui.painter();
    let bar = |at: Pos2, width: f32, color: Color32| {
        painter.rect_filled(Rect::from_min_size(at, vec2(width, 4.0)), 2.0, color);
    };
    let window = rect.with_max_y(rect.top() + 46.0).shrink(1.0);
    painter.rect_filled(window, 7.0, t.surface);
    bar(window.min + vec2(9.0, 9.0), 30.0, t.dim);
    let row = Rect::from_min_size(window.min + vec2(5.0, 19.0), vec2(window.width() - 10.0, 11.0));
    painter.rect_filled(row, 3.0, t.selected);
    bar(row.min + vec2(4.0, 3.5), 34.0, t.accent);
    bar(pos2(row.left() + 4.0, row.bottom() + 5.0), 26.0, t.text);
    let edge = match () {
        () if chosen => Stroke::new(2.0, p.accent),
        () if r.hovered() || r.has_focus() => Stroke::new(1.0, p.text),
        () => Stroke::new(1.0, p.axis),
    };
    painter.rect_stroke(window, 7.0, edge, StrokeKind::Outside);
    let ink = if chosen { p.text } else { p.dim };
    let name = rect.with_min_y(window.bottom() + 3.0);
    widgets::line(painter, name, t.name, theme::small(), ink, false);
    r
}

fn files(app: &mut App, ui: &mut Ui) {
    let status = app.engine.status();
    let text = match status.scanning {
        Some(n) => format!("Reading your drives, {} files and folders so far.", count(n)),
        None => format!("Knows {} files and folders on this PC.", count(status.count)),
    };
    row(ui, "Files", &text, |ui| {
        ui.add_enabled_ui(status.scanning.is_none(), |ui| {
            if ui.button("Read again").clicked() {
                app.engine.rescan(&app.config);
            }
        });
    });
    let text = "Folders with these names are found, but what is in them is not.";
    row(ui, "Leave out", text, |_| {});
    let mut skip = app.settings.skip.take().unwrap_or_else(|| app.config.skip.join(", "));
    let r = ui.add(TextEdit::multiline(&mut skip).desired_width(f32::INFINITY).desired_rows(2));
    ui.ctx().accesskit_node_builder(r.id, |node| node.set_label("Leave out"));
    if r.changed() {
        let names = skip.split([',', '\n']).map(str::trim).filter(|n| !n.is_empty());
        app.config.skip = names.map(str::to_owned).collect();
    }
    app.settings.skip = Some(skip);
    let text = "What you pick comes first the next time. This is only kept on this PC.";
    row(ui, "What you picked", text, |ui| {
        ui.add_enabled_ui(!app.engine.is_empty_handed(), |ui| {
            if ui.button("Forget all").clicked() {
                app.engine.forget_all();
            }
        });
    });
}
