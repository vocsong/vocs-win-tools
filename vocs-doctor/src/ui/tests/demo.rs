//! A made-up PC with some trouble, for tests and pictures.

use crate::model::changes::Change;
use crate::model::checks;
use crate::model::checkup::CheckUp;
use crate::model::cleanup::{Large, Other, Row, Seen};
use crate::model::doctor::{Doctor, Wake};
use crate::model::facts::testing::{GB, ago, healthy, now, signed};
use crate::model::facts::{Facts, File};
use crate::model::fix::{Action, Fix, Page, Trial};
use crate::model::happenings::{Trouble, What};
use crate::model::trial::connection::{Connection, Hop, Server, Web};
use crate::model::trial::drive::DriveTest;
use crate::model::trial::memory::Memory;
use crate::model::trial::processor::{Processor, Thread};
use crate::model::trial::{End, Running, Verdict};
use crate::sys::autostart::{Entry, Source};
use crate::sys::cpu::Logical;
use crate::sys::devices::{Device, Driver};
use crate::sys::drives::{Drive, Health, Volume};
use crate::sys::dump::Dump;
use crate::sys::dump::testing::module;
use crate::sys::power::{Plan, SAVER};
use crate::sys::space::{Kind, Place};
use crate::sys::spots::Spot;
use crate::sys::sweep::Measured;
use crate::sys::{DAY, Missing};
use crate::ui::cleanup::CleanUp;
use crate::ui::dialogs::Dialog;
use crate::ui::trials::Trials;
use std::collections::HashMap;
use std::time::Duration;

const HOUR: i64 = DAY / 24;

/// Blue screens since a new driver, a hard disk that wears out, and what else people have.
pub fn facts() -> Facts {
    let mut f = blue_screens(healthy());
    let app = |program: &str, code: u32| What::AppCrash {
        program: program.into(),
        module: "ntdll.dll".into(),
        code,
        path: format!(r"C:\Program Files\Contoso\{program}"),
    };
    let update = |title: &str| What::UpdateInstalled { title: title.into() };
    let program = |name: &str| What::ProgramInstalled { name: name.into() };
    for (days, hours, what) in [
        (41, 3, update("2026-11 Cumulative Update for Windows 11")),
        (33, 5, program("Contoso Writer")),
        (27, 2, app("writer.exe", 0xC000_0005)),
        (26, 1, app("writer.exe", 0xC000_0005)),
        (20, 7, program("Fabrikam Player")),
        (13, 4, update("2026-12 Cumulative Update for Windows 11")),
        (13, 3, What::ShutDown),
        (13, 2, What::Started),
        (6, 6, What::AppHang { program: "player.exe".into() }),
        (4, 1, app("writer.exe", 0xC000_0005)),
        (3, 2, What::Drive { drive: Some(1), trouble: Trouble::BadBlock }),
        (1, 9, What::Drive { drive: Some(1), trouble: Trouble::BadBlock }),
        (1, 8, What::PowerLoss { button: false }),
    ] {
        f = f.happened(days, what.clone());
        let last =
            f.happenings.as_mut().unwrap().iter_mut().find(|h| h.what == what && h.at == ago(days));
        last.expect("it was just added").at -= hours * HOUR;
    }
    f.happenings.as_mut().unwrap().sort_by_key(|h| h.at);
    f.machine.elevated = true;
    f.drives.push(Drive {
        model: "Contoso HDD 4TB".into(),
        firmware: "0001".into(),
        bus: "SATA",
        solid_state: Some(false),
        bytes: 4_000_787_030_016,
        letters: "D:".into(),
        index: 1,
        health: Health {
            temperature: Some(38),
            hours: Some(31_200),
            replaced: Some(24),
            waiting: Some(8),
            cable_errors: Some(0),
            ..Health::default()
        },
    });
    f.volumes[0].free = 61 * GB;
    f.volumes.push(Volume {
        letter: "D:".into(),
        label: "Photos".into(),
        file_system: "NTFS".into(),
        total: 3725 * GB,
        free: 1210 * GB,
    });
    f.verdicts = Ok(vec![("Contoso SSD 1TB".into(), 0), ("Contoso HDD 4TB".into(), 0)]);
    let place = |name, path: &str, kind, gb: u64| Place {
        name,
        path: path.into(),
        kind,
        bytes: gb * GB,
        partly: false,
    };
    f.space = vec![
        place("Downloads", r"C:\Users\sam\Downloads", Kind::Yours, 48),
        place("Temporary files", r"C:\Users\sam\AppData\Local\Temp", Kind::Safe, 21),
        place("Recycle Bin", r"C:\$Recycle.Bin", Kind::Safe, 9),
    ];
    f.devices.as_mut().unwrap().push(Device {
        id: r"PCI\VEN_1217&DEV_8621\4&2A".into(),
        name: "PCI Device".into(),
        problem: Some(28),
        hardware_ids: vec![r"PCI\VEN_1217&DEV_8621".into()],
        ..Device::default()
    });
    for m in &mut f.machine.hardware.modules {
        (m.speed, m.rated) = (4800, 6000);
    }
    for name in ["Contoso Chat", "Fabrikam Player", "Tailspin Cloud", "Woodgrove Launcher"] {
        let exe = format!(r"C:\Program Files\{name}\{}.exe", name.replace(' ', ""));
        f.files.0.insert(exe.to_lowercase(), signed(name.split(' ').next().unwrap()));
        f.autostart.as_mut().unwrap().push(Entry {
            name: name.into(),
            command: exe.clone(),
            exe: Some(exe.into()),
            source: Source::RunUser,
            id: name.into(),
            enabled: true,
            at_start: true,
            ..Entry::default()
        });
    }
    f.upkeep.as_mut().unwrap().restart = vec!["an update is waiting to be finished"];
    f.memory_integrity = Ok(false);
    let name = "Power saver".into();
    f.power.as_mut().unwrap().plan = Plan { id: SAVER.into(), name, most_speed: Some(100) };
    f.machine.cpu.efficient_cores = 4;
    f.machine.cpu.logical = (0..16)
        .map(|i| Logical {
            core: if i < 12 { i / 2 } else { i - 6 },
            efficient: i >= 12,
            number: i as u8,
            ..Logical::default()
        })
        .collect();
    f
}

