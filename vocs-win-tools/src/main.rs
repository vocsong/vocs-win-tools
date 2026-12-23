// No console window behind the app.
#![windows_subsystem = "windows"]

use eframe::egui::{IconData, ViewportBuilder};
use std::time::Duration;
use wintools::model::manager::{OWN, Places, WATCH_FLAG, look_for_updates};
use wintools::model::place::{self, is_aside};
use wintools::model::state::is_ours;
use wintools::sys::{Only, notify, programs};
use wintools::ui::{self, AFTER_FLAG, App, TITLE};

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(places) = Places::find() else { return Ok(()) };
    if args.iter().any(|a| a == WATCH_FLAG) {
        watch(&places);
        return Ok(());
    }
    let handoff = match &args[..] {
        [flag, pid, confirm] if flag == AFTER_FLAG && confirm == "--confirm" => {
            pid.parse::<u32>().ok()
        }
        _ => None,
    };
    let claim = || Only::claim(&format!("{OWN}{}", trial()));
    let mut only = None;
    if handoff.is_none() {
        if let [flag, pid] = &args[..]
            && flag == AFTER_FLAG
        {
            // Previous installer versions did not require a readiness signal.
            take_over(pid, &places);
        } else if !places.is_home() && open_installed(&places) {
            return Ok(());
        }
        only = claim();
        if only.is_none() {
            ui::show_other();
            return Ok(());
        }
    }
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(TITLE)
            // None from eframe. The window takes the one in the program file.
            .with_icon(IconData::default())
            .with_inner_size([720.0, 560.0])
            .with_min_inner_size([480.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native(
        OWN,
        options,
        Box::new(|cc| {
            if let Some(pid) = handoff {
                std::fs::write(places.folder.join(format!(".ready-{pid}")), b"ready")?;
                if !programs::wait(pid, 30_000) {
                    return Err("The previous installer is still open".into());
                }
                only = claim();
                if only.is_none() {
                    return Err("Another installer took over".into());
                }
                take_over(&pid.to_string(), &places);
            }
            // No other writer can be in the middle of a transaction now.
            let recovery = place::clean(&places.folder).err();
            let mut app = App::new(cc, places);
            if let Some(error) = recovery {
                app.recovery_error(error);
            }
            Ok(Box::new(app))
        }),
    )
}

/// Something that keeps a trial apart from the real one.
fn trial() -> String {
    std::env::var("VOCS_WIN_TOOLS_HOME").unwrap_or_default().replace(['\\', ':', '/'], "-")
}

/// Whoever opens a download again wants the installed one, unless the download is newer.
fn open_installed(places: &Places) -> bool {
    let installed = places.folder.join(format!("{OWN}.exe"));
    let me = std::env::current_exe().ok().and_then(|p| programs::version(&p));
    let there = programs::version(&installed);
    there.is_some() && there >= me && programs::start(&installed, &[]).is_ok()
}

/// After an update: waits for the old version, also the one in the background.
fn take_over(pid: &str, places: &Places) {
    if let Ok(pid) = pid.parse() {
        programs::wait(pid, 10_000);
    }
    let old = programs::running(&[&format!("{OWN}.exe")]);
    let ended = old
        .iter()
        .filter(|r| is_aside(&r.path) && is_ours(r, &places.folder) && programs::end(r))
        .count();
    if ended > 0
        && let Ok(me) = std::env::current_exe()
    {
        let _ = programs::start(&me, &[WATCH_FLAG]);
    }
}

/// Without a window: looks now and then, and says so once if there is something new.
fn watch(places: &Places) {
    const FIRST: Duration = Duration::from_secs(60);
    const AGAIN: Duration = Duration::from_secs(4 * 3600);
    let Some(_only) = Only::claim(&format!("{OWN}-watch{}", trial())) else { return };
    let mut told = Vec::new();
    std::thread::sleep(FIRST);
    loop {
        if let Some(new) = look_for_updates(places).filter(|new| !new.is_empty() && *new != told) {
            let names: Vec<&str> = new.iter().map(|(title, _)| title.as_str()).collect();
            let title = match names.len() {
                1 => "1 update for your tools".to_owned(),
                n => format!("{n} updates for your tools"),
            };
            if notify::tell(&title, &names.join(", "), AGAIN)
                && let Ok(me) = std::env::current_exe()
            {
                let _ = programs::start(&me, &[]);
            }
            told = new;
        }
        std::thread::sleep(AGAIN);
    }
}
