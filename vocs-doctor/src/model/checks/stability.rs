//! Crashes, and whatever else goes down by itself.

use super::{Check, Judged, check, day, fine, found, known, moment, times};
use crate::model::diagnose::{self, Microcode, graphics_steps, made_here};
use crate::model::facts::Facts;
use crate::model::finding::{Area, Finding, Outcome, Severity, join, join_some};
use crate::model::fix::{Action, Fix, Page, Tool, Trial};
use crate::model::format::{exit_code, plural};
use crate::model::happenings::{Part, What};
use crate::model::scan::DAYS;
use crate::sys;

const AREA: Area = Area::Stability;

pub const CHECKS: &[Check] = &[
    check("blue-screens", AREA, "Blue screens", blue_screens),
    check("power-loss", AREA, "Sudden switching off", power_loss),
    check("hardware-errors", AREA, "Errors reported by the hardware", hardware_errors),
    check("processor-wear", AREA, "Processors known to wear out", processor_wear),
    check("graphics-resets", AREA, "Graphics card", graphics_resets),
    check("crashes", AREA, "Programs that crash", crashes),
    check("hangs", AREA, "Programs that stop responding", hangs),
    check("services", AREA, "Services", services),
];

/// Three times in this many days is no longer chance.
const LATELY: i64 = 14;
const OFTEN: usize = 3;

fn blue_screens(f: &Facts) -> Judged {
    known(&f.happenings)?;
    match diagnose::blue_screens(f) {
        Some(finding) => found(finding),
        None => fine(format!("None in the last {DAYS} days")),
    }
}

fn power_loss(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let all: Vec<(i64, bool)> = f
        .lately(30)
        .filter_map(|h| match h.what {
            What::PowerLoss { button } => Some((h.at, button)),
            _ => None,
        })
        .collect();
    if all.len() < OFTEN || f.machine.virtual_machine {
        return fine(match all.len() {
            0 => "Never in the last 30 days".into(),
            n => format!("Only {} in the last 30 days", times(n)),
        });
    }
    let mut out = Finding::new(
        "power-loss",
        AREA,
        Severity::Warning,
        format!("The PC went off {} without shutting down", times(all.len())),
        "Windows had no time to write down why. That happens when the power goes out, when the PC \
         gets too hot, or when it hangs and somebody holds down the power button.",
    );
    for (at, button) in all.iter().rev().take(8) {
        let how = if *button { "With the power button" } else { "Without a warning" };
        out = out.evidence(moment(*at), how);
    }
    found(
        out.step(
            "If it happens while the PC works hard, as in games: check that all fans turn and the \
             vents are free. If they are, the power supply may be too weak or too old.",
        )
        .step("If it happens at any time: try another socket and another power cable."),
    )
}

