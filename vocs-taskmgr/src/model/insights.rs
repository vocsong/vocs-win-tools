//! Turns numbers into plain answers: what is wrong, why it matters and what to do about it.
//!
//! Every check needs a condition to last, so a short burst of work never raises an alarm.

use super::events::{EventKind, EventLog, is_crash};
use super::format::{bytes, duration, exit_code, plural};
use super::history::{History, steady_growth};
use super::snapshot::{Proc, Snapshot, Status, Usage};
use crate::sys::TICKS_PER_SEC;
use crate::sys::memory::percent;
use crate::sys::process::ProcKey;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Info,
    Warning,
    Serious,
    Critical,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Info => "Tip",
            Self::Warning => "Warning",
            Self::Serious => "Serious",
            Self::Critical => "Critical",
        }
    }
}

/// Something the user can do about it with one click.
#[derive(Clone, Debug, PartialEq)]
pub enum Remedy {
    /// End these processes, after showing the list.
    End(Vec<ProcKey>),
    Close(ProcKey),
    /// Jump to the process.
    Show(ProcKey),
    /// Open the process list with this search.
    Search(String),
    /// Open a page of Windows Settings.
    Settings(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Insight {
    /// Stays the same between refreshes, so it can be ignored for good.
    pub id: String,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub remedies: Vec<Remedy>,
}

pub struct Facts<'a> {
    pub now: &'a Snapshot,
    pub history: &'a History,
    pub events: &'a EventLog,
    pub logical: usize,
    /// Logical processors on efficiency cores, for hybrid processors.
    pub efficient: usize,
}

const SHORT: Duration = Duration::from_secs(10);
const MEDIUM: Duration = Duration::from_secs(30);
const LONG: Duration = Duration::from_secs(120);

const GB: u64 = 1 << 30;
const MB: u64 = 1 << 20;

pub fn find(f: &Facts<'_>) -> Vec<Insight> {
    let mut out = Vec::new();
    memory_pressure(f, &mut out);
    commit_pressure(f, &mut out);
    busy_programs(f, &mut out);
    stuck_loops(f, &mut out);
    frozen_apps(f, &mut out);
    busy_disks(f, &mut out);
    drive_health(f, &mut out);
    full_volumes(f, &mut out);
    leaks(f, &mut out);
    leftovers(f, &mut out);
    crash_loops(f, &mut out);
    throttling(f, &mut out);
    interrupts(f, &mut out);
    graphics(f, &mut out);
    out.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.id.cmp(&b.id)));
    out
}

impl Facts<'_> {
    /// Average of a system metric, only once enough time has been recorded.
    fn average(
        &self,
        span: Duration,
        value: impl Fn(&super::history::Point) -> f32,
    ) -> Option<f32> {
        let points: Vec<_> = self.history.recent(span).collect();
        let (first, last) = (points.first()?, points.last()?);
        if last.when - first.when < span.mul_f32(0.8) {
            return None;
        }
        Some(points.iter().map(|p| value(p)).sum::<f32>() / points.len() as f32)
    }

    fn samples_in(&self, span: Duration) -> usize {
        self.history.recent(span).count().max(1)
    }

    fn one_processor(&self) -> f32 {
        100.0 / self.logical.max(1) as f32
    }

    /// Every program by how much it uses, the biggest first. All processes of one count together.
    fn programs(&self, value: impl Fn(&Proc) -> f64) -> Vec<Program<'_>> {
        let mut programs: HashMap<&str, Program<'_>> = HashMap::new();
        for p in self.now.alive().filter(|p| p.key.pid != 0) {
            let of = programs.entry(&p.name).or_insert(Program {
                name: &p.name,
                value: 0.0,
                keys: Vec::new(),
            });
            of.value += value(p);
            of.keys.push(p.key);
        }
        let mut programs: Vec<_> = programs.into_values().filter(|p| p.value > 0.0).collect();
        programs.sort_by(|a, b| b.value.total_cmp(&a.value).then_with(|| a.name.cmp(b.name)));
        programs
    }

    /// The three programs that use the most.
    fn biggest(&self, value: impl Fn(&Usage) -> f64, say: impl Fn(f64) -> String) -> String {
        top_three(&self.programs(|p| value(&p.usage)), say)
    }
}

struct Program<'a> {
    name: &'a str,
    value: f64,
    keys: Vec<ProcKey>,
}

