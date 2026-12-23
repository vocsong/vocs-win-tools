//! What keeps this PC from being as fast as it could be.

use super::{Check, Judged, READ_FROM, check, fine, found, known, moment, times};
use crate::model::diagnose;
use crate::model::facts::Facts;
use crate::model::finding::{Area, Finding, Outcome, Severity, join, join_some};
use crate::model::fix::{Action, Fix};
use crate::model::format::{bytes, duration, plural};
use crate::model::happenings::What;
use crate::model::known::sold_speed;
use crate::sys::autostart::{Entry, Source};
use crate::sys::power::{BALANCED, SAVER};
use crate::sys::{DAY, TICKS_PER_SEC, system_drive};
use std::collections::HashSet;

const AREA: Area = Area::Performance;

pub const CHECKS: &[Check] = &[
    check("memory", AREA, "Memory in use", memory),
    check("memory-shortage", AREA, "Running out of memory", memory_shortage),
    check("memory-speed", AREA, "Speed of the memory", memory_speed),
    check("memory-lanes", AREA, "Memory modules", memory_lanes),
    check("processor", AREA, "Processor in use", processor),
    check("throttling", AREA, "Processor held back", throttling),
    check("power-plan", AREA, "Power plan", power_plan),
    check("system-drive", AREA, "Drive that Windows runs from", system_drive_kind),
    check("trim", AREA, "Upkeep of solid state drives", trim),
    check("lanes", AREA, "Connection of graphics card and drives", lanes),
    check("refresh-rate", AREA, "Screens", refresh_rate),
    check("startup", AREA, "What slows down the start", startup),
    check("boot-time", AREA, "Time to start Windows", boot_time),
    check("uptime", AREA, "Time since the last restart", uptime),
    check("battery", AREA, "Battery", battery),
];

