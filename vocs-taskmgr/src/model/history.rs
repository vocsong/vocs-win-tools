//! What happened in the last hour, including who was busy at each moment.
//!
//! Keeping the top processes with every sample is what lets a chart answer "what caused that
//! spike?" minutes after it happened.

use super::snapshot::Snapshot;
use crate::sys::process::ProcKey;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const SPAN: Duration = Duration::from_secs(3600);
const MAX_POINTS: usize = 7200;
const PROCESS_POINTS: usize = 300;
const TREND_EVERY: Duration = Duration::from_secs(30);
const TREND_POINTS: usize = 240;
const TOP: usize = 5;

/// One program that was busy. All its processes count together.
#[derive(Clone, Debug, PartialEq)]
pub struct TopEntry {
    pub name: Arc<str>,
    /// The busiest of its processes.
    pub key: ProcKey,
    pub value: f32,
    /// How many of its processes took part.
    pub count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Metric {
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

impl Metric {
    pub const ALL: [Self; 5] = [Self::Cpu, Self::Memory, Self::Disk, Self::Network, Self::Gpu];
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DiskPoint {
    pub active: f32,
    pub read: f32,
    pub write: f32,
    pub latency: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GpuPoint {
    pub usage: f32,
    pub memory: f32,
    pub temperature: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NetPoint {
    pub luid: u64,
    pub received: f32,
    pub sent: f32,
}

#[derive(Clone, Debug)]
pub struct Point {
    /// Counts up from the start of the recording.
    pub n: u64,
    pub when: Instant,
    /// FILETIME, for labels.
    pub at: i64,
    pub cpu: f32,
    pub kernel: f32,
    /// Load of each logical processor, 0-100.
    pub cores: Box<[u8]>,
    pub mhz: u32,
    pub memory: f32,
    pub commit: f32,
    pub disk_active: f32,
    pub read: f32,
    pub write: f32,
    pub received: f32,
    pub sent: f32,
    pub gpu: f32,
    pub disks: Box<[DiskPoint]>,
    pub gpus: Box<[GpuPoint]>,
    pub nets: Box<[NetPoint]>,
    /// Busiest programs, one list per [`Metric`].
    pub top: [Box<[TopEntry]>; 5],
}

impl Point {
    pub fn top(&self, metric: Metric) -> &[TopEntry] {
        &self.top[metric as usize]
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ProcPoint {
    pub cpu: f32,
    pub memory: f32,
    pub disk: f32,
    pub net: f32,
    pub gpu: f32,
}

#[derive(Default)]
pub struct ProcHistory {
    pub points: VecDeque<ProcPoint>,
    /// Commit size and handle count every 30 seconds, for spotting leaks.
    pub trend: VecDeque<(u64, u32)>,
}

#[derive(Default)]
pub struct History {
    pub points: VecDeque<Point>,
    pub procs: HashMap<ProcKey, ProcHistory>,
    last_trend: Option<Instant>,
}

/// The programs that used the most of each [`Metric`].
fn busiest(s: &Snapshot) -> [Box<[TopEntry]>; 5] {
    /// What the processes of one program use together, and the busiest of them.
    #[derive(Clone, Copy, Default)]
    struct Share {
        total: f32,
        most: f32,
        key: ProcKey,
        count: u32,
    }
    let mut index: HashMap<&str, usize> = HashMap::new();
    let mut programs: Vec<(&Arc<str>, [Share; 5])> = Vec::new();
    // The idle process is the absence of work, not work.
    for p in s.alive().filter(|p| p.key.pid != 0) {
        let at = *index.entry(&p.name).or_insert_with(|| {
            programs.push((&p.name, Default::default()));
            programs.len() - 1
        });
        let u = &p.usage;
        let used = [u.cpu, u.memory as f32, u.disk() as f32, u.net.unwrap_or(0.0) as f32, u.gpu];
        for (share, v) in programs[at].1.iter_mut().zip(used).filter(|(_, v)| *v > 0.0) {
            share.total += v;
            share.count += 1;
            if v > share.most {
                share.most = v;
                share.key = p.key;
            }
        }
    }
    Metric::ALL.map(|m| {
        let mut best: Vec<_> = programs
            .iter()
            .map(|(name, shares)| (*name, shares[m as usize]))
            .filter(|(_, share)| share.total > 0.0)
            .collect();
        best.sort_by(|a, b| b.1.total.total_cmp(&a.1.total));
        best.into_iter()
            .take(TOP)
            .map(|(name, Share { total, key, count, .. })| TopEntry {
                name: name.clone(),
                key,
                value: total,
                count,
            })
            .collect()
    })
}

impl History {
    pub fn push(&mut self, s: &Snapshot, now: Instant) {
        let (read, write) = s.disk_totals();
        self.points.push_back(Point {
            n: self.points.back().map_or(0, |p| p.n + 1),
            when: now,
            at: s.at,
            cpu: s.cpu.total,
            kernel: s.cpu.kernel,
            cores: s.cpu.cores.iter().map(|c| c.total.round() as u8).collect(),
            mhz: s.cpu.mhz,
            memory: s.memory.used_percent(),
            commit: s.memory.commit_percent(),
            disk_active: s.disk_active(),
            read: read as f32,
            write: write as f32,
            received: s.net_in as f32,
            sent: s.net_out as f32,
            gpu: s.gpu_usage(),
            disks: s
                .disks
                .iter()
                .map(|d| DiskPoint {
                    active: d.sample.active,
                    read: d.sample.read as f32,
                    write: d.sample.write as f32,
                    latency: d.sample.latency_ms,
                })
                .collect(),
            gpus: s
                .gpus
                .iter()
                .map(|g| GpuPoint {
                    usage: g.sample.usage,
                    memory: crate::sys::memory::percent(
                        g.sample.dedicated_used,
                        g.info.dedicated_total,
                    ),
                    temperature: g.sensors.temperature.unwrap_or(0.0),
                })
                .collect(),
            nets: s
                .nets
                .iter()
                .map(|n| NetPoint {
                    luid: n.sample.luid,
                    received: n.sample.received as f32,
                    sent: n.sample.sent as f32,
                })
                .collect(),
            top: busiest(s),
        });
        while self.points.len() > MAX_POINTS
            || self.points.front().is_some_and(|p| now - p.when > SPAN)
        {
            self.points.pop_front();
        }

        let trend = self.last_trend.is_none_or(|t| now - t >= TREND_EVERY);
        if trend {
            self.last_trend = Some(now);
        }
        for p in s.alive() {
            let h = self.procs.entry(p.key).or_default();
            h.points.push_back(ProcPoint {
                cpu: p.usage.cpu,
                memory: p.usage.memory as f32,
                disk: p.usage.disk() as f32,
                net: p.usage.net.unwrap_or(0.0) as f32,
                gpu: p.usage.gpu,
            });
            if h.points.len() > PROCESS_POINTS {
                h.points.pop_front();
            }
            if trend {
                h.trend.push_back((p.usage.commit, p.usage.handles));
                if h.trend.len() > TREND_POINTS {
                    h.trend.pop_front();
                }
            }
        }
        self.procs.retain(|key, _| s.get(*key).is_some());
    }

    /// Points within the last `span`, oldest first.
    pub fn recent(&self, span: Duration) -> impl DoubleEndedIterator<Item = &Point> {
        let last = self.points.back().map(|p| p.when);
        let from =
            self.points.partition_point(|p| last.is_some_and(|l| l.duration_since(p.when) > span));
        self.points.range(from..)
    }

    /// Average share of the machine a process used over the last `n` samples.
    pub fn average_cpu(&self, key: ProcKey, n: usize) -> Option<f32> {
        let points = &self.procs.get(&key)?.points;
        if points.len() < n {
            return None;
        }
        Some(points.iter().rev().take(n).map(|p| p.cpu).sum::<f32>() / n as f32)
    }
}

/// Growth over time that looks like a leak rather than normal work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Growth {
    pub from: f64,
    pub to: f64,
    pub minutes: f64,
}

/// Fits a line through the samples and accepts it only if the climb is steady and never gives
/// memory back. A program that is merely busy goes up *and* down.
pub fn steady_growth(samples: &[f64], minimum: f64) -> Option<Growth> {
    const MIN_SAMPLES: usize = 20; // ten minutes
    let n = samples.len();
    if n < MIN_SAMPLES {
        return None;
    }
    let (first, last) = (samples[0], samples[n - 1]);
    let grown = last - first;
    if grown < minimum || grown < first * 0.15 {
        return None;
    }
    let mut peak = first;
    for &v in samples {
        if v < peak - grown * 0.1 {
            return None;
        }
        peak = peak.max(v);
    }
    let mean_x = (n - 1) as f64 / 2.0;
    let mean_y = samples.iter().sum::<f64>() / n as f64;
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
    for (i, &y) in samples.iter().enumerate() {
        let (dx, dy) = (i as f64 - mean_x, y - mean_y);
        xy += dx * dy;
        xx += dx * dx;
        yy += dy * dy;
    }
    let r_squared = if yy > 0.0 { xy * xy / (xx * yy) } else { 0.0 };
    // One big allocation is a step, not a slope, and fits a line badly.
    (r_squared > 0.9).then_some(Growth {
        from: first,
        to: last,
        minutes: (n - 1) as f64 * TREND_EVERY.as_secs_f64() / 60.0,
    })
}

#[cfg(test)]
mod tests {
    use super::super::snapshot::testing::*;
    use super::*;

    #[test]
    fn remembers_who_was_busy() {
        let mut history = History::default();
        let mut a = proc(10, 0, "a.exe");
        a.usage.cpu = 40.0;
        let mut b = proc(11, 0, "b.exe");
        b.usage.cpu = 60.0;
        b.usage.memory = 5;
        let mut idle = proc(0, 0, "Idle");
        idle.usage.cpu = 90.0;
        let t = Instant::now();
        history.push(&snapshot(vec![idle, a, b, proc(12, 0, "c.exe")]), t);
        let top = history.points[0].top(Metric::Cpu);
        let names: Vec<_> = top.iter().map(|e| &*e.name).collect();
        assert_eq!(names, ["b.exe", "a.exe"]);
        assert_eq!(history.points[0].top(Metric::Memory).len(), 1);
        assert!(history.points[0].top(Metric::Gpu).is_empty());
    }

    #[test]
    fn a_program_counts_all_its_processes() {
        let mut history = History::default();
        let mut procs: Vec<_> = [3.0, 9.0, 4.0]
            .into_iter()
            .enumerate()
            .map(|(i, cpu)| {
                let mut p = proc(20 + i as u32, 0, "rustc.exe");
                p.usage.cpu = cpu;
                p
            })
            .collect();
        let mut single = proc(30, 0, "python.exe");
        single.usage.cpu = 10.0;
        procs.push(single);
        // Does nothing, so it is not one of those that took part.
        procs.push(proc(40, 0, "rustc.exe"));
        history.push(&snapshot(procs), Instant::now());
        let top = history.points[0].top(Metric::Cpu);
        assert_eq!((&*top[0].name, top[0].value, top[0].count), ("rustc.exe", 16.0, 3));
        assert_eq!(top[0].key.pid, 21, "the busiest one is where a click leads");
        assert_eq!((&*top[1].name, top[1].count), ("python.exe", 1));
    }

    #[test]
    fn drops_old_points_and_dead_processes() {
        let mut history = History::default();
        let t = Instant::now();
        history.push(&snapshot(vec![proc(10, 0, "a"), proc(11, 0, "b")]), t);
        history.push(&snapshot(vec![proc(11, 0, "b")]), t + SPAN + Duration::from_secs(1));
        assert_eq!(history.points.len(), 1);
        assert_eq!(history.procs.len(), 1);
        assert_eq!(history.average_cpu(ProcKey { pid: 11, start: 11 }, 2), Some(0.0));
        assert_eq!(history.average_cpu(ProcKey { pid: 11, start: 11 }, 3), None);
    }

    #[test]
    fn recent_selects_by_time_not_count() {
        let mut history = History::default();
        let t = Instant::now();
        for i in 0..100 {
            history.push(&snapshot(vec![]), t + Duration::from_secs(i));
        }
        assert_eq!(history.recent(Duration::from_secs(10)).count(), 11);
        assert_eq!(history.recent(SPAN).count(), 100);
    }

    #[test]
    fn leaks_are_steady_climbs() {
        const MB: f64 = 1e6;
        let leak: Vec<f64> = (0..40).map(|i| 200.0 * MB + i as f64 * 10.0 * MB).collect();
        let g = steady_growth(&leak, 100.0 * MB).unwrap();
        assert_eq!((g.from, g.to, g.minutes), (200.0 * MB, 590.0 * MB, 19.5));
        // Too short, one step, a sawtooth, and growth too small to matter.
        assert_eq!(steady_growth(&leak[..10], 100.0 * MB), None);
        let step: Vec<f64> = (0..40).map(|i| if i < 20 { 200.0 } else { 900.0 } * MB).collect();
        assert_eq!(steady_growth(&step, 100.0 * MB), None);
        let saw: Vec<f64> = (0..40).map(|i| (200.0 + (i % 10) as f64 * 60.0) * MB).collect();
        assert_eq!(steady_growth(&saw, 100.0 * MB), None);
        assert_eq!(steady_growth(&leak, 500.0 * MB), None);
    }
}
