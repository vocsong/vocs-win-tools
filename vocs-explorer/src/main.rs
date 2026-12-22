// No console window behind the app.
#![windows_subsystem = "windows"]

use eframe::egui::{IconData, ViewportBuilder};
use explorer::model::config::Config;
use explorer::sys::arrive::{self, Ask};
use explorer::sys::places::typed;
use explorer::ui::App;
use std::path::PathBuf;

fn main() -> eframe::Result {
    let here = std::env::current_dir().unwrap_or_else(|_| "C:\\".into());
    let (mut asks, mut select, mut new_window) = (Vec::new(), false, false);
    for arg in std::env::args_os().skip(1) {
        match arg.to_string_lossy().as_ref() {
            // The next one is selected in its folder, also if it is a folder itself.
            "--select" => select = true,
            "--new-window" => new_window = true,
            text => asks.extend(typed(text, &here).map(|path| match std::mem::take(&mut select) {
                true => Ask::Select(path),
                false => Ask::Open(path),
            })),
        }
    }
    let path = Config::path();
    if !asks.is_empty() && !new_window && arrive::hand_over(&asks, path.as_deref()) {
        return Ok(());
    }
    // The folders at once, so that the window does not start empty. What is to be selected follows.
    let open: Vec<PathBuf> = asks
        .iter()
        .map(|ask| match ask {
            Ask::Open(path) => path.clone(),
            Ask::Select(path) => path.parent().unwrap_or(path).to_owned(),
        })
        .collect();
    arrive::leave(asks.into_iter().filter(|a| matches!(a, Ask::Select(_))).collect());
    let config = path.as_deref().map(Config::load).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("vocs explorer")
            // None from eframe. The window takes the one in the program file.
            .with_icon(IconData::default())
            .with_inner_size([1320.0, 820.0])
            .with_min_inner_size([420.0, 300.0])
            .with_maximized(config.maximized),
        ..Default::default()
    };
    eframe::run_native(
        "vocs-explorer",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, config, path, &open)))),
    )
}
