//! What this PC is made of, in the words of a data sheet.

use super::facts::Facts;
use super::finding::join;
use super::format::{bits, bytes, count, duration, plural};
use crate::sys::{TICKS_PER_SEC, plain_date};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    pub rows: Vec<(String, String)>,
}

/// Leaves out what is not known.
fn group(name: &str, rows: Vec<(String, String)>) -> Group {
    let rows = rows.into_iter().filter(|(_, value)| !value.trim().is_empty()).collect();
    Group { name: name.into(), rows }
}

fn row(label: impl Into<String>, value: impl Into<String>) -> (String, String) {
    (label.into(), value.into())
}

pub fn describe(f: &Facts) -> Vec<Group> {
    let m = &f.machine;
    let (h, w) = (&m.hardware, &m.windows);
    let mut out = Vec::new();

    let running = (f.now - m.booted).max(0) as f64 / TICKS_PER_SEC as f64;
    out.push(group(
        "Windows",
        vec![
            row("Version", format!("{} {}", w.name, w.version)),
            row(
                "Build",
                if w.build > 0 { format!("{}.{}", w.build, w.revision) } else { String::new() },
            ),
            row("Installed on", plain_date(w.installed)),
            row("Running for", if m.booted > 0 { duration(running) } else { String::new() }),
        ],
    ));

    let cores = match m.cpu.efficient_cores {
        0 => plural(m.cpu.cores as usize, "core", "cores"),
        e => format!("{} fast and {e} economical cores", m.cpu.cores - e),
    };
    out.push(group(
        "Processor",
        vec![
            row("Name", &m.cpu.name),
            row(
                "Cores",
                if m.cpu.cores > 0 {
                    format!("{cores}, {} threads", m.cpu.logical.len())
                } else {
                    String::new()
                },
            ),
            row("Microcode", m.cpu.microcode.map(|n| format!("0x{n:X}")).unwrap_or_default()),
        ],
    ));

    let mut memory = vec![row("Size", bytes(m.memory))];
    for module in &h.modules {
        let made = format!("{} {}", module.maker, module.part);
        let speed = format!("{} {} at {} MT/s", bytes(module.bytes), module.kind, module.speed);
        memory.push(row(&module.slot, format!("{speed}, {}", made.trim())));
    }
    if h.slots as usize > h.modules.len() {
        memory.push(row("Free slots", (h.slots as usize - h.modules.len()).to_string()));
    }
    out.push(group("Memory", memory));

    let mut graphics = Vec::new();
    for d in f.devices.iter().flatten().filter(|d| d.class == "Display") {
        let driver =
            d.driver.as_ref().map(|d| format!("driver {} from {}", d.version, plain_date(d.date)));
        graphics.push(row(&d.name, driver.unwrap_or_else(|| "no driver".into())));
    }
    for d in &f.displays {
        graphics.push(row(&d.name, format!("{} × {} at {} Hz", d.width, d.height, d.hertz)));
    }
    out.push(group("Graphics and screens", graphics));

    let mut drives = Vec::new();
    for d in &f.drives {
        let kind = match (d.bus, d.solid_state) {
            ("NVMe", _) => "NVMe SSD".to_owned(),
            (bus, Some(true)) => format!("{bus} SSD"),
            (bus, Some(false)) => format!("{bus} hard disk"),
            (bus, None) => bus.to_owned(),
        };
        let mut parts = vec![bytes(d.bytes), kind.trim().to_owned()];
        parts.extend(d.health.worn.map(|w| format!("{w}% worn")));
        parts.extend(d.health.hours.map(|n| format!("{} hours", count(n))));
        if !d.firmware.is_empty() {
            parts.push(format!("firmware {}", d.firmware));
        }
        drives.push(row(d.title(), parts.join(", ")));
    }
    for v in &f.volumes {
        let name = format!("{} {}", v.letter, v.label);
        drives.push(row(
            name.trim(),
            format!("{} of {} free, {}", bytes(v.free), bytes(v.total), v.file_system),
        ));
    }
    out.push(group("Drives", drives));

    let mut network = Vec::new();
    for a in f.net.iter().flat_map(|n| &n.adapters).filter(|a| a.hardware) {
        let state = if a.up { bits(a.link_bps as f64) } else { "not connected".into() };
        network.push(row(&a.name, format!("{}, {state}", a.description)));
    }
    out.push(group("Network", network));

    let power = f.power.as_ref().ok();
    out.push(group(
        "Motherboard",
        vec![
            row(
                "PC",
                join(
                    &[h.maker.as_str(), h.model.as_str()]
                        .into_iter()
                        .filter(|t| !t.is_empty())
                        .collect::<Vec<_>>(),
                )
                .replace(" and ", " "),
            ),
            row("Board", format!("{} {}", h.board_maker, h.board)),
            row(
                "BIOS",
                match plain_date(h.bios_date) {
                    date if date.is_empty() => h.bios.clone(),
                    date => format!("{} from {date}", h.bios),
                },
            ),
            row("Power plan", power.map(|p| p.plan.name.clone()).unwrap_or_default()),
        ],
    ));
    out.retain(|g| !g.rows.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::super::facts::testing::healthy;
    use super::*;

    #[test]
    fn a_data_sheet() {
        let sheet = describe(&healthy());
        let find = |group: &str, label: &str| {
            let g = sheet.iter().find(|g| g.name == group).unwrap_or_else(|| panic!("{group}"));
            g.rows.iter().find(|(l, _)| l == label).map(|(_, v)| v.as_str())
        };
        assert_eq!(find("Windows", "Version"), Some("Windows 11 Pro 25H2"));
        assert_eq!(find("Windows", "Running for"), Some("2 d"));
        assert_eq!(find("Memory", "A2"), Some("16.0 GB DDR5 at 5600 MT/s, Contoso CT16G56C46U5"));
        assert_eq!(find("Memory", "Free slots"), Some("2"));
        assert_eq!(
            find("Drives", "Contoso SSD 1TB (C:)"),
            Some("932 GB, NVMe SSD, 4% worn, 4,000 hours, firmware 1.0")
        );
        assert_eq!(find("Motherboard", "PC"), Some("Contoso Ltd. Tower 5"));
        assert_eq!(find("Network", "Ethernet"), Some("Contoso network card, 1.0 Gbps"));
    }

    #[test]
    fn what_is_not_known_is_left_out() {
        let sheet = describe(&Facts::nothing(1));
        for g in &sheet {
            assert!(g.rows.iter().all(|(_, value)| !value.is_empty()), "{g:?}");
        }
        assert!(!sheet.iter().any(|g| g.name == "Drives"));
    }
}
