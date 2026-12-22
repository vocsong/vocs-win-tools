//! One moment of the whole system. Built on the sampling thread, then shared and never changed.

use crate::sys::conns::Conn;
use crate::sys::cpu::CpuSample;
use crate::sys::disk::{DiskHealth, DiskInfo, DiskSample, Volume};
use crate::sys::gpu::{Engine, GpuInfo, GpuSample, GpuSensors};
use crate::sys::memory::MemorySample;
use crate::sys::netif::{AdapterAddresses, AdapterSample};
use crate::sys::process::ProcKey;
use crate::sys::procinfo::ProcInfo;
use crate::sys::services::Service;
use crate::sys::version::VersionInfo;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    #[default]
    Running,
    Suspended,
    NotResponding,
    /// Ended a moment ago; still listed so you can see what it was.
    Exited,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Suspended => "Suspended",
            Self::NotResponding => "Not responding",
            Self::Exited => "Ended",
        }
    }
}

/// The counters that make sense to add up over a group of processes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// Percent of the whole machine since the last picture, 0-100. For charts and averages.
    pub cpu: f32,
    /// The same over a few seconds. Lists show and sort by this, so rows do not jump around.
    pub cpu_smooth: f32,
    /// Private working set: the RAM only this process uses.
    pub memory: u64,
    pub commit: u64,
    pub read: f64,
    pub write: f64,
    /// Bytes per second in and out, or `None` where Windows will not say.
    pub net: Option<f64>,
    pub gpu: f32,
    pub gpu_memory: u64,
    pub threads: u32,
    pub handles: u32,
}

impl Usage {
    pub fn add(&mut self, o: &Self) {
        self.cpu += o.cpu;
        self.cpu_smooth += o.cpu_smooth;
        self.memory += o.memory;
        self.commit += o.commit;
        self.read += o.read;
        self.write += o.write;
        self.net = match (self.net, o.net) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
        // Different engines run in parallel, so a sum can pass 100 where the hardware cannot.
        self.gpu = (self.gpu + o.gpu).min(100.0);
        self.gpu_memory += o.gpu_memory;
        self.threads += o.threads;
        self.handles += o.handles;
    }

    pub fn disk(&self) -> f64 {
        self.read + self.write
    }
}

#[derive(Clone, Debug, Default)]
pub struct Proc {
    pub key: ProcKey,
    pub ppid: u32,
    /// The parent, only if it is still running and really is the one that started this process.
    pub parent: Option<ProcKey>,
    pub name: Arc<str>,
    pub usage: Usage,
    pub status: Status,
    /// Started within the last few seconds.
    pub fresh: bool,
    pub session: u32,
    pub base_priority: i32,
    /// CPU time in 100 ns units.
    pub cpu_time: i64,
    pub ws: u64,
    pub ws_peak: u64,
    pub commit_peak: u64,
    pub virtual_size: u64,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
    pub read_total: u64,
    pub write_total: u64,
    pub net_total: Option<u64>,
    pub gpu_engine: Option<Engine>,
    pub gpu_shared: u64,
    pub context_switches: f64,
    pub page_faults: f64,
    pub hard_faults: f64,
    pub info: Arc<ProcInfo>,
    pub version: Option<Arc<VersionInfo>>,
    /// Window titles, front-most first.
    pub titles: Arc<[Arc<str>]>,
    /// Services hosted here, by display name.
    pub services: Arc<[Arc<str>]>,
    /// TCP ports it is listening on.
    pub ports: Arc<[u16]>,
    pub connections: u32,
}

impl Proc {
    pub fn is_app(&self) -> bool {
        !self.titles.is_empty()
    }

    pub fn description(&self) -> &str {
        self.version.as_ref().map_or("", |v| &v.description)
    }

    pub fn company(&self) -> &str {
        self.version.as_ref().map_or("", |v| &v.company)
    }

    /// Seconds since it started.
    pub fn age(&self, now: i64) -> f64 {
        if self.key.start <= 0 {
            return 0.0;
        }
        (now - self.key.start).max(0) as f64 / crate::sys::TICKS_PER_SEC
    }

    /// Its parent is gone. Normal for apps, a sign of a leftover for command-line tools.
    pub fn is_orphan(&self) -> bool {
        self.parent.is_none() && self.ppid != 0
    }
}

/// How long each part of a refresh took, in microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    pub total: u32,
    pub list: u32,
    pub details: u32,
    pub gpu: u32,
    pub system: u32,
    pub network: u32,
    pub windows: u32,
    pub services: u32,
}

#[derive(Clone, Debug, Default)]
pub struct DiskState {
    pub info: DiskInfo,
    pub sample: DiskSample,
    pub health: DiskHealth,
}

#[derive(Clone, Debug, Default)]
pub struct GpuState {
    pub info: GpuInfo,
    pub sample: GpuSample,
    pub sensors: GpuSensors,
}

#[derive(Clone, Debug, Default)]
pub struct NetState {
    pub sample: AdapterSample,
    pub addresses: AdapterAddresses,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub seq: u64,
    /// FILETIME of this sample.
    pub at: i64,
    /// Seconds covered by the rates in this sample.
    pub seconds: f64,
    /// Sorted by PID.
    pub procs: Vec<Proc>,
    pub cpu: CpuSample,
    pub memory: MemorySample,
    /// Memory held in compressed form instead of being written to disk.
    pub compressed: u64,
    pub disks: Vec<DiskState>,
    pub volumes: Arc<Vec<Volume>>,
    pub gpus: Vec<GpuState>,
    pub nets: Vec<NetState>,
    pub net_in: f64,
    pub net_out: f64,
    pub conns: Arc<Vec<Conn>>,
    pub services: Arc<Vec<Service>>,
    pub uptime: f64,
    pub cost: Cost,
}