fn hardware_errors(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let mut parts: Vec<(Part, usize, usize)> = Vec::new();
    let mut cores: Vec<&str> = Vec::new();
    for h in f.lately(30) {
        let What::HardwareError { fatal, part, core } = &h.what else { continue };
        let at = match parts.iter().position(|(p, ..)| p == part) {
            Some(at) => at,
            None => {
                parts.push((*part, 0, 0));
                parts.len() - 1
            }
        };
        let entry = &mut parts[at];
        *(if *fatal { &mut entry.1 } else { &mut entry.2 }) += 1;
        if *part == Part::Processor && !cores.contains(&core.as_str()) {
            cores.push(core);
        }
    }
    // A few corrected errors on the way to a card or drive are normal.
    const NORMAL: usize = 50;
    parts.retain(|(part, fatal, corrected)| {
        *fatal > 0 || !matches!(part, Part::Bus | Part::Unknown) || *corrected >= NORMAL
    });
    if parts.is_empty() {
        return fine("None that matter in the last 30 days");
    }
    let name = |part: Part| match part {
        Part::Processor => "the processor",
        Part::Memory => "the memory",
        Part::Bus => "the connection to a card or drive",
        Part::Unknown => "a part of the PC",
    };
    let has = |part: Part| parts.iter().any(|(p, ..)| *p == part);
    let severity = match has(Part::Processor) || has(Part::Memory) {
        true => Severity::Serious,
        false if parts.iter().any(|(_, fatal, _)| *fatal > 0) => Severity::Serious,
        false => Severity::Warning,
    };
    let names: Vec<&str> = parts.iter().map(|(p, ..)| name(*p)).collect();
    let total: usize = parts.iter().map(|(_, fatal, corrected)| fatal + corrected).sum();
    let mut out = Finding::new(
        "hardware-errors",
        AREA,
        severity,
        format!("The hardware reported {}", plural(total, "error", "errors")),
        format!(
            "They come from {} itself, not from Windows or a program. Corrected ones do no harm \
             yet, but they announce the others.",
            join(&names)
        ),
    );
    for (part, fatal, corrected) in &parts {
        let mut text = name(*part).to_owned();
        text[..1].make_ascii_uppercase();
        out = out.evidence(text, format!("{fatal} that stopped Windows, {corrected} corrected"));
    }
    if let [core] = cores[..]
        && !core.is_empty()
        && total > 2
    {
        out = out.clue(format!("They always come from the same core, number {core}."));
    }
    if has(Part::Processor) || has(Part::Memory) {
        out = out
            .step(
                "Take back any overclocking in the BIOS, also that of the memory, which is called \
                 XMP or EXPO.",
            )
            .step("Check that the cooler of the processor sits firmly and its fan turns.")
            .step("Test the memory and the processor. If the errors stay, that part is broken.")
            .fix(Fix::Try(Trial::Memory))
            .fix(Fix::Try(Trial::Processor));
    }
    if has(Part::Bus) {
        out = out
            .step("Take out the graphics card and the drives, and push them firmly back in.")
            .step(format!("Install the newest BIOS for the {}.", f.board()));
    }
    found(out)
}

fn processor_wear(f: &Facts) -> Judged {
    let version = f.machine.cpu.microcode.map(|n| format!("0x{n:X}")).unwrap_or_default();
    let finding = |severity, title: &str, detail: &str| {
        Finding::new("processor-wear", AREA, severity, title, detail)
            .evidence("Processor", &f.machine.cpu.name)
            .evidence("Microcode now", version.clone())
            .evidence("Needed", "0x12B or newer, best 0x12F")
            .evidence("BIOS", format!("{} of the {}", f.machine.hardware.bios, f.board()))
            .step(format!("Install the newest BIOS for the {}.", f.board()))
            .step("In the BIOS, choose Intel's default settings for power and voltage.")
            .fix(Fix::search(format!("{} BIOS update", f.board())))
    };
    if f.machine.cpu.name.is_empty() {
        return Err(Outcome::Unknown("The processor could not be read".into()));
    }
    match diagnose::microcode(f) {
        Microcode::NotAffected => fine("This processor is not one of them"),
        Microcode::Unknown => {
            Err(Outcome::Unknown("Windows does not tell the version of the microcode".into()))
        }
        Microcode::Latest => fine(format!("It is one of them, and has Intel's fix ({version})")),
        Microcode::Missing => found(finding(
            Severity::Serious,
            "The processor is slowly damaging itself",
            "Intel's 13th and 14th generation asks for too much voltage, which wears it out until \
             programs crash. A newer BIOS stops that. It should be installed soon, as the damage \
             stays.",
        )),
        Microcode::Older => found(finding(
            Severity::Tip,
            "There is a newer fix for the processor",
            "Intel's 13th and 14th generation can wear out from too much voltage. This PC has the \
             fix for that. A later addition helps PCs that run for days with little to do.",
        )),
    }
}

