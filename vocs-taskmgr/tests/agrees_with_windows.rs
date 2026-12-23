//! The numbers on screen against the ones Windows publishes itself, over the same seconds.
//!
//! A wrong unit or a shifted field is wrong every time. A PC under load is only now and then too
//! jumpy to compare, so one good window out of a few is enough.

use std::collections::HashMap;
use std::time::Duration;
use taskmgr::model::sampler::{Sampler, Slow};
use taskmgr::model::snapshot::Snapshot;
use taskmgr::sys::cpu::CpuTopology;
use taskmgr::sys::pdh::{Counter, Pdh};

const WINDOW: Duration = Duration::from_secs(3);
const TRIES: usize = 4;
const PAGE: f64 = 4096.0;
const MB: f64 = 1024.0 * 1024.0;
const KB: f64 = 1024.0;

/// Differences up to `slack`, or up to `share` of Windows' number, are only timing.
fn agree(mine: f64, windows: f64, share: f64, slack: f64) -> bool {
    (mine - windows).abs() <= (windows.abs() * share).max(slack)
}

/// Reads the same window with the app's own sampler and with Windows' counters.
struct Both {
    sampler: Sampler,
    windows: Pdh,
}

impl Both {
    fn new() -> Self {
        let topology = CpuTopology::read();
        Self {
            sampler: Sampler::new(&topology),
            windows: Pdh::open().expect("performance counters are available"),
        }
    }

    fn counter(&mut self, path: &str) -> Counter {
        self.windows.add(path).unwrap_or_else(|| panic!("Windows has no counter {path}"))
    }

    fn measure(&mut self) -> Snapshot {
        let first = self.sampler.tick(None, &Slow::default(), None).unwrap().snapshot;
        self.windows.collect();
        std::thread::sleep(WINDOW);
        self.windows.collect();
        self.sampler.tick(Some(&first), &Slow::default(), None).unwrap().snapshot
    }

    fn values(&mut self, counter: Counter) -> HashMap<String, f64> {
        let mut out = HashMap::new();
        self.windows.values(counter, |name, value| {
            out.insert(name, value);
        });
        out
    }
}

/// Runs `attempt` until it has nothing to complain about.
fn eventually(mut attempt: impl FnMut() -> Vec<String>) {
    let mut complaints = Vec::new();
    for _ in 0..TRIES {
        complaints = attempt();
        if complaints.is_empty() {
            return;
        }
    }
    panic!("in {TRIES} windows, the last one with:\n{}", complaints.join("\n"));
}