impl Snapshot {
    pub fn by_pid(&self, pid: u32) -> Option<&Proc> {
        let i = self.procs.binary_search_by_key(&pid, |p| p.key.pid).ok()?;
        // A PID can appear twice for a moment: just ended, and reused. Prefer the living one.
        let same = |j: usize| self.procs.get(j).filter(|p| p.key.pid == pid);
        [Some(i), i.checked_sub(1), Some(i + 1)]
            .into_iter()
            .flatten()
            .filter_map(same)
            .min_by_key(|p| p.status == Status::Exited)
    }

    pub fn get(&self, key: ProcKey) -> Option<&Proc> {
        let start = self.procs.partition_point(|p| p.key < key);
        self.procs.get(start).filter(|p| p.key == key)
    }

    pub fn children(&self) -> HashMap<ProcKey, Vec<usize>> {
        let mut map: HashMap<ProcKey, Vec<usize>> = HashMap::new();
        for (i, p) in self.procs.iter().enumerate() {
            if let Some(parent) = p.parent {
                map.entry(parent).or_default().push(i);
            }
        }
        map
    }

    /// Like [`Self::children`], for showing and ending trees. See [`Self::starter`].
    pub fn branches(&self) -> HashMap<ProcKey, Vec<usize>> {
        let mut map: HashMap<ProcKey, Vec<usize>> = HashMap::new();
        for (i, p) in self.procs.iter().enumerate() {
            if let Some(starter) = self.starter(p) {
                map.entry(starter).or_default().push(i);
            }
        }
        map
    }

    /// The process that started this one, unless that is the desktop. explorer.exe starts whatever
    /// is opened from the Start menu or the taskbar, which does not make those a part of it.
    pub fn starter(&self, p: &Proc) -> Option<ProcKey> {
        p.parent.filter(|k| {
            self.get(*k).is_none_or(|parent| !parent.name.eq_ignore_ascii_case("explorer.exe"))
        })
    }

    pub fn disk_totals(&self) -> (f64, f64) {
        self.disks.iter().fold((0.0, 0.0), |(r, w), d| (r + d.sample.read, w + d.sample.write))
    }

    pub fn disk_active(&self) -> f32 {
        self.disks.iter().map(|d| d.sample.active).fold(0.0, f32::max)
    }

    pub fn gpu_usage(&self) -> f32 {
        self.gpus.iter().map(|g| g.sample.usage).fold(0.0, f32::max)
    }

    pub fn alive(&self) -> impl Iterator<Item = &Proc> {
        self.procs.iter().filter(|p| p.status != Status::Exited)
    }
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// A minimal process for tests of search, grouping and advice.
    pub fn proc(pid: u32, ppid: u32, name: &str) -> Proc {
        Proc {
            key: ProcKey { pid, start: pid as i64 },
            ppid,
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn snapshot(mut procs: Vec<Proc>) -> Snapshot {
        procs.sort_by_key(|p| p.key);
        let keys: HashMap<u32, ProcKey> = procs.iter().map(|p| (p.key.pid, p.key)).collect();
        for p in &mut procs {
            p.parent = keys.get(&p.ppid).copied().filter(|k| *k != p.key);
        }
        Snapshot { seq: 1, at: 1_000_000_000, seconds: 1.0, procs, ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn lookups_prefer_the_living_process() {
        let mut old = proc(10, 0, "old.exe");
        old.key.start = 1;
        old.status = Status::Exited;
        let mut new = proc(10, 0, "new.exe");
        new.key.start = 5;
        let s = snapshot(vec![new, proc(4, 0, "System"), old]);
        assert_eq!(&*s.by_pid(10).unwrap().name, "new.exe");
        assert_eq!(&*s.get(ProcKey { pid: 10, start: 1 }).unwrap().name, "old.exe");
        assert!(s.by_pid(11).is_none());
        assert!(s.get(ProcKey { pid: 10, start: 2 }).is_none());
    }

    #[test]
    fn the_desktop_does_not_own_what_it_starts() {
        let s = snapshot(vec![
            proc(1, 0, "Explorer.EXE"),
            proc(2, 1, "terminal.exe"),
            proc(3, 2, "node.exe"),
        ]);
        let starters: Vec<_> = s.procs.iter().map(|p| s.starter(p).map(|k| k.pid)).collect();
        assert_eq!(starters, [None, None, Some(2)]);
        assert_eq!(s.procs[1].parent.map(|k| k.pid), Some(1), "still known for the details");
    }

    #[test]
    fn usage_adds_up_without_inventing_network_numbers() {
        let mut a = Usage { cpu: 1.0, gpu: 70.0, ..Default::default() };
        let b = Usage { cpu: 2.0, gpu: 60.0, memory: 5, ..Default::default() };
        a.add(&b);
        assert_eq!((a.cpu, a.gpu, a.memory, a.net), (3.0, 100.0, 5, None));
        a.add(&Usage { net: Some(4.0), ..Default::default() });
        assert_eq!(a.net, Some(4.0));
    }
}