fn blue_screens(mut f: Facts) -> Facts {
    let driver = module("cwifi7.sys", 0x20_0000);
    let windows = module("ntoskrnl.exe", 0x10_0000);
    let maker = File {
        company: "Contoso Networks".into(),
        ..signed("Microsoft Windows Hardware Compatibility Publisher")
    };
    f.files.0.insert(driver.file().to_lowercase(), maker);
    f.files.0.insert(windows.file().to_lowercase(), signed("Microsoft Windows"));
    f.devices.as_mut().unwrap().push(Device {
        id: r"PCI\VEN_14C3&DEV_7925\3".into(),
        name: "Contoso Wi-Fi 7".into(),
        class: "Net".into(),
        driver: Some(Driver {
            provider: "Contoso Networks".into(),
            version: "7.1.0.44".into(),
            date: ago(30),
            ..Driver::default()
        }),
        ..Device::default()
    });
    f = f.happened(
        12,
        What::DriverInstalled {
            name: "Contoso Networks, version 7.1.0.44".into(),
            device: r"PCI\VEN_14C3&DEV_7925\3".into(),
        },
    );
    let mut dumps = HashMap::new();
    for (days, code) in [(11, 0xD1), (8, 0x139), (5, 0xD1), (2, 0x133)] {
        let name = format!("122{days}26-9000-01.dmp");
        let dump = Dump {
            code,
            modules: vec![windows.clone(), driver.clone()],
            stack: vec![0x10_0010, 0x20_0010],
            ..Dump::default()
        };
        dumps.insert(name.clone(), dump);
        f = f.happened(days, What::BlueScreen { code, params: [0; 4], dump: name });
    }
    f.dumps = Ok(dumps);
    f
}

/// The same PC, seen without administrator rights.
pub fn without_admin() -> Facts {
    let mut f = facts();
    f.machine.elevated = false;
    f.dumps = Err(Missing::NeedsAdmin);
    f.exclusions = Err(Missing::NeedsAdmin);
    f.encryption = Err(Missing::NeedsAdmin);
    f
}

