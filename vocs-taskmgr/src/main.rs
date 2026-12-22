// No console window behind the app.
#![windows_subsystem = "windows"]

use eframe::egui::{IconData, ViewportBuilder};
use taskmgr::model::config::Config;
use taskmgr::sys::actions;
use taskmgr::ui::{self, App, Only, RESTARTED_FLAG, Start};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, action] = &args[..]
        && flag == actions::ELEVATED_FLAG
    {
        std::process::exit(actions::run_encoded(action));
    }
    // When this replaces Task Manager, Windows adds the path of the original. It means nothing here.
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let path = Config::path();
    let name = ui::instance_name(path.as_deref());
    let Some(_only) = Only::claim(&name, has(RESTARTED_FLAG)) else {
        ui::wake_other(&name);
        return Ok(());
    };

    let config = path.as_deref().map(Config::load).unwrap_or_default();
    let start = Start { hidden: has(actions::TRAY_FLAG) };
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("vocs task manager")
            // None from eframe. The window takes the one in the program file.
            .with_icon(IconData::default())
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([640.0, 360.0])
            // Windows shows a window to maximise it, so a hidden one waits until it opens.
            .with_maximized(config.maximized && !start.hidden)
            // Takes the keyboard when it opens. `App::new` sees to it that a hidden one stays hidden.
            .with_active(!start.hidden),
        ..Default::default()
    };
    eframe::run_native(
        "vocs-taskmgr",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, config, path, &start)))),
    )
}