/// Name, Windows' counters added up, their unit, ours, tolerated share and difference.
type Check = (&'static str, &'static [&'static str], f64, fn(&Snapshot) -> f64, f64, f64);

#[test]
fn the_whole_machine() {
    let checks: &[Check] = &[
        (
            "processor busy %",
            &[r"\Processor Information(_Total)\% Processor Time"],
            1.0,
            |s| s.cpu.total as f64,
            0.0,
            3.0,
        ),
        (
            "in the kernel %",
            &[r"\Processor Information(_Total)\% Privileged Time"],
            1.0,
            |s| s.cpu.kernel as f64,
            0.0,
            2.0,
        ),
        (
            "interrupts %",
            &[
                r"\Processor Information(_Total)\% Interrupt Time",
                r"\Processor Information(_Total)\% DPC Time",
            ],
            1.0,
            |s| s.cpu.interrupt as f64,
            0.0,
            1.0,
        ),
        (
            "context switches",
            &[r"\System\Context Switches/sec"],
            1.0,
            |s| s.cpu.context_switches,
            0.15,
            2_000.0,
        ),
        (
            "system calls",
            &[r"\System\System Calls/sec"],
            1.0,
            |s| s.cpu.system_calls,
            0.15,
            5_000.0,
        ),
        ("page faults", &[r"\Memory\Page Faults/sec"], 1.0, |s| s.memory.faults, 0.15, 2_000.0),
        (
            "read back from disk",
            &[r"\Memory\Pages Input/sec"],
            PAGE,
            |s| s.memory.page_in,
            0.2,
            2.0 * MB,
        ),
        (
            "available memory",
            &[r"\Memory\Available Bytes"],
            1.0,
            |s| s.memory.available as f64,
            0.02,
            200.0 * MB,
        ),
        (
            "committed memory",
            &[r"\Memory\Committed Bytes"],
            1.0,
            |s| s.memory.commit as f64,
            0.02,
            200.0 * MB,
        ),
        (
            "commit limit",
            &[r"\Memory\Commit Limit"],
            1.0,
            |s| s.memory.commit_limit as f64,
            0.001,
            0.0,
        ),
        (
            "disk reads",
            &[r"\PhysicalDisk(_Total)\Disk Read Bytes/sec"],
            1.0,
            |s| s.disk_totals().0,
            0.15,
            2.0 * MB,
        ),
        (
            "disk writes",
            &[r"\PhysicalDisk(_Total)\Disk Write Bytes/sec"],
            1.0,
            |s| s.disk_totals().1,
            0.15,
            2.0 * MB,
        ),
        ("processes", &[r"\System\Processes"], 1.0, |s| s.memory.processes as f64, 0.02, 5.0),
        ("threads", &[r"\System\Threads"], 1.0, |s| s.memory.threads as f64, 0.02, 100.0),
    ];
    let mut both = Both::new();
    let counters: Vec<Vec<Counter>> = checks
        .iter()
        .map(|(_, paths, ..)| paths.iter().map(|p| both.counter(p)).collect())
        .collect();
    eventually(|| {
        let s = both.measure();
        let mut complaints = Vec::new();
        for ((name, _, unit, mine, share, slack), counters) in checks.iter().zip(&counters) {
            let sum: Option<f64> = counters.iter().map(|c| both.windows.value(*c)).sum();
            let windows = sum.unwrap_or_else(|| panic!("no value for {name}")) * unit;
            let mine = mine(&s);
            println!("{name:22} {mine:16.1} here {windows:16.1} by Windows");
            if !agree(mine, windows, *share, *slack) {
                complaints.push(format!("{name}: {mine:.1} here, {windows:.1} by Windows"));
            }
        }
        complaints
    });
}

#[test]
fn every_process() {
    // Name, Windows' counter, its unit, ours, tolerated share and difference.
    let logical = CpuTopology::read().logical.len() as f64;
    type Of = fn(&taskmgr::model::snapshot::Proc) -> f64;
    let checks: [(&str, &str, f64, Of, f64, f64); 7] = [
        ("processor %", "% Processor Time", 1.0 / logical, |p| p.usage.cpu as f64, 0.15, 0.7),
        ("memory", "Working Set - Private", 1.0, |p| p.usage.memory as f64, 0.1, 8.0 * MB),
        ("committed", "Private Bytes", 1.0, |p| p.usage.commit as f64, 0.1, 8.0 * MB),
        ("handles", "Handle Count", 1.0, |p| p.usage.handles as f64, 0.05, 20.0),
        ("threads", "Thread Count", 1.0, |p| p.usage.threads as f64, 0.05, 4.0),
        ("reads", "IO Read Bytes/sec", 1.0, |p| p.usage.read, 0.2, 500.0 * KB),
        ("writes", "IO Write Bytes/sec", 1.0, |p| p.usage.write, 0.2, 500.0 * KB),
    ];
    let mut both = Both::new();
    // Named `chrome:1234`. Windows 10 does not have these.
    if both.windows.add(r"\Process V2(*)\Handle Count").is_none() {
        println!(
            "this Windows cannot tell processes with the same name apart, so nothing to compare"
        );
        return;
    }
    let counters: Vec<Counter> =
        checks.iter().map(|(_, c, ..)| both.counter(&format!(r"\Process V2(*)\{c}"))).collect();
    eventually(|| {
        let s = both.measure();
        let mut complaints = Vec::new();
        for ((name, _, unit, mine, share, slack), counter) in checks.iter().zip(&counters) {
            let (mut right, mut wrong) = (0, Vec::new());
            for (instance, value) in both.values(*counter) {
                let pid = instance.rsplit_once(':').and_then(|(_, pid)| pid.parse().ok());
                let Some(p) = pid.filter(|p| *p != 0).and_then(|pid| s.by_pid(pid)) else {
                    continue;
                };
                let (mine, windows) = (mine(p), value * unit);
                if agree(mine, windows, *share, *slack) {
                    right += 1;
                } else {
                    wrong.push(format!("{instance} {mine:.1} here, {windows:.1} by Windows"));
                }
            }
            println!("{name:12} {right} agree, {} do not", wrong.len());
            // Now and then, Windows has nothing to say about any of them.
            if right + wrong.len() <= 20 {
                complaints.push(format!("{name}: only {right} processes to compare"));
                continue;
            }
            // A few start, end or burst right at the edge of the window.
            if wrong.len() * 50 > right {
                wrong.truncate(5);
                complaints.push(format!("{name}: {right} agree, but {}", wrong.join("; ")));
            }
        }
        complaints
    });
}

#[test]
fn graphics_and_network() {
    let mut both = Both::new();
    let engines = both.windows.add(r"\GPU Engine(*)\Utilization Percentage");
    let received = both.counter(r"\Network Interface(*)\Bytes Received/sec");
    let sent = both.counter(r"\Network Interface(*)\Bytes Sent/sec");
    // Windows puts other brackets into counter names than into the name of the adapter.
    let plain = |name: &str| {
        name.replace(['[', '('], "(").replace([']', ')'], ")").replace(['_', '/', '#'], "_")
    };
    eventually(|| {
        let s = both.measure();
        let mut complaints = Vec::new();
        if let Some(engines) = engines.filter(|_| !s.gpus.is_empty()) {
            // Named `pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D`. The busiest engine speaks for all.
            let mut by_engine: HashMap<String, f64> = HashMap::new();
            for (name, value) in both.values(engines) {
                let engine = name.split_once("_luid_").map_or(name.as_str(), |(_, e)| e);
                *by_engine.entry(engine.to_owned()).or_default() += value;
            }
            let windows = by_engine.values().copied().fold(0.0, f64::max);
            let mine = s.gpu_usage() as f64;
            println!("graphics {mine:.1}% here, {windows:.1}% by Windows");
            if !agree(mine, windows, 0.2, 6.0) {
                complaints.push(format!("graphics: {mine:.1} here, {windows:.1} by Windows"));
            }
        }
        for (what, counter, incoming) in [("received", received, true), ("sent", sent, false)] {
            let windows: HashMap<String, f64> =
                both.values(counter).into_iter().map(|(name, v)| (plain(&name), v)).collect();
            for net in s.nets.iter().filter(|n| n.sample.hardware) {
                let Some(windows) = windows.get(&plain(&net.sample.description)) else { continue };
                let mine = if incoming { net.sample.received } else { net.sample.sent };
                println!("{what} on {}: {mine:.0} here, {windows:.0} by Windows", net.sample.name);
                if !agree(mine, *windows, 0.2, 100.0 * KB) {
                    let name = &net.sample.name;
                    complaints
                        .push(format!("{what} on {name}: {mine:.0} here, {windows:.0} by Windows"));
                }
            }
        }
        complaints
    });
}