pub fn check_up(f: &Facts) -> CheckUp {
    let changes = [Change { at: ago(9), action: Action::Trim(true), undone: false }];
    CheckUp::new(f, checks::run(f), Duration::from_millis(4200), &changes)
}

/// The check-up of a week ago, before some of it began and with something that is gone since.
fn before() -> CheckUp {
    let mut f = facts();
    f.doors.old_file_sharing = true;
    f.drives.truncate(1);
    CheckUp { at: now() - 7 * DAY, ..check_up(&f) }
}

pub fn doctor(f: &Facts, wake: Wake) -> Doctor {
    let mut last = check_up(f);
    last.compare(&before());
    let doctor = Doctor::still(last, wake);
    let good = "All good. The internet answers in 9 ms, and nothing got lost.";
    doctor.finished(Trial::Connection, Verdict::Good(good.into()));
    doctor
}

fn hop(address: &str, typical: f32, lost: &[usize]) -> Hop {
    let answer = |i: usize| typical * (1.0 + 0.25 * ((i * 7 % 5) as f32 - 2.0) / 2.0);
    let knocks = (0..20).map(|i| (!lost.contains(&i)).then(|| answer(i))).collect();
    Hop { address: address.into(), knocks }
}

pub fn connection() -> Connection {
    let server = |name: &str, address: &str, typical: f32, own| Server {
        address: address.into(),
        name: name.into(),
        asked: 5,
        times: vec![typical; 5],
        own,
    };
    Connection {
        router: Some(hop("192.168.0.1", 0.7, &[])),
        internet: vec![hop("1.1.1.1", 24.0, &[4, 11, 12]), hop("8.8.8.8", 27.0, &[2, 3, 15])],
        servers: vec![
            server("Your router", "192.168.0.1", 31.0, true),
            server("Cloudflare", "1.1.1.1", 24.0, false),
            server("Quad9", "9.9.9.9", 28.0, false),
        ],
        web: Some(Web::Fine(96.0)),
        clock: Some(0.4),
        done: 1.0,
        finished: true,
        ..Connection::default()
    }
}

pub fn memory() -> Memory {
    Memory {
        bytes: 22 * GB,
        total: 32 * GB,
        rounds: 2,
        pattern: "Addresses".into(),
        seconds: 214.0,
        planned: 600.0,
        ..Memory::default()
    }
}

pub fn processor(wrong: bool) -> Processor {
    let thread = |i: u16| Thread {
        core: if i < 12 { i / 2 } else { i - 6 },
        efficient: i >= 12,
        right: 4120 + u64::from(i) * 37,
        wrong: u64::from(wrong && i == 5) * 3,
    };
    Processor {
        name: "Intel(R) Core(TM) i5-13400".into(),
        seconds: 95.0,
        planned: 600.0,
        threads: (0..16).map(thread).collect(),
        alone: Some(6),
    }
}

pub fn drive() -> DriveTest {
    DriveTest {
        letter: "C:".into(),
        model: "Contoso SSD 1TB".into(),
        solid_state: Some(true),
        bus: "NVMe".into(),
        step: "Looking for small pieces".into(),
        done: 1.0,
        write: 5.1e9,
        read: 6.8e9,
        answer: 0.06,
        worst_answer: 0.21,
        finished: true,
        ..DriveTest::default()
    }
}

