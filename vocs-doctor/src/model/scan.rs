//! Reads everything at the same time, and says how far it is.

use super::checks::{self, Checked};
use super::facts::{Facts, File, Files};
use super::happenings;
use crate::sys::{
    self, DAY, Got, Missing, autostart, conns::ConnReader, devices, displays, drives, dump, hooks,
    load, machine::Machine, net::Net, power, programs, security, services, signature, space,
    upkeep, version, windows_folder, wmi,
};
use std::collections::{HashMap, HashSet};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

/// How far back it looks.
pub const DAYS: u32 = 60;
/// For questions that other programs answer.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long it watches what the PC is busy with.
const WATCH: Duration = Duration::from_secs(3);

/// Puts what was read into its place.
type Put = Box<dyn FnOnce(&mut Facts) + Send>;

/// What is read, and what to call it meanwhile.
type Reader = (&'static str, fn() -> Put);

const READERS: [Reader; 27] = [
    ("this PC", || {
        let machine = Machine::read();
        Box::new(|f| f.machine = machine)
    }),
    ("the event log", || {
        let read = happenings::read(DAYS);
        Box::new(|f| f.happenings = read)
    }),
    ("the last starts", || {
        let read = happenings::read_starts(DAYS);
        Box::new(|f| f.starts = read)
    }),
    ("crash dumps", || {
        let read = dumps();
        Box::new(|f| f.dumps = read)
    }),
    ("devices", || {
        let read = devices::list();
        Box::new(|f| f.devices = read)
    }),
    ("drives", || {
        let (drives, volumes) = (drives::list(), drives::volumes());
        Box::new(|f| (f.drives, f.volumes) = (drives, volumes))
    }),
    ("the health of the drives", || {
        let read = verdicts();
        Box::new(|f| f.verdicts = read)
    }),
    ("disk space", || {
        let places = space::places();
        Box::new(|f| f.space = places)
    }),
    ("the network", || {
        let read = Net::read();
        Box::new(|f| f.net = read)
    }),
    ("open connections", || {
        let conns = ConnReader::default().read();
        Box::new(|f| f.conns = conns)
    }),
    ("programs that start by themselves", || {
        let (services, autostart) = (services::list(), autostart::list());
        let files = files_of(&services, &autostart);
        Box::new(|f| {
            (f.services, f.autostart) = (services, autostart);
            f.files.0.extend(files.0);
        })
    }),
    ("installed programs", || {
        let programs = programs::list();
        Box::new(|f| f.programs = programs)
    }),
    ("hidden places to start from", || {
        let (hooks, wmi) = (hooks::list(), hooks::wmi_consumers(PATIENCE));
        Box::new(|f| (f.hooks, f.wmi_hooks) = (hooks, wmi))
    }),
    ("the antivirus", || {
        let read = security::antivirus(PATIENCE);
        Box::new(|f| f.antivirus = read)
    }),
    ("Windows' own antivirus", || {
        let read = security::defender(PATIENCE);
        Box::new(|f| f.defender = read)
    }),
    ("what the antivirus found", || {
        let (threats, left_out) = (security::threats(PATIENCE), security::exclusions(PATIENCE));
        Box::new(|f| (f.threats, f.exclusions) = (threats, left_out))
    }),
    ("the firewall", || {
        let (own, others) = (security::firewall(), security::other_firewalls(PATIENCE));
        Box::new(|f| (f.firewall, f.other_firewalls) = (own, others))
    }),
    ("encryption", || {
        let read = security::encryption(&sys::system_drive());
        Box::new(|f| f.encryption = read)
    }),
    ("Secure Boot", || {
        let (boot, tpm) = (security::secure_boot(), security::tpm());
        Box::new(move |f| (f.secure_boot, f.tpm) = (boot, tpm))
    }),
    ("memory integrity", || {
        let read = security::memory_integrity(PATIENCE);
        Box::new(|f| f.memory_integrity = read)
    }),
    ("open doors", || {
        let doors = security::doors();
        Box::new(|f| f.doors = doors)
    }),
    ("certificates", || {
        let read = security::added_roots();
        Box::new(|f| f.roots = read)
    }),
    ("power", || {
        let read = power::read();
        Box::new(|f| f.power = read)
    }),
    ("screens", || {
        let displays = displays::list();
        Box::new(|f| f.displays = displays)
    }),
    ("what the PC is busy with", || {
        let mut read = load::watch(WATCH);
        if let Ok(load) = &mut read {
            leave_out_this(load);
        }
        let files = suspicious_processes(&read);
        Box::new(|f| {
            f.load = read;
            f.files.0.extend(files.0);
        })
    }),
    ("updates", || {
        let read = upkeep::read();
        Box::new(|f| f.upkeep = read)
    }),
    // The first question of a thread to WMI is slow. This keeps the others from waiting for it.
    ("Windows Management", || {
        let _ = wmi::read("root/cimv2", "Win32_OperatingSystem", ["Caption"], PATIENCE);
        Box::new(|_| {})
    }),
];

/// What is still being read, for somebody who waits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: usize,
    pub all: usize,
    /// The ones that take the longest are left at the end.
    pub waiting_for: Vec<&'static str>,
}

