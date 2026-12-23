//! Devices, their drivers and the BIOS.

use super::{Check, Judged, READ_FROM, check, fine, found, known};
use crate::model::facts::Facts;
use crate::model::finding::{Area, Finding, Severity, join_some};
use crate::model::fix::{Action, Fix, Page, Tool};
use crate::model::format::plural;
use crate::model::known::{device_problem, pci_class, vendor};
use crate::sys::devices::Device;
use crate::sys::services::StartType;
use crate::sys::{DAY, plain_date};
use std::path::Path;

const AREA: Area = Area::Drivers;

pub const CHECKS: &[Check] = &[
    check("missing-drivers", AREA, "Devices without a driver", missing),
    check("failing-devices", AREA, "Devices that do not work", failing),
    check("graphics-driver", AREA, "Graphics driver", graphics),
    check("unsigned-drivers", AREA, "Drivers without a signature", signatures),
    check("test-mode", AREA, "Test mode", test_mode),
    check("leftover-drivers", AREA, "Leftovers of removed drivers", leftovers),
    check("bios", AREA, "BIOS", bios),
];

const YEAR: i64 = 365 * DAY;

/// Device Manager says "has no driver" in these ways.
fn lacks_driver(d: &Device) -> bool {
    matches!(d.problem, Some(1 | 3 | 18 | 28))
}

/// Says as much as possible about something that has no name yet.
fn describe(d: &Device) -> String {
    let id = d.hardware_ids.first().unwrap_or(&d.id);
    let kind = pci_class(&d.compatible_ids);
    let maker = vendor(id);
    let vague = d.name.is_empty() || matches!(d.name.as_str(), "PCI Device" | "Unknown device");
    match (maker, kind) {
        (Some(maker), Some(kind)) if vague => format!("{maker}, {kind}"),
        (Some(maker), None) if vague => format!("{maker}, unknown device"),
        (None, Some(kind)) if vague => kind.to_owned(),
        (None, None) if vague => "Unknown device".into(),
        (Some(maker), _) if !d.name.contains(maker) => format!("{} ({maker})", d.name),
        _ => d.name.clone(),
    }
}

/// `PCI\VEN_8086&DEV_7A23`, which is what to search the web for.
fn short_id(d: &Device) -> String {
    let id = d.hardware_ids.first().unwrap_or(&d.id);
    id.split('&').take(2).collect::<Vec<_>>().join("&")
}

fn missing(f: &Facts) -> Judged {
    let devices = known(&f.devices)?;
    let without: Vec<&Device> = devices.iter().filter(|d| lacks_driver(d)).collect();
    if without.is_empty() {
        return fine(format!("All {} have one", plural(devices.len(), "device", "devices")));
    }
    let board = f.board();
    let maker = |d: &&Device| vendor(d.hardware_ids.first().unwrap_or(&d.id));
    // Parts of the motherboard itself, which all come with one package.
    let chipset = without.iter().all(|d| {
        matches!(maker(d), Some("Intel" | "AMD"))
            && !matches!(pci_class(&d.compatible_ids), Some(c) if c.contains("card"))
    });
    let first = maker(&without[0]).unwrap_or_default();
    let title = match without[..] {
        [one] => format!("{} has no driver", describe(one)),
        _ if chipset => format!("{} parts of the {first} chipset have no driver", without.len()),
        _ => format!("{} devices have no driver", without.len()),
    };
    let detail = if chipset {
        "The PC runs without them, but some of its parts do not: sensors, saving power, or \
         functions of the motherboard. Now and then they also cause crashes."
    } else {
        "Windows found them, but does not know how to use them."
    };
    let mut out = Finding::new("missing-drivers", AREA, Severity::Warning, title, detail);
    for d in without.iter().take(14) {
        out = out.evidence(describe(d), short_id(d));
    }
    if chipset {
        out = out
            .step(format!(
                "Open the support page of the {board}, and install the chipset driver from there. \
                 On boards for Intel, also install \"Serial IO\" and \"Management Engine\" if they \
                 are listed."
            ))
            .fix(Fix::search(format!("{board} chipset driver download")));
    } else {
        out = out
            .step(format!("Look for drivers on the support page of the {board}."))
            .step("Search the web for the number of a device to find out what it is.")
            .fix(Fix::search(match without[..] {
                [one] => format!("{} driver", short_id(one)),
                _ => format!("{board} drivers"),
            }));
    }
    found(
        out.step("Windows Update sometimes has them too, under optional updates.")
            .fix(Fix::Do(Action::FindDevices))
            .fix(Fix::Open(Page::Tool(Tool::DeviceManager))),
    )
}

