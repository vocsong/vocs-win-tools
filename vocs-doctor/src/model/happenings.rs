//! What happened on this PC lately, taken out of the event logs.
//!
//! The numbers and fields of the events come from the definitions that Windows keeps of them, as
//! listed by `Get-WinEvent -ListProvider`, and from the texts in `IoLogMsg.dll` and `netevent.dll`.

use crate::sys::eventlog::{self, Event, Wanted};
use crate::sys::services::driver_file;
use crate::sys::{self, DAY, Got, TICKS_PER_SEC, windows_folder};

#[derive(Clone, Debug, PartialEq)]
pub struct Happening {
    /// FILETIME.
    pub at: i64,
    pub what: What,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Processor,
    Memory,
    /// Cards and drives on the PCI Express bus.
    Bus,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// A place on the drive that cannot be read.
    BadBlock,
    /// The drive expects to fail.
    Forecast,
    /// It gave up on a request.
    Failed,
    /// It had to be asked again, or did not answer and was reset.
    Retried,
    /// The connection to it broke.
    Vanished,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    MissingLog {
        log: &'static str,
        reason: sys::Missing,
    },
    BlueScreen {
        code: u32,
        params: [u64; 4],
        /// File name of what Windows saved about it, or nothing.
        dump: String,
    },
    /// The PC went off without Windows having a say in it.
    PowerLoss {
        button: bool,
    },
    HardwareError {
        fatal: bool,
        part: Part,
        /// Which processor reported it, for telling whether it is always the same.
        core: String,
    },
    AppCrash {
        program: String,
        module: String,
        code: u32,
        path: String,
    },
    AppHang {
        program: String,
    },
    ServiceFailed {
        service: String,
        /// The error it ended with, or 0 if it just vanished.
        code: u32,
        /// It never got as far as running.
        at_start: bool,
    },
    /// The graphics card stopped answering and was started again.
    GraphicsReset,
    Drive {
        /// The number of the drive, if it says so.
        drive: Option<u32>,
        trouble: Trouble,
    },
    DamagedFiles {
        volume: String,
        /// Windows could not put it right by itself.
        for_good: bool,
    },
    DriverNotLoaded {
        driver: String,
    },
    LowMemory,
    Throttled,
    TemporaryProfile,
    NameNotFound,
    PortsUsedUp,
    AddressTaken,
    AdapterReset {
        adapter: String,
    },
    UpdateInstalled {
        title: String,
    },
    UpdateFailed {
        title: String,
        code: u32,
    },
    ProgramInstalled {
        name: String,
    },
    ProgramRemoved {
        name: String,
    },
    DriverInstalled {
        /// `NVIDIA, version 32.0.16.2147`
        name: String,
        device: String,
    },
    /// A program brought a driver of its own.
    DriverAdded {
        name: String,
        file: String,
    },
    Started,
    ShutDown,
    /// How long Windows took to start, in milliseconds.
    BootTook(u32),
}

impl What {
    pub fn is_change(&self) -> bool {
        matches!(
            self,
            Self::UpdateInstalled { .. }
                | Self::ProgramInstalled { .. }
                | Self::ProgramRemoved { .. }
                | Self::DriverInstalled { .. }
                | Self::DriverAdded { .. }
        )
    }
}

/// Events of one log, and who writes them.
type Source = (&'static str, &'static [(&'static str, &'static [u32])]);