fn graphics_resets(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let resets: Vec<i64> =
        f.lately(30).filter(|h| h.what == What::GraphicsReset).map(|h| h.at).collect();
    if resets.is_empty() {
        super::application_log(f)?;
        return fine("It has not stopped answering in the last 30 days");
    }
    let severity = if resets.len() >= OFTEN { Severity::Serious } else { Severity::Warning };
    let mut out = Finding::new(
        "graphics-resets",
        AREA,
        severity,
        format!("The graphics card stopped answering {}", times(resets.len())),
        "Windows had to start it again. The screen goes black for a moment then, and games often \
         end.",
    );
    for at in resets.iter().rev().take(6) {
        out = out.evidence(moment(*at), "Started again by Windows");
    }
    out.steps = graphics_steps(f);
    found(out)
}

/// How often each program had something happen to it, the most often first.
fn by_program<'a>(
    f: &'a Facts,
    pick: impl Fn(&'a What) -> Option<&'a str>,
) -> Vec<(&'a str, usize, i64)> {
    let mut out: Vec<(&str, usize, i64)> = Vec::new();
    for h in f.lately(LATELY) {
        let Some(name) = pick(&h.what) else { continue };
        match out.iter_mut().find(|(n, ..)| n.eq_ignore_ascii_case(name)) {
            Some((_, count, last)) => (*count, *last) = (*count + 1, h.at),
            None => out.push((name, 1, h.at)),
        }
    }
    out.sort_by_key(|(_, count, last)| (std::cmp::Reverse(*count), std::cmp::Reverse(*last)));
    out
}

/// Libraries that belong to the driver of the graphics card.
fn of_graphics(module: &str) -> bool {
    let name = module.to_lowercase();
    [
        "nvwgf2",
        "nvoglv",
        "nvd3d",
        "nvgpucomp",
        "atidxx",
        "atio",
        "amdxx",
        "amdxc",
        "igd",
        "igc",
        "igvk",
    ]
    .iter()
    .any(|start| name.starts_with(start))
}

fn crashes(f: &Facts) -> Judged {
    super::application_log(f)?;
    let all = by_program(f, |w| match w {
        What::AppCrash { program, path, .. } if !made_here(path) => Some(program),
        _ => None,
    });
    let screens = diagnose::screens(f);
    let correlated = if screens.is_empty() {
        Vec::new()
    } else {
        diagnose::suspects(f, &screens).into_iter().next().map(|s| s.correlated).unwrap_or_default()
    };
    let often: Vec<_> = all
        .iter()
        .filter(|(name, count, _)| {
            *count >= OFTEN && !correlated.iter().any(|p| p.eq_ignore_ascii_case(name))
        })
        .take(5)
        .collect();
    if often.is_empty() {
        if !correlated.is_empty() {
            return fine("Related crashes are listed with the blue screens");
        }
        return fine(match all.len() {
            0 => "None in the last two weeks".to_owned(),
            _ => {
                let names: Vec<&str> = all.iter().map(|(name, ..)| *name).collect();
                format!("Only now and then in the last two weeks: {}", join_some(&names, 4))
            }
        });
    }
    let findings = often.into_iter().map(|(program, count, last)| {
        let last_one = f.lately(LATELY).rev().find_map(|h| match &h.what {
            What::AppCrash { program: p, module, code, path }
                if p.eq_ignore_ascii_case(program) =>
            {
                Some((module, *code, path))
            }
            _ => None,
        });
        let (module, code, path) = last_one.expect("it was counted");
        let own = module.eq_ignore_ascii_case(program);
        let (detail, steps) = if of_graphics(module) {
            (format!("It breaks off inside the graphics driver, in {module}."), graphics_steps(f))
        } else {
            let detail = match own {
                true => "The fault is in the program itself.".to_owned(),
                false => format!("It breaks off inside {module}, a library it uses."),
            };
            let steps = vec![
                "Look for an update of the program.".to_owned(),
                "If that does not help, uninstall it, restart Windows and install it again.".into(),
            ];
            (detail, steps)
        };
        let mut out = Finding::new(
            format!("crash:{}", program.to_lowercase()),
            AREA,
            Severity::Warning,
            format!("{program} crashed {} in two weeks", times(*count)),
            detail,
        )
        .evidence("Last time", moment(*last))
        .evidence(
            "Error",
            match exit_code(code) {
                Some(text) => format!("0x{code:X}, {text}"),
                None => format!("0x{code:X}"),
            },
        )
        .fix(Fix::search(format!("{program} crash {module} 0x{code:X}")));
        out.steps = steps;
        if !path.is_empty() {
            out = out.evidence("Program", path).fix(Fix::show(path));
        }
        out
    });
    Ok(Outcome::Found(findings.collect()))
}

