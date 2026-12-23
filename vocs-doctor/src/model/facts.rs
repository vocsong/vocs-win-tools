//! Everything that is known about this PC during one check-up. The checks only see this, so a test
//! can make up any PC it likes.

use super::happenings::{Happening, What};
use crate::sys::autostart::Entry;
use crate::sys::conns::Conn;
use crate::sys::devices::Device;
use crate::sys::displays::Display;
use crate::sys::drives::{Drive, Volume};
use crate::sys::dump::Dump;
use crate::sys::hooks::Hook;
use crate::sys::load::Load;
use crate::sys::machine::Machine;
use crate::sys::net::Net;
use crate::sys::power::Power;
use crate::sys::programs::Program;
use crate::sys::security::{Antivirus, Defender, Doors, Encryption, Firewall, SecureBoot, Threat};
use crate::sys::services::Service;
use crate::sys::signature::Signature;
use crate::sys::space::Place;
use crate::sys::upkeep::Upkeep;
use crate::sys::{DAY, Got, Missing};
use std::collections::HashMap;

/// Who made a file.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub signature: Signature,
    pub company: String,
    pub description: String,
    /// FILETIME of when it came to this PC.
    pub created: i64,
}

impl File {
    /// Made by Microsoft, and unchanged since.
    pub fn of_microsoft(&self) -> bool {
        matches!(&self.signature, Signature::Signed(who) if who.contains("Microsoft"))
    }

    pub fn is_signed(&self) -> bool {
        matches!(self.signature, Signature::Signed(_))
    }

    /// The best name there is for its maker.
    pub fn maker(&self) -> &str {
        match &self.signature {
            Signature::Signed(who) if !who.contains("Microsoft") || self.company.is_empty() => who,
            _ => &self.company,
        }
    }
}

/// Files by their full path in small letters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files(pub HashMap<String, File>);

impl Files {
    pub fn get(&self, path: &str) -> Option<&File> {
        self.0.get(&path.to_lowercase())
    }
}

#[derive(Clone, Debug)]
pub struct Facts {
    /// FILETIME of this check-up.
    pub now: i64,
    pub machine: Machine,
    /// The oldest first.
    pub happenings: Got<Vec<Happening>>,
    pub starts: Got<Vec<Happening>>,
    /// By file name.
    pub dumps: Got<HashMap<String, Dump>>,
    pub devices: Got<Vec<Device>>,
    pub drives: Vec<Drive>,
    pub volumes: Vec<Volume>,
    /// Model and state of each drive as Windows sees it. 0 is healthy.
    pub verdicts: Got<Vec<(String, u64)>>,
    pub space: Vec<Place>,
    pub net: Got<Net>,
    pub conns: Vec<Conn>,
    pub services: Got<Vec<Service>>,
    pub programs: Vec<Program>,
    pub autostart: Got<Vec<Entry>>,
    pub hooks: Vec<Hook>,
    pub wmi_hooks: Got<Vec<Hook>>,
    pub files: Files,
    pub antivirus: Got<Vec<Antivirus>>,
    pub defender: Got<Defender>,
    pub threats: Got<Vec<Threat>>,
    pub exclusions: Got<Vec<String>>,
    pub firewall: Got<Firewall>,
    pub other_firewalls: Got<Vec<Antivirus>>,
    pub encryption: Got<Encryption>,
    pub secure_boot: SecureBoot,
    pub tpm: Option<u32>,
    pub memory_integrity: Got<bool>,
    pub doors: Doors,
    pub roots: Got<Vec<String>>,
    pub power: Got<Power>,
    pub displays: Vec<Display>,
    pub load: Got<Load>,
    pub upkeep: Got<Upkeep>,
}

