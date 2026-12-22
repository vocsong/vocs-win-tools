// No console window behind the app.
#![windows_subsystem = "windows"]

use eframe::egui::{IconData, ViewportBuilder};
use spotlight::model::config::Config;
use spotlight::sys::launch::QUIET_FLAG;
use spotlight::ui::{self, App, Only, Start, size};

fn main() -> eframe::Result {
    let quiet = std::env::args().skip(1).any(|a| a == QUIET_FLAG);
    let path = Config::path();
    let name = ui::instance_name(path.as_deref());
    let Some(_only) = Only::claim(&name, false) else {
        ui::wake_other(&name);
        return Ok(());
    };
    let config = path.as_deref().map(Config::load).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("vocs spotlight")
            .with_icon(IconData::default())
            .with_inner_size(size::with_shadow([size::WIDTH, size::BAR].into()))
            .with_transparent(true)
            .with_decorations(false)
            .with_resizable(false)
            .with_taskbar(false)
            .with_always_on_top()
            // Comes to the front by itself once it is asked for.
            .with_active(false),
        ..Default::default()
    };
    eframe::run_native(
        "vocs-spotlight",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, config, path, &Start { quiet })))),
    )
}