fn failing(f: &Facts) -> Judged {
    let devices = known(&f.devices)?;
    let broken: Vec<(&Device, &str)> = devices
        .iter()
        .filter(|d| !lacks_driver(d))
        .filter_map(|d| Some((d, device_problem(d.problem?)?)))
        .collect();
    if broken.is_empty() {
        let off: Vec<&str> =
            devices.iter().filter(|d| d.problem == Some(22)).map(|d| d.name.as_str()).collect();
        return fine(match off.is_empty() {
            true => "All of them work".to_owned(),
            false => format!("All of them work. Switched off: {}", join_some(&off, 3)),
        });
    }
    let title = match broken[..] {
        [(d, problem)] => format!("{} {problem}", describe(d)),
        _ => format!("{} devices do not work", broken.len()),
    };
    let usb = broken.iter().any(|(d, _)| d.id.starts_with(r"USB\"));
    let detail = if usb && broken.len() == 1 {
        "Windows noticed that something was plugged in, but could not talk to it."
    } else {
        "Windows knows them, but cannot use them."
    };
    let mut out = Finding::new("failing-devices", AREA, Severity::Warning, title, detail);
    for (d, problem) in broken.iter().take(12) {
        let place =
            if d.location.is_empty() { String::new() } else { format!(" ({})", d.location) };
        let mut problem = (*problem).to_owned();
        problem[..1].make_ascii_uppercase();
        out = out.evidence(
            describe(d),
            format!("{problem}{place} (code {})", d.problem.unwrap_or_default()),
        );
    }
    if usb {
        out = out.step(
            "Unplug it and plug it into another port, best one at the back of the PC. Try another \
             cable. If it fails there too, or on another PC, it is broken.",
        );
    }
    found(
        out.step("Restart Windows. Many devices only need a fresh start.")
            .step("Install the newest driver from the maker of the device.")
            .fix(Fix::Open(Page::Tool(Tool::DeviceManager)))
            .fix(Fix::Do(Action::FindDevices)),
    )
}

fn graphics(f: &Facts) -> Judged {
    let devices = known(&f.devices)?;
    let cards: Vec<&Device> = devices.iter().filter(|d| d.class == "Display").collect();
    if let Some(d) = cards.iter().find(|d| d.name.contains("Basic Display"))
        && !f.machine.virtual_machine
    {
        return found(
            Finding::new(
                "graphics-driver",
                AREA,
                Severity::Serious,
                "The graphics card runs with an emergency driver",
                "Everything is slow this way, games do not start, and the picture may not fit the \
                 screen.",
            )
            .evidence("Now", &d.name)
            .step("Install the driver from the maker of the card: NVIDIA, AMD or Intel.")
            .fix(Fix::settings("windowsupdate"))
            .fix(Fix::Open(Page::Tool(Tool::DeviceManager))),
        );
    }
    let mut own: Vec<(&Device, i64)> = cards
        .iter()
        .filter_map(|d| Some((*d, d.driver.as_ref()?)))
        .filter(|(_, driver)| driver.provider != "Microsoft" && driver.date > 0)
        .map(|(d, driver)| (d, driver.date))
        .collect();
    own.sort_by_key(|(_, date)| *date);
    let Some((d, date)) = own.first() else {
        return fine("The one that comes with Windows");
    };
    let age = f.now - date;
    let written = plain_date(*date);
    if age < YEAR {
        let (d, date) = own.last().expect("there is one");
        return fine(format!("{}, from {}", d.name, plain_date(*date)));
    }
    let severity = if age > 3 * YEAR { Severity::Warning } else { Severity::Tip };
    let maker = ["NVIDIA", "AMD", "Intel"]
        .into_iter()
        .find(|m| d.name.contains(m) || d.driver.as_ref().is_some_and(|d| d.provider.contains(m)));
    found(
        Finding::new(
            "graphics-driver",
            AREA,
            severity,
            format!("The graphics driver is from {written}"),
            "Newer ones close security holes, and new games and programs often need them. If all is \
             well, this can wait.",
        )
        .evidence("Graphics card", &d.name)
        .evidence("Version", d.driver.as_ref().map_or("", |d| &d.version))
        .step(format!("Get the newest one from {}.", maker.unwrap_or("the maker of the card")))
        .fix(Fix::search(format!("{} driver download", d.name))),
    )
}

fn signatures(f: &Facts) -> Judged {
    let services = known(&f.services)?;
    let mut bad: Vec<(&str, String, String)> = Vec::new();
    use crate::sys::signature::Signature;
    let mut running = 0;
    let mut examined = 0;
    for s in services.iter().filter(|s| s.kernel && s.running) {
        running += 1;
        let Some(path) = s.file() else { continue };
        let Some(file) = f.files.get(&path) else { continue };
        if matches!(file.signature, Signature::Unreadable) {
            continue;
        }
        examined += 1;
        if matches!(file.signature, Signature::Unsigned | Signature::Untrusted(_)) {
            bad.push((&s.display, path, file.signature.label()));
        }
    }
    if bad.is_empty() {
        if examined != running {
            return Err(crate::model::finding::Outcome::Unknown(format!(
                "Could read {examined} of {running} driver signatures"
            )));
        }
        return fine(format!("All {running} that are running have one"));
    }
    let mut out = Finding::new(
        "unsigned-drivers",
        AREA,
        Severity::Serious,
        match bad.len() {
            1 => format!("The driver {} has no valid signature", bad[0].0),
            n => format!("{n} drivers have no valid signature"),
        },
        "Drivers can do anything on this PC. Without a signature nobody can say who made them, or \
         whether they were changed.",
    );
    for (name, path, why) in &bad {
        out = out.evidence_with(*name, format!("{path}. {why}"), Fix::show(path));
    }
    found(
        out.step("If you know the program it belongs to, install its newest version.")
            .step("If you do not, start a full scan of the antivirus.")
            .fix(Fix::Do(Action::FullScan)),
    )
}

fn test_mode(f: &Facts) -> Judged {
    if !f.machine.windows.test_mode {
        return fine("Off, so Windows only loads drivers that are signed");
    }
    found(
        Finding::new(
            "test-mode",
            AREA,
            Severity::Warning,
            "Windows accepts drivers from anybody",
            "Test mode is on. It is meant for people who write drivers. Malware likes it too, as it \
             can then hide in the heart of Windows.",
        )
        .evidence(READ_FROM, "bcdedit, at testsigning")
        .step(
            "If you do not need it: open Terminal as administrator, enter bcdedit /set testsigning \
             off, and restart Windows.",
        )
        .fix(Fix::search("windows turn off test mode bcdedit testsigning off")),
    )
}

fn leftovers(f: &Facts) -> Judged {
    let services = known(&f.services)?;
    let gone: Vec<(&str, String)> = services
        .iter()
        .filter(|s| s.kernel && !s.running)
        .filter(|s| matches!(s.start, StartType::Boot | StartType::Automatic))
        .filter_map(|s| Some((s.display.as_str(), s.file()?)))
        // Every file that is there was looked at.
        .filter(|(_, path)| Path::new(path).is_absolute() && f.files.get(path).is_none())
        .collect();
    // One or two are on most PCs, and cost nothing but a line in the event log.
    if gone.len() < 3 {
        return fine(match gone.is_empty() {
            true => "None".to_owned(),
            false => format!("Only {}, which does no harm", gone[0].0),
        });
    }
    let mut out = Finding::new(
        "leftover-drivers",
        AREA,
        Severity::Tip,
        format!("{} drivers of removed programs are still registered", gone.len()),
        "Windows looks for them at every start and does not find them. That does no harm.",
    );
    for (name, path) in gone.iter().take(10) {
        out = out.evidence(*name, path);
    }
    found(out.step("If a program among them is one you still use, install it again."))
}

fn bios(f: &Facts) -> Judged {
    let h = &f.machine.hardware;
    if h.bios_date == 0 || f.machine.virtual_machine {
        return fine("It does not say how old it is");
    }
    let written = plain_date(h.bios_date);
    if f.now - h.bios_date < 4 * YEAR {
        return fine(format!("{}, from {written}", h.bios));
    }
    found(
        Finding::new(
            "bios",
            AREA,
            Severity::Tip,
            format!("The BIOS is from {written}"),
            "Makers fix security holes and trouble with memory and drives in newer ones. Older PCs \
             may not get any more.",
        )
        .evidence("Version", &h.bios)
        .evidence("For", f.board())
        .step("See whether the maker has a newer one, and what it says it is for.")
        .step("Update it only when the PC has power for sure. Never switch it off meanwhile.")
        .fix(Fix::search(format!("{} BIOS update", f.board()))),
    )
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::model::facts::testing::*;
    use crate::sys::devices::Driver;
    use crate::sys::services::Service;

    fn unknown(id: &str, class: &str) -> Device {
        Device {
            id: format!(r"{id}\3&11583659"),
            name: "PCI Device".into(),
            problem: Some(28),
            hardware_ids: vec![format!("{id}&SUBSYS_00000000&REV_11")],
            compatible_ids: vec![format!(r"PCI\VEN_8086&CC_{class}")],
            ..Device::default()
        }
    }

    #[test]
    fn a_chipset_without_drivers_is_one_finding() {
        let mut f = healthy();
        f.devices.as_mut().unwrap().extend([
            unknown(r"PCI\VEN_8086&DEV_7A4D", "0C8000"),
            unknown(r"PCI\VEN_8086&DEV_7A23", "0C0500"),
        ]);
        let found = one(&f, "missing-drivers");
        assert_eq!(found.title, "2 parts of the Intel chipset have no driver");
        assert_eq!(found.evidence[0].label, "Intel, serial bus controller of the chipset");
        assert_eq!(found.evidence[0].value, r"PCI\VEN_8086&DEV_7A4D");
        assert!(found.steps[0].contains("Contoso B760 PRO"));
    }

    #[test]
    fn a_single_card_without_a_driver_is_named() {
        let mut f = healthy();
        let mut card = unknown(r"PCI\VEN_10EC&DEV_8125", "020000");
        card.name = "Ethernet Controller".into();
        f.devices.as_mut().unwrap().push(card);
        let found = one(&f, "missing-drivers");
        assert_eq!(found.title, "Ethernet Controller (Realtek) has no driver");
        let search = Fix::search(r"PCI\VEN_10EC&DEV_8125 driver");
        assert!(found.fixes.contains(&search), "{:?}", found.fixes);
    }

    #[test]
    fn devices_that_do_not_work() {
        let mut f = healthy();
        let device = |name: &str, id: &str, problem| Device {
            name: name.into(),
            id: id.into(),
            problem: Some(problem),
            ..Device::default()
        };
        let list = f.devices.as_mut().unwrap();
        list.push(device("Wi-Fi card", r"PCI\X", 22));
        list.push(device("Waiting", r"ACPI\X", 51));
        assert_eq!(nothing(&f, "failing-devices"), "All of them work. Switched off: Wi-Fi card");
        f.devices.as_mut().unwrap().push(device("Unknown USB Device", r"USB\X", 43));
        let found = one(&f, "failing-devices");
        assert_eq!(found.title, "Unknown USB Device reported a problem, so Windows stopped it");
        assert!(found.steps[0].contains("another port"));
    }

    #[test]
    fn old_graphics_drivers() {
        let mut f = healthy();
        let age = |f: &mut Facts, days| {
            f.devices.as_mut().unwrap()[0].driver.as_mut().unwrap().date = ago(days);
        };
        age(&mut f, 360);
        nothing(&f, "graphics-driver");
        age(&mut f, 400);
        assert_eq!(one(&f, "graphics-driver").severity, Severity::Tip);
        age(&mut f, 1200);
        assert_eq!(one(&f, "graphics-driver").severity, Severity::Warning);
        let card = &mut f.devices.as_mut().unwrap()[0];
        card.name = "Microsoft Basic Display Adapter".into();
        card.driver = Some(Driver { provider: "Microsoft".into(), ..Driver::default() });
        assert_eq!(one(&f, "graphics-driver").severity, Severity::Serious);
        f.machine.virtual_machine = true;
        nothing(&f, "graphics-driver");
    }

    #[test]
    fn unreadable_driver_signatures_are_not_valid_signatures() {
        use crate::model::finding::Outcome;
        use crate::sys::signature::Signature;
        let mut f = healthy();
        let path = f.services.as_ref().unwrap()[1].file().unwrap().to_lowercase();
        f.files.0.get_mut(&path).unwrap().signature = Signature::Unreadable;
        assert!(matches!(outcome(&f, "unsigned-drivers"), Outcome::Unknown(_)));
        f.files.0.clear();
        assert!(matches!(outcome(&f, "unsigned-drivers"), Outcome::Unknown(_)));
        f.services.as_mut().unwrap()[1].command.clear();
        assert!(matches!(outcome(&f, "unsigned-drivers"), Outcome::Unknown(_)));
    }

    #[test]
    fn device_problem_codes_are_not_silently_dropped() {
        let mut f = healthy();
        for code in [32, 999] {
            f.devices.as_mut().unwrap()[0].problem = Some(code);
            assert!(one(&f, "failing-devices").evidence[0].value.contains(&code.to_string()));
        }
    }

    #[test]
    fn drivers_nobody_signed() {
        let mut f = healthy();
        let path = r"C:\odd\odd.sys";
        let driver = |running| Service {
            name: "odd".into(),
            display: "Odd".into(),
            kernel: true,
            running,
            start: StartType::Automatic,
            command: format!(r"\??\{path}"),
            ..Service::default()
        };
        f.files.0.insert(path.to_lowercase(), unsigned());
        f.services.as_mut().unwrap().push(driver(true));
        let found = one(&f, "unsigned-drivers");
        assert_eq!(found.title, "The driver Odd has no valid signature");
        assert_eq!(found.evidence[0].fix, Some(Fix::show(path)));
        *f.services.as_mut().unwrap().last_mut().unwrap() = driver(false);
        nothing(&f, "unsigned-drivers");
    }

    #[test]
    fn many_leftovers_are_worth_a_line() {
        let mut f = healthy();
        for i in 0..3 {
            nothing(&f, "leftover-drivers");
            f.services.as_mut().unwrap().push(Service {
                name: format!("old{i}"),
                display: format!("Old {i}"),
                kernel: true,
                start: StartType::Automatic,
                command: format!(r"\??\C:\no such folder\old{i}.sys"),
                ..Service::default()
            });
        }
        assert_eq!(one(&f, "leftover-drivers").severity, Severity::Tip);
    }

    #[test]
    fn test_mode_and_an_old_bios() {
        let mut f = healthy();
        f.machine.windows.test_mode = true;
        assert_eq!(one(&f, "test-mode").severity, Severity::Warning);
        f.machine.hardware.bios_date = ago(5 * 365);
        assert!(one(&f, "bios").title.starts_with("The BIOS is from "));
        f.machine.hardware.bios_date = 0;
        nothing(&f, "bios");
    }
}