const SOURCES: [Source; 4] = [
    (
        "System",
        &[
            ("Microsoft-Windows-WER-SystemErrorReporting", &[1001]),
            ("Microsoft-Windows-Kernel-Power", &[41]),
            ("Microsoft-Windows-WHEA-Logger", &[]),
            ("Service Control Manager", &[7000, 7022, 7023, 7024, 7031, 7034, 7045]),
            ("Display", &[4101]),
            ("disk", &[7, 11, 51, 52, 153, 154, 157]),
            ("storahci", &[129]),
            ("stornvme", &[129]),
            ("Ntfs", &[55, 131]),
            ("Microsoft-Windows-Ntfs", &[55, 131]),
            ("Microsoft-Windows-Kernel-PnP", &[219]),
            ("Microsoft-Windows-Resource-Exhaustion-Detector", &[2004]),
            ("Microsoft-Windows-Kernel-Processor-Power", &[37]),
            ("Microsoft-Windows-DNS-Client", &[1014]),
            ("Tcpip", &[4199, 4227, 4231, 4266]),
            ("Microsoft-Windows-NDIS", &[10400]),
            ("Microsoft-Windows-WindowsUpdateClient", &[19, 20]),
            ("Microsoft-Windows-Kernel-General", &[12, 13]),
        ],
    ),
    (
        "Application",
        &[
            ("Application Error", &[1000]),
            ("Application Hang", &[1002]),
            ("Windows Error Reporting", &[1001]),
            ("MsiInstaller", &[1033, 1034]),
            ("Microsoft-Windows-User Profiles Service", &[1511]),
        ],
    ),
    ("Microsoft-Windows-Kernel-PnP/Configuration", &[("Microsoft-Windows-Kernel-PnP", &[400])]),
    (
        "Microsoft-Windows-Diagnostics-Performance/Operational",
        &[("Microsoft-Windows-Diagnostics-Performance", &[100])],
    ),
];

/// Everything of the last days in one of the logs, the oldest first.
fn read_log(source: &Source, days: u32) -> Got<Vec<Happening>> {
    let wanted: Vec<Wanted> =
        source.1.iter().map(|(provider, ids)| Wanted { provider, ids }).collect();
    collect(days, |receive| eventlog::visit(source.0, &wanted, days, usize::MAX, receive))
}

fn collect(days: u32, fetch: impl FnOnce(&mut dyn FnMut(Event)) -> Got<()>) -> Got<Vec<Happening>> {
    let oldest = sys::now() - days as i64 * DAY;
    let mut out = Vec::new();
    fetch(&mut |event| {
        let at = moment_of(&event);
        if at > oldest
            && let Some(what) = understand(&event)
        {
            out.push(Happening { at, what });
        }
    })?;
    out.reverse();
    out.sort_by_key(|h| h.at);
    out.dedup();
    Ok(out)
}

/// Windows writes a report about a driver that hung again at every start, for months. When it
/// really happened is in the name of the file that belongs to it: `WATCHDOG-20261213-2303.dmp`.
fn moment_of(e: &Event) -> i64 {
    if e.provider != "Windows Error Reporting" {
        return e.at;
    }
    let read = || {
        let name = e.field("AttachedFiles").split(".dmp").next()?;
        let mut parts = name.rsplit('-');
        let (time, date) = (parts.next()?, parts.next()?);
        let number = |text: &str, from: usize, to: usize| text.get(from..to)?.parse::<u16>().ok();
        sys::from_local(
            number(date, 0, 4)?,
            number(date, 4, 6)?,
            number(date, 6, 8)?,
            number(time, 0, 2)?,
            number(time, 2, 4)?,
        )
    };
    read().unwrap_or(e.at)
}

/// The logs that everybody may read.
pub fn read(days: u32) -> Got<Vec<Happening>> {
    read_with(|s| read_log(s, days))
}

fn read_with(fetch: impl Fn(&Source) -> Got<Vec<Happening>> + Sync) -> Got<Vec<Happening>> {
    let mut all = std::thread::scope(|scope| {
        let logs = SOURCES[..3].iter().map(|s| scope.spawn(|| fetch(s)));
        let logs: Vec<_> = logs.collect();
        let mut all = Vec::new();
        let mut system_error = None;
        for (source, worker) in SOURCES.iter().zip(logs) {
            match worker
                .join()
                .unwrap_or_else(|_| Err(sys::Missing::Failed("Event log reader stopped".into())))
            {
                Ok(more) => all.extend(more),
                Err(reason) if source.0 == "System" => system_error = Some(reason),
                Err(reason) => all.push(Happening {
                    at: sys::now(),
                    what: What::MissingLog { log: source.0, reason },
                }),
            }
        }
        system_error.map_or(Ok(all), Err)
    })?;
    all.sort_by_key(|h| h.at);
    Ok(tidy(all))
}

/// How long the last starts of Windows took. Only administrators may know.
pub fn read_starts(days: u32) -> Got<Vec<Happening>> {
    read_log(&SOURCES[3], days)
}