fn hangs(f: &Facts) -> Judged {
    super::application_log(f)?;
    let all = by_program(f, |w| match w {
        What::AppHang { program } => Some(program),
        _ => None,
    });
    let often: Vec<_> = all.iter().filter(|(_, count, _)| *count >= OFTEN).take(5).collect();
    if often.is_empty() {
        let names: Vec<&str> = all.iter().map(|(name, ..)| *name).collect();
        return fine(match names.is_empty() {
            true => "None in the last two weeks".to_owned(),
            false => format!("Only now and then in the last two weeks: {}", join_some(&names, 4)),
        });
    }
    let mut out = Finding::new(
        "hangs",
        AREA,
        Severity::Warning,
        match often[..] {
            [(program, count, _)] => {
                format!("{program} stopped responding {} in two weeks", times(*count))
            }
            _ => format!("{} programs stop responding again and again", often.len()),
        },
        "Such a program waits for something that does not come: a slow drive, the network, or \
         another program.",
    );
    for (program, count, last) in often {
        out = out.evidence(*program, format!("{}, last on {}", times(*count), day(*last)));
    }
    found(out.step("Look for updates of these programs.").step(
        "Watch the disk and the network in Task Manager the next time it happens. If one of \
             them is busy, look at the findings about storage or the network.",
    ))
}

/// These fail on many PCs that work well, and nobody misses anything.
const HARMLESS: [&str; 6] = [
    "Downloaded Maps Manager",
    "Update Orchestrator Service",
    "Connected Devices Platform",
    "Windows Push Notifications",
    "Clipboard User Service",
    "Delivery Optimization",
];