fn top_three(programs: &[Program<'_>], say: impl Fn(f64) -> String) -> String {
    let names: Vec<String> =
        programs.iter().take(3).map(|p| format!("{} ({})", p.name, say(p.value))).collect();
    join(&names)
}

/// `a`, `a and b`, `a, b and c`.
fn join(names: &[String]) -> String {
    match names {
        [] => "nothing in particular".into(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

fn memory_pressure(f: &Facts<'_>, out: &mut Vec<Insight>) {
    let m = &f.now.memory;
    if m.total == 0 {
        return;
    }
    let Some(used) = f.average(SHORT, |p| p.memory) else { return };
    if used < 88.0 {
        return;
    }
    let paging = m.page_in > 20e6;
    out.push(Insight {
        id: "memory".into(),
        severity: match used {
            _ if paging && used >= 94.0 => Severity::Critical,
            94.0.. => Severity::Serious,
            _ => Severity::Warning,
        },
        title: format!("Memory is nearly full: {} left", bytes(m.available)),
        detail: format!(
            "{}The biggest users are {}.",
            if paging {
                "Windows is already moving memory to disk and back, which is what makes everything \
                 feel slow. "
            } else {
                ""
            },
            f.biggest(|u| u.memory as f64, |n| bytes(n as u64))
        ),
        remedies: vec![Remedy::Search("mem>500m".into())],
    });
}

fn commit_pressure(f: &Facts<'_>, out: &mut Vec<Insight>) {
    let m = &f.now.memory;
    let used = m.commit_percent();
    if used < 90.0 {
        return;
    }
    out.push(Insight {
        id: "commit".into(),
        severity: if used >= 97.0 { Severity::Critical } else { Severity::Serious },
        title: format!("Programs may soon fail to get memory ({used:.0}% promised)"),
        detail: format!(
            "Windows has promised {} of the {} it can back with RAM and the page file. At the limit \
             programs crash even if RAM is still free. Close something large, or let Windows manage \
             the page file size.",
            bytes(m.commit),
            bytes(m.commit_limit)
        ),
        remedies: vec![Remedy::Search("commit>1g".into())],
    });
}

/// One program using much of the whole machine.
fn busy_programs(f: &Facts<'_>, out: &mut Vec<Insight>) {
    let Some(total) = f.average(SHORT, |p| p.cpu) else { return };
    if total < 60.0 {
        return;
    }
    let n = f.samples_in(SHORT);
    let programs = f.programs(|p| f.history.average_cpu(p.key, n).unwrap_or(0.0) as f64);
    let Some(Program { name, value, keys }) = programs.first() else { return };
    let title = if *value >= 25.0 {
        format!("{name} is using {value:.0}% of the processor")
    } else {
        format!("The processor is {total:.0}% busy, spread over many programs")
    };
    out.push(Insight {
        id: format!("cpu:{}", name.to_lowercase()),
        severity: if total >= 90.0 { Severity::Serious } else { Severity::Warning },
        title,
        detail: format!(
            "Busiest right now: {}. If this is work you want done but the PC feels slow, set it to \
             efficiency mode{} and everything else goes first.",
            top_three(&programs, |share| format!("{share:.0}%")),
            if f.efficient > 0 { " or keep it on the efficiency cores" } else { "" }
        ),
        remedies: match keys[..] {
            [only] => vec![Remedy::Show(only)],
            _ => vec![Remedy::Search(format!("name:{name}"))],
        },
    });
}

/// One thread spinning flat out is only a few percent on a big processor, so it hides well.
/// Keeps exactly one processor busy and gets nowhere: a loop that never ends. Number crunching
/// also fills a processor, but it needs more memory or files now and then, or shares its work
/// between several processes.
fn stuck_loops(f: &Facts<'_>, out: &mut Vec<Insight>) {
    /// Per second, on average.
    const NO_TRAFFIC: f32 = 4096.0;
    const SAME_MEMORY: f32 = 1024.0 * 1024.0;
    let one = f.one_processor();
    let n = f.samples_in(LONG);
    if f.average(LONG, |p| p.cpu).is_none() || f.logical < 4 {
        return;
    }
    let recent = |p: &Proc| {
        let h = f.history.procs.get(&p.key).filter(|h| h.points.len() >= n)?;
        Some(h.points.iter().rev().take(n))
    };
    let mut busy: HashMap<&str, Vec<&Proc>> = HashMap::new();
    for p in f.now.alive().filter(|p| p.key.pid > 4 && p.status == Status::Running) {
        let Some(points) = recent(p) else { continue };
        let steady = points.filter(|x| x.cpu > one * 0.85 && x.cpu < one * 1.15).count();
        if steady as f32 >= n as f32 * 0.95 {
            busy.entry(&p.name).or_default().push(p);
        }
    }
    for p in busy.into_values().filter(|same| same.len() == 1).flatten() {
        let Some(points) = recent(p) else { continue };
        let (mut least, mut most, mut traffic) = (f32::MAX, 0.0_f32, 0.0);
        for x in points {
            least = least.min(x.memory);
            most = most.max(x.memory);
            traffic += x.disk + x.net;
        }
        if most - least > SAME_MEMORY || traffic / n as f32 > NO_TRAFFIC {
            continue;
        }
        let spent = p.cpu_time as f64 / TICKS_PER_SEC;
        out.push(Insight {
            id: format!("loop:{}", p.name.to_lowercase()),
            severity: Severity::Warning,
            title: format!("{} (PID {}) may be stuck in a loop", p.name, p.key.pid),
            detail: format!(
                "It has kept exactly one processor fully busy for the last {}, without any files, \
                 network or new memory, and has used {} of processor time in total. That is only \
                 {one:.1}% of this PC, so it is easy to miss, but it costs heat, power and \
                 battery.{}",
                duration(LONG.as_secs_f64()),
                duration(spent),
                command_hint(p)
            ),
            remedies: vec![Remedy::Show(p.key), Remedy::End(vec![p.key])],
        });
    }
}

fn command_hint(p: &Proc) -> String {
    let Some(command) = &p.info.cmdline else { return String::new() };
    let short: String = command.chars().take(120).collect();
    let more = if short.len() < command.len() { "…" } else { "" };
    format!(" Command: {short}{more}")
}

fn frozen_apps(f: &Facts<'_>, out: &mut Vec<Insight>) {
    for p in f.now.alive().filter(|p| p.status == Status::NotResponding) {
        let since = f
            .events
            .items
            .iter()
            .rev()
            .find(|e| e.key == p.key && matches!(e.kind, EventKind::Froze))
            .map_or(0.0, |e| (f.now.at - e.at) as f64 / TICKS_PER_SEC);
        if since < 5.0 {
            continue;
        }
        let busy = p.usage.cpu > f.one_processor() * 0.5;
        out.push(Insight {
            id: format!("hung:{}", p.name.to_lowercase()),
            severity: Severity::Serious,
            title: format!("{} has not responded for {}", p.name, duration(since)),
            detail: if busy {
                "It is still working hard, so it may come back if you give it time.".into()
            } else {
                "It is not using the processor, so it is waiting for something. Open its threads in \
                 the details panel to see what."
                    .into()
            },
            remedies: vec![Remedy::Show(p.key), Remedy::Close(p.key), Remedy::End(vec![p.key])],
        });
    }
}

fn busy_disks(f: &Facts<'_>, out: &mut Vec<Insight>) {
    for (i, d) in f.now.disks.iter().enumerate() {
        let of = |value: fn(&super::history::DiskPoint) -> f32| {
            f.average(MEDIUM, |p| p.disks.get(i).map_or(0.0, value))
        };
        let (Some(active), Some(latency)) = (of(|d| d.active), of(|d| d.latency)) else { continue };
        if active < 90.0 && latency < 60.0 {
            continue;
        }
        out.push(Insight {
            id: format!("disk:{}", d.info.index),
            severity: if latency >= 60.0 { Severity::Serious } else { Severity::Warning },
            title: format!("Disk {} {} is the bottleneck", d.info.index, d.info.letters),
            detail: format!(
                "It was busy {active:.0}% of the last {} and takes {latency:.0} ms per request. \
                 Most active: {}.{}",
                duration(MEDIUM.as_secs_f64()),
                f.biggest(Usage::disk, |n| format!("{}/s", bytes(n as u64))),
                if d.info.solid_state == Some(false) {
                    " It is a hard disk, so this is common."
                } else {
                    ""
                }
            ),
            remedies: vec![Remedy::Search("disk>1m".into())],
        });
    }
}

fn drive_health(f: &Facts<'_>, out: &mut Vec<Insight>) {
    for d in &f.now.disks {
        let h = &d.health;
        let mut problems = Vec::new();
        let mut severity = Severity::Warning;
        if let Some(wear) = h.wear_percent.filter(|w| *w >= 90) {
            problems.push(format!("it has used {wear}% of its rated lifetime"));
        }
        let errors = h.media_errors.unwrap_or(0);
        if errors > 0 {
            severity = Severity::Serious;
            problems.push(format!("it has had {errors} read or write errors"));
        }
        // A drive swaps failing blocks for spare ones, so together with errors any loss counts.
        if let Some(spare) = h.spare_percent.filter(|s| *s < 60 || (errors > 0 && *s < 100)) {
            severity = if spare < 20 { Severity::Critical } else { Severity::Serious };
            problems.push(format!("only {spare}% of its spare blocks are left"));
        }
        if let Some(t) = h.temperature.filter(|t| *t >= 72) {
            problems.push(format!("it is {t} °C hot and may slow itself down"));
        }
        if problems.is_empty() {
            continue;
        }
        out.push(Insight {
            id: format!("health:{}", d.info.model),
            severity,
            title: format!("Check drive {} {}", d.info.model, d.info.letters),
            detail: format!(
                "The drive itself says {}.{}",
                join(&problems),
                if severity >= Severity::Serious {
                    " Back up what is on it first, then look for newer firmware from its maker."
                } else {
                    ""
                }
            ),
            remedies: Vec::new(),
        });
    }
}

fn full_volumes(f: &Facts<'_>, out: &mut Vec<Insight>) {
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    for v in f.now.volumes.iter().filter(|v| v.total > 8 * GB) {
        let is_system = v.letter.eq_ignore_ascii_case(&system);
        let low = v.free < 5 * GB || (percent(v.free, v.total) < 5.0 && v.free < 30 * GB);
        if !low {
            continue;
        }
        out.push(Insight {
            id: format!("volume:{}", v.letter),
            severity: match v.free {
                n if n < GB => Severity::Critical,
                n if is_system && n < 5 * GB => Severity::Serious,
                _ => Severity::Warning,
            },
            title: format!("{} has only {} free", v.letter, bytes(v.free)),
            detail: if is_system {
                "Windows needs room here for updates, the page file and temporary files. When it \
                 runs out, programs fail in odd ways."
                    .into()
            } else {
                "Programs that write to this drive will start to fail when it is full.".into()
            },
            remedies: vec![Remedy::Settings("ms-settings:storagesense")],
        });
    }
}

fn leaks(f: &Facts<'_>, out: &mut Vec<Insight>) {
    for p in f.now.alive() {
        let Some(h) = f.history.procs.get(&p.key) else { continue };
        let sizes: Vec<f64> = h.trend.iter().map(|t| t.0 as f64).collect();
        if let Some(g) = steady_growth(&sizes, 200.0 * MB as f64) {
            let per_hour = (g.to - g.from) / g.minutes * 60.0;
            let left = f.now.memory.commit_limit.saturating_sub(f.now.memory.commit) as f64;
            out.push(Insight {
                id: format!("leak:{}", p.name.to_lowercase()),
                severity: if left / per_hour < 4.0 { Severity::Serious } else { Severity::Warning },
                title: format!("{} (PID {}) keeps growing", p.name, p.key.pid),
                detail: format!(
                    "Its memory went from {} to {} in {} and never went down. At this rate it fills \
                     the remaining memory in about {}. This usually means a memory leak; restarting \
                     it helps for a while.",
                    bytes(g.from as u64),
                    bytes(g.to as u64),
                    duration(g.minutes * 60.0),
                    duration(left / per_hour * 3600.0)
                ),
                remedies: vec![Remedy::Show(p.key)],
            });
        }
        let handles: Vec<f64> = h.trend.iter().map(|t| t.1 as f64).collect();
        if let Some(g) = steady_growth(&handles, 3000.0) {
            out.push(Insight {
                id: format!("handles:{}", p.name.to_lowercase()),
                severity: Severity::Warning,
                title: format!("{} (PID {}) is leaking handles", p.name, p.key.pid),
                detail: format!(
                    "It went from {:.0} to {:.0} open handles in {} without closing any. Programs \
                     that do this slow down and finally fail.",
                    g.from,
                    g.to,
                    duration(g.minutes * 60.0)
                ),
                remedies: vec![Remedy::Show(p.key)],
            });
        }
    }
}

/// Command-line tools that people start from a terminal or editor, which should end with it.
const TOOLS: [&str; 44] = [
    "node",
    "python",
    "python3",
    "pythonw",
    "py",
    "deno",
    "bun",
    "ruby",
    "php",
    "java",
    "javaw",
    "dotnet",
    "go",
    "cargo",
    "rustc",
    "rust-analyzer",
    "esbuild",
    "tsserver",
    "uv",
    "git",
    "ssh",
    "curl",
    "bash",
    "sh",
    "zsh",
    "cmd",
    "powershell",
    "pwsh",
    "tail",
    "head",
    "cat",
    "grep",
    "rg",
    "sed",
    "awk",
    "find",
    "less",
    "sleep",
    "tee",
    "xargs",
    "sort",
    "watch",
    "make",
    "ninja",
];

fn is_tool(name: &str) -> bool {
    let name = name.to_lowercase();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    TOOLS.contains(&stem)
}

/// Dev tools whose parent is gone and which have done nothing for minutes. They pile up when a
/// terminal or an agent is killed, and hold on to memory and ports.
pub fn leftovers_in(f: &Facts<'_>) -> Vec<Vec<ProcKey>> {
    const OLD_ENOUGH: f64 = 600.0;
    let s = f.now;
    let children = s.children();
    let n = f.samples_in(LONG);
    let quiet = |p: &Proc| {
        f.history.procs.get(&p.key).is_some_and(|h| {
            h.points.len() >= n
                && h.points
                    .iter()
                    .rev()
                    .take(n)
                    .all(|x| x.cpu < 0.15 && x.disk < 50e3 && x.net < 2e3)
        })
    };
    let mut out = Vec::new();
    for root in s.alive().filter(|p| p.is_orphan() && is_tool(&p.name)) {
        let mut tree = vec![root];
        let mut next = 0;
        while next < tree.len() && tree.len() < 500 {
            for &c in children.get(&tree[next].key).into_iter().flatten() {
                let c = &s.procs[c];
                if c.status != Status::Exited && tree.iter().all(|t| t.key != c.key) {
                    tree.push(c);
                }
            }
            next += 1;
        }
        // One busy, visible or connected member means the whole thing is probably in use.
        let idle = tree.iter().all(|p| {
            p.age(s.at) > OLD_ENOUGH
                && !p.is_app()
                && p.services.is_empty()
                && p.session == root.session
                && p.connections == 0
                && quiet(p)
        });
        if idle {
            out.push(tree.iter().map(|p| p.key).collect());
        }
    }
    out
}

fn leftovers(f: &Facts<'_>, out: &mut Vec<Insight>) {
    if f.average(LONG, |p| p.cpu).is_none() {
        return;
    }
    let trees = leftovers_in(f);
    let keys: Vec<ProcKey> = trees.into_iter().flatten().collect();
    let procs: Vec<&Proc> = keys.iter().filter_map(|k| f.now.get(*k)).collect();
    let memory: u64 = procs.iter().map(|p| p.usage.memory).sum();
    let ports: Vec<String> =
        procs.iter().flat_map(|p| p.ports.iter()).map(|p| p.to_string()).collect();
    // A few forgotten helpers of a megabyte each are not worth anyone's time.
    if memory < 100 * MB && ports.is_empty() {
        return;
    }
    let mut names: Vec<(String, usize)> = Vec::new();
    for p in &procs {
        match names.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&p.name)) {
            Some((_, count)) => *count += 1,
            None => names.push((p.name.to_string(), 1)),
        }
    }
    names.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let list: Vec<String> = names.iter().take(4).map(|(n, c)| format!("{c} × {n}")).collect();
    let oldest = procs.iter().map(|p| p.age(f.now.at)).fold(0.0, f64::max);
    out.push(Insight {
        id: "leftovers".into(),
        severity: if memory > 2 * GB { Severity::Warning } else { Severity::Info },
        title: format!(
            "{} left behind, holding {}",
            plural(procs.len(), "idle tool was", "idle tools were"),
            bytes(memory)
        ),
        detail: format!(
            "{}. Whatever started them has closed, they have no window or connection, and they have \
             done nothing for at least {}. The oldest has been around for {}.{} Look through the \
             list before ending them, in case one is meant to wait in the background.",
            join(&list),
            duration(LONG.as_secs_f64()),
            duration(oldest),
            if ports.is_empty() { String::new() } else { format!(" They still block port {}.", join(&ports)) }
        ),
        remedies: vec![Remedy::End(keys), Remedy::Search("is:orphan -is:app -is:service".into())],
    });
}

fn crash_loops(f: &Facts<'_>, out: &mut Vec<Insight>) {
    const WINDOW: f64 = 300.0;
    let since = f.now.at - (WINDOW * TICKS_PER_SEC) as i64;
    struct Crashes<'a> {
        count: u32,
        code: u32,
        parent: Option<&'a Arc<str>>,
    }
    let mut failures: HashMap<&Arc<str>, Crashes<'_>> = HashMap::new();
    for e in f.events.since(since) {
        if let EventKind::Exited { code: Some(code), .. } = e.kind
            && is_crash(code)
        {
            let first = || Crashes { count: 0, code, parent: e.parent.as_ref() };
            failures.entry(&e.name).or_insert_with(first).count += 1;
        }
    }
    for (name, Crashes { count, code, parent }) in failures {
        if count < 3 {
            continue;
        }
        out.push(Insight {
            id: format!("crash:{}", name.to_lowercase()),
            severity: Severity::Serious,
            title: format!("{name} keeps crashing"),
            detail: format!(
                "It ended {count} times in {} with \"{}\"{}. The Activity page has every one of them.",
                duration(WINDOW),
                exit_code(code).unwrap_or("an error"),
                parent.map(|p| format!(", restarted by {p}")).unwrap_or_default()
            ),
            remedies: vec![Remedy::Search(format!("name:{name}"))],
        });
    }
}

fn throttling(f: &Facts<'_>, out: &mut Vec<Insight>) {
    let Some(limit) = f.now.cpu.limit_percent.filter(|l| *l > 0.0 && *l < 90.0) else { return };
    if f.average(MEDIUM, |p| p.cpu).is_none_or(|cpu| cpu < 30.0) {
        return;
    }
    out.push(Insight {
        id: "throttle".into(),
        severity: Severity::Warning,
        title: format!("The processor is being held back to {limit:.0}% speed"),
        detail:
            "The firmware lowers the clock because of heat or a power limit. Check that the fans \
                 and vents are clean, and the power mode in Windows."
                .into(),
        remedies: vec![Remedy::Settings("ms-settings:powersleep")],
    });
}

fn interrupts(f: &Facts<'_>, out: &mut Vec<Insight>) {
    if f.average(SHORT, |p| p.kernel).is_none() || f.now.cpu.interrupt < 8.0 {
        return;
    }
    out.push(Insight {
        id: "interrupts".into(),
        severity: Severity::Warning,
        title: format!("Hardware interrupts take {:.0}% of the processor", f.now.cpu.interrupt),
        detail:
            "No program causes this. It points to a driver or a device, often network, audio or \
                 USB. Unplug devices one at a time, or update their drivers."
                .into(),
        remedies: Vec::new(),
    });
}

fn graphics(f: &Facts<'_>, out: &mut Vec<Insight>) {
    for (i, g) in f.now.gpus.iter().enumerate() {
        let full = percent(g.sample.dedicated_used, g.info.dedicated_total);
        if g.info.dedicated_total > GB && full >= 93.0 {
            let mut users: Vec<&Proc> = f.now.alive().filter(|p| p.usage.gpu_memory > 0).collect();
            users.sort_by_key(|p| std::cmp::Reverse(p.usage.gpu_memory));
            let names: Vec<String> = users
                .iter()
                .take(3)
                .map(|p| format!("{} ({})", p.name, bytes(p.usage.gpu_memory)))
                .collect();
            out.push(Insight {
                id: format!("vram:{i}"),
                severity: Severity::Warning,
                title: format!("Graphics memory is {full:.0}% full"),
                detail: format!(
                    "When it runs out, games stutter and models fail to load. The biggest users are {}.",
                    join(&names)
                ),
                remedies: vec![Remedy::Search("vram>300m".into())],
            });
        }
        let hot = f.average(MEDIUM, |p| p.gpus.get(i).map_or(0.0, |g| g.temperature));
        if let Some(t) = hot.filter(|t| *t >= 86.0) {
            out.push(Insight {
                id: format!("gpu-hot:{i}"),
                severity: Severity::Warning,
                title: format!("{} is running at {t:.0} °C", g.info.name),
                detail:
                    "It will slow down to protect itself. Check its fans and the airflow in the \
                         case."
                        .into(),
                remedies: Vec::new(),
            });
        }
    }
}

/// Drops the ones the user has chosen to ignore.
pub fn without(mut all: Vec<Insight>, ignored: &HashSet<String>) -> Vec<Insight> {
    all.retain(|i| !ignored.contains(&i.id));
    all
}

#[cfg(test)]
mod tests {
    use super::super::events::Event;
    use super::super::snapshot::testing::*;
    use super::super::snapshot::{DiskState, GpuState};
    use super::*;
    use crate::sys::disk::{DiskHealth, Volume};
    use std::time::Instant;

    const NOW: i64 = 100_000_000_000;

    /// Plays the same picture for a while, as if nothing changed.
    fn steady(s: &Snapshot, seconds: u64) -> History {
        let mut h = History::default();
        let t = Instant::now();
        for i in 0..=seconds {
            h.push(s, t + Duration::from_secs(i));
        }
        h
    }

    fn check(s: &Snapshot, h: &History, e: &EventLog) -> Vec<Insight> {
        find(&Facts { now: s, history: h, events: e, logical: 20, efficient: 0 })
    }

    fn ids(s: &Snapshot, seconds: u64) -> Vec<String> {
        check(s, &steady(s, seconds), &EventLog::default()).into_iter().map(|i| i.id).collect()
    }

    fn world(procs: Vec<Proc>) -> Snapshot {
        let mut s = snapshot(procs);
        s.at = NOW;
        s.memory.total = 64 * GB;
        s.memory.used = 20 * GB;
        s.memory.available = 44 * GB;
        s.memory.commit = 20 * GB;
        s.memory.commit_limit = 80 * GB;
        s
    }

    #[test]
    fn a_healthy_pc_gets_no_advice() {
        let mut busy = proc(10, 0, "game.exe");
        busy.usage.cpu = 30.0;
        assert_eq!(ids(&world(vec![busy]), 200), Vec::<String>::new());
    }

    #[test]
    fn short_bursts_are_ignored() {
        let mut p = proc(10, 0, "build.exe");
        p.usage.cpu = 95.0;
        let mut s = world(vec![p]);
        s.cpu.total = 95.0;
        assert!(ids(&s, 3).is_empty());
        assert_eq!(ids(&s, 15), ["cpu:build.exe"]);
    }

    #[test]
    fn memory_pressure_names_the_biggest_programs() {
        let mut a = proc(10, 0, "small.exe");
        a.usage.memory = GB;
        let (mut b, mut c) = (proc(11, 0, "tabs.exe"), proc(12, 0, "tabs.exe"));
        b.usage.memory = 3 * GB;
        c.usage.memory = 4 * GB;
        let mut s = world(vec![a, b, c]);
        (s.memory.used, s.memory.available) = (60 * GB, 4 * GB);
        let found = check(&s, &steady(&s, 15), &EventLog::default());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].severity, Severity::Warning);
        assert!(
            found[0].detail.contains("tabs.exe (7.00 GB) and small.exe"),
            "{}",
            found[0].detail
        );
    }

    #[test]
    fn a_single_pegged_thread_is_found_but_real_work_is_not() {
        let mut stuck = proc(10, 0, "node.exe");
        stuck.usage.cpu = 5.0; // exactly one of twenty processors
        let mut work = proc(11, 0, "encoder.exe");
        work.usage.cpu = 40.0;
        let s = world(vec![stuck, work]);
        assert!(ids(&s, 60).is_empty(), "too early to tell");
        assert_eq!(ids(&s, 200), ["loop:node.exe"]);
    }

    #[test]
    fn number_crunching_on_one_processor_each_is_not_stuck() {
        let cruncher = |pid| {
            let mut p = proc(pid, 0, "python.exe");
            p.usage.cpu = 5.0;
            p.usage.memory = 200 << 20;
            p
        };
        let pool = world(vec![cruncher(10), cruncher(11), cruncher(12)]);
        assert!(ids(&pool, 200).is_empty(), "several of the same program share the work");

        // Alone, but its memory or its files show that it gets somewhere.
        let changes: [fn(&mut Usage, u64); 3] = [
            |u, second| u.memory += (second % 30) << 20,
            |u, _| u.read = 50_000.0,
            |u, _| u.net = Some(50_000.0),
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut h = History::default();
            let t = Instant::now();
            let mut s = world(vec![]);
            for second in 0..=200 {
                let mut p = cruncher(10);
                change(&mut p.usage, second);
                s = world(vec![p]);
                h.push(&s, t + Duration::from_secs(second));
            }
            let found = check(&s, &h, &EventLog::default());
            assert!(found.is_empty(), "sign of life {i}: {}", found[0].id);
        }
    }

    /// An idle dev tool that has been running for an hour with nobody left above it.
    fn leftover(pid: u32, ppid: u32) -> Proc {
        let mut p = proc(pid, ppid, "node.exe");
        p.key.start = NOW - 36_000_000_000;
        p.usage.memory = 150 * MB;
        p
    }

    #[test]
    fn leftovers_are_idle_orphaned_tools() {
        let s = world(vec![leftover(10, 999), leftover(11, 10), leftover(12, 998)]);
        let found = check(&s, &steady(&s, 200), &EventLog::default());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].title.starts_with("3 idle tools were left behind"), "{}", found[0].title);
        let Remedy::End(keys) = &found[0].remedies[0] else { panic!("{found:?}") };
        assert_eq!(keys.len(), 3);
    }

    #[test]
    fn tiny_leftovers_are_only_mentioned_when_they_block_a_port() {
        let mut tiny = leftover(10, 999);
        tiny.usage.memory = MB;
        let s = world(vec![tiny.clone()]);
        assert!(check(&s, &steady(&s, 200), &EventLog::default()).is_empty());
        tiny.ports = Arc::new([3000]);
        let s = world(vec![tiny]);
        let found = check(&s, &steady(&s, 200), &EventLog::default());
        assert!(found[0].detail.contains("still block port 3000"), "{}", found[0].detail);
    }

    #[test]
    fn anything_in_use_is_not_a_leftover() {
        type Change = fn(&mut Proc);
        let in_use: [Change; 6] = [
            |p| p.usage.cpu = 1.0,
            |p| p.connections = 1,
            |p| p.titles = vec!["Window".into()].into(),
            |p| p.services = vec!["Service".into()].into(),
            |p| p.key.start = NOW - 1_000_000_000, // 100 seconds old
            |p| p.name = "chrome.exe".into(),
        ];
        for (i, change) in in_use.into_iter().enumerate() {
            // Alive on its own, and as the child of an otherwise idle tool.
            let mut root = leftover(10, 999);
            let mut child = leftover(11, 10);
            if i == 5 {
                change(&mut root)
            } else {
                change(&mut child)
            }
            let s = world(vec![root, child]);
            let h = steady(&s, 200);
            let facts = Facts {
                now: &s,
                history: &h,
                events: &EventLog::default(),
                logical: 20,
                efficient: 0,
            };
            assert!(leftovers_in(&facts).is_empty(), "case {i}");
        }
        // With its parent alive it is simply somebody's idle child.
        let s = world(vec![leftover(10, 9), proc(9, 0, "code.exe")]);
        let h = steady(&s, 200);
        let facts =
            Facts { now: &s, history: &h, events: &EventLog::default(), logical: 20, efficient: 0 };
        assert!(leftovers_in(&facts).is_empty());
    }

    #[test]
    fn repeated_crashes_are_reported_once() {
        let mut log = EventLog::default();
        let mut crash = |code, at| {
            log.push(Event {
                seq: 0,
                at,
                kind: EventKind::Exited { code: Some(code), seconds: 1.0 },
                key: ProcKey::default(),
                name: "worker.exe".into(),
                parent: Some("supervisor.exe".into()),
                command: None,
            });
        };
        crash(0xC000_0005, NOW - 6_000_000_000); // ten minutes ago, too old to count
        crash(0xC000_0005, NOW - 100);
        crash(0xC000_0005, NOW - 90);
        crash(1, NOW - 80);
        let s = world(vec![]);
        assert!(check(&s, &History::default(), &log).is_empty());
        log.push(Event { at: NOW - 70, ..log.items[1].clone() });
        let found = check(&s, &History::default(), &log);
        assert_eq!(found.len(), 1);
        assert!(found[0].detail.contains("3 times"), "{}", found[0].detail);
        assert!(found[0].detail.contains("restarted by supervisor.exe"));
    }

    #[test]
    fn drives_and_graphics() {
        let mut s = world(vec![]);
        s.volumes = Arc::new(vec![
            Volume { letter: "C:".into(), total: 500 * GB, free: 3 * GB, ..Default::default() },
            Volume { letter: "D:".into(), total: 4000 * GB, free: 100 * GB, ..Default::default() },
        ]);
        s.disks = vec![DiskState {
            health: DiskHealth {
                media_errors: Some(3),
                wear_percent: Some(12),
                ..Default::default()
            },
            ..Default::default()
        }];
        let mut g = GpuState::default();
        g.info.dedicated_total = 12 * GB;
        g.sample.dedicated_used = 12 * GB - 200 * MB;
        s.gpus = vec![g];
        let mut found = ids(&s, 5);
        found.sort();
        assert_eq!(found, ["health:", "volume:C:", "vram:0"]);
    }

    #[test]
    fn a_failing_drive_shows_in_its_errors_and_spare_blocks() {
        let check_drive = |errors, spare, wear| {
            let mut s = world(vec![]);
            s.disks = vec![DiskState {
                health: DiskHealth {
                    media_errors: Some(errors),
                    spare_percent: Some(spare),
                    wear_percent: Some(wear),
                    ..Default::default()
                },
                ..Default::default()
            }];
            check(&s, &History::default(), &EventLog::default()).pop()
        };
        assert!(check_drive(0, 100, 8).is_none());
        assert!(check_drive(0, 92, 40).is_none(), "normal for a drive in its middle age");
        let failing = check_drive(276, 61, 8).unwrap();
        assert_eq!(failing.severity, Severity::Serious);
        assert!(failing.detail.contains("276 read or write errors"), "{}", failing.detail);
        assert!(failing.detail.contains("61% of its spare blocks"), "{}", failing.detail);
        assert!(failing.detail.contains("Back up"), "{}", failing.detail);
        assert_eq!(check_drive(0, 12, 8).unwrap().severity, Severity::Critical);
        let worn = check_drive(0, 100, 95).unwrap();
        assert_eq!(worn.severity, Severity::Warning);
        assert!(!worn.detail.contains("Back up"), "{}", worn.detail);
    }

    #[test]
    fn the_biggest_programs_are_counted_as_a_whole() {
        let mut procs: Vec<Proc> = (10..14).map(|pid| proc(pid, 0, "worker.exe")).collect();
        for p in &mut procs {
            p.usage.cpu_smooth = 10.0;
        }
        let mut single = proc(20, 0, "single.exe");
        single.usage.cpu_smooth = 12.0;
        procs.push(single);
        let s = world(procs);
        let (history, events) = (History::default(), EventLog::default());
        let f = Facts { now: &s, history: &history, events: &events, logical: 8, efficient: 0 };
        let text = f.biggest(|u| u.cpu_smooth as f64, |v| format!("{v:.0}%"));
        assert_eq!(text, "worker.exe (40%) and single.exe (12%)");
    }

    #[test]
    fn ignored_advice_stays_away() {
        let mut s = world(vec![]);
        s.memory.commit = 79 * GB;
        let all = check(&s, &History::default(), &EventLog::default());
        assert_eq!(all[0].severity, Severity::Critical);
        assert!(without(all, &HashSet::from(["commit".to_owned()])).is_empty());
    }

    #[test]
    fn lists_read_naturally() {
        let l = |n: &[&str]| join(&n.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(l(&["a"]), "a");
        assert_eq!(l(&["a", "b", "c"]), "a, b and c");
    }
}