/// Windows writes down a blue screen twice, and installs a driver once for each of its devices.
fn tidy(all: Vec<Happening>) -> Vec<Happening> {
    const CLOSE: i64 = 10 * 60 * TICKS_PER_SEC;
    let mut out: Vec<Happening> = Vec::with_capacity(all.len());
    for h in all {
        if !matches!(
            h.what,
            What::BlueScreen { .. } | What::DriverInstalled { .. } | What::ProgramInstalled { .. }
        ) {
            out.push(h);
            continue;
        }
        let near = |o: &&mut Happening| h.at - o.at < CLOSE;
        let known = out.iter_mut().rev().take_while(near).any(|o| match (&mut o.what, &h.what) {
            (
                What::BlueScreen { code, dump, .. },
                What::BlueScreen { code: other, dump: file, .. },
            ) if code == other
                && (dump.is_empty() || file.is_empty() || dump.eq_ignore_ascii_case(file)) =>
            {
                if dump.is_empty() {
                    dump.clone_from(file);
                }
                true
            }
            (What::DriverInstalled { name, .. }, What::DriverInstalled { name: other, .. }) => {
                name == other
            }
            (What::ProgramInstalled { name }, What::ProgramInstalled { name: other }) => {
                name == other
            }
            _ => false,
        });
        if !known {
            out.push(h);
        }
    }
    out
}

fn hex(text: &str) -> Option<u64> {
    let text = text.trim();
    u64::from_str_radix(text.strip_prefix("0x").or(text.strip_prefix("0X")).unwrap_or(text), 16)
        .ok()
}

/// `%%1053` or `%%2147500037`
fn error_code(text: &str) -> u32 {
    text.trim_start_matches('%').parse().unwrap_or(0)
}

