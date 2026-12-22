//! GPU load per engine and per process, video memory, temperature and power.
//!
//! This asks the graphics kernel directly (the source Task Manager uses) instead of going through
//! the "GPU Engine" performance counters, which create thousands of instances and are slow to read.

use super::from_wide;
use std::time::Instant;
use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_ADAPTER_PERFDATA, D3DKMT_ADAPTERINFO, D3DKMT_ADAPTERREGISTRYINFO, D3DKMT_CLOSEADAPTER,
    D3DKMT_ENUMADAPTERS2, D3DKMT_NODE_PERFDATA, D3DKMT_NODEMETADATA, D3DKMT_QUERYADAPTERINFO,
    D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_ADAPTER, D3DKMT_QUERYSTATISTICS_NODE,
    D3DKMT_QUERYSTATISTICS_PROCESS_ADAPTER, D3DKMT_QUERYSTATISTICS_PROCESS_NODE,
    D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT, D3DKMT_QUERYSTATISTICS_SEGMENT, D3DKMT_SEGMENTSIZEINFO,
    D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo, D3DKMTQueryStatistics,
    KMTQAITYPE_ADAPTERPERFDATA, KMTQAITYPE_ADAPTERREGISTRYINFO, KMTQAITYPE_ADAPTERTYPE,
    KMTQAITYPE_GETSEGMENTSIZE, KMTQAITYPE_NODEMETADATA, KMTQAITYPE_NODEPERFDATA,
    KMTQAITYPE_UMD_DRIVER_VERSION, KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Foundation::{HANDLE, LUID};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Engine {
    ThreeD,
    Compute,
    Copy,
    VideoDecode,
    VideoEncode,
    VideoProcessing,
    Other,
}

impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Self::ThreeD => "3D",
            Self::Compute => "Compute",
            Self::Copy => "Copy",
            Self::VideoDecode => "Video decode",
            Self::VideoEncode => "Video encode",
            Self::VideoProcessing => "Video processing",
            Self::Other => "Other",
        }
    }

    fn from_node(kind: i32, name: &str) -> Self {
        match kind {
            1 => Self::ThreeD,
            2 => Self::VideoDecode,
            3 => Self::VideoEncode,
            4 => Self::VideoProcessing,
            6 => Self::Copy,
            // Vendors report compute queues as "other" with a name.
            _ if name.to_ascii_lowercase().contains("compute") => Self::Compute,
            _ if name.to_ascii_lowercase().contains("cuda") => Self::Compute,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuInfo {
    pub name: String,
    pub driver: String,
    pub dedicated_total: u64,
    pub shared_total: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuSample {
    /// The busiest engine, 0-100. Same definition as Task Manager.
    pub usage: f32,
    pub engines: Vec<(Engine, f32)>,
    pub dedicated_used: u64,
    pub shared_used: u64,
}

impl GpuSample {
    /// Several engines can be of the same kind; the busiest one speaks for them.
    fn note(&mut self, engine: Engine, used: f32) {
        match self.engines.iter_mut().find(|(e, _)| *e == engine) {
            Some((_, best)) => *best = best.max(used),
            None => self.engines.push((engine, used)),
        }
        self.usage = self.usage.max(used);
    }
}

/// What the card measures about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuSensors {
    pub temperature: Option<f32>,
    /// Share of the board's power limit.
    pub power_percent: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub core_mhz: Option<u32>,
    pub memory_mhz: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuUse {
    pub usage: f32,
    pub engine: Option<Engine>,
    pub dedicated: u64,
    pub shared: u64,
}

struct Adapter {
    handle: u32,
    luid: LUID,
    info: GpuInfo,
    nodes: Vec<Engine>,
    /// Whether each memory segment is system memory shared with the CPU.
    segments: Vec<bool>,
    last: Vec<NodeTime>,
}

/// Running time of one engine at the last look. The counter can be negative, so "not looked yet"
/// needs to be told apart from any value.
#[derive(Clone, Copy, Debug, Default)]
struct NodeTime {
    seen: Option<(i64, Instant)>,
    /// Samples to sit out, for an engine that was idle.
    skip: u8,
}

impl NodeTime {
    /// Percent of the time since the last look that the engine was running.
    fn advance(&mut self, time: i64, now: Instant) -> Option<f32> {
        let (last, then) = self.seen.replace((time, now))?;
        let elapsed = (now - then).as_secs_f64() * super::TICKS_PER_SEC;
        self.skip = if time == last { 2 } else { 0 };
        (elapsed > 0.0).then(|| usage(time, last, elapsed))
    }
}

fn usage(time: i64, last: i64, elapsed: f64) -> f32 {
    (100.0 * time.wrapping_sub(last) as f64 / elapsed).clamp(0.0, 100.0) as f32
}

/// Running time per engine for one process, kept by the caller between samples.
#[derive(Clone, Debug, Default)]
pub struct ProcessGpu {
    last: Vec<Option<i64>>,
    /// Samples to sit out, for a process that was not using the GPU.
    skip: u8,
    beat: u8,
}

pub struct GpuSampler {
    adapters: Vec<Adapter>,
    last: Option<Instant>,
    /// Length of the current interval in 100 ns units.
    elapsed: f64,
}

fn query_adapter<T: Default>(
    handle: u32,
    kind: KMTQUERYADAPTERINFOTYPE,
    mut value: T,
) -> Option<T> {
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: handle,
        Type: kind,
        pPrivateDriverData: (&raw mut value).cast(),
        PrivateDriverDataSize: size_of::<T>() as u32,
    };
    unsafe { D3DKMTQueryAdapterInfo(&mut query) }.is_ok().then_some(value)
}

/// Runs a statistics query. The kernel writes the answer into `query` despite the const pointer.
fn statistics(query: &mut D3DKMT_QUERYSTATISTICS) -> bool {
    unsafe { D3DKMTQueryStatistics(&raw mut *query) }.is_ok()
}

fn known(value: u32) -> Option<u32> {
    (value > 0 && value < u32::MAX).then_some(value)
}

impl GpuSampler {
    pub fn open() -> Self {
        let mut found = [D3DKMT_ADAPTERINFO::default(); 32];
        let mut list =
            D3DKMT_ENUMADAPTERS2 { NumAdapters: found.len() as u32, pAdapters: found.as_mut_ptr() };
        let mut adapters = Vec::new();
        if unsafe { D3DKMTEnumAdapters2(&mut list) }.is_ok() {
            for a in &found[..(list.NumAdapters as usize).min(found.len())] {
                match Adapter::describe(a) {
                    Some(adapter) => adapters.push(adapter),
                    None => close(a.hAdapter),
                }
            }
        }
        // Discrete cards first: they are what people mean by "the GPU".
        adapters.sort_by_key(|a| std::cmp::Reverse(a.info.dedicated_total));
        Self { adapters, last: None, elapsed: 0.0 }
    }

    pub fn infos(&self) -> Vec<GpuInfo> {
        self.adapters.iter().map(|a| a.info.clone()).collect()
    }

    /// In the order of [`Self::infos`]. The driver has to ask the card and takes several
    /// milliseconds, so this is read less often than the rest.
    pub fn sensors(&self) -> Vec<GpuSensors> {
        self.adapters.iter().map(Adapter::sensors).collect()
    }

    /// Call once per sample, before any [`Self::process`] call.
    pub fn sample(&mut self) -> Vec<GpuSample> {
        let now = Instant::now();
        self.elapsed = self.last.map_or(0.0, |t| (now - t).as_secs_f64() * super::TICKS_PER_SEC);
        self.last = Some(now);
        self.adapters.iter_mut().map(Adapter::sample).collect()
    }

    /// GPU use of one process. `handle` needs PROCESS_QUERY_INFORMATION.
    pub fn process(&self, handle: HANDLE, state: &mut ProcessGpu) -> GpuUse {
        let mut out = GpuUse::default();
        if state.skip > 0 {
            state.skip -= 1;
            return out;
        }
        let mut slot = 0;
        for a in &self.adapters {
            let first = slot;
            slot += a.nodes.len();
            // Most processes have never touched the GPU. One cheap call rules them out.
            let mut query = a.query(D3DKMT_QUERYSTATISTICS_PROCESS_ADAPTER, handle);
            if !statistics(&mut query)
                || unsafe { query.QueryResult.ProcessAdapterInformation.NodeCount } == 0
            {
                continue;
            }
            if state.last.len() < slot {
                state.last.resize(slot, None);
                state.beat = (handle.0 as usize / 4 % 8) as u8;
            }
            for (node, engine) in a.nodes.iter().enumerate() {
                // A card has a dozen engines or more and most programs use one or two, so the
                // ones it has never used are only looked at every eighth time.
                if state.last[first + node] == Some(0) && state.beat != 0 {
                    continue;
                }
                let mut query = a.query(D3DKMT_QUERYSTATISTICS_PROCESS_NODE, handle);
                query.Anonymous.QueryProcessNode.NodeId = node as u32;
                if !statistics(&mut query) {
                    continue;
                }
                let time = unsafe { query.QueryResult.ProcessNodeInformation.RunningTime };
                // Coming from zero covers an unknown stretch of time, so it only sets the start.
                let Some(last) = state.last[first + node].replace(time).filter(|t| *t != 0) else {
                    continue;
                };
                if self.elapsed <= 0.0 {
                    continue;
                }
                let used = usage(time, last, self.elapsed);
                if used > out.usage {
                    out.usage = used;
                    out.engine = Some(*engine);
                }
            }
            for (segment, shared) in a.segments.iter().enumerate() {
                let mut query = a.query(D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT, handle);
                query.Anonymous.QueryProcessSegment.SegmentId = segment as u32;
                if statistics(&mut query) {
                    let bytes =
                        unsafe { query.QueryResult.ProcessSegmentInformation.BytesCommitted };
                    *(if *shared { &mut out.shared } else { &mut out.dedicated }) += bytes;
                }
            }
        }
        state.beat = (state.beat + 1) % 8;
        if state.last.is_empty() {
            // Look again in a few seconds, on a different beat for each process.
            state.skip = 4 + (handle.0 as usize / 4 % 6) as u8;
        }
        out
    }
}

fn close(handle: u32) {
    unsafe {
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: handle });
    }
}