/// What there is to clean up on the made-up PC. Edge is open, and nobody can look into one place.
pub fn seen() -> Seen {
    const MB: u64 = 1 << 20;
    let size = |spot: Spot| match spot {
        Spot::Temporary => 21 * GB,
        Spot::Updates => 6 * GB,
        Spot::Graphics => 3 * GB,
        Spot::Chrome => 1300 * MB,
        Spot::Edge => 900 * MB,
        Spot::Crashes => 420 * MB,
        Spot::Npm => 7 * GB,
        Spot::NuGet => 4 * GB,
        Spot::RecycleBin => 9 * GB,
        Spot::WindowsCrashes => 2 * GB,
        _ => 0,
    };
    let row = |spot: Spot| {
        let (bytes, hidden) = (size(spot), spot == Spot::WindowsTemporary);
        let measured = Measured { bytes, hidden, ..Measured::default() };
        Row { spot, size: Some(measured), so_far: bytes, here: bytes, busy: spot == Spot::Edge }
    };
    let file = |path: &str, mb: u64, days: i64| {
        let (path, bytes) = (format!(r"C:\Users\sam\{path}"), mb * MB);
        Large { path, bytes, size: bytes, at: ago(days) }
    };
    let films = (1..=9).map(|i| file(&format!(r"Videos\Holiday {i}.mp4"), 1900 - i * 100, 400));
    let mut files = vec![
        file(r"Downloads\windows-11.iso", 6300, 210),
        file(r"Documents\Virtual machines\test.vhdx", 4100, 95),
    ];
    files.extend(films);
    Seen {
        rows: Spot::ALL.map(row).into(),
        files: Some(files),
        others: vec![
            Other {
                name: "Hibernation",
                bytes: 13 * GB,
                how: "Holds what is open while the PC is off".into(),
                fix: Fix::settings("powersleep"),
            },
            Other {
                name: "Disks of Docker",
                bytes: 11 * GB,
                how: "\"docker system prune\" removes what no container uses".into(),
                fix: Fix::Open(Page::Folder(r"C:\no\such\folder".into())),
            },
        ],
        volume: Some(Volume {
            letter: "C:".into(),
            label: "Windows".into(),
            file_system: "NTFS".into(),
            total: 931 * GB,
            free: 61 * GB,
        }),
        done: true,
    }
}

/// The page Clean up in one of its states.
pub fn cleanup(which: &str) -> CleanUp {
    let mut seen = seen();
    match which {
        "looking" => {
            for row in seen.rows.iter_mut().skip(9) {
                (row.size, row.so_far) = (None, 0);
            }
            (seen.rows[0].size, seen.rows[0].so_far) = (None, 14 * GB);
            (seen.files, seen.others, seen.done) = (None, Vec::new(), false);
        }
        "clean" => {
            for row in &mut seen.rows {
                (row.size, row.so_far) = (Some(Measured::default()), 0);
            }
            (seen.files, seen.others) = (Some(Vec::new()), Vec::new());
        }
        _ => {}
    }
    CleanUp::given(seen)
}

/// A dialog in one of its stages.
pub fn dialog(which: &str) -> Dialog {
    let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    match which {
        "question" => Dialog::ask(Action::Startup {
            source: Source::RunMachine,
            id: "Woodgrove Launcher".into(),
            name: "Woodgrove Launcher".into(),
            enabled: false,
        }),
        "running" => {
            let lines =
                ["> Dism.exe /Online /Cleanup-Image /ScanHealth", "[=======      37.4%          ]"];
            Dialog::running(Action::CheckWindows, &lines).0
        }
        "over" => {
            let output = "> Dism.exe /Online /Cleanup-Image /ScanHealth\n\
                 No component store corruption detected.\n\
                 The operation completed successfully.\n\
                 > sfc.exe /verifyonly\n\
                 Windows Resource Protection did not find any integrity violations.";
            Dialog::over(
                Action::CheckWindows,
                Ok("The files of Windows were checked".into()),
                lines(output),
            )
        }
        _ => panic!("{which} is no dialog"),
    }
}

/// Which of the tests runs in a picture.
pub fn trials(which: &str) -> Trials {
    match which {
        "connection" => {
            let done = Running::still(connection(), Some(End::Complete));
            Trials::given(Some(done), None, None, None)
        }
        "memory" => Trials::given(None, Some(Running::still(memory(), None)), None, None),
        "processor" => {
            Trials::given(None, None, Some(Running::still(processor(false), None)), None)
        }
        "wrong" => {
            let done = Running::still(processor(true), Some(End::Stopped));
            Trials::given(None, None, Some(done), None)
        }
        "drive" => {
            let done = Running::still(drive(), Some(End::Complete));
            Trials::given(None, None, None, Some(done))
        }
        _ => Trials::default(),
    }
}