/// The number in `\Device\Harddisk2\DR2`.
fn drive_number(text: &str) -> Option<u32> {
    let (_, rest) = text.split_once("Harddisk")?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

pub fn understand(e: &Event) -> Option<What> {
    Some(match (e.provider.as_str(), e.id) {
        ("Microsoft-Windows-WER-SystemErrorReporting", 1001) => {
            // `0x0000007e (0xffffffffc0000005, 0xfffff8002e2b3b76, 0x…, 0x…)`
            let (code, rest) = e.nth(0).split_once('(').unwrap_or((e.nth(0), ""));
            let mut numbers = rest.trim_end_matches(')').split(',').map(|n| hex(n).unwrap_or(0));
            What::BlueScreen {
                code: hex(code)? as u32,
                params: std::array::from_fn(|_| numbers.next().unwrap_or(0)),
                dump: e.nth(1).rsplit('\\').next().unwrap_or("").to_owned(),
            }
        }
        ("Microsoft-Windows-Kernel-Power", 41) => {
            let code: u32 = e.field("BugcheckCode").parse().unwrap_or(0);
            if code == 0 {
                let held = e.field("PowerButtonTimestamp");
                return Some(What::PowerLoss { button: !matches!(held, "" | "0") });
            }
            let param = |i| hex(e.field(&format!("BugcheckParameter{i}"))).unwrap_or(0);
            What::BlueScreen {
                code: plain_code(code),
                params: [param(1), param(2), param(3), param(4)],
                dump: String::new(),
            }
        }
        ("Microsoft-Windows-WHEA-Logger", id) => hardware_error(id, e)?,
        ("Service Control Manager", id) => service_event(id, e)?,
        ("Display", 4101) => What::GraphicsReset,
        ("disk", id) => What::Drive {
            drive: drive_number(e.nth(0)),
            trouble: match id {
                7 => Trouble::BadBlock,
                52 => Trouble::Forecast,
                154 => Trouble::Failed,
                11 | 51 | 153 => Trouble::Retried,
                157 => Trouble::Vanished,
                _ => return None,
            },
        },
        ("storahci" | "stornvme", 129) => What::Drive { drive: None, trouble: Trouble::Retried },
        ("Ntfs" | "Microsoft-Windows-Ntfs", id @ (55 | 131)) => {
            let volume = match id {
                55 => e.field("DriveName"),
                _ => e.field("VolumeId"),
            };
            What::DamagedFiles { volume: volume.trim().to_owned(), for_good: id == 131 }
        }
        ("Microsoft-Windows-Kernel-PnP", 219) => What::DriverNotLoaded {
            driver: e.field("FailureName").trim_start_matches(r"\Driver\").to_owned(),
        },
        ("Microsoft-Windows-Kernel-PnP", 400) => driver_installed(e)?,
        ("Microsoft-Windows-Resource-Exhaustion-Detector", 2004) => What::LowMemory,
        ("Microsoft-Windows-Kernel-Processor-Power", 37) => What::Throttled,
        ("Microsoft-Windows-DNS-Client", 1014) => What::NameNotFound,
        ("Tcpip", 4227 | 4231 | 4266) => What::PortsUsedUp,
        ("Tcpip", 4199) => What::AddressTaken,
        ("Microsoft-Windows-NDIS", 10400) => {
            What::AdapterReset { adapter: e.field("AdapterName").to_owned() }
        }
        ("Microsoft-Windows-WindowsUpdateClient", 19) => {
            What::UpdateInstalled { title: update_title(e.field("updateTitle")) }
        }
        ("Microsoft-Windows-WindowsUpdateClient", 20) => What::UpdateFailed {
            title: update_title(e.field("updateTitle")),
            code: hex(e.field("errorCode"))? as u32,
        },
        ("Microsoft-Windows-Kernel-General", 12) => What::Started,
        ("Microsoft-Windows-Kernel-General", 13) => What::ShutDown,
        ("Application Error", 1000) => What::AppCrash {
            program: e.nth(0).to_owned(),
            module: e.nth(3).to_owned(),
            code: hex(e.nth(6)).unwrap_or(0) as u32,
            path: e.nth(10).to_owned(),
        },
        ("Application Hang", 1002) => What::AppHang { program: e.nth(0).to_owned() },
        // Reports about drivers that hung without a blue screen. These two are about graphics.
        ("Windows Error Reporting", 1001) => {
            let hung =
                e.field("EventName") == "LiveKernelEvent" && matches!(e.field("P1"), "141" | "117");
            hung.then_some(What::GraphicsReset)?
        }
        // The fourth value is the result, where 0 is success.
        ("MsiInstaller", 1033) if e.nth(3) == "0" => {
            What::ProgramInstalled { name: e.nth(0).to_owned() }
        }
        ("MsiInstaller", 1034) if e.nth(3) == "0" => {
            What::ProgramRemoved { name: e.nth(0).to_owned() }
        }
        ("Microsoft-Windows-User Profiles Service", 1511) => What::TemporaryProfile,
        ("Microsoft-Windows-Diagnostics-Performance", 100) => {
            What::BootTook(e.field("BootTime").parse().ok()?)
        }
        _ => return None,
    })
}

/// Small dumps mark some codes with a bit, `0x1000007E` for `0x7E`. Others are that large by nature.
pub fn plain_code(code: u32) -> u32 {
    if code >> 28 == 1 { code & 0x0FFF_FFFF } else { code }
}

fn hardware_error(id: u32, e: &Event) -> Option<What> {
    // Number 29 is filed as a warning, but its text says fatal.
    let fatal = match id {
        1 | 16 | 18 | 20 | 22 | 24 | 26 | 29 | 40 | 42 | 44 | 46 | 48 => true,
        2 | 17 | 19 | 21 | 23 | 25 | 27 | 28 | 41 | 43 | 45 | 47 | 49 => false,
        // Notes that nothing is wrong with, such as one at every start.
        _ => return None,
    };
    let part = match id {
        18..=21 | 28 | 29 => Part::Processor,
        22 | 23 | 46..=49 => Part::Memory,
        16 | 17 | 24..=27 | 40..=45 => Part::Bus,
        _ => Part::Unknown,
    };
    Some(What::HardwareError { fatal, part, core: e.field("ApicId").to_owned() })
}

fn service_event(id: u32, e: &Event) -> Option<What> {
    if id == 7045 {
        let file = e.field("ImagePath");
        return e.field("ServiceType").contains("kernel").then(|| What::DriverAdded {
            name: e.field("ServiceName").to_owned(),
            file: driver_file(file, e.field("ServiceName")),
        });
    }
    let failed = |code, at_start| What::ServiceFailed {
        service: e.field("param1").to_owned(),
        code,
        at_start,
    };
    Some(match id {
        7000 => failed(error_code(e.field("param2")), true),
        7022 => failed(1053, true),
        7023 | 7024 => failed(error_code(e.field("param2")), false),
        7031 | 7034 => failed(0, false),
        _ => return None,
    })
}

/// Windows brings most drivers along. Only those of somebody else are a change.
fn driver_installed(e: &Event) -> Option<What> {
    let provider = e.field("DriverProvider");
    if e.field("DriverInbox") == "true" || provider.is_empty() || provider == "Microsoft" {
        return None;
    }
    let version = e.field("DriverVersion");
    Some(What::DriverInstalled {
        name: format!("{provider}, version {version}"),
        device: e.field("DeviceInstanceId").to_owned(),
    })
}

/// Store apps are listed as `9MV0B5HZVK9Z-Microsoft.GamingApp`.
fn update_title(title: &str) -> String {
    match title.split_once('-') {
        Some((id, name))
            if id.len() == 12
                && id.starts_with('9')
                && id.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) =>
        {
            let name = name.rsplit_once('.').map_or(name, |(_, last)| last);
            format!("{name} (Store app)")
        }
        _ => title.to_owned(),
    }
}

impl Happening {
    /// The antivirus is updated several times a day, and brings a driver of its own. That says
    /// nothing about what somebody changed.
    pub fn is_routine(&self) -> bool {
        const OFTEN: [&str; 4] = [
            "Defender",
            "Security Intelligence",
            "Windows Security platform",
            "Malicious Software",
        ];
        match &self.what {
            What::UpdateInstalled { title } => OFTEN.iter().any(|name| title.contains(name)),
            What::DriverAdded { file, .. } => of_windows(file),
            _ => false,
        }
    }
}

/// Belongs to Windows itself.
pub fn of_windows(path: &str) -> bool {
    path.to_lowercase().starts_with(&format!("{}\\", windows_folder().to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::eventlog::testing::event;

    fn what(provider: &str, id: u32, data: &[(&str, &str)]) -> Option<What> {
        understand(&event(provider, id, 1, data))
    }

    #[test]
    fn blue_screens() {
        let text = "0x0000007e (0xffffffffc0000005, 0xfffff8002e2b3b76, 0x3, 0x4)";
        let data = [("param1", text), ("param2", r"C:\WINDOWS\Minidump\121626-17218-01.dmp")];
        let expected = What::BlueScreen {
            code: 0x7E,
            params: [0xffff_ffff_c000_0005, 0xffff_f800_2e2b_3b76, 3, 4],
            dump: "121626-17218-01.dmp".into(),
        };
        assert_eq!(what("Microsoft-Windows-WER-SystemErrorReporting", 1001, &data), Some(expected));
        // The same crash as the kernel saw it: another number, and no file.
        let data = [("BugcheckCode", "268435582"), ("BugcheckParameter1", "0x5")];
        let Some(What::BlueScreen { code, params, dump }) =
            what("Microsoft-Windows-Kernel-Power", 41, &data)
        else {
            panic!()
        };
        assert_eq!((code, params, dump.as_str()), (0x7E, [5, 0, 0, 0], ""));
        assert_eq!(plain_code(0xC000_021A), 0xC000_021A, "large by nature");
    }

    #[test]
    fn losing_power_is_not_a_blue_screen() {
        let of = |held| {
            let data = [("BugcheckCode", "0"), ("PowerButtonTimestamp", held)];
            what("Microsoft-Windows-Kernel-Power", 41, &data)
        };
        assert_eq!(of("0"), Some(What::PowerLoss { button: false }));
        assert_eq!(of("134433216000000000"), Some(What::PowerLoss { button: true }));
    }

    #[test]
    fn hardware_errors_by_part() {
        let of = |id| what("Microsoft-Windows-WHEA-Logger", id, &[("ApicId", "24")]);
        let error = |fatal, part| Some(What::HardwareError { fatal, part, core: "24".into() });
        assert_eq!(of(18), error(true, Part::Processor));
        assert_eq!(of(29), error(true, Part::Processor), "filed as a warning");
        assert_eq!(of(19), error(false, Part::Processor));
        assert_eq!(of(47), error(false, Part::Memory));
        assert_eq!(of(17), error(false, Part::Bus));
        assert_eq!(of(3), None, "a note at every start");
    }

    #[test]
    fn services_and_the_drivers_that_programs_bring() {
        let of = |id, data: &[(&str, &str)]| what("Service Control Manager", id, data);
        let failed =
            |code, at_start| Some(What::ServiceFailed { service: "Steam".into(), code, at_start });
        assert_eq!(of(7000, &[("param1", "Steam"), ("param2", "%%1053")]), failed(1053, true));
        assert_eq!(
            of(7024, &[("param1", "Steam"), ("param2", "%%2147500037")]),
            failed(0x8000_4005, false)
        );
        assert_eq!(of(7031, &[("param1", "Steam"), ("param2", "1")]), failed(0, false));
        let added = [
            ("ServiceName", "FACEIT"),
            ("ImagePath", r"\??\C:\FACEIT.sys"),
            ("ServiceType", "kernel mode driver"),
        ];
        let expected = What::DriverAdded { name: "FACEIT".into(), file: r"C:\FACEIT.sys".into() };
        assert_eq!(of(7045, &added), Some(expected));
        assert_eq!(of(7045, &[("ServiceName", "x"), ("ServiceType", "user mode service")]), None);
    }

    #[test]
    fn drives_and_file_systems() {
        let of = |id| what("disk", id, &[("", r"\Device\Harddisk2\DR2")]);
        assert_eq!(of(7), Some(What::Drive { drive: Some(2), trouble: Trouble::BadBlock }));
        assert_eq!(of(153), Some(What::Drive { drive: Some(2), trouble: Trouble::Retried }));
        let damaged = what("Ntfs", 55, &[("DriveName", "D:")]);
        assert_eq!(damaged, Some(What::DamagedFiles { volume: "D:".into(), for_good: false }));
    }

    #[test]
    fn changes() {
        let title =
            [("updateTitle", "9MV0B5HZVK9Z-Microsoft.GamingApp"), ("errorCode", "0x80073d02")];
        let expected =
            What::UpdateFailed { title: "GamingApp (Store app)".into(), code: 0x8007_3D02 };
        assert_eq!(what("Microsoft-Windows-WindowsUpdateClient", 20, &title), Some(expected));
        assert_eq!(
            update_title("2026-12 Cumulative Update - KB1"),
            "2026-12 Cumulative Update - KB1"
        );

        let driver = |inbox, provider| {
            let data = [
                ("DeviceInstanceId", "PCI\\X"),
                ("DriverVersion", "32.0.16.2147"),
                ("DriverProvider", provider),
                ("DriverInbox", inbox),
            ];
            what("Microsoft-Windows-Kernel-PnP", 400, &data)
        };
        assert!(driver("true", "Intel").is_none() && driver("false", "Microsoft").is_none());
        let installed = driver("false", "NVIDIA").unwrap();
        assert!(installed.is_change());
        assert!(
            matches!(installed, What::DriverInstalled { name, .. } if name == "NVIDIA, version 32.0.16.2147")
        );

        let msi = |id, result| {
            what("MsiInstaller", id, &[("", "Tool"), ("", "1.0"), ("", "1033"), ("", result)])
        };
        assert_eq!(msi(1033, "0"), Some(What::ProgramInstalled { name: "Tool".into() }));
        assert_eq!(msi(1033, "1603"), None, "it did not work");
        assert_eq!(msi(1034, "0"), Some(What::ProgramRemoved { name: "Tool".into() }));
    }

    #[test]
    fn graphics_that_hung_without_a_blue_screen() {
        let of = |name, code| {
            what("Windows Error Reporting", 1001, &[("EventName", name), ("P1", code)])
        };
        assert_eq!(of("LiveKernelEvent", "141"), Some(What::GraphicsReset));
        assert_eq!(of("LiveKernelEvent", "144"), None);
        assert_eq!(of("BEX64", "141"), None);
    }

    #[test]
    fn old_reports_keep_their_real_date() {
        let file =
            r"\\?\C:\WINDOWS\LiveKernelReports\WATCHDOG\WATCHDOG-20260617-0311.dmp \\?\C:\x.xml";
        let e = event("Windows Error Reporting", 1001, 77, &[("AttachedFiles", file)]);
        let at = sys::LocalTime::from_filetime(moment_of(&e)).unwrap();
        assert_eq!((at.year, at.day(), at.clock()), (2026, "17 June".into(), "03:11".into()));
        let without = event("Windows Error Reporting", 1001, 77, &[("AttachedFiles", "x-y.dmp")]);
        assert_eq!(moment_of(&without), 77);
        assert_eq!(moment_of(&event("disk", 7, 5, &[])), 5);
    }

    #[test]
    fn the_antivirus_updating_itself_is_routine() {
        let is = |what| Happening { at: 1, what }.is_routine();
        let update = |title: &str| What::UpdateInstalled { title: title.into() };
        assert!(is(update("Update for Microsoft Defender Antivirus antimalware platform")));
        assert!(!is(update("2026-12 Cumulative Update for Windows 11")));
        let driver = |file: &str| {
            let data =
                [("ServiceName", "x"), ("ImagePath", file), ("ServiceType", "kernel mode driver")];
            what("Service Control Manager", 7045, &data).unwrap()
        };
        assert!(is(driver(r"system32\drivers\wd\KslD.sys")));
        assert!(!is(driver(r"\??\C:\Program Files\FACEIT AC\faceit.sys")));
    }

    #[test]
    fn history_retains_a_crash_behind_twenty_thousand_newer_events() {
        let mut noise = event("Microsoft-Windows-DNS-Client", 1014, 1, &[]);
        noise.at = sys::now();
        let mut crash = event("Microsoft-Windows-Kernel-Power", 41, 1, &[("BugcheckCode", "126")]);
        crash.at = noise.at - DAY;
        let all = collect(30, |receive| {
            std::iter::repeat_n(noise, 20_000).chain([crash]).for_each(receive);
            Ok(())
        })
        .unwrap();
        assert!(matches!(all[0].what, What::BlueScreen { .. }));
    }

    #[test]
    fn history_keeps_separate_dumps_for_the_same_stop_code() {
        let screens: Vec<_> = [0, 4, 8]
            .map(|minute| Happening {
                at: minute * 60 * TICKS_PER_SEC,
                what: What::BlueScreen { code: 126, params: [0; 4], dump: format!("{minute}.dmp") },
            })
            .into();
        assert_eq!(tidy(screens.clone()), screens);
    }

    #[test]
    fn history_retains_system_failures_when_other_logs_are_missing() {
        use crate::model::{checks, facts::testing::healthy, finding::Outcome, timeline};
        let mut f = healthy();
        f.happenings = read_with(|source| match source.0 {
            "System" => Ok(vec![Happening {
                at: f.now,
                what: What::BlueScreen { code: 126, params: [0; 4], dump: "a.dmp".into() },
            }]),
            "Application" => Err(sys::Missing::NeedsAdmin),
            _ => panic!("reader failed"),
        });
        let checked = checks::run(&f);
        let result = |id| &checked.iter().find(|c| c.id == id).unwrap().outcome;
        assert!(matches!(result("blue-screens"), Outcome::Found(_)));
        for id in ["crashes", "hangs", "graphics-resets"] {
            assert_eq!(result(id), &Outcome::NeedsAdmin);
        }
        let marks = timeline::marks(&f, &[]);
        for log in ["Application", "Kernel-PnP"] {
            assert!(marks.iter().any(|m| m.title.contains(log)), "{marks:?}");
        }
    }

    #[test]
    fn one_crash_is_written_down_twice() {
        let screen = |at: i64, code, dump: &str| Happening {
            at: at * TICKS_PER_SEC,
            what: What::BlueScreen { code, params: [0; 4], dump: dump.into() },
        };
        let all = vec![screen(10, 0x7E, ""), screen(20, 0x7E, "a.dmp"), screen(5000, 0x7E, "")];
        let tidy = tidy(all);
        assert_eq!(tidy, [screen(10, 0x7E, "a.dmp"), screen(5000, 0x7E, "")]);
    }

    #[test]
    fn reads_this_pc() {
        let all = read(60).unwrap();
        assert!(all.windows(2).all(|w| w[0].at <= w[1].at), "in order");
        assert!(all.iter().any(|h| h.what == What::Started || h.what.is_change()), "{}", all.len());
    }
}