fn services(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let harmless = |name: &str| HARMLESS.iter().any(|h| name.starts_with(h));
    let all = by_program(f, |w| match w {
        What::ServiceFailed { service, .. } if !harmless(service) => Some(service),
        _ => None,
    });
    let often: Vec<_> = all.iter().filter(|(_, count, _)| *count >= OFTEN).take(5).collect();
    if often.is_empty() {
        let names: Vec<&str> = all.iter().map(|(name, ..)| *name).collect();
        return fine(match names.is_empty() {
            true => "None failed in the last two weeks".to_owned(),
            false => format!("Only now and then in the last two weeks: {}", join_some(&names, 4)),
        });
    }
    let findings = often.into_iter().map(|(name, count, last)| {
        let last_one = f.lately(LATELY).rev().find_map(|h| match &h.what {
            What::ServiceFailed { service, code, at_start } if service == name => {
                Some((*code, *at_start))
            }
            _ => None,
        });
        let (code, at_start) = last_one.expect("it was counted");
        let service = f.services.iter().flatten().find(|s| s.display == *name || s.name == *name);
        let detail = match (code, at_start) {
            (0, _) => "It ends without saying why. Windows starts it again each time.".to_owned(),
            (_, true) => "It does not get as far as running.".into(),
            _ => "It ends with an error.".into(),
        };
        let mut out = Finding::new(
            format!("service:{}", name.to_lowercase()),
            AREA,
            Severity::Warning,
            format!("{name} failed {} in two weeks", times(*count)),
            detail,
        )
        .evidence("Last time", moment(*last));
        if code != 0 {
            out = out.evidence("Error", format!("{code}: {}", sys::message(code)));
        }
        if let Some(file) = service.and_then(|s| s.file()) {
            out = out.evidence("Program", &file).fix(Fix::show(file));
        }
        out = out
            .step("Look for an update of the program it belongs to, or install that again.")
            .step("If you do not need it, uninstall the program.");
        if let Some(s) = service.filter(|s| !s.running) {
            out = out.evidence("Now", "Not running").fix(Fix::Do(Action::StartService {
                name: s.name.clone(),
                display: s.display.clone(),
            }));
        }
        out.fix(Fix::Open(Page::Tool(Tool::Services)))
    });
    Ok(Outcome::Found(findings.collect()))
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::model::facts::testing::*;
    use crate::sys::services::Service;

    fn times_each(mut f: Facts, count: i64, what: &What) -> Facts {
        for i in 0..count {
            f = f.happened(1 + i, what.clone());
        }
        f
    }

    #[test]
    fn going_off_now_and_then_is_no_problem() {
        let off = What::PowerLoss { button: false };
        assert_eq!(
            nothing(&times_each(healthy(), 2, &off), "power-loss"),
            "Only twice in the last 30 days"
        );
        let found = one(&times_each(healthy(), 3, &off), "power-loss");
        assert_eq!(found.title, "The PC went off 3 times without shutting down");
        assert_eq!(found.evidence.len(), 3);
    }

    #[test]
    fn errors_of_the_hardware() {
        let error = |fatal, part| What::HardwareError { fatal, part, core: "24".into() };
        let processor = times_each(healthy(), 4, &error(false, Part::Processor));
        let found = one(&processor, "hardware-errors");
        assert_eq!(found.severity, Severity::Serious);
        assert!(found.clues[0].contains("same core, number 24"), "{:?}", found.clues);
        assert_eq!(found.evidence[0].label, "The processor");
        // Small slips on the way to a card happen on every PC.
        let mut bus = healthy();
        for _ in 0..49 {
            bus = bus.happened(1, error(false, Part::Bus));
        }
        nothing(&bus, "hardware-errors");
        let bus = bus.happened(1, error(false, Part::Bus));
        assert_eq!(one(&bus, "hardware-errors").severity, Severity::Warning);
    }

    #[test]
    fn processors_that_need_a_new_bios() {
        let mut f = healthy();
        f.machine.cpu.name = "13th Gen Intel(R) Core(TM) i9-13900K".into();
        f.machine.cpu.microcode = Some(0x119);
        assert_eq!(one(&f, "processor-wear").severity, Severity::Serious);
        f.machine.cpu.microcode = Some(0x12B);
        assert_eq!(one(&f, "processor-wear").severity, Severity::Tip);
        // Newer ones than this program knows are fine too.
        for n in [0x12F, 0x133] {
            f.machine.cpu.microcode = Some(n);
            assert!(nothing(&f, "processor-wear").contains("has Intel's fix"));
        }
        f.machine.cpu.microcode = None;
        assert!(matches!(outcome(&f, "processor-wear"), Outcome::Unknown(_)));
    }

    fn crash(program: &str, module: &str) -> What {
        What::AppCrash {
            program: program.into(),
            module: module.into(),
            code: 0xC000_0005,
            path: format!(r"C:\Program Files\{program}"),
        }
    }

    #[test]
    fn history_groups_only_crashes_used_in_the_leading_diagnosis() {
        use crate::model::checks;
        let mut f = healthy();
        for program in ["one.exe", "two.exe", "three.exe"] {
            f = times_each(f, 3, &crash(program, program));
        }
        assert!(matches!(outcome(&f, "crashes"), Outcome::Found(v) if v.len() == 3));
        for code in [0x139, 0xD1, 0x133] {
            f = f.happened(1, What::BlueScreen { code, params: [0; 4], dump: String::new() });
        }
        let unrelated = What::AppCrash {
            program: "other.exe".into(),
            module: "other.exe".into(),
            code: 1,
            path: String::new(),
        };
        let all = checks::findings(&checks::run(&times_each(f, 3, &unrelated)));
        let screens = all.iter().find(|x| x.id == "blue-screens").unwrap();
        assert!(screens.clues.join(" ").contains("one.exe"));
        let programs: Vec<_> = all.iter().filter(|x| x.id.starts_with("crash:")).collect();
        assert_eq!(programs.len(), 1);
        assert_eq!(programs[0].id, "crash:other.exe");
    }

    #[test]
    fn programs_that_crash_again_and_again() {
        let f = times_each(healthy(), 2, &crash("one.exe", "one.exe"));
        assert!(nothing(&f, "crashes").ends_with("one.exe"));
        let f = times_each(f, 3, &crash("game.exe", "nvwgf2umx.dll"));
        let found = one(&f, "crashes");
        assert_eq!(
            (found.id.as_str(), found.title.as_str()),
            ("crash:game.exe", "game.exe crashed 3 times in two weeks")
        );
        assert!(found.detail.contains("graphics driver"));
        assert!(found.steps[0].contains("NVIDIA"), "{:?}", found.steps);
        let f = times_each(healthy(), 3, &crash("one.exe", "one.exe"));
        assert!(one(&f, "crashes").detail.contains("the program itself"));
    }

    #[test]
    fn programs_that_somebody_is_writing_may_crash() {
        let mine = What::AppCrash {
            program: "x.exe".into(),
            module: "x.exe".into(),
            code: 1,
            path: r"C:\code\target\debug\x.exe".into(),
        };
        assert_eq!(
            nothing(&times_each(healthy(), 9, &mine), "crashes"),
            "None in the last two weeks"
        );
    }

    #[test]
    fn hanging_programs_are_one_finding() {
        let hang = |p: &str| What::AppHang { program: p.into() };
        let f = times_each(healthy(), 3, &hang("a.exe"));
        assert_eq!(one(&f, "hangs").title, "a.exe stopped responding 3 times in two weeks");
        let f = times_each(f, 4, &hang("b.exe"));
        let found = one(&f, "hangs");
        assert_eq!((found.id.as_str(), found.evidence.len()), ("hangs", 2));
    }

    #[test]
    fn services_that_fail() {
        let failed = |service: &str, code| What::ServiceFailed {
            service: service.into(),
            code,
            at_start: false,
        };
        let mut f = times_each(healthy(), 5, &failed("Tunnel agent", 0));
        f.services.as_mut().unwrap().push(Service {
            name: "tunnel".into(),
            display: "Tunnel agent".into(),
            command: r#""C:\tunnel.exe" run"#.into(),
            ..Service::default()
        });
        let found = one(&f, "services");
        assert_eq!(found.title, "Tunnel agent failed 5 times in two weeks");
        assert!(
            found.fixes.iter().any(
                |x| matches!(x, Fix::Do(Action::StartService { name, .. }) if name == "tunnel")
            )
        );
        // This one fails on every other PC, and it does not matter.
        nothing(&times_each(healthy(), 9, &failed("Downloaded Maps Manager", 50)), "services");
        let f = times_each(healthy(), 3, &failed("Steam", 1053));
        let error = one(&f, "services").evidence.into_iter().find(|e| e.label == "Error").unwrap();
        assert!(error.value.starts_with("1053: ") && error.value.len() > 20, "{error:?}");
    }

    #[test]
    fn a_graphics_card_that_stops() {
        let f = healthy().happened(3, What::GraphicsReset);
        assert_eq!(one(&f, "graphics-resets").severity, Severity::Warning);
        assert_eq!(
            one(&times_each(f, 2, &What::GraphicsReset), "graphics-resets").severity,
            Severity::Serious
        );
    }
}
