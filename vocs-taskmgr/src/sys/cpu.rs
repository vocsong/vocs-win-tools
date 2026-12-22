//! Processor layout, per-core load and real clock speeds.

use super::nt::{
    self, QueryBuf, SystemPerformanceInformation, SystemProcessorPerformanceInformation,
};
use super::pdh::{Counter, Pdh};
use super::registry;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::{
    CACHE_RELATIONSHIP, GROUP_AFFINITY, GetLogicalProcessorInformationEx, PROCESSOR_RELATIONSHIP,
    RelationAll, RelationCache, RelationProcessorCore, RelationProcessorPackage,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{
    GetActiveProcessorCount, GetActiveProcessorGroupCount, IsProcessorFeaturePresent,
    PROCESSOR_FEATURE_ID,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogicalCpu {
    pub group: u16,
    pub number: u8,
    pub core: u16,
    /// An efficiency core on a hybrid processor.
    pub efficient: bool,
    /// The second hardware thread of its core.
    pub smt_sibling: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CpuTopology {
    pub name: String,
    pub base_mhz: u32,
    pub sockets: u32,
    pub cores: u32,
    pub performance_cores: u32,
    pub efficient_cores: u32,
    pub logical: Vec<LogicalCpu>,
    pub l1: u64,
    pub l2: u64,
    pub l3: u64,
    pub virtualization: bool,
}

impl CpuTopology {
    pub fn hybrid(&self) -> bool {
        self.efficient_cores > 0
    }

    /// Affinity mask within group 0 for the cores matching `pick`.
    pub fn mask(&self, pick: impl Fn(&LogicalCpu) -> bool) -> usize {
        self.logical
            .iter()
            .filter(|c| c.group == 0 && pick(c))
            .fold(0, |mask, c| mask | (1usize << c.number))
    }

    pub fn read() -> Self {
        let mut topo = Self::default();
        let key = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
        topo.name = registry::read_string(HKEY_LOCAL_MACHINE, key, "ProcessorNameString")
            .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_else(|| "Processor".into());
        topo.base_mhz = registry::read_u32(HKEY_LOCAL_MACHINE, key, "~MHz").unwrap_or(0);
        // PF_VIRT_FIRMWARE_ENABLED reads false when a hypervisor already owns the feature.
        topo.virtualization = unsafe { IsProcessorFeaturePresent(PROCESSOR_FEATURE_ID(21)) }
            .as_bool()
            || hypervisor_present();
        topo.read_relations();
        topo
    }

    fn read_relations(&mut self) {
        let mut len = 0u32;
        unsafe {
            let _ = GetLogicalProcessorInformationEx(RelationAll, None, &mut len);
        }
        if len == 0 {
            return;
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ptr = buf.as_mut_ptr().cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
        if unsafe { GetLogicalProcessorInformationEx(RelationAll, Some(ptr), &mut len) }.is_err() {
            return;
        }
        let mut classes = Vec::new();
        let mut offset = 0usize;
        while offset + 8 <= len as usize {
            // SAFETY: Windows wrote `len` bytes of variable-size records; `Size` steps over each.
            let record = unsafe {
                &*buf
                    .as_ptr()
                    .cast::<u8>()
                    .add(offset)
                    .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>()
            };
            unsafe {
                match record.Relationship {
                    r if r == RelationProcessorCore => {
                        let core = &record.Anonymous.Processor;
                        self.add_core(core);
                        classes.push(core.EfficiencyClass);
                    }
                    r if r == RelationProcessorPackage => self.sockets += 1,
                    r if r == RelationCache => self.add_cache(&record.Anonymous.Cache),
                    _ => {}
                }
            }
            if record.Size == 0 {
                break;
            }
            offset += record.Size as usize;
        }
        self.cores = classes.len() as u32;
        let best = classes.iter().copied().max().unwrap_or(0);
        for cpu in &mut self.logical {
            cpu.efficient = classes[cpu.core as usize] < best;
        }
        self.efficient_cores = classes.iter().filter(|&&c| c < best).count() as u32;
        self.performance_cores = self.cores - self.efficient_cores;
        self.logical.sort_by_key(|c| (c.group, c.number));
    }

    unsafe fn add_core(&mut self, core: &PROCESSOR_RELATIONSHIP) {
        let index = self.logical.iter().map(|c| c.core + 1).max().unwrap_or(0);
        let groups = unsafe {
            std::slice::from_raw_parts(core.GroupMask.as_ptr(), core.GroupCount as usize)
        };
        let mut first = true;
        for GROUP_AFFINITY { Mask, Group, .. } in groups {
            for number in 0..usize::BITS as u8 {
                if *Mask & (1usize << number) != 0 {
                    self.logical.push(LogicalCpu {
                        group: *Group,
                        number,
                        core: index,
                        efficient: false,
                        smt_sibling: !first,
                    });
                    first = false;
                }
            }
        }
    }

    fn add_cache(&mut self, cache: &CACHE_RELATIONSHIP) {
        let size = cache.CacheSize as u64;
        match cache.Level {
            1 => self.l1 += size,
            2 => self.l2 += size,
            3 => self.l3 += size,
            _ => {}
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn hypervisor_present() -> bool {
    std::arch::x86_64::__cpuid(1).ecx & (1 << 31) != 0
}

#[cfg(not(target_arch = "x86_64"))]
fn hypervisor_present() -> bool {
    false
}

/// The invariant counter Windows charges process cycles against, or 0 where there is none.
#[cfg(target_arch = "x86_64")]
pub fn timestamp_counter() -> u64 {
    unsafe { std::arch::x86_64::_rdtsc() }
}

#[cfg(not(target_arch = "x86_64"))]
pub fn timestamp_counter() -> u64 {
    0
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CoreLoad {
    /// 0-100.
    pub total: f32,
    /// The part of `total` spent in the kernel, drivers and interrupts.
    pub kernel: f32,
    pub mhz: u32,
}

#[derive(Clone, Debug, Default)]
pub struct CpuSample {
    pub total: f32,
    pub kernel: f32,
    /// Time spent on hardware interrupts and deferred driver work. High values mean driver trouble.
    pub interrupt: f32,
    pub cores: Vec<CoreLoad>,
    pub mhz: u32,
    pub max_core_mhz: u32,
    /// Below 100 when firmware is holding the clock back for heat or power.
    pub limit_percent: Option<f32>,
    pub context_switches: f64,
    pub system_calls: f64,
    pub interrupts: f64,
}

#[derive(Clone, Copy, Default)]
struct Times {
    idle: i64,
    kernel: i64,
    user: i64,
    interrupt: i64,
    count: u32,
}

pub struct CpuSampler {
    buf: QueryBuf,
    last: Vec<Times>,
    last_perf: Option<(u32, u32)>,
    clocks: Option<Clocks>,
    /// Opening performance counters takes Windows a quarter of a second, so it happens on the side
    /// and the first samples simply have no clock speeds.
    opening: Option<Receiver<Clocks>>,
    logical: Vec<LogicalCpu>,
}

struct Clocks {
    query: Pdh,
    performance: Counter,
    frequency: Counter,
    limit: Option<Counter>,
}

impl Clocks {
    fn open() -> Option<Self> {
        let mut query = Pdh::open()?;
        let performance = query.add(r"\Processor Information(*)\% Processor Performance")?;
        let frequency = query.add(r"\Processor Information(*)\Processor Frequency")?;
        let limit = query.add(r"\Processor Information(_Total)\% Performance Limit");
        query.collect();
        Some(Self { query, performance, frequency, limit })
    }
}

impl CpuSampler {
    pub fn new(topology: &CpuTopology) -> Self {
        let (send, opening) = channel();
        std::thread::spawn(move || {
            if let Some(clocks) = Clocks::open() {
                let _ = send.send(clocks);
            }
        });
        Self {
            buf: QueryBuf::with_capacity(16 << 10),
            last: Vec::new(),
            last_perf: None,
            clocks: None,
            opening: Some(opening),
            logical: topology.logical.clone(),
        }
    }

    fn read_times(&mut self) -> Vec<Times> {
        let mut out = Vec::with_capacity(self.logical.len());
        for group in 0..unsafe { GetActiveProcessorGroupCount() } {
            let count = unsafe { GetActiveProcessorCount(group) } as usize;
            let bytes = self.buf.fill(|ptr, len, needed| unsafe {
                nt::NtQuerySystemInformationEx(
                    nt::SYSTEM_PROCESSOR_PERFORMANCE,
                    (&raw const group).cast(),
                    2,
                    ptr,
                    len,
                    needed,
                )
            });
            let Ok(bytes) = bytes else { continue };
            for i in 0..count {
                let at = i * size_of::<SystemProcessorPerformanceInformation>();
                let Some(t) = nt::read_at::<SystemProcessorPerformanceInformation>(bytes, at)
                else {
                    break;
                };
                out.push(Times {
                    idle: t.idle_time,
                    kernel: t.kernel_time,
                    user: t.user_time,
                    interrupt: t.dpc_time + t.interrupt_time,
                    count: t.interrupt_count,
                });
            }
        }
        out
    }

    /// Load since the previous call. The first call only sets the baseline.
    pub fn sample(&mut self, seconds: f64) -> CpuSample {
        let now = self.read_times();
        let mut sample =
            CpuSample { cores: vec![CoreLoad::default(); now.len()], ..Default::default() };
        if self.last.len() == now.len() && !now.is_empty() {
            let (mut busy, mut kernel, mut interrupt, mut all, mut count) = (0, 0, 0, 0, 0u64);
            for ((t, p), core) in now.iter().zip(&self.last).zip(&mut sample.cores) {
                let (idle, k, u) = (t.idle - p.idle, t.kernel - p.kernel, t.user - p.user);
                // NT counts idle time as kernel time.
                let whole = (k + u).max(1);
                let work = (whole - idle).clamp(0, whole);
                let in_kernel = (k - idle).clamp(0, whole);
                core.total = 100.0 * work as f32 / whole as f32;
                core.kernel = 100.0 * in_kernel as f32 / whole as f32;
                busy += work;
                kernel += in_kernel;
                interrupt += t.interrupt - p.interrupt;
                all += whole;
                count += t.count.wrapping_sub(p.count) as u64;
            }
            sample.total = 100.0 * busy as f32 / all as f32;
            sample.kernel = 100.0 * kernel as f32 / all as f32;
            sample.interrupt = (100.0 * interrupt as f32 / all as f32).clamp(0.0, 100.0);
            sample.interrupts = count as f64 / seconds;
        }
        self.last = now;
        self.sample_counters(&mut sample, seconds);
        self.sample_clocks(&mut sample);
        sample
    }

    fn sample_counters(&mut self, sample: &mut CpuSample, seconds: f64) {
        let Ok(bytes) = self.buf.query_system(nt::SYSTEM_PERFORMANCE) else {
            return;
        };
        let Some(p) = nt::read_at::<SystemPerformanceInformation>(bytes, 0) else {
            return;
        };
        if let Some((switches, calls)) = self.last_perf {
            sample.context_switches = p.context_switches.wrapping_sub(switches) as f64 / seconds;
            sample.system_calls = p.system_calls.wrapping_sub(calls) as f64 / seconds;
        }
        self.last_perf = Some((p.context_switches, p.system_calls));
    }

    fn sample_clocks(&mut self, sample: &mut CpuSample) {
        match self.opening.as_ref().map(Receiver::try_recv) {
            Some(Ok(clocks)) => {
                self.clocks = Some(clocks);
                self.opening = None;
            }
            Some(Err(TryRecvError::Disconnected)) => self.opening = None,
            _ => {}
        }
        let Some(clocks) = &mut self.clocks else { return };
        if !clocks.query.collect() {
            return;
        }
        let index = |name: &str| -> Option<usize> {
            let (group, number) = name.split_once(',')?;
            let (group, number) = (group.parse::<u16>().ok()?, number.parse::<u8>().ok()?);
            self.logical.iter().position(|c| c.group == group && c.number == number)
        };
        let mut nominal = vec![0.0; sample.cores.len()];
        clocks.query.values(clocks.frequency, |name, mhz| {
            if let Some(slot) = index(&name).and_then(|i| nominal.get_mut(i)) {
                *slot = mhz;
            }
        });
        clocks.query.values(clocks.performance, |name, percent| {
            if let Some(i) = index(&name)
                && let (Some(core), Some(base)) = (sample.cores.get_mut(i), nominal.get(i))
            {
                core.mhz = (base * percent / 100.0).round() as u32;
            }
        });
        let clocks_seen = sample.cores.iter().filter(|c| c.mhz > 0).count().max(1);
        let sum: u64 = sample.cores.iter().map(|c| c.mhz as u64).sum();
        sample.mhz = (sum / clocks_seen as u64) as u32;
        sample.max_core_mhz = sample.cores.iter().map(|c| c.mhz).max().unwrap_or(0);
        sample.limit_percent = clocks.limit.and_then(|c| clocks.query.value(c)).map(|v| v as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn topology_matches_windows() {
        let topo = CpuTopology::read();
        let logical = std::thread::available_parallelism().unwrap().get();
        assert_eq!(topo.logical.len(), logical);
        assert_eq!(topo.cores, topo.performance_cores + topo.efficient_cores);
        assert!(topo.cores >= 1 && topo.cores as usize <= logical);
        assert!(topo.sockets >= 1);
        assert!(topo.l2 > 0);
        assert!(!topo.name.is_empty());
        // Each core contributes exactly one first thread.
        let first = topo.logical.iter().filter(|c| !c.smt_sibling).count();
        assert_eq!(first, topo.cores as usize);
        assert_eq!(topo.mask(|_| true).count_ones() as usize, logical.min(64));
    }

    #[test]
    fn a_spinning_thread_shows_up_as_load() {
        let topo = CpuTopology::read();
        let mut sampler = CpuSampler::new(&topo);
        sampler.sample(1.0);
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(600) {
            std::hint::spin_loop();
        }
        let s = sampler.sample(started.elapsed().as_secs_f64());
        assert_eq!(s.cores.len(), topo.logical.len());
        let one_core = 100.0 / topo.logical.len() as f32;
        assert!(s.total >= one_core * 0.7, "total {} of {}", s.total, one_core);
        assert!(s.total <= 100.0 && s.kernel <= s.total + 0.01);
        assert!(s.context_switches > 0.0);
        // Clock speeds join in once Windows has opened its counters.
        let mut mhz = s.mhz;
        while mhz == 0 && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(50));
            mhz = sampler.sample(0.05).mhz;
        }
        assert!(mhz > 400, "{mhz} MHz");
    }

    #[test]
    fn kernel_counters_agree_with_windows() {
        let mut windows = Pdh::open().unwrap();
        let switches = windows.add(r"\System\Context Switches/sec").unwrap();
        let calls = windows.add(r"\System\System Calls/sec").unwrap();
        let mut sampler = CpuSampler::new(&CpuTopology::read());
        windows.collect();
        sampler.sample(1.0);
        let started = Instant::now();
        std::thread::sleep(Duration::from_secs(1));
        windows.collect();
        let s = sampler.sample(started.elapsed().as_secs_f64());
        for (name, ours, theirs) in [
            ("context switches", s.context_switches, windows.value(switches).unwrap()),
            ("system calls", s.system_calls, windows.value(calls).unwrap()),
        ] {
            let ratio = ours / theirs;
            assert!((0.7..1.4).contains(&ratio), "{name}: {ours:.0} against {theirs:.0}");
        }
    }
}