impl Facts {
    /// Before anybody has looked.
    pub fn nothing(now: i64) -> Self {
        const NOT: Missing = Missing::NotRead;
        Self {
            now,
            machine: Machine::default(),
            happenings: Err(NOT),
            starts: Err(NOT),
            dumps: Err(NOT),
            devices: Err(NOT),
            drives: Vec::new(),
            volumes: Vec::new(),
            verdicts: Err(NOT),
            space: Vec::new(),
            net: Err(NOT),
            conns: Vec::new(),
            services: Err(NOT),
            programs: Vec::new(),
            autostart: Err(NOT),
            hooks: Vec::new(),
            wmi_hooks: Err(NOT),
            files: Files::default(),
            antivirus: Err(NOT),
            defender: Err(NOT),
            threats: Err(NOT),
            exclusions: Err(NOT),
            firewall: Err(NOT),
            other_firewalls: Err(NOT),
            encryption: Err(NOT),
            secure_boot: SecureBoot::default(),
            tpm: None,
            memory_integrity: Err(NOT),
            doors: Doors::default(),
            roots: Err(NOT),
            power: Err(NOT),
            displays: Vec::new(),
            load: Err(NOT),
            upkeep: Err(NOT),
        }
    }

    /// What happened in the last `days`, the oldest first. Empty if the event log is unknown, so
    /// ask for that first.
    pub fn lately(&self, days: i64) -> impl DoubleEndedIterator<Item = &Happening> + Clone {
        let from = self.now - days * DAY;
        self.happenings.iter().flatten().filter(move |h| h.at >= from)
    }

    /// How many of the last `days` have something that `wanted` says yes to.
    pub fn count(&self, days: i64, wanted: impl Fn(&What) -> bool) -> usize {
        self.lately(days).filter(|h| wanted(&h.what)).count()
    }

    pub fn drive_of(&self, letter: &str) -> Option<&Drive> {
        self.drives.iter().find(|d| d.holds(letter))
    }