impl Drop for GpuSampler {
    fn drop(&mut self) {
        for a in &self.adapters {
            close(a.handle);
        }
    }
}

impl Adapter {
    fn query(
        &self,
        kind: windows::Wdk::Graphics::Direct3D::D3DKMT_QUERYSTATISTICS_TYPE,
        process: HANDLE,
    ) -> D3DKMT_QUERYSTATISTICS {
        D3DKMT_QUERYSTATISTICS {
            Type: kind,
            AdapterLuid: self.luid,
            hProcess: process,
            ..Default::default()
        }
    }

    fn describe(a: &D3DKMT_ADAPTERINFO) -> Option<Self> {
        const SOFTWARE_DEVICE: u32 = 1 << 2;
        const RENDER_SUPPORTED: u32 = 1;
        let flags = query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERTYPE, 0u32)?;
        if flags & SOFTWARE_DEVICE != 0 || flags & RENDER_SUPPORTED == 0 {
            return None;
        }
        let names = query_adapter(
            a.hAdapter,
            KMTQAITYPE_ADAPTERREGISTRYINFO,
            Zeroed::<D3DKMT_ADAPTERREGISTRYINFO>::default(),
        );
        let sizes =
            query_adapter(a.hAdapter, KMTQAITYPE_GETSEGMENTSIZE, D3DKMT_SEGMENTSIZEINFO::default())
                .unwrap_or_default();
        let driver = query_adapter(a.hAdapter, KMTQAITYPE_UMD_DRIVER_VERSION, 0u64).unwrap_or(0);
        let mut out = Self {
            handle: a.hAdapter,
            luid: a.AdapterLuid,
            info: GpuInfo {
                name: names
                    .map(|n| from_wide(&unsafe { n.get() }.AdapterString))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "Graphics adapter".into()),
                driver: match driver {
                    0 => String::new(),
                    v => format!(
                        "{}.{}.{}.{}",
                        v >> 48,
                        (v >> 32) & 0xFFFF,
                        (v >> 16) & 0xFFFF,
                        v & 0xFFFF
                    ),
                },
                dedicated_total: sizes.DedicatedVideoMemorySize,
                shared_total: sizes.SharedSystemMemorySize,
            },
            nodes: Vec::new(),
            segments: Vec::new(),
            last: Vec::new(),
        };
        let mut query = out.query(D3DKMT_QUERYSTATISTICS_ADAPTER, HANDLE::default());
        if !statistics(&mut query) {
            return None;
        }
        let (nodes, segments) = unsafe {
            let info = &query.QueryResult.AdapterInformation;
            (info.NodeCount, info.NbSegments)
        };
        for node in 0..nodes {
            let mut meta = Zeroed::<D3DKMT_NODEMETADATA>::default();
            unsafe { meta.get_mut() }.NodeOrdinalAndAdapterIndex = node;
            let engine = query_adapter(a.hAdapter, KMTQAITYPE_NODEMETADATA, meta).map(|m| {
                let data = unsafe { m.get() }.NodeData;
                let name = data.FriendlyName;
                Engine::from_node({ data.EngineType }.0, &from_wide(&name))
            });
            out.nodes.push(engine.unwrap_or(Engine::Other));
        }
        for segment in 0..segments {
            let mut query = out.query(D3DKMT_QUERYSTATISTICS_SEGMENT, HANDLE::default());
            query.Anonymous.QuerySegment.SegmentId = segment;
            let shared = statistics(&mut query)
                && unsafe { query.QueryResult.SegmentInformation.Aperture } != 0;
            out.segments.push(shared);
        }
        out.last = vec![NodeTime::default(); out.nodes.len()];
        Some(out)
    }

    fn sample(&mut self) -> GpuSample {
        let mut out = GpuSample::default();
        for node in 0..self.nodes.len() {
            let engine = self.nodes[node];
            // Each of these takes the kernel a quarter of a millisecond, and a card has a dozen
            // engines or more. The idle ones are looked at every third time.
            if self.last[node].skip > 0 {
                self.last[node].skip -= 1;
                out.note(engine, 0.0);
                continue;
            }
            let mut query = self.query(D3DKMT_QUERYSTATISTICS_NODE, HANDLE::default());
            query.Anonymous.QueryNode.NodeId = node as u32;
            if !statistics(&mut query) {
                continue;
            }
            let time = unsafe { query.QueryResult.NodeInformation.GlobalInformation.RunningTime };
            if let Some(used) = self.last[node].advance(time, Instant::now()) {
                out.note(engine, used);
            }
        }
        out.engines.sort_by_key(|(e, _)| *e);
        for (segment, shared) in self.segments.iter().enumerate() {
            let mut query = self.query(D3DKMT_QUERYSTATISTICS_SEGMENT, HANDLE::default());
            query.Anonymous.QuerySegment.SegmentId = segment as u32;
            if statistics(&mut query) {
                let bytes = unsafe { query.QueryResult.SegmentInformation.BytesResident };
                *(if *shared { &mut out.shared_used } else { &mut out.dedicated_used }) += bytes;
            }
        }
        out
    }

    fn sensors(&self) -> GpuSensors {
        let mut out = GpuSensors::default();
        if let Some(p) = query_adapter(
            self.handle,
            KMTQAITYPE_ADAPTERPERFDATA,
            D3DKMT_ADAPTER_PERFDATA::default(),
        ) {
            out.temperature = known(p.Temperature).map(|t| t as f32 / 10.0);
            out.power_percent = known(p.Power).map(|t| t as f32 / 10.0);
            out.fan_rpm = known(p.FanRPM);
            out.memory_mhz = known((p.MemoryFrequency / 1_000_000) as u32);
        }
        if let Some(p) =
            query_adapter(self.handle, KMTQAITYPE_NODEPERFDATA, D3DKMT_NODE_PERFDATA::default())
        {
            out.core_mhz = known((p.Frequency / 1_000_000) as u32);
        }
        out
    }
}