/// How long each reader took, for `vdr bench`.
pub type Times = Vec<(&'static str, Duration)>;

pub fn read(mut tell: impl FnMut(&Progress)) -> (Facts, Times) {
    let mut facts = Facts::nothing(sys::now());
    let mut times = Times::new();
    let mut waiting: Vec<&'static str> = READERS.iter().map(|(name, _)| *name).collect();
    std::thread::scope(|scope| {
        let (send, receive) = mpsc::channel::<(&'static str, Duration, Option<Put>)>();
        for (name, reader) in READERS {
            let send = send.clone();
            scope.spawn(move || {
                sys::com();
                let begin = Instant::now();
                // One reader that fails must not take the others along.
                let put = std::panic::catch_unwind(reader).ok();
                let _ = send.send((name, begin.elapsed(), put));
            });
        }
        drop(send);
        let tell_now = |waiting: &[&'static str], tell: &mut dyn FnMut(&Progress)| {
            tell(&Progress {
                done: READERS.len() - waiting.len(),
                all: READERS.len(),
                waiting_for: waiting.to_vec(),
            });
        };
        tell_now(&waiting, &mut tell);
        for (name, took, put) in receive {
            if let Some(put) = put {
                put(&mut facts);
            }
            times.push((name, took));
            waiting.retain(|w| *w != name);
            tell_now(&waiting, &mut tell);
        }
    });
    let blamed = files_in_dumps(&facts);
    facts.files.0.extend(blamed.0);
    (facts, times)
}

/// What this check-up itself uses says nothing about the PC.
fn leave_out_this(load: &mut load::Load) {
    let me = std::process::id();
    let own: f32 = load.processes.iter().filter(|p| p.pid == me).map(|p| p.cpu).sum();
    load.cpu = (load.cpu - own).max(0.0);
    load.processes.retain(|p| p.pid != me);
}

/// Reads and judges.
pub fn check(tell: impl FnMut(&Progress)) -> (Facts, Vec<Checked>) {
    let (facts, _) = read(tell);
    let checked = checks::run(&facts);
    (facts, checked)
}

/// Small dumps of the last days, by file name.
fn dumps() -> Got<HashMap<String, dump::Dump>> {
    let folder = Path::new(&windows_folder()).join("Minidump");
    if !sys::local::path(&folder) {
        return Err(Missing::Failed("The crash dump folder isn't on a known local disk.".into()));
    }
    if !folder.try_exists()? {
        return Ok(HashMap::new());
    }
    let oldest = sys::now() - DAYS as i64 * DAY;
    let mut out = HashMap::new();
    let mut refused = None;
    for file in std::fs::read_dir(folder)?.flatten() {
        let new = file.metadata().is_ok_and(|m| m.last_write_time() as i64 > oldest);
        let name = file.file_name().to_string_lossy().to_lowercase();
        if !new || !name.ends_with(".dmp") {
            continue;
        }
        match dump::read(&file.path()) {
            Ok(dump) => {
                out.insert(name, dump);
            }
            // One damaged dump does not matter. Not being allowed to read any does.
            Err(Missing::NeedsAdmin) => refused = Some(Missing::NeedsAdmin),
            Err(_) => {}
        }
    }
    match refused {
        Some(why) if out.is_empty() => Err(why),
        _ => Ok(out),
    }
}

/// What Windows thinks of each drive.
fn verdicts() -> Got<Vec<(String, u64)>> {
    let fields = ["FriendlyName", "HealthStatus"];
    let rows = wmi::read("root/Microsoft/Windows/Storage", "MSFT_PhysicalDisk", fields, PATIENCE)?;
    Ok(rows
        .iter()
        .filter_map(|[name, state]| Some((name.text().trim().to_owned(), state.number()?)))
        .collect())
}

fn files_of(services: &Got<Vec<services::Service>>, entries: &Got<Vec<autostart::Entry>>) -> Files {
    let services = services.iter().flatten().filter_map(|s| s.file());
    let entries = entries.iter().flatten().filter_map(|e| e.exe.as_ref());
    look_at(services.chain(entries.map(|p| p.to_string_lossy().into_owned())).collect())
}

/// Drivers that were at work during a crash.
fn files_in_dumps(facts: &Facts) -> Files {
    let dumps = facts.dumps.iter().flat_map(|d| d.values());
    let paths = dumps.flat_map(|d| {
        let addresses = d.address().into_iter().chain(d.stack.iter().copied());
        addresses.filter_map(|a| d.module_at(a)).map(|m| m.file()).collect::<HashSet<_>>()
    });
    look_at(paths.filter(|p| facts.files.get(p).is_none()).collect())
}

/// Programs that run from places where programs do not belong.
fn suspicious_processes(load: &Got<load::Load>) -> Files {
    let paths = load.iter().flat_map(|l| &l.processes).filter_map(|p| p.path.clone());
    look_at(paths.filter(|p| checks::security::is_odd_place(p)).collect())
}

/// Signature and maker of each file. Reading them all is most of the work of a check-up, so several
/// threads share it.
fn look_at(paths: HashSet<String>) -> Files {
    let paths: Vec<String> = paths.into_iter().filter(|p| sys::local::file(Path::new(p))).collect();
    let next = AtomicUsize::new(0);
    let out = Mutex::new(HashMap::with_capacity(paths.len()));
    let signatures = signature::Signatures::default();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2)).min(8);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let about = version::read(path).unwrap_or_default();
                    let file = File {
                        signature: signatures.verify(path),
                        company: about.company.to_string(),
                        description: about.description.to_string(),
                        created: std::fs::metadata(path).map_or(0, |m| m.creation_time() as i64),
                    };
                    out.lock().unwrap().insert(path.to_lowercase(), file);
                }
            });
        }
    });
    Files(out.into_inner().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_all_of_this_pc() {
        let mut seen = Vec::new();
        let (facts, times) = read(|p| seen.push(p.done));
        assert_eq!(times.len(), READERS.len(), "every reader came back: {times:?}");
        assert_eq!((seen.first(), seen.last()), (Some(&0), Some(&READERS.len())));
        // These need no special rights and exist everywhere.
        assert!(facts.happenings.is_ok(), "{:?}", facts.happenings.err());
        assert!(facts.devices.is_ok() && facts.services.is_ok() && facts.autostart.is_ok());
        assert!(facts.load.is_ok() && facts.power.is_ok() && facts.net.is_ok());
        assert!(!facts.drives.is_empty() && !facts.volumes.is_empty());
        assert!(facts.files.0.len() > 100, "{}", facts.files.0.len());
        let own = facts.files.0.values().filter(|f| f.of_microsoft()).count();
        assert!(own * 2 > facts.files.0.len(), "most of it is Windows itself: {own}");
    }

    #[test]
    fn offline_scan_does_not_follow_the_working_directory() {
        // A relative path could resolve on a share. Even an existing file must stay unknown.
        let files = look_at(["Cargo.toml".to_owned()].into());
        assert!(files.0.is_empty());
    }

    #[test]
    fn files_are_only_looked_at_if_they_exist() {
        let real = format!(r"{}\System32\ntdll.dll", windows_folder());
        let files = look_at([real.clone(), r"C:\no\such.exe".to_owned()].into());
        assert_eq!(files.0.len(), 1);
        assert!(files.get(&real.to_uppercase()).unwrap().of_microsoft());
    }
}