    /// `MSI PRO B760-P WIFI`, or the name of the whole PC for a ready-made one.
    pub fn board(&self) -> String {
        let h = &self.machine.hardware;
        // Makers of laptops and office PCs name the PC and keep the drivers there.
        let (maker, model) = if self.machine.laptop || h.board.is_empty() {
            (&h.maker, &h.model)
        } else {
            (&h.board_maker, &h.board)
        };
        let maker = maker.split([' ', ',']).next().unwrap_or("");
        if model.to_lowercase().starts_with(&maker.to_lowercase()) {
            model.clone()
        } else {
            format!("{maker} {model}").trim().to_owned()
        }
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;
    use crate::sys::autostart::Source;
    use crate::sys::cpu::Cpu;
    use crate::sys::devices::Driver;
    use crate::sys::drives::Health;
    use crate::sys::filetime_of;
    use crate::sys::load::{Memory, Process};
    use crate::sys::machine::Windows;
    use crate::sys::net::{Adapter, Medium};
    use crate::sys::power::{BALANCED, Plan};
    use crate::sys::services::StartType;
    use crate::sys::smbios::{Hardware, MemoryModule};

    pub const GB: u64 = 1 << 30;

    /// Noon on 23 December 2026 in UTC.
    pub fn now() -> i64 {
        filetime_of(2026, 12, 23, 12 * 3600)
    }

    pub fn ago(days: i64) -> i64 {
        now() - days * DAY
    }

    pub fn signed(who: &str) -> File {
        File {
            signature: Signature::Signed(who.into()),
            company: who.into(),
            description: String::new(),
            created: ago(300),
        }
    }

    pub fn unsigned() -> File {
        File { signature: Signature::Unsigned, company: String::new(), ..signed("") }
    }

    /// A tidy desktop PC with nothing wrong. Every reading is there, so that a check that finds
    /// something, or cannot look, is at fault.
    pub fn healthy() -> Facts {
        let module = |slot: &str| MemoryModule {
            slot: slot.into(),
            bytes: 16 * GB,
            kind: "DDR5",
            speed: 4800,
            rated: 5600,
            maker: "Contoso".into(),
            part: "CT16G56C46U5".into(),
        };
        let device = |name: &str, class: &str, provider: &str| Device {
            id: format!(r"PCI\VEN_10DE&DEV_{}", name.len()),
            name: name.into(),
            class: class.into(),
            link: (class == "Display").then_some(crate::sys::devices::Link {
                lanes: 16,
                most_lanes: 16,
                generation: 4,
                best_generation: 4,
            }),
            driver: Some(Driver {
                provider: provider.into(),
                version: "32.0.15.1".into(),
                date: ago(60),
                ..Driver::default()
            }),
            ..Device::default()
        };
        let process = |pid, name: &str, path: &str| Process {
            pid,
            name: name.into(),
            path: Some(path.into()),
            memory: GB / 4,
            cpu: 0.5,
        };
        let service = |name: &str, kernel| Service {
            name: name.into(),
            display: name.into(),
            running: true,
            start: StartType::Automatic,
            command: if kernel {
                format!(r"C:\Windows\System32\drivers\{name}.sys")
            } else {
                r"C:\Windows\System32\svchost.exe -k x".into()
            },
            kernel,
            ..Service::default()
        };
        let onedrive = r"C:\Program Files\Microsoft OneDrive\OneDrive.exe";
        let files = [
            (onedrive, signed("Microsoft Corporation")),
            (r"C:\Windows\System32\svchost.exe", signed("Microsoft Windows")),
            (r"C:\Windows\System32\drivers\ntfs.sys", signed("Microsoft Windows")),
            (r"C:\Windows\explorer.exe", signed("Microsoft Windows")),
        ];
        Facts {
            machine: Machine {
                hardware: Hardware {
                    maker: "Contoso Ltd.".into(),
                    model: "Tower 5".into(),
                    board_maker: "Contoso Ltd.".into(),
                    board: "B760 PRO".into(),
                    bios: "F10".into(),
                    bios_date: ago(400),
                    modules: vec![module("A2"), module("B2")],
                    slots: 4,
                    ..Hardware::default()
                },
                cpu: Cpu {
                    name: "Intel(R) Core(TM) i5-13400".into(),
                    vendor: "GenuineIntel".into(),
                    microcode: Some(0x3A),
                    cores: 10,
                    ..Cpu::default()
                },
                windows: Windows {
                    name: "Windows 11 Pro".into(),
                    version: "25H2".into(),
                    build: 26_200,
                    revision: 7000,
                    edition: "Professional".into(),
                    installed: ago(300),
                    ..Windows::default()
                },
                memory: 32 * GB,
                booted: ago(2),
                ..Machine::default()
            },
            happenings: Ok(vec![
                Happening { at: ago(2) - 60, what: What::ShutDown },
                Happening { at: ago(2), what: What::Started },
            ]),
            starts: Ok(vec![Happening { at: ago(2), what: What::BootTook(18_000) }]),
            dumps: Ok(HashMap::new()),
            devices: Ok(vec![
                device("Contoso GPU", "Display", "NVIDIA"),
                device("Contoso network card", "Net", "Intel"),
            ]),
            drives: vec![Drive {
                model: "Contoso SSD 1TB".into(),
                firmware: "1.0".into(),
                bus: "NVMe",
                solid_state: Some(true),
                bytes: 1_000_204_886_016,
                letters: "C:".into(),
                health: Health {
                    temperature: Some(41),
                    worn: Some(4),
                    spare: Some(100),
                    least_spare: Some(10),
                    errors: Some(0),
                    hours: Some(4000),
                    ..Health::default()
                },
                ..Drive::default()
            }],
            volumes: vec![Volume {
                letter: "C:".into(),
                file_system: "NTFS".into(),
                total: 930 * GB,
                free: 500 * GB,
                ..Volume::default()
            }],
            verdicts: Ok(vec![("Contoso SSD 1TB".into(), 0)]),
            net: Ok(Net {
                adapters: vec![Adapter {
                    name: "Ethernet".into(),
                    description: "Contoso network card".into(),
                    medium: Medium::Cable,
                    hardware: true,
                    up: true,
                    link_bps: 1_000_000_000,
                    packets: 5_000_000,
                    errors: 0,
                    ips: vec!["192.168.0.20".parse().unwrap()],
                    gateways: vec!["192.168.0.1".parse().unwrap()],
                    dns: vec!["192.168.0.1".parse().unwrap()],
                }],
                internet: true,
                ..Net::default()
            }),
            services: Ok(vec![service("EventLog", false), service("ntfs", true)]),
            programs: vec![Program {
                name: "Contoso Writer".into(),
                publisher: "Contoso".into(),
                installed: ago(200),
                ..Program::default()
            }],
            autostart: Ok(vec![Entry {
                name: "OneDrive".into(),
                command: format!("\"{onedrive}\" /background"),
                exe: Some(onedrive.into()),
                source: Source::RunUser,
                id: "OneDrive".into(),
                enabled: true,
                at_start: true,
                ..Entry::default()
            }]),
            wmi_hooks: Ok(Vec::new()),
            files: Files(files.map(|(path, file)| (path.to_lowercase(), file)).into()),
            antivirus: Ok(vec![Antivirus {
                name: "Windows Defender".into(),
                on: true,
                up_to_date: true,
            }]),
            defender: Ok(Defender {
                mode: "Normal".into(),
                enabled: true,
                real_time: true,
                tamper_protection: true,
                signatures_age: 0,
                quick_scan_age: Some(1),
                full_scan_age: Some(100),
            }),
            threats: Ok(Vec::new()),
            exclusions: Ok(Vec::new()),
            firewall: Ok(Firewall { domain: true, private: true, public: true, off_here: false }),
            other_firewalls: Ok(Vec::new()),
            encryption: Ok(Encryption::On),
            secure_boot: SecureBoot { on: Some(true), certificates: Some("Updated".into()) },
            tpm: Some(2),
            memory_integrity: Ok(true),
            doors: Doors {
                uac: true,
                smart_screen: true,
                remote_desktop_secure: true,
                blocks_bad_drivers: Some(true),
                ..Doors::default()
            },
            roots: Ok(Vec::new()),
            power: Ok(Power {
                plan: Plan { id: BALANCED.into(), name: "Balanced".into(), most_speed: Some(100) },
                ..Power::default()
            }),
            displays: vec![Display {
                name: "Contoso 27".into(),
                width: 2560,
                height: 1440,
                hertz: 144,
                best_hertz: 144,
            }],
            load: Ok(Load {
                cpu: 6.0,
                memory: Memory {
                    total: 32 * GB,
                    available: 20 * GB,
                    commit: 14 * GB,
                    commit_limit: 40 * GB,
                },
                processes: vec![
                    process(100, "explorer.exe", r"C:\Windows\explorer.exe"),
                    process(200, "svchost.exe", r"C:\Windows\System32\svchost.exe"),
                ],
                speed_limit: Some(100.0),
            }),
            upkeep: Ok(Upkeep {
                last_update: ago(12),
                genuine: Some(true),
                restore_points: true,
                keeps_dumps: true,
                trim: true,
                ..Upkeep::default()
            }),
            ..Facts::nothing(now())
        }
    }

    impl Facts {
        /// Something happened, so many days ago.
        pub fn happened(mut self, days: i64, what: What) -> Self {
            let all = self.happenings.as_mut().expect("the event log is known");
            all.push(Happening { at: ago(days), what });
            all.sort_by_key(|h| h.at);
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn boards_have_one_name() {
        let mut f = healthy();
        assert_eq!(f.board(), "Contoso B760 PRO");
        f.machine.hardware.board = "Contoso X1".into();
        assert_eq!(f.board(), "Contoso X1", "not twice");
        f.machine.laptop = true;
        assert_eq!(f.board(), "Contoso Tower 5", "drivers of a laptop are listed under its name");
    }

    #[test]
    fn only_what_happened_lately_counts() {
        let f = healthy()
            .happened(3, What::LowMemory)
            .happened(9, What::LowMemory)
            .happened(40, What::LowMemory);
        let low = |w: &What| *w == What::LowMemory;
        assert_eq!((f.count(7, low), f.count(30, low), f.count(60, low)), (1, 2, 3));
    }

    #[test]
    fn makers_of_files() {
        assert!(signed("Microsoft Windows").of_microsoft());
        // Drivers of others carry a signature of Microsoft, but the name of their maker.
        let driver = File {
            company: "NVIDIA Corporation".into(),
            ..signed("Microsoft Windows Hardware Compatibility Publisher")
        };
        assert_eq!(driver.maker(), "NVIDIA Corporation");
        assert_eq!(signed("Contoso").maker(), "Contoso");
        assert!(!unsigned().is_signed());
    }
}