/// Programs by how much they have of something, all processes of one together.
fn biggest(f: &Facts, value: impl Fn(&crate::sys::load::Process) -> f64) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = Vec::new();
    for p in f.load.iter().flat_map(|l| &l.processes) {
        match out.iter_mut().find(|(name, _)| name.eq_ignore_ascii_case(&p.name)) {
            Some((_, sum)) => *sum += value(p),
            None => out.push((p.name.clone(), value(p))),
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

fn share(part: u64, whole: u64) -> f64 {
    if whole == 0 { 0.0 } else { part as f64 * 100.0 / whole as f64 }
}

fn memory(f: &Facts) -> Judged {
    let m = known(&f.load)?.memory;
    let used = share(m.total.saturating_sub(m.available), m.total);
    let promised = share(m.commit, m.commit_limit);
    let (id, severity, title, detail) = if promised >= 90.0 {
        (
            "commit",
            Severity::Serious,
            format!("Programs may soon fail to get memory ({promised:.0}% is promised)"),
            "Windows can only promise as much as memory and page file hold together. At that point \
             programs crash, even if some memory is still free.",
        )
    } else if used >= 90.0 {
        (
            "memory",
            if used >= 95.0 { Severity::Serious } else { Severity::Warning },
            format!("Memory is nearly full: {} left", bytes(m.available)),
            "When it runs out, Windows moves memory to the drive and back, and everything gets slow.",
        )
    } else {
        return fine(format!("{used:.0}% of {} is in use", bytes(m.total)));
    };
    let mut out = Finding::new(id, AREA, severity, title, detail);
    for (name, value) in biggest(f, |p| p.memory as f64).iter().take(6) {
        out = out.evidence(name, bytes(*value as u64));
    }
    out = out.step("Close what you do not need. The biggest are listed above.");
    if id == "commit" {
        out = out.step(
            "Let Windows choose the size of the page file, and keep room on the drive for it.",
        );
    }
    found(out.step("If this happens often, the PC needs more memory for what you do with it."))
}

fn memory_shortage(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let count = f.count(14, |w| *w == What::LowMemory);
    if count == 0 {
        return fine("Not in the last two weeks");
    }
    let memory = f.load.as_ref().map(|l| l.memory).unwrap_or_default();
    found(
        Finding::new(
            "memory-shortage",
            AREA,
            Severity::Warning,
            format!("Windows ran out of memory {} in two weeks", times(count)),
            "Programs close or crash when that happens.",
        )
        .evidence("Memory", bytes(memory.total))
        .evidence("Together with the page file", bytes(memory.commit_limit))
        .step("See which program grows over time. The Insights page of vocs-taskmgr points at it.")
        .step("Let Windows choose the size of the page file, and keep room on the drive for it."),
    )
}

fn memory_speed(f: &Facts) -> Judged {
    let modules = &f.machine.hardware.modules;
    let Some(now) = modules.iter().map(|m| m.speed).filter(|s| *s > 0).min() else {
        return Err(Outcome::Unknown("The memory does not tell its speed".into()));
    };
    let sold = modules.iter().map(|m| sold_speed(&m.part)).collect::<Option<Vec<u32>>>();
    let could = sold.and_then(|s| s.into_iter().min()).filter(|could| *could > now + 200);
    // Faster memory is the last thing that a shaky PC needs.
    let shaky = f.happenings.is_err()
        || !diagnose::screens(f).is_empty()
        || f.lately(30).any(|h| matches!(h.what, What::HardwareError { .. }));
    let Some(could) = could.filter(|_| !shaky) else {
        return fine(match diagnose::overclocked_memory(f) {
            Some((speed, standard)) => {
                format!("{speed} MT/s, faster than the standard {standard}")
            }
            None => format!("{now} MT/s"),
        });
    };
    found(
        Finding::new(
            "memory-speed",
            AREA,
            Severity::Tip,
            format!("The memory runs at {now}, but is sold for {could} MT/s"),
            "New memory starts at a safe speed. The faster one has to be chosen in the BIOS. It is \
             overclocking, which nearly always works.",
        )
        .evidence("Module", &modules[0].part)
        .step("Switch on XMP (Intel) or EXPO (AMD) in the BIOS.")
        .step("If the PC crashes or does not start afterwards, switch it off again.")
        .fix(Fix::search(format!("{} enable XMP EXPO", f.board()))),
    )
}

fn memory_lanes(f: &Facts) -> Judged {
    let h = &f.machine.hardware;
    let list: Vec<String> =
        h.modules.iter().map(|m| format!("{} {}", bytes(m.bytes), m.kind).trim().into()).collect();
    match h.modules.len() {
        0 => Err(Outcome::Unknown("The memory does not say how it is built".into())),
        1 if h.slots >= 2 => found(
            Finding::new(
                "memory-lanes",
                AREA,
                Severity::Tip,
                "The memory uses only one of two lanes",
                "With two modules of the same kind the processor reads from both at once. Graphics \
                 without a card of their own gain the most.",
            )
            .evidence("Module", format!("{} in {}", list[0], h.modules[0].slot))
            .evidence("Slots", h.slots.to_string())
            .step("Add a second module of the same kind. The manual says which slots go together."),
        ),
        _ => fine(join(&list)),
    }
}

fn processor(f: &Facts) -> Judged {
    let load = known(&f.load)?;
    if load.cpu < 60.0 {
        return fine(format!("{:.0}% busy during this check", load.cpu));
    }
    let top = biggest(f, |p| p.cpu as f64);
    let title = match top.first() {
        Some((name, part)) if *part >= 25.0 => format!("{name} uses {part:.0}% of the processor"),
        _ => format!("The processor is {:.0}% busy", load.cpu),
    };
    let mut out = Finding::new(
        "processor",
        AREA,
        Severity::Tip,
        title,
        "That is fine if it is work you want done. This only looked for a few seconds.",
    );
    for (name, part) in top.iter().take(5) {
        out = out.evidence(name, format!("{part:.0}%"));
    }
    found(out.step(
        "If the PC is slow though you are not doing anything, look at the program at the top. \
         vocs-taskmgr shows what it is doing.",
    ))
}

fn throttling(f: &Facts) -> Judged {
    known(&f.happenings)?;
    // Windows notes it once for every core, so hours are counted instead.
    let hours: HashSet<i64> = f
        .lately(7)
        .filter(|h| h.what == What::Throttled)
        .map(|h| h.at / (3600 * TICKS_PER_SEC))
        .collect();
    let now = f.load.as_ref().ok().and_then(|l| l.speed_limit).filter(|l| *l > 0.0 && *l < 90.0);
    if hours.len() < 3 && now.is_none() {
        return fine("It may run at full speed");
    }
    let mut out = Finding::new(
        "throttling",
        AREA,
        Severity::Warning,
        match now {
            Some(limit) => format!("The processor is held back to {limit:.0}% of its speed"),
            None => format!("The processor was held back {} in a week", times(hours.len())),
        },
        "The firmware lowers the speed when the PC gets too hot or takes too much power.",
    );
    if let Some(limit) = now {
        out = out.evidence("Allowed right now", format!("{limit:.0}% of the full speed"));
    }
    if let Some(last) = f.lately(7).rev().find(|h| h.what == What::Throttled) {
        out = out.evidence("Last time", moment(last.at));
    }
    if f.machine.laptop {
        out = out.step("Use the charger that came with it. A weaker one causes this.");
    }
    found(
        out.step("Clean the fans and vents, and check that the cooler sits firmly.")
            .step("Look at the power and temperature limits in the BIOS."),
    )
}

fn power_plan(f: &Facts) -> Judged {
    let plan = &known(&f.power)?.plan;
    let limited = plan.most_speed.filter(|speed| *speed < 100);
    let saving = plan.id == SAVER && !f.machine.laptop;
    if !saving && limited.is_none() {
        return fine(&plan.name);
    }
    let (title, detail) = match limited {
        Some(speed) => (
            format!("The power plan holds the processor at {speed}%"),
            "It never runs at full speed, however much there is to do.",
        ),
        None => (
            "The PC saves power, and is slower for it".to_owned(),
            "This plan is made for laptops that run on their battery.",
        ),
    };
    let balanced = Action::Plan {
        id: BALANCED.into(),
        name: "Balanced".into(),
        before: (plan.id.clone(), plan.name.clone()),
    };
    let mut out = Finding::new("power-plan", AREA, Severity::Warning, title, detail)
        .evidence("Plan in use", &plan.name)
        .step("Use the balanced plan. It also saves power while there is little to do.");
    // With the balanced plan itself changed, choosing it again would do nothing.
    if plan.id != BALANCED {
        out = out.fix(Fix::Do(balanced));
    } else {
        out = out
            .step("Set \"Maximum processor state\" back to 100% in the plan's advanced settings.");
    }
    found(out.fix(Fix::settings("powersleep")))
}

fn system_drive_kind(f: &Facts) -> Judged {
    let Some(drive) = f.drive_of(&system_drive()) else {
        return Err(Outcome::Unknown("The drive could not be found".into()));
    };
    if drive.solid_state != Some(false) || f.machine.virtual_machine {
        return fine(&drive.model);
    }
    found(
        Finding::new(
            "system-drive",
            AREA,
            Severity::Warning,
            "Windows runs from a hard disk",
            "This is what makes this PC slow. A solid state drive answers about a hundred times \
             faster, and nothing else you could buy makes as much of a difference.",
        )
        .evidence("Drive", drive.title())
        .step("Get a solid state drive, and copy Windows over with the program its maker offers.")
        .step("Keep the hard disk for photos, films and backups."),
    )
}

fn trim(f: &Facts) -> Judged {
    let upkeep = known(&f.upkeep)?;
    let drives: Vec<String> =
        f.drives.iter().filter(|d| d.solid_state == Some(true)).map(|d| d.title()).collect();
    if drives.is_empty() {
        return fine("There are none");
    }
    if upkeep.trim {
        return fine("Windows tells them which blocks are free");
    }
    found(
        Finding::new(
            "trim",
            AREA,
            Severity::Warning,
            "Solid state drives get slower over time",
            "Windows does not tell them which blocks are free, as TRIM is switched off. So they \
             copy old data around for nothing.",
        )
        .evidence("Drives", join(&drives))
        .evidence(
            READ_FROM,
            r"HKLM\SYSTEM\CurrentControlSet\Control\FileSystem, DisableDeleteNotification: 1",
        )
        .step("Switch TRIM on.")
        .fix(Fix::Do(Action::Trim(true))),
    )
}

fn lanes(f: &Facts) -> Judged {
    let devices = known(&f.devices)?;
    let mut findings = Vec::new();
    let mut notes = Vec::new();
    let mut missing = false;
    for d in devices {
        if matches!(d.class.as_str(), "Display" | "SCSIAdapter")
            && d.link.is_none_or(|l| l.lanes == 0 || l.most_lanes == 0)
        {
            missing = true;
        }
        let Some(link) = d.link.filter(|l| l.lanes > 0 && l.most_lanes > l.lanes) else { continue };
        let card = d.class == "Display" && link.most_lanes >= 8;
        let drive = d.class == "SCSIAdapter" && link.most_lanes >= 4;
        if !card && !drive {
            continue;
        }
        // Half of them is common when a drive shares the slot, and costs a few percent at most.
        if card && link.lanes >= 8 {
            notes.push(format!("{} uses {} of {} lanes", d.name, link.lanes, link.most_lanes));
            continue;
        }
        findings.push(
            Finding::new(
                format!("lanes:{}", d.id.to_lowercase()),
                AREA,
                Severity::Warning,
                format!("{} uses only {} of its {} lanes", d.name, link.lanes, link.most_lanes),
                "It could move much more data than it does. Often it is in the wrong slot, or does \
                 not sit in it properly.",
            )
            .evidence("Lanes in use", format!("{} of {}", link.lanes, link.most_lanes))
            .evidence("Where", if d.location.is_empty() { &d.id } else { &d.location })
            .step(if card {
                "Put the card into the slot closest to the processor, and push it in until it \
                 clicks."
            } else {
                "Look in the manual of the motherboard for a slot with more lanes, and check \
                 whether another card takes them away."
            })
            .fix(Fix::search(format!("{} PCIe slots lanes manual", f.board()))),
        );
    }
    if findings.is_empty() {
        if missing {
            return Err(Outcome::Unknown("Windows could not read all PCIe link widths".into()));
        }
        return fine(match notes.is_empty() {
            true => "All of them use all of their lanes".to_owned(),
            false => format!("{}, which hardly costs any speed", join(&notes)),
        });
    }
    Ok(Outcome::Found(findings))
}

fn refresh_rate(f: &Facts) -> Judged {
    let size = |d: &crate::sys::displays::Display| format!("{} × {}", d.width, d.height);
    let slow: Vec<_> =
        f.displays.iter().filter(|d| d.best_hertz >= 75 && d.best_hertz >= d.hertz + 10).collect();
    if slow.is_empty() {
        let list: Vec<String> =
            f.displays.iter().map(|d| format!("{} at {} Hz", size(d), d.hertz)).collect();
        return fine(if list.is_empty() { "None connected".into() } else { join(&list) });
    }
    let mut out = Finding::new(
        "refresh-rate",
        AREA,
        Severity::Tip,
        match slow[..] {
            [d] => format!("A screen runs at {} Hz, but can do {}", d.hertz, d.best_hertz),
            _ => format!("{} screens could show more pictures per second", slow.len()),
        },
        "Movements look smoother with more. Windows often starts new screens at 60 Hz.",
    );
    for d in &slow {
        out = out.evidence(
            format!("{} ({})", d.name, size(d)),
            format!("{} of {} Hz", d.hertz, d.best_hertz),
        );
    }
    found(
        out.step("Choose the highest refresh rate in the advanced display settings.")
            .step(
                "If it is not offered, use another cable, best the one that came with the screen.",
            )
            .fix(Fix::settings("display-advanced")),
    )
}

/// Started for the person who signs in, and not a part of Windows.
fn starts_along(e: &&Entry) -> bool {
    let of_windows = e.source == Source::Task && e.id.starts_with(r"\Microsoft\");
    e.enabled && e.at_start && !e.missing && !of_windows
}

fn startup(f: &Facts) -> Judged {
    const MANY: usize = 15;
    let entries: Vec<&Entry> = known(&f.autostart)?.iter().filter(starts_along).collect();
    if entries.len() < MANY {
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        return fine(match names.is_empty() {
            true => "Nothing but Windows itself".to_owned(),
            false => {
                format!("{}: {}", plural(names.len(), "program", "programs"), join_some(&names, 4))
            }
        });
    }
    let mut out = Finding::new(
        "startup",
        AREA,
        Severity::Tip,
        format!("{} programs start together with Windows", entries.len()),
        "Each of them makes the start longer and keeps some memory. Most work just as well if you \
         open them when you need them.",
    );
    for e in entries.iter().take(30) {
        let path = e.exe.as_ref().map(|p| p.to_string_lossy()).unwrap_or_default();
        let maker = e.publisher.clone().unwrap_or_else(|| {
            f.files.get(&path).map(|file| file.maker().to_owned()).unwrap_or_default()
        });
        let off = Action::Startup {
            source: e.source,
            id: e.id.clone(),
            name: e.name.clone(),
            enabled: false,
        };
        let maker = if maker.is_empty() { e.source.label().to_owned() } else { maker };
        out = out.evidence_with(&e.name, maker, Fix::Do(off));
    }
    found(
        out.step("Switch off what you do not need right away. Keep the antivirus and drivers.")
            .fix(Fix::settings("startupapps")),
    )
}

fn boot_time(f: &Facts) -> Judged {
    let took: Vec<u32> = known(&f.starts)?
        .iter()
        .filter_map(|h| match h.what {
            What::BootTook(ms) => Some(ms),
            _ => None,
        })
        .collect();
    let last: Vec<u32> = took.iter().rev().take(5).copied().collect();
    if last.is_empty() {
        return fine("Windows has not measured it lately");
    }
    let typical = last.iter().sum::<u32>() as f64 / last.len() as f64 / 1000.0;
    if typical < 60.0 {
        return fine(format!("About {}", duration(typical)));
    }
    found(
        Finding::new(
            "boot-time",
            AREA,
            Severity::Tip,
            format!("Windows takes {} to start", duration(typical)),
            "That is long. Programs that start along with it, or a slow drive, are the usual \
             reasons.",
        )
        .evidence("Average of", plural(last.len(), "start", "starts"))
        .step("Switch off programs that start with Windows and that you do not need right away.")
        .fix(Fix::settings("startupapps")),
    )
}

fn uptime(f: &Facts) -> Judged {
    if f.machine.booted == 0 {
        return Err(Outcome::Unknown("Could not be read".into()));
    }
    let days = (f.now - f.machine.booted) / DAY;
    if days < 21 {
        let since = (f.now - f.machine.booted) as f64 / TICKS_PER_SEC as f64;
        return fine(duration(since));
    }
    let mut out = Finding::new(
        "uptime",
        AREA,
        Severity::Tip,
        format!("Windows has not been restarted for {days} days"),
        "Over time programs keep memory they no longer need, and updates wait to be finished.",
    )
    .evidence("Last start", moment(f.machine.booted))
    .step("Restart Windows once.");
    if f.power.as_ref().is_ok_and(|p| p.fast_startup) {
        out = out.step(
            "Choose Restart, not Shut down. To start faster, shutting down only puts Windows to \
             sleep.",
        );
    }
    found(out)
}

fn battery(f: &Facts) -> Judged {
    let all = &known(&f.power)?.batteries;
    let left = |b: &crate::sys::power::Battery| share(b.full as u64, b.designed as u64);
    let Some(worst) = all.iter().min_by(|a, b| left(a).total_cmp(&left(b))) else {
        return fine("There is none");
    };
    let holds = left(worst).min(100.0);
    if holds >= 75.0 {
        return fine(format!("Holds {holds:.0}% of what it did when it was new"));
    }
    let severity = if holds < 50.0 { Severity::Warning } else { Severity::Tip };
    let mut out = Finding::new(
        "battery",
        AREA,
        severity,
        format!("The battery only holds {holds:.0}% of what it did when it was new"),
        "Batteries wear out with use and heat. This one lasts that much shorter.",
    )
    .evidence("When new", format!("{:.1} Wh", worst.designed as f64 / 1000.0))
    .evidence("Now", format!("{:.1} Wh", worst.full as f64 / 1000.0));
    if worst.cycles > 0 {
        out = out.evidence("Charged", format!("{} times", worst.cycles));
    }
    found(out.step("Have it replaced if the time without a charger is too short for you.").step(
        "If the laptop is mostly plugged in, let it charge to 80% only. Many makers have a \
             setting for that.",
    ))
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::model::facts::testing::*;
    use crate::sys::devices::Link;
    use crate::sys::displays::Display;
    use crate::sys::load::Process;
    use crate::sys::power::Battery;

    #[test]
    fn memory_that_runs_out() {
        let mut f = healthy();
        let load = f.load.as_mut().unwrap();
        load.memory.available = 3 * GB;
        for pid in [1, 2] {
            load.processes.push(Process {
                pid,
                name: "tabs.exe".into(),
                memory: 5 * GB,
                ..Process::default()
            });
        }
        let found = one(&f, "memory");
        assert_eq!(
            (found.severity, found.title.as_str()),
            (Severity::Warning, "Memory is nearly full: 3.00 GB left")
        );
        assert_eq!(
            (found.evidence[0].label.as_str(), found.evidence[0].value.as_str()),
            ("tabs.exe", "10.0 GB")
        );
        f.load.as_mut().unwrap().memory.commit = 38 * GB;
        assert_eq!(one(&f, "memory").id, "commit", "the worse of the two");
        assert_eq!(
            one(&healthy().happened(2, What::LowMemory), "memory-shortage").severity,
            Severity::Warning
        );
    }

    #[test]
    fn faster_memory_is_not_for_a_shaky_pc() {
        let mut f = healthy();
        for m in &mut f.machine.hardware.modules {
            (m.part, m.speed) = ("F5-6000J3040G32G".into(), 4800);
        }
        let found = one(&f, "memory-speed");
        assert_eq!(found.title, "The memory runs at 4800, but is sold for 6000 MT/s");
        let crashed = f
            .clone()
            .happened(9, What::BlueScreen { code: 0xD1, params: [0; 4], dump: String::new() });
        assert_eq!(nothing(&crashed, "memory-speed"), "4800 MT/s");
        let error = What::HardwareError {
            fatal: false,
            part: crate::model::happenings::Part::Memory,
            core: String::new(),
        };
        assert_eq!(nothing(&f.clone().happened(2, error), "memory-speed"), "4800 MT/s");
        for m in &mut f.machine.hardware.modules {
            m.speed = 6000;
        }
        assert_eq!(nothing(&f, "memory-speed"), "6000 MT/s, faster than the standard 4800");
    }

    #[test]
    fn unreadable_pcie_links_are_not_full_width() {
        let mut f = healthy();
        for link in
            [None, Some(Link { lanes: 0, most_lanes: 16, generation: 4, best_generation: 4 })]
        {
            f.devices.as_mut().unwrap()[0].link = link;
            assert!(matches!(outcome(&f, "lanes"), Outcome::Unknown(_)));
        }
    }

    #[test]
    fn a_single_module() {
        let mut f = healthy();
        f.machine.hardware.modules.truncate(1);
        assert_eq!(one(&f, "memory-lanes").severity, Severity::Tip);
        f.machine.hardware.slots = 1;
        nothing(&f, "memory-lanes");
    }

    #[test]
    fn a_busy_processor_is_only_a_tip() {
        let mut f = healthy();
        let load = f.load.as_mut().unwrap();
        load.cpu = 88.0;
        load.processes[0].cpu = 71.0;
        let found = one(&f, "processor");
        assert_eq!(
            (found.severity, found.title.as_str()),
            (Severity::Tip, "explorer.exe uses 71% of the processor")
        );
    }

    #[test]
    fn being_held_back() {
        let mut f = healthy();
        for core in 0..28 {
            let _ = core;
            f = f.happened(1, What::Throttled);
        }
        nothing(&f, "throttling");
        let f = f.happened(2, What::Throttled).happened(3, What::Throttled);
        assert!(one(&f, "throttling").title.ends_with("3 times in a week"));
        let mut f = healthy();
        f.load.as_mut().unwrap().speed_limit = Some(55.0);
        assert!(one(&f, "throttling").title.contains("55%"));
    }

    #[test]
    fn power_plans() {
        let mut f = healthy();
        let plan = &mut f.power.as_mut().unwrap().plan;
        (plan.id, plan.name) = (SAVER.into(), "Power saver".into());
        let found = one(&f, "power-plan");
        let Fix::Do(action) = &found.fixes[0] else { panic!("{found:?}") };
        assert_eq!(action.undo().unwrap().undo().unwrap(), *action);
        f.machine.laptop = true;
        assert_eq!(nothing(&f, "power-plan"), "Power saver");
        let mut f = healthy();
        f.power.as_mut().unwrap().plan.most_speed = Some(99);
        assert!(one(&f, "power-plan").steps.iter().any(|s| s.contains("Maximum processor state")));
    }

    #[test]
    fn hard_disks_and_trim() {
        let mut f = healthy();
        f.drives[0].solid_state = Some(false);
        f.drives[0].letters = system_drive();
        assert_eq!(one(&f, "system-drive").severity, Severity::Warning);
        f.upkeep.as_mut().unwrap().trim = false;
        assert_eq!(nothing(&f, "trim"), "There are none");
        f.drives[0].solid_state = Some(true);
        assert_eq!(one(&f, "trim").fixes, [Fix::Do(Action::Trim(true))]);
    }

    #[test]
    fn cards_in_the_wrong_slot() {
        let mut f = healthy();
        let link = |f: &mut Facts, class: &str, lanes, most_lanes| {
            let d = &mut f.devices.as_mut().unwrap()[0];
            d.class = class.into();
            d.link = Some(Link { lanes, most_lanes, generation: 4, best_generation: 4 });
        };
        link(&mut f, "Display", 8, 16);
        assert!(nothing(&f, "lanes").contains("8 of 16 lanes"));
        link(&mut f, "Display", 4, 16);
        assert!(one(&f, "lanes").steps[0].contains("closest to the processor"));
        link(&mut f, "SCSIAdapter", 2, 4);
        assert!(one(&f, "lanes").title.contains("only 2 of its 4"));
        link(&mut f, "Net", 1, 4);
        nothing(&f, "lanes");
    }

    #[test]
    fn screens_that_could_do_more() {
        let mut f = healthy();
        f.displays.push(Display {
            name: "B".into(),
            width: 1920,
            height: 1080,
            hertz: 59,
            best_hertz: 60,
        });
        assert_eq!(nothing(&f, "refresh-rate"), "2560 × 1440 at 144 Hz and 1920 × 1080 at 59 Hz");
        f.displays[0].hertz = 60;
        assert_eq!(one(&f, "refresh-rate").title, "A screen runs at 60 Hz, but can do 144");
    }

    #[test]
    fn many_programs_at_the_start() {
        let mut f = healthy();
        let entry = f.autostart.as_ref().unwrap()[0].clone();
        let mut own = entry.clone();
        (own.source, own.id) = (Source::Task, r"\Microsoft\Windows\X".into());
        f.autostart = Ok((0..14)
            .map(|i| Entry { name: format!("App {i}"), ..entry.clone() })
            .chain([own])
            .collect());
        assert!(nothing(&f, "startup").starts_with("14 programs"));
        f.autostart.as_mut().unwrap().push(entry);
        let found = one(&f, "startup");
        assert_eq!(found.title, "15 programs start together with Windows");
        assert!(
            found
                .evidence
                .iter()
                .all(|e| matches!(e.fix, Some(Fix::Do(Action::Startup { enabled: false, .. }))))
        );
        assert_eq!(found.evidence[0].value, "Microsoft Corporation");
    }

    #[test]
    fn slow_starts_and_long_times_without_one() {
        let mut f = healthy();
        f.starts.as_mut().unwrap()[0].what = What::BootTook(95_000);
        assert_eq!(one(&f, "boot-time").title, "Windows takes 1 min 35 s to start");
        f.machine.booted = ago(30);
        assert_eq!(one(&f, "uptime").steps.len(), 1);
        f.power.as_mut().unwrap().fast_startup = true;
        assert!(one(&f, "uptime").steps[1].contains("not Shut down"));
    }

    #[test]
    fn worn_batteries() {
        let mut f = healthy();
        let holds = |f: &mut Facts, full| {
            f.power.as_mut().unwrap().batteries =
                vec![Battery { designed: 50_000, full, cycles: 300 }];
        };
        assert_eq!(nothing(&f, "battery"), "There is none");
        holds(&mut f, 52_000);
        assert_eq!(nothing(&f, "battery"), "Holds 100% of what it did when it was new");
        holds(&mut f, 35_000);
        assert_eq!(one(&f, "battery").severity, Severity::Tip);
        holds(&mut f, 20_000);
        assert_eq!(one(&f, "battery").severity, Severity::Warning);
    }
}