/// Zero-initialised storage for driver structs that do not implement `Default`.
#[repr(transparent)]
struct Zeroed<T>(std::mem::MaybeUninit<T>);

impl<T> Default for Zeroed<T> {
    fn default() -> Self {
        Self(std::mem::MaybeUninit::zeroed())
    }
}

impl<T> Zeroed<T> {
    /// # Safety
    /// All-zero bytes must be a valid `T`, which holds for plain C structs.
    unsafe fn get(&self) -> &T {
        unsafe { self.0.assume_init_ref() }
    }

    /// # Safety
    /// See [`Self::get`].
    unsafe fn get_mut(&mut self) -> &mut T {
        unsafe { self.0.assume_init_mut() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_names() {
        assert_eq!(Engine::from_node(1, ""), Engine::ThreeD);
        assert_eq!(Engine::from_node(0, "Compute_0"), Engine::Compute);
        assert_eq!(Engine::from_node(0, "Security"), Engine::Other);
    }

    #[test]
    fn counters_below_zero_still_count() {
        // Seen on a real NVIDIA card: the 3D engine's running time was -23,714,404,213.
        let start = Instant::now();
        let mut node = NodeTime::default();
        assert_eq!(
            node.advance(-23_714_404_213, start),
            None,
            "the first look only sets the start"
        );
        let later = start + std::time::Duration::from_secs(1);
        assert_eq!(node.advance(-23_714_404_213 + 2_500_000, later), Some(25.0));
        assert_eq!(node.skip, 0);
        let later = later + std::time::Duration::from_secs(1);
        assert_eq!(node.advance(-23_711_904_213, later), Some(0.0));
        assert!(node.skip > 0, "idle engines are looked at less often");
        assert_eq!(usage(i64::MIN, i64::MAX, 1e7), 0.00001, "wrapping around is not a crash");
    }

    #[test]
    fn samples_stay_in_range() {
        let mut gpus = GpuSampler::open();
        gpus.sample();
        std::thread::sleep(std::time::Duration::from_millis(120));
        for (info, s) in gpus.infos().iter().zip(gpus.sample()) {
            assert!((0.0..=100.0).contains(&s.usage), "{}: {}", info.name, s.usage);
            assert!(s.engines.iter().all(|(_, v)| *v <= s.usage));
            if info.dedicated_total > 0 {
                assert!(s.dedicated_used <= info.dedicated_total * 2);
            }
        }
        let sensors = gpus.sensors();
        assert_eq!(sensors.len(), gpus.infos().len());
        for t in sensors.iter().filter_map(|s| s.temperature) {
            assert!((1.0..130.0).contains(&t), "{t} C");
        }
    }
}
