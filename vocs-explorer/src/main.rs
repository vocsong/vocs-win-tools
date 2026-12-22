// No console window behind the app.
#![windows_subsystem = "windows"]

use eframe::egui::{IconData, ViewportBuilder};
use explorer::model::config::Config;
use explorer::sys::places::typed;
use explorer::ui::App;
use std::path::PathBuf;

fn main() -> eframe::Result {
    let here = std::env::current_dir().unwrap_or_else(|_| "C:\\".into());
    let open: Vec<PathBuf> =
        std::env::args_os().skip(1).filter_map(|a| typed(&a.to_string_lossy(), &here)).collect();
    let path = Config::path();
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
