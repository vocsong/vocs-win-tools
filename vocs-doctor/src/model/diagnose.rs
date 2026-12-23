//! Puts the clues about blue screens together, and says what they point to.
//!
//! One blue screen says little: the driver that Windows caught is often not the one that did the
//! damage. Several of them, and what else went wrong at that time, say much more.

use super::facts::Facts;
use super::finding::{Area, Finding, Severity, join, join_some};
use super::fix::{Fix, Page, Tool, Trial};
use super::format::plural;
use super::happenings::{Happening, Part, Trouble, What, of_windows};
use super::known::{self, INTEL_FIX, INTEL_LATEST, Kind};
use crate::sys::dump::{Dump, Module};
use crate::sys::{DAY, LocalTime, Missing, system_drive};
use std::collections::{HashMap, HashSet};

/// Who was at work when Windows stopped.
#[derive(Clone, Debug, PartialEq)]
pub enum Blame {
    /// There is no dump, or it may not be read.
    Unknown,
    /// Only Windows itself, which is rarely the cause.
    Windows,
    Driver {
        /// `nvlddmkm.sys`
        file: String,
        path: String,
        maker: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub at: i64,
    pub code: u32,
    pub blame: Blame,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suspect {
    /// In the middle of a sentence: `the memory or the processor`.
    pub who: String,
    pub points: u32,
    pub clues: Vec<String>,
    pub steps: Vec<String>,
    pub fixes: Vec<Fix>,
    /// Program crashes already explained by this suspect, if it leads.
    pub correlated: Vec<String>,
}

/// From here on the clues are worth naming somebody.
const LIKELY: u32 = 5;
const POSSIBLE: u32 = 3;

pub fn screens(f: &Facts) -> Vec<Screen> {
    let dumps = f.dumps.as_ref().ok();
    f.lately(super::scan::DAYS as i64)
        .filter_map(|h| match &h.what {
            What::BlueScreen { code, dump, .. } => {
                let dump = dumps.and_then(|d| d.get(&dump.to_lowercase()));
                Some(Screen {
                    at: h.at,
                    code: *code,
                    blame: dump.map_or(Blame::Unknown, |d| blame(f, d)),
                })
            }
            _ => None,
        })
        .collect()
}

/// The driver of somebody else that is closest to the crash.
fn blame(f: &Facts, dump: &Dump) -> Blame {
    let foreign = |m: &&Module| {
        // One that is gone since then cannot be a part of Windows.
        f.files.get(&m.file()).is_none_or(|file| !file.company.contains("Microsoft"))
    };
    let at_fault = dump.address().and_then(|a| dump.module_at(a)).filter(foreign);
    let mut on_stack = dump.stack.iter().filter_map(|a| dump.module_at(*a));
    match at_fault.or_else(|| on_stack.find(foreign)) {
        Some(module) => {
            let path = module.file();
            let maker = f.files.get(&path).map(|file| file.maker().to_owned());
            Blame::Driver { file: module.name().into(), path, maker: maker.unwrap_or_default() }
        }
        None if dump.modules.is_empty() => Blame::Unknown,
        None => Blame::Windows,
    }
}

/// Built on this PC by somebody who writes programs, so crashes are part of the work.
pub fn made_here(path: &str) -> bool {
    let path = path.to_lowercase();
    [r"\target\", r"\debug\", r"\appdata\local\temp\", r"\obj\", r"\node_modules\"]
        .iter()
        .any(|part| path.contains(part))
}

/// Programs that broke off because they touched memory that was not theirs. That is what happens
/// when bits change by themselves. Programs that end themselves on an error use other codes.
fn strangers(f: &Facts, days: i64) -> Vec<String> {
    const TOUCHED: [u32; 4] = [0xC000_0005, 0xC000_001D, 0xC000_0096, 0xC000_0006];
    let mut out: Vec<String> = Vec::new();
    for h in f.lately(days) {
        if let What::AppCrash { program, code, path, .. } = &h.what
            && TOUCHED.contains(code)
            && !made_here(path)
            && !out.iter().any(|p| p.eq_ignore_ascii_case(program))
        {
            out.push(program.clone());
        }
    }
    out
}

/// What the memory runs at, and the most that the processor is specified for, if it is above that.
pub fn overclocked_memory(f: &Facts) -> Option<(u32, u32)> {
    let modules = &f.machine.hardware.modules;
    let fastest = modules.iter().max_by_key(|m| m.speed)?;
    let standard = known::standard_speed(&f.machine.cpu.name, fastest.kind)?;
    (fastest.speed > standard).then_some((fastest.speed, standard))
}

fn day(at: i64) -> String {
    LocalTime::from_filetime(at).map(|t| t.day()).unwrap_or_default()
}

/// Everybody the clues speak against, the strongest case first.
pub fn suspects(f: &Facts, screens: &[Screen]) -> Vec<Suspect> {
    let mut out = drivers(f, screens);
    if out.is_empty() {
        out.extend(newcomer(f, screens));
    }
    out.push(memory_or_processor(f, screens, &out));
    out.push(graphics(f, screens));
    out.push(drives(f, screens));
    out.push(power(screens));
    out.retain(|s| s.points >= POSSIBLE);
    out.sort_by_key(|s| std::cmp::Reverse(s.points));
    out
}

fn drivers(f: &Facts, screens: &[Screen]) -> Vec<Suspect> {
    let read = screens.iter().filter(|s| s.blame != Blame::Unknown).count();
    let mut times: HashMap<&str, (usize, &str, &str)> = HashMap::new();
    for s in screens {
        if let Blame::Driver { file, path, maker } = &s.blame {
            times.entry(file).or_insert((0, path, maker)).0 += 1;
        }
    }
    let first = screens.first().map_or(0, |s| s.at);
    let mut out: Vec<Suspect> = times
        .into_iter()
        .map(|(file, (count, path, maker))| {
            let by = if maker.is_empty() { String::new() } else { format!(" from {maker}") };
            let mut s = Suspect {
                correlated: Vec::new(),
                who: format!("the driver {file}{by}"),
                // One time can be chance. The same one again is not.
                points: count as u32 * 3 + if count > 1 { 2 } else { 0 },
                clues: vec![format!(
                    "{file} was at work in {count} of {}.",
                    plural(read, "crash dump", "crash dumps")
                )],
                steps: vec![
                    format!(
                        "Install the newest version of the driver{by}. If the trouble began with \
                         the newest one, go back to the one before."
                    ),
                    format!(
                        "If {file} belongs to a program you can do without, remove that program."
                    ),
                ],
                fixes: vec![Fix::search(format!("{file} {maker} driver blue screen"))],
            };
            if f.files.get(path).is_some() {
                s.fixes.push(Fix::show(path));
            }
            // The name of a maker is often longer in one place than in the other.
            let maker = maker.split([' ', ',']).next().unwrap_or("").to_lowercase();
            let installed = |h: &&Happening| {
                let new = first - 5 * DAY < h.at && h.at <= first;
                let same = matches!(&h.what, What::DriverInstalled { name, .. }
                    if !maker.is_empty() && name.to_lowercase().contains(&maker));
                new && same
            };
            if let Some(h) = f.happenings.iter().flatten().find(installed) {
                s.points += 3;
                s.clues.push(format!(
                    "A new driver{by} was installed on {}, right before the first one.",
                    day(h.at)
                ));
            }
            s
        })
        .collect();
    out.sort_by_key(|s| (std::cmp::Reverse(s.points), s.who.clone()));
    out
}

/// A driver that was new when it began, for as long as no dump names one.
fn newcomer(f: &Facts, screens: &[Screen]) -> Option<Suspect> {
    let first = screens.first()?.at;
    // There has to be a good time to compare with, or everything was new. That is what it looks
    // like after Windows was installed.
    let oldest = f.happenings.iter().flatten().next()?.at;
    if screens.len() < 2 || oldest > first - 14 * DAY {
        return None;
    }
    let mut names: Vec<&str> = Vec::new();
    let mut last = 0;
    for h in f.happenings.iter().flatten().filter(|h| h.at > first - 3 * DAY && h.at <= first) {
        let name = match &h.what {
            _ if h.is_routine() => continue,
            What::DriverInstalled { name, .. } => name,
            What::DriverAdded { name, file } if !of_windows(file) => name,
            _ => continue,
        };
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
        last = h.at;
    }
    if names.is_empty() {
        return None;
    }
    Some(Suspect {
        correlated: Vec::new(),
        who: "a driver that was new then".into(),
        points: 4,
        clues: vec![format!(
            "There had been none for two weeks or more. On {} a driver was installed ({}), and on \
             {} came the first one.",
            day(last),
            join_some(&names, 3),
            day(first)
        )],
        steps: vec![
            "Go back to the driver from before: open Device Manager, right-click the device, and \
             choose Properties, Driver, Roll Back Driver."
                .into(),
            "If that is not offered, install the newest driver from the website of the maker."
                .into(),
        ],
        fixes: vec![Fix::Open(Page::Tool(Tool::DeviceManager))],
    })
}

fn memory_or_processor(f: &Facts, screens: &[Screen], drivers: &[Suspect]) -> Suspect {
    let mut s = Suspect { who: "the memory or the processor".into(), ..Suspect::default() };
    let codes: HashSet<u32> = screens.iter().map(|s| s.code).collect();
    let culprit = drivers.first().is_some_and(|d| d.points >= LIKELY + 3);
    if screens.len() >= 3 && codes.len() >= 3 && !culprit {
        s.points += 4;
        s.clues.push(format!(
            "The {} blue screens have {} different codes. A bad driver tends to cause the same one \
             again and again.",
            screens.len(),
            codes.len()
        ));
    }
    let strangers = strangers(f, 30);
    if strangers.len() >= 3 {
        s.correlated.clone_from(&strangers);
        s.points += 3;
        s.clues.push(format!(
            "Programs that have nothing to do with each other broke off with the same kind of \
             error: {}.",
            join_some(&strangers, 5)
        ));
    }
    let reported = |fatal: bool, part: Part| {
        f.count(30, |w| {
            matches!(w, What::HardwareError { fatal: a, part: b, .. } if *a == fatal && *b == part)
        })
    };
    for (part, name) in [(Part::Processor, "processor"), (Part::Memory, "memory")] {
        let (fatal, corrected) = (reported(true, part), reported(false, part));
        if fatal + corrected > 0 {
            s.points += 5;
            s.who = format!("the {name}");
            s.clues.push(format!(
                "The {name} reported {} itself.",
                plural(fatal + corrected, "error", "errors")
            ));
        }
    }
    let kind = |wanted: Kind| {
        screens
            .iter()
            .filter(|s| known::stop_code(s.code).is_some_and(|c| c.kind == wanted))
            .count()
    };
    if kind(Kind::Hardware) > 0 {
        s.points += 4;
        s.clues.push(format!(
            "{} of the blue screens came from the hardware itself.",
            kind(Kind::Hardware)
        ));
    }
    // What follows makes a case stronger, but is no case by itself: it is true for many PCs that
    // run well.
    let has_case = s.points > 0;
    let memory = overclocked_memory(f);
    if let Some((speed, standard)) = memory {
        s.points += if has_case { 2 } else { 1 };
        s.clues.push(format!(
            "The memory runs at {speed} MT/s, but the processor is made for up to {standard}. That \
             works on most PCs, and not on all."
        ));
        s.steps.push(format!(
            "Switch off XMP or EXPO in the BIOS, so that the memory runs at its standard speed, \
             and use the PC as usual for a few days. If it stops, {speed} MT/s was too fast."
        ));
    }
    let worn = known::wears_out(&f.machine.cpu.name);
    let microcode = f.machine.cpu.microcode.unwrap_or(0);
    if worn {
        s.points += if has_case { 3 } else { 1 };
        let state = match microcode {
            0 => "Whether Intel's fix is installed is not known.".to_owned(),
            n if n < INTEL_FIX => "Intel's fix for that is not installed.".to_owned(),
            _ => "Intel's fix is installed, but it only prevents the wear.".to_owned(),
        };
        s.clues.push(format!(
            "The processor is of a series that can wear out from too much voltage, and then causes \
             exactly this. {state}"
        ));
        if microcode < INTEL_FIX {
            s.steps
                .push(format!("Install the newest BIOS for the {}. It brings the fix.", f.board()));
            s.fixes.push(Fix::search(format!("{} BIOS update", f.board())));
        }
    }
    s.steps.push(
        "Test the memory. The test in this app reaches what is free. Windows Memory Diagnostic \
         restarts the PC and reaches nearly everything."
            .into(),
    );
    s.steps.push(if worn {
        "Test the processor. If it gets a single result wrong, ask the shop or Intel for another \
         one: Intel has extended the warranty of this series by two years, to at most five."
            .into()
    } else {
        "Test the processor. It must never get a result wrong.".into()
    });
    s.fixes.insert(0, Fix::Try(Trial::Memory));
    s.fixes.insert(1, Fix::Try(Trial::Processor));
    s.fixes.push(Fix::Open(Page::Tool(Tool::MemoryDiagnostic)));
    s
}

fn graphics(f: &Facts, screens: &[Screen]) -> Suspect {
    let mut s = Suspect { who: "the graphics card or its driver".into(), ..Suspect::default() };
    let codes = screens
        .iter()
        .filter(|s| known::stop_code(s.code).is_some_and(|c| c.kind == Kind::Graphics));
    let codes = codes.count();
    if codes > 0 {
        s.points += codes as u32 * 3;
        s.clues.push(format!("{codes} of the blue screens are about graphics."));
    }
    let resets = f.count(30, |w| *w == What::GraphicsReset);
    if resets > 0 {
        s.points += (resets as u32).min(3) + 1;
        s.clues.push(format!(
            "The graphics card stopped answering {} in the last 30 days.",
            plural(resets, "time", "times")
        ));
    }
    s.steps = graphics_steps(f);
    s
}

pub fn graphics_steps(f: &Facts) -> Vec<String> {
    let maker = f.devices.iter().flatten().filter(|d| d.class == "Display").find_map(|d| {
        ["NVIDIA", "AMD", "Intel"].into_iter().find(|m| {
            d.name.contains(m) || d.driver.as_ref().is_some_and(|d| d.provider.contains(m))
        })
    });
    vec![
        format!(
            "Install the newest graphics driver from {}, and choose a clean installation if it is \
             offered.",
            maker.unwrap_or("the maker of the card")
        ),
        "If it goes on, take back any overclocking of the card, and check that its power cables \
         are pushed in all the way and that its fans turn."
            .into(),
    ]
}

fn drives(f: &Facts, screens: &[Screen]) -> Suspect {
    let mut s = Suspect { who: "the drive Windows is on".into(), ..Suspect::default() };
    let codes =
        screens.iter().filter(|s| known::stop_code(s.code).is_some_and(|c| c.kind == Kind::Drive));
    let codes = codes.count();
    if codes > 0 {
        s.points += codes as u32 * 3;
        s.clues.push(format!("In {codes} of them, Windows could not read from its drive."));
    }
    let own = f.drive_of(&system_drive()).map(|d| d.index);
    let bad = f.count(30, |w| match w {
        What::Drive { trouble: Trouble::Vanished, .. } => false,
        // Trouble with another drive does not stop Windows.
        What::Drive { drive, .. } => drive.is_none() || own.is_none() || *drive == own,
        _ => false,
    });
    if bad > 0 {
        s.points += 2 + (bad as u32).min(3);
        s.clues.push(format!("Windows noted {} with it.", plural(bad, "problem", "problems")));
    }
    s.steps = vec![
        "Back up what matters to you before anything else.".into(),
        "Look at the findings about storage. If there are none, check that the drive sits firmly \
         in its slot, and look for newer firmware from its maker."
            .into(),
    ];
    s
}

fn power(screens: &[Screen]) -> Suspect {
    let codes =
        screens.iter().filter(|s| known::stop_code(s.code).is_some_and(|c| c.kind == Kind::Power));
    let codes = codes.count();
    Suspect {
        correlated: Vec::new(),
        who: "a device that does not wake up properly".into(),
        points: codes as u32 * 3,
        clues: vec![format!("{codes} of them happened while going to sleep or waking up.")],
        steps: vec![
            "Install the newest drivers for the network card, Wi-Fi and Bluetooth, which cause \
             this the most."
                .into(),
            "If it goes on, let the PC shut down instead of sleep for a while.".into(),
        ],
        fixes: vec![Fix::settings("powersleep")],
    }
}

/// The finding about all blue screens, or nothing if there were none.
pub fn blue_screens(f: &Facts) -> Option<Finding> {
    let screens = screens(f);
    let first = screens.first()?;
    let count = screens.len();
    let lately = screens.iter().filter(|s| s.at > f.now - 7 * DAY).count();
    let severity = match count {
        _ if lately >= 3 => Severity::Critical,
        1 => Severity::Warning,
        _ => Severity::Serious,
    };
    let title = match count {
        1 => format!("A blue screen on {}", day(first.at)),
        n => format!("{n} blue screens since {}", day(first.at)),
    };
    let suspects = suspects(f, &screens);
    let detail = match &suspects[..] {
        [] if count == 1 => {
            "One alone often has no lasting cause. If another one follows, there is more to go by."
                .to_owned()
        }
        [] => "There are too few clues to say what causes them.".into(),
        [top, rest @ ..] => {
            let others: Vec<&str> = rest.iter().take(2).map(|s| s.who.as_str()).collect();
            let also = match others.is_empty() {
                true => String::new(),
                false => format!(" Less likely, but possible: {}.", join(&others)),
            };
            let point = if top.points >= LIKELY { "The clues point to" } else { "It could be" };
            format!("{point} {}.{also}", top.who)
        }
    };
    let mut out = Finding::new("blue-screens", Area::Stability, severity, title, detail);
    for s in screens.iter().rev().take(10) {
        let when = LocalTime::from_filetime(s.at).map(|t| t.short()).unwrap_or_default();
        let name = known::stop_name(s.code);
        out = out.evidence(
            when,
            match &s.blame {
                Blame::Driver { file, maker, .. } if maker.is_empty() => format!("{name}, {file}"),
                Blame::Driver { file, maker, .. } => format!("{name}, {file} ({maker})"),
                Blame::Windows => format!("{name}, in Windows itself"),
                Blame::Unknown => match known::stop_code(s.code) {
                    Some(c) => format!("{name}: {}", known::stop_meaning(c.kind)),
                    None => name,
                },
            },
        );
    }
    if let Some(top) = suspects.first() {
        out.clues.clone_from(&top.clues);
        out.steps.clone_from(&top.steps);
        out.fixes.clone_from(&top.fixes);
    } else {
        out = out
            .step("Install the updates of Windows, and the newest driver of the graphics card.")
            .step("If another one follows, check again. Several of them have more in common.");
    }
    if f.dumps == Err(Missing::NeedsAdmin) {
        out.steps.insert(
            0,
            "Check again as administrator. Then the crash dumps show which driver was at work."
                .into(),
        );
        out.fixes.insert(0, Fix::AsAdmin);
    }
    if f.upkeep.as_ref().is_ok_and(|u| !u.keeps_dumps) {
        out.clues.push(
            "Windows is set to save nothing about blue screens, so there is little to go by."
                .into(),
        );
    }
    if let Some(before) = changes_before(f, first.at) {
        out = out.evidence("Shortly before the first", before);
    }
    Some(out)
}

#[cfg(test)]
impl Finding {
    /// For tests of what `blue_screens` says.
    #[track_caller]
    fn complete(self) -> Self {
        self.assert_complete();
        self
    }
}

/// What was new in the three days before trouble began.
pub fn changes_before(f: &Facts, first: i64) -> Option<String> {
    let new = f.happenings.iter().flatten().filter(|h| h.at > first - 3 * DAY && h.at <= first);
    let mut names: Vec<String> = Vec::new();
    for h in new.filter(|h| h.what.is_change() && !h.is_routine()) {
        let name = match &h.what {
            What::DriverInstalled { name, .. } => format!("driver of {name}"),
            What::DriverAdded { name, file } if !of_windows(file) => format!("driver {name}"),
            What::ProgramInstalled { name } => name.clone(),
            What::UpdateInstalled { title } if !title.contains("Store app") => title.clone(),
            _ => continue,
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    (!names.is_empty()).then(|| join_some(&names, 4))
}

/// Whether the processor has what Intel made against the wear.
pub enum Microcode {
    NotAffected,
    Missing,
    Older,
    Latest,
    Unknown,
}

pub fn microcode(f: &Facts) -> Microcode {
    if !known::wears_out(&f.machine.cpu.name) {
        return Microcode::NotAffected;
    }
    match f.machine.cpu.microcode {
        None => Microcode::Unknown,
        Some(n) if n < INTEL_FIX => Microcode::Missing,
        Some(n) if n < INTEL_LATEST => Microcode::Older,
        Some(_) => Microcode::Latest,
    }
}

#[cfg(test)]
mod tests {
    use super::super::facts::File;
    use super::super::facts::testing::*;
    use super::*;
    use crate::sys::dump::testing::module;

    fn screen(code: u32) -> What {
        What::BlueScreen { code, params: [0; 4], dump: format!("{code:x}.dmp") }
    }

    fn crash(program: &str, code: u32, path: &str) -> What {
        What::AppCrash { program: program.into(), module: String::new(), code, path: path.into() }
    }

    /// A PC with a 14700K and fast memory, five blue screens with four codes, and
    /// four programs that broke off.
    fn shaky() -> Facts {
        let mut f = healthy();
        f.machine.cpu.name = "Intel(R) Core(TM) i7-14700K".into();
        f.machine.cpu.microcode = Some(0x12F);
        for m in &mut f.machine.hardware.modules {
            m.speed = 6000;
        }
        f.dumps = Err(Missing::NeedsAdmin);
        for (days, code) in [(40, 0x139), (26, 0xD1), (19, 0x133), (15, 0x139), (7, 0x7E)] {
            f = f.happened(days, screen(code));
        }
        for program in ["dwm.exe", "tar.exe", "MsMpEng.exe", "python.exe"] {
            f = f.happened(1, crash(program, 0xC000_0005, r"C:\x.exe"));
        }
        f
    }

    #[test]
    fn many_codes_and_strange_crashes_point_to_the_hardware() {
        let found = blue_screens(&shaky()).unwrap().complete();
        assert_eq!(found.severity, Severity::Serious);
        assert!(found.title.starts_with("5 blue screens since "), "{}", found.title);
        assert!(found.detail.starts_with("The clues point to the memory or the processor."));
        let clues = found.clues.join("\n");
        for part in [
            "5 blue screens have 4 different codes",
            "tar.exe",
            "6000 MT/s",
            "up to 5600",
            "only prevents the wear",
        ] {
            assert!(clues.contains(part), "{part} is missing in {clues}");
        }
        assert_eq!(found.fixes[0], Fix::AsAdmin, "the dumps would tell more");
        assert!(found.steps.iter().any(|s| s.contains("XMP")));
        assert!(!found.steps.iter().any(|s| s.contains("newest BIOS")), "it has the fix");
        assert_eq!(found.evidence.len(), 5);
        assert!(found.evidence[0].value.contains("SYSTEM_THREAD"), "the last one first");
    }

    #[test]
    fn without_the_fix_the_bios_comes_first() {
        let mut f = shaky();
        f.machine.cpu.microcode = Some(0x11D);
        let found = blue_screens(&f).unwrap().complete();
        assert!(found.clues.join("\n").contains("is not installed"));
        assert!(found.steps.iter().any(|s| s.contains("newest BIOS for the Contoso B760 PRO")));
        assert!(matches!(microcode(&f), Microcode::Missing));
    }

    /// A PC whose dumps all have the same driver in them.
    fn driven() -> Facts {
        let mut f = healthy();
        let path = r"c:\windows\system32\drivers\nvlddmkm.sys";
        let file = File {
            company: "NVIDIA Corporation".into(),
            ..signed("Microsoft Windows Hardware Compatibility Publisher")
        };
        f.files.0.insert(path.into(), file);
        f.files.0.insert(
            r"c:\windows\system32\drivers\ntoskrnl.exe".into(),
            signed("Microsoft Windows"),
        );
        let modules = vec![module("ntoskrnl.exe", 0x10_0000), module("nvlddmkm.sys", 0x20_0000)];
        let mut dumps = HashMap::new();
        for (days, code) in [(9, 0xD1), (6, 0x133), (3, 0x3B)] {
            let dump = Dump {
                code,
                modules: modules.clone(),
                stack: vec![0x10_0010, 0x20_0010],
                ..Dump::default()
            };
            dumps.insert(format!("{code:x}.dmp"), dump);
            f = f.happened(days, screen(code));
        }
        f.dumps = Ok(dumps);
        f
    }

    #[test]
    fn the_same_driver_again_is_the_first_suspect() {
        // Windows' own folder may be spelled differently on the PC that runs this.
        let mut f = driven();
        let real = module("nvlddmkm.sys", 0).file().to_lowercase();
        let kernel = module("ntoskrnl.exe", 0).file().to_lowercase();
        f.files.0.insert(real, f.files.0[r"c:\windows\system32\drivers\nvlddmkm.sys"].clone());
        f.files.0.insert(kernel, signed("Microsoft Windows"));
        let found = blue_screens(&f).unwrap().complete();
        assert!(
            found.detail.contains("the driver nvlddmkm.sys from NVIDIA Corporation"),
            "{}",
            found.detail
        );
        assert!(found.clues[0].contains("3 of 3 crash dumps"), "{:?}", found.clues);
        assert!(found.evidence[0].value.contains("nvlddmkm.sys (NVIDIA Corporation)"));
        assert!(!found.fixes.contains(&Fix::AsAdmin));

        let f = f.happened(
            11,
            What::DriverInstalled { name: "NVIDIA, version 32.0.16".into(), device: String::new() },
        );
        let found = blue_screens(&f).unwrap().complete();
        assert!(
            found.clues.iter().any(|c| c.contains("right before the first one")),
            "{:?}",
            found.clues
        );
        let before = found.evidence.last().unwrap();
        assert!(before.label.contains("before") && before.value.contains("NVIDIA"), "{before:?}");
    }

    /// Drivers of two days before the first blue screen, and a log that begins so many days ago.
    fn renewed(oldest: i64) -> Facts {
        let new = |name: &str| What::DriverInstalled { name: name.into(), device: String::new() };
        let mut f = healthy()
            .happened(oldest, What::Started)
            .happened(12, new("Contoso Networks, version 7"))
            .happened(12, new("Contoso Networks, version 7"));
        f.dumps = Err(Missing::NeedsAdmin);
        for (days, code) in [(10, 0xD1), (8, 0x139), (5, 0xD1), (2, 0x133)] {
            f = f.happened(days, screen(code));
        }
        f
    }

    #[test]
    fn what_was_new_when_it_began_is_suspected_before_the_dumps_are_read() {
        let found = blue_screens(&renewed(40)).unwrap().complete();
        assert!(found.detail.starts_with("It could be a driver that was new then."), "{found:?}");
        assert!(found.detail.contains("possible: the memory or the processor"), "{found:?}");
        assert_eq!(found.clues.len(), 1);
        assert!(found.clues[0].contains("(Contoso Networks, version 7)"), "once");
        assert_eq!(found.fixes[0], Fix::AsAdmin, "that still tells the most");
        // Right after Windows was installed, every driver is new.
        let fresh = blue_screens(&renewed(20)).unwrap().complete();
        assert!(!fresh.detail.contains("new then"), "{}", fresh.detail);
        // A dump that names a driver knows better.
        let mut f = driven();
        f = f.happened(40, What::Started).happened(
            10,
            What::DriverInstalled { name: "Other, version 1".into(), device: String::new() },
        );
        assert!(!blue_screens(&f).unwrap().complete().detail.contains("new then"));
    }

    #[test]
    fn only_the_drive_windows_is_on_can_stop_it() {
        let with = |number| {
            let bad = What::Drive { drive: number, trouble: Trouble::BadBlock };
            let mut f = healthy().happened(3, screen(0xD1)).happened(2, bad.clone());
            f.drives[0].letters = system_drive();
            blue_screens(&f.happened(1, bad)).unwrap().complete().detail
        };
        assert!(with(Some(0)).contains("the drive Windows is on"));
        assert!(with(None).contains("the drive Windows is on"), "could be any of them");
        assert!(!with(Some(1)).contains("the drive Windows is on"));
    }

    #[test]
    fn one_alone_is_no_reason_to_worry() {
        let found = blue_screens(&healthy().happened(20, screen(0xD1))).unwrap().complete();
        assert_eq!(found.severity, Severity::Warning);
        assert!(found.title.starts_with("A blue screen on "));
        assert!(found.detail.starts_with("One alone"), "{}", found.detail);
        assert!(found.clues.is_empty());
        assert_eq!(found.steps.len(), 2, "but there is always something to do");
        assert_eq!(blue_screens(&healthy()), None);
    }

    #[test]
    fn fast_memory_alone_accuses_nobody() {
        let mut f = healthy().happened(20, screen(0xD1));
        for m in &mut f.machine.hardware.modules {
            m.speed = 6000;
        }
        f.machine.cpu.name = "Intel(R) Core(TM) i7-14700K".into();
        f.machine.cpu.microcode = Some(0x12F);
        assert!(
            blue_screens(&f).unwrap().complete().clues.is_empty(),
            "both are true for PCs that run well"
        );
    }

    #[test]
    fn three_in_a_week_are_critical() {
        let f = healthy().happened(1, screen(1)).happened(2, screen(1)).happened(3, screen(1));
        assert_eq!(blue_screens(&f).unwrap().complete().severity, Severity::Critical);
    }

    #[test]
    fn graphics_drives_and_power_have_their_own_codes() {
        let top = |f: Facts| blue_screens(&f).unwrap().complete().detail;
        let twice = |code| healthy().happened(5, screen(code)).happened(9, screen(code));
        assert!(top(twice(0x116)).contains("the graphics card or its driver"));
        assert!(top(twice(0x7A)).contains("the drive Windows is on"));
        assert!(top(twice(0x9F)).contains("does not wake up properly"));
        let f = healthy().happened(5, screen(0x124)).happened(
            5,
            What::HardwareError { fatal: true, part: Part::Processor, core: "8".into() },
        );
        assert!(top(f).contains("The clues point to the processor."));
    }

    #[test]
    fn crashes_of_programs_somebody_is_writing_do_not_count() {
        let f = healthy()
            .happened(1, crash("a.exe", 0xC000_0005, r"C:\code\target\debug\a.exe"))
            .happened(1, crash("b.exe", 0xC000_0409, r"C:\Program Files\b.exe"))
            .happened(1, crash("c.exe", 0xC000_0005, r"C:\Program Files\c.exe"))
            .happened(1, crash("C.EXE", 0xC000_0005, r"C:\Program Files\c.exe"));
        assert_eq!(strangers(&f, 30), ["c.exe"]);
    }
}
