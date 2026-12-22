//! What can be done with files, on a right click.

use super::tab::Tab;
use super::theme::glyph;
use super::widgets::entry;
use super::{Do, Shared};
use crate::model::entry::Kind;
use eframe::egui::Ui;

fn begin(ui: &mut Ui) {
    ui.set_width(250.0);
    ui.spacing_mut().item_spacing.y = 0.0;
}

fn gap(ui: &mut Ui) {
    ui.add_space(3.0);
    ui.separator();
    ui.add_space(3.0);
}

pub fn files(ui: &mut Ui, tab: &Tab, s: &mut Shared) {
    begin(ui);
    let chosen = tab.chosen();
    let Some(first) = chosen.first() else {
        ui.close();
        return;
    };
    let one = chosen.len() == 1;
    let path = tab.path(first);
    let mut add = |ui: &mut Ui, sign: &str, text: &str, keys: &str, what: Do| {
        if entry(ui, sign, text, keys) {
            s.todo.push(what);
        }
    };
    add(ui, glyph::FOLDER, "Open", "Enter", Do::OpenChosen);
    if one && first.is_folder() {
        add(ui, glyph::ADD, "Open in new tab", "", Do::NewTab(Some(path.clone())));
        add(ui, glyph::PIN, "Pin to sidebar", "Ctrl+D", Do::Pin(path.clone()));
        add(ui, glyph::CODE, "Terminal here", "", Do::Terminal(path.clone()));
    } else if one {
        add(ui, glyph::PROGRAM, "Open with…", "", Do::OpenWith(path.clone()));
        if first.kind == Kind::Program {
            add(ui, glyph::WARNING, "Run as administrator", "", Do::Elevated(path.clone()));
        }
        if first.kind == Kind::Archive {
            add(ui, glyph::ARCHIVE, "Extract here", "", Do::Extract(path.clone()));
        }
        if first.below.is_some() {
            add(ui, glyph::FOLDER_FULL, "Go to its folder", "", Do::Reveal(path.clone()));
        }
    }
    gap(ui);
    add(ui, "", "Cut", "Ctrl+X", Do::Copy(true));
    add(ui, "", "Copy", "Ctrl+C", Do::Copy(false));
    add(ui, "", "Copy path", "Ctrl+Shift+C", Do::CopyPath);
    if one && first.is_folder() {
        add(ui, "", "Paste into it", "", Do::PasteInto(path.clone()));
    }
    gap(ui);
    add(ui, "", if one { "Rename" } else { "Rename all…" }, "F2", Do::Rename);
    add(ui, "", "Compress to zip", "", Do::Compress);
    add(ui, glyph::DELETE, "Delete", "Del", Do::Delete);
    gap(ui);
    add(ui, "", "Properties", "Alt+Enter", Do::Properties);
    add(ui, glyph::MORE, "More from Windows…", "", Do::WindowsMenu);
}

pub fn folder(ui: &mut Ui, tab: &Tab, s: &mut Shared) {
    begin(ui);
    let Some(path) = tab.folder.clone() else {
        ui.close();
        return;
    };
    let hidden = s.config.hidden_files;
    let mut add = |ui: &mut Ui, sign: &str, text: &str, keys: &str, what: Do| {
        if entry(ui, sign, text, keys) {
            s.todo.push(what);
        }
    };
    add(ui, glyph::FOLDER, "New folder", "Ctrl+Shift+N", Do::NewFolder);
    add(ui, glyph::PAPER, "New text file", "", Do::NewFile);
    add(ui, "", "Paste", "Ctrl+V", Do::Paste);
    gap(ui);
    add(
        ui,
        "",
        if hidden { "Leave out hidden files" } else { "Show hidden files" },
        "Ctrl+H",
        Do::Hidden,
    );
    add(ui, glyph::PIN, "Pin to sidebar", "Ctrl+D", Do::Pin(path.clone()));
    add(ui, glyph::CODE, "Terminal here", "Ctrl+`", Do::Terminal(path.clone()));
    gap(ui);
    add(ui, "", "Properties", "", Do::PropertiesOf(path));
}
