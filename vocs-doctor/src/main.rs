//! The desktop app. A copy of it also runs the tests, and carries out what needs administrator
//! rights.

// No console window behind the app.
#![windows_subsystem = "windows"]

use doctor::model::config::{self, Config};
use doctor::model::trial;
use doctor::sys::act;
use doctor::ui::{self, App, Only, RESTARTED_FLAG};
use eframe::egui::{IconData, ViewportBuilder};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match &args[..] {
        [flag, action, line] if flag == act::HELPER_FLAG => {
            std::process::exit(act::help(action, line))
        }
        [flag, task] if flag == trial::TRIAL_FLAG => std::process::exit(trial::serve(task)),
        _ => {}
    }
    let home = config::home();
    let path = home.as_deref().map(|h| h.join("config.json"));
    let restarted = args.iter().any(|a| a == RESTARTED_FLAG);
    let Some(_only) = Only::claim(&ui::instance_name(path.as_deref()), restarted) else {
        ui::show_other();
        return Ok(());
    };

    let config = path.as_deref().map(Config::load).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(ui::TITLE)
            // None from eframe. The window takes the one in the program file.
            .with_icon(IconData::default())
            .with_inner_size([1180.0, 820.0])
            .with_min_inner_size([560.0, 400.0])
            .with_maximized(config.maximized),
        ..Default::default()
    };
    eframe::run_native(
        "vocs-doctor",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, home, config)))),
    )
}
