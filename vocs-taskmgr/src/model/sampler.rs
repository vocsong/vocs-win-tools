//! Takes one complete picture of the system at a time.
//!
//! The counters Windows keeps only ever grow, so every "per second" here is the difference to the
//! previous picture. Facts that do not change are read once per process and reused.

use super::files::Versions;
use super::snapshot::{Cost, DiskState, GpuState, NetState, Proc, Snapshot, Status, Usage};
use crate::sys::conns::{Conn, ConnReader};
use crate::sys::cpu::{CpuSampler, CpuTopology, timestamp_counter};
use crate::sys::disk::{self, Disk, DiskHealth, Volume};
use crate::sys::gpu::{GpuInfo, GpuSampler, GpuSensors, GpuUse, ProcessGpu};
use crate::sys::memory::MemorySampler;
use crate::sys::netif::{self, AdapterAddresses, NetSampler};
use crate::sys::process::{ProcKey, ProcessReader, RawProcess};
use crate::sys::procinfo::{self, InfoReader, ProcInfo};
use crate::sys::services::Service;
use crate::sys::version::VersionInfo;
use crate::sys::{Handle, TICKS_PER_SEC, now_filetime, winlist};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Storage::FileSystem::GetLogicalDrives;
use windows::Win32::System::SystemInformation::GetTickCount64;

/// How long a new or ended process stays marked in the list.
const MARK_FOR: Duration = Duration::from_secs(4);
/// Seconds over which the processor share in lists is smoothed.
const SMOOTH_OVER: f64 = 2.5;
/// Working folders can change, so each one is read again about this often.
const FOLDER_ROUNDS: u64 = 30;

/// Things too slow to read with every sample. Another thread keeps them up to date.
#[derive(Clone, Default)]
pub struct Slow {
    pub services: Arc<Vec<Service>>,
    pub volumes: Arc<Vec<Volume>>,
    pub addresses: Arc<HashMap<u64, AdapterAddresses>>,
    /// By disk index.
    pub health: Arc<HashMap<u32, DiskHealth>>,
    /// In the order of the graphics adapters.
    pub sensors: Arc<Vec<GpuSensors>>,
}

#[derive(Clone, Copy, Default)]
struct Totals {
    cycles: u64,
    cpu_time: i64,
    read: u64,
    write: u64,
    net: Option<u64>,
    switches: u64,
    faults: u32,
    hard_faults: u32,
}

struct Tracked {
    name: Arc<str>,
    info: Arc<ProcInfo>,
    /// `None` until the file has been looked at.
    version: Option<Option<Arc<VersionInfo>>>,
    handle: Option<Handle>,
    gpu: ProcessGpu,
    last: Totals,
    /// `None` until there are two readings to compare.
    smooth: Option<f32>,
    /// When it was noticed, or `None` if it was already running at the first look.
    seen: Option<Instant>,
    titles: Arc<[Arc<str>]>,
    ports: Arc<[u16]>,
}

#[derive(Clone, Debug)]
pub struct Ended {
    pub key: ProcKey,
    pub name: Arc<str>,
    pub parent: Option<Arc<str>>,
    pub command: Option<Arc<str>>,
    pub code: Option<u32>,
    pub at: i64,
}

/// A picture and what changed since the one before.
pub struct Tick {
    pub snapshot: Snapshot,
    pub started: Vec<ProcKey>,
    pub ended: Vec<Ended>,
}

pub struct Sampler {
    processes: ProcessReader,
    info: InfoReader,
    cpu: CpuSampler,
    logical: f64,
    memory: MemorySampler,
    gpu: GpuSampler,
    gpus: Vec<GpuInfo>,
    disks: Vec<Disk>,
    drives: u32,
    net: NetSampler,
    conns: ConnReader,
    tracked: HashMap<ProcKey, Tracked>,
    /// Recently ended processes and when that was noticed.
    gone: HashMap<ProcKey, Instant>,
    last: Option<(Instant, u64)>,
    seq: u64,
    hosted: HashMap<u32, Arc<[Arc<str>]>>,
    hosted_from: Option<Arc<Vec<Service>>>,
    no_text: Arc<[Arc<str>]>,
    no_ports: Arc<[u16]>,
}

fn micros(since: Instant) -> u32 {
    since.elapsed().as_micros().min(u32::MAX as u128) as u32
}

/// Keeps the old allocation when nothing changed.
fn share<T: PartialEq + Clone>(old: &Arc<[T]>, new: &[T]) -> Arc<[T]> {
    if **old == *new { old.clone() } else { new.into() }
}

impl Sampler {
    pub fn new(topology: &CpuTopology) -> Self {
        let gpu = GpuSampler::open();
        Self {
            processes: ProcessReader::default(),
            info: InfoReader::default(),
            cpu: CpuSampler::new(topology),
            logical: topology.logical.len().max(1) as f64,
            memory: MemorySampler::default(),
            gpus: gpu.infos(),
            gpu,
            disks: Vec::new(),
            drives: 0,
            net: NetSampler::default(),
            conns: ConnReader::default(),
            tracked: HashMap::with_capacity(1024),
            gone: HashMap::new(),
            last: None,
            seq: 0,
            hosted: HashMap::new(),
            hosted_from: None,
            no_text: Arc::new([]),
            no_ports: Arc::new([]),
        }
    }

    /// `previous` is the last picture, used to keep showing processes that have just ended.
    pub fn tick(
        &mut self,
        previous: Option<&Snapshot>,
        slow: &Slow,
        versions: Option<&Versions>,
    ) -> Result<Tick, String> {
        self.tick_with(previous, slow, versions, ProcessReader::read)
    }

    fn tick_with(
        &mut self,
        previous: Option<&Snapshot>,
        slow: &Slow,
        versions: Option<&Versions>,
        read: impl FnOnce(&mut ProcessReader) -> Result<Vec<RawProcess>, i32>,
    ) -> Result<Tick, String> {
        let begin = Instant::now();
        // Never advance a counter, clock or process lifetime without an actual sample.
        let raw = read(&mut self.processes)
            .map_err(|status| format!("Cannot read the process list (0x{status:08X})."))?;
        if raw.is_empty() {
            return Err("Windows returned an empty process list.".into());
        }
        let mut cost = Cost::default();
        self.seq += 1;

        let (now, tsc) = (Instant::now(), timestamp_counter());
        let first = self.last.is_none();
        let (seconds, cycles) = match self.last.replace((now, tsc)) {
            Some((then, before)) => {
                ((now - then).as_secs_f64().max(0.001), tsc.saturating_sub(before) as f64)
            }
            None => (1.0, 0.0),
        };
        cost.list = micros(begin);

        let t = Instant::now();
        let started = self.meet(&raw, now, first);
        cost.details = micros(t);

        let t = Instant::now();
        let gpu_samples = self.gpu.sample();
        let mut gpu_use: HashMap<ProcKey, GpuUse> = HashMap::new();
        for (key, p) in &mut self.tracked {
            if let Some(h) = &p.handle {
                let used = self.gpu.process(h.0, &mut p.gpu);
                if used != GpuUse::default() {
                    gpu_use.insert(*key, used);
                }
            }
        }
        cost.gpu = micros(t);

        let t = Instant::now();
        let cpu = self.cpu.sample(seconds);
        let memory = self.memory.sample(seconds);
        let disks = self.sample_disks(slow);
        cost.system = micros(t);

        let t = Instant::now();
        let adapters = self.net.sample(seconds);
        let (net_in, net_out) = netif::totals(&adapters);
        let conns = self.conns.read();
        let sockets = sockets_by_pid(&conns);
        cost.network = micros(t);

        let t = Instant::now();
        let windows = winlist::app_windows();
        let windows = winlist::by_process(&windows);
        cost.windows = micros(t);

        let t = Instant::now();
        self.map_services(slow);
        cost.services = micros(t);

        let at = now_filetime();
        let running: HashMap<u32, ProcKey> = raw.iter().map(|p| (p.key.pid, p.key)).collect();
        let compressed = raw.iter().find(|p| p.name == "Memory Compression").map_or(0, |p| p.ws);
        let alpha = (1.0 - (-seconds / SMOOTH_OVER).exp()) as f32;
        let mut procs = Vec::with_capacity(raw.len() + 16);
        for r in &raw {
            let Some(t) = self.tracked.get_mut(&r.key) else { continue };
            let net_total = t.handle.as_ref().and_then(|h| procinfo::network_bytes(h.0));
            let totals = Totals {
                cycles: r.cycles,
                cpu_time: r.user_time + r.kernel_time,
                read: r.read_bytes,
                write: r.write_bytes,
                net: net_total,
                switches: r.context_switches,
                faults: r.page_faults,
                hard_faults: r.hard_faults,
            };
            let last = std::mem::replace(&mut t.last, totals);
            let per_second = |now: u64, then: u64| now.saturating_sub(then) as f64 / seconds;
            let share = if cycles > 0.0 && r.cycles > 0 {
                r.cycles.saturating_sub(last.cycles) as f64 / (cycles * self.logical)
            } else {
                (totals.cpu_time - last.cpu_time).max(0) as f64
                    / (seconds * TICKS_PER_SEC * self.logical)
            };
            let cpu = if first { 0.0 } else { (share * 100.0).clamp(0.0, 100.0) as f32 };
            if !first {
                let before = t.smooth.unwrap_or(cpu);
                t.smooth = Some(before + (cpu - before) * alpha);
            }
            let used = gpu_use.get(&r.key).copied().unwrap_or_default();
            let mine = windows.get(&r.key.pid);
            let titles: Vec<Arc<str>> =
                mine.map(|w| w.iter().map(|w| w.title.clone()).collect()).unwrap_or_default();
            t.titles = share_or(&t.titles, &titles, &self.no_text);
            let (ports, connections) = match sockets.get(&r.key.pid) {
                Some(s) => (s.0.as_slice(), s.1),
                None => (&[][..], 0),
            };
            t.ports = share_or(&t.ports, ports, &self.no_ports);
            if t.version.is_none()
                && let (Some(cache), Some(path)) = (versions, &t.info.path)
            {
                t.version = cache.get(path);
            }
            let status = if mine.is_some_and(|w| w.iter().any(|w| w.hung)) {
                Status::NotResponding
            } else if r.suspended {
                Status::Suspended
            } else {
                Status::Running
            };
            let parent = running
                .get(&r.ppid)
                .filter(|k| r.ppid != 0 && k.start <= r.key.start && **k != r.key)
                .copied();
            procs.push(Proc {
                key: r.key,
                ppid: r.ppid,
                parent,
                name: t.name.clone(),
                usage: Usage {
                    cpu,
                    cpu_smooth: t.smooth.unwrap_or(0.0),
                    memory: r.ws_private,
                    commit: r.private,
                    read: if first { 0.0 } else { per_second(r.read_bytes, last.read) },
                    write: if first { 0.0 } else { per_second(r.write_bytes, last.write) },
                    net: net_total.map(|n| match (first, last.net) {
                        (false, Some(then)) => per_second(n, then),
                        _ => 0.0,
                    }),
                    gpu: used.usage,
                    gpu_memory: used.dedicated,
                    threads: r.threads,
                    handles: r.handles,
                },
                status,
                fresh: t.seen.is_some_and(|seen| now - seen < MARK_FOR),
                session: r.session,
                base_priority: r.base_priority,
                cpu_time: totals.cpu_time,
                ws: r.ws,
                ws_peak: r.ws_peak,
                commit_peak: r.private_peak,
                virtual_size: r.virtual_size,
                paged_pool: r.paged_pool,
                nonpaged_pool: r.nonpaged_pool,
                read_total: r.read_bytes,
                write_total: r.write_bytes,
                net_total,
                gpu_engine: used.engine,
                gpu_shared: used.shared,
                context_switches: if first {
                    0.0
                } else {
                    per_second(r.context_switches, last.switches)
                },
                page_faults: rate32(first, r.page_faults, last.faults, seconds),
                hard_faults: rate32(first, r.hard_faults, last.hard_faults, seconds),
                info: t.info.clone(),
                version: t.version.clone().flatten(),
                titles: t.titles.clone(),
                services: self.hosted.get(&r.key.pid).unwrap_or(&self.no_text).clone(),
                ports: t.ports.clone(),
                connections,
            });
        }

        let alive: HashSet<ProcKey> = raw.iter().map(|p| p.key).collect();
        let ended = self.part(&alive, previous, now, at);
        if let Some(previous) = previous {
            self.gone.retain(|key, when| !alive.contains(key) && now - *when < MARK_FOR);
            procs.extend(self.gone.keys().filter_map(|k| previous.get(*k)).map(|p| Proc {
                usage: Usage { net: p.usage.net.map(|_| 0.0), ..Usage::default() },
                status: Status::Exited,
                fresh: false,
                titles: self.no_text.clone(),
                ports: self.no_ports.clone(),
                connections: 0,
                ..p.clone()
            }));
        }
        procs.sort_unstable_by_key(|p| p.key);
        self.refresh_folders();

        let snapshot = Snapshot {
            seq: self.seq,
            at,
            seconds,
            procs,
            cpu,
            memory,
            compressed,
            disks,
            volumes: slow.volumes.clone(),
            gpus: self
                .gpus
                .iter()
                .cloned()
                .zip(gpu_samples)
                .enumerate()
                .map(|(i, (info, sample))| GpuState {
                    info,
                    sample,
                    sensors: slow.sensors.get(i).copied().unwrap_or_default(),
                })
                .collect(),
            nets: adapters
                .into_iter()
                .map(|sample| NetState {
                    addresses: slow.addresses.get(&sample.luid).cloned().unwrap_or_default(),
                    sample,
                })
                .collect(),
            net_in,
            net_out,
            conns: Arc::new(conns),
            services: slow.services.clone(),
            uptime: unsafe { GetTickCount64() } as f64 / 1000.0,
            cost: Cost { total: micros(begin), ..cost },
        };
        Ok(Tick { snapshot, started, ended })
    }

    /// Reads the details of processes seen for the first time.
    fn meet(&mut self, raw: &[RawProcess], now: Instant, first: bool) -> Vec<ProcKey> {
        let mut started = Vec::new();
        for r in raw {
            if self.tracked.contains_key(&r.key) {
                continue;
            }
            let (info, handle) = self.info.read(r.key);
            self.tracked.insert(
                r.key,
                Tracked {
                    name: r.name.as_str().into(),
                    info: Arc::new(info),
                    version: None,
                    handle,
                    gpu: ProcessGpu::default(),
                    // A process born since the last picture did all its work since then, so
                    // counting from zero is right. On the first picture nothing is known yet.
                    last: Totals { net: (!first).then_some(0), ..Default::default() },
                    smooth: None,
                    seen: (!first).then_some(now),
                    titles: self.no_text.clone(),
                    ports: self.no_ports.clone(),
                },
            );
            if !first {
                started.push(r.key);
            }
        }
        started
    }

    /// Lets go of processes that are no longer listed, and notes how they ended.
    fn part(
        &mut self,
        alive: &HashSet<ProcKey>,
        previous: Option<&Snapshot>,
        now: Instant,
        at: i64,
    ) -> Vec<Ended> {
        let missing: Vec<ProcKey> =
            self.tracked.keys().filter(|k| !alive.contains(k)).copied().collect();
        missing
            .into_iter()
            .filter_map(|key| {
                let t = self.tracked.remove(&key)?;
                self.gone.insert(key, now);
                let exit = t.handle.as_ref().and_then(|h| procinfo::exit_of(h.0));
                let parent =
                    previous.and_then(|s| s.get(s.get(key)?.parent?)).map(|p| p.name.clone());
                Some(Ended {
                    key,
                    name: t.name,
                    parent,
                    command: t.info.cmdline.clone(),
                    code: exit.map(|e| e.code),
                    at: exit.map(|e| e.at).filter(|t| *t > 0).unwrap_or(at),
                })
            })
            .collect()
    }

    fn sample_disks(&mut self, slow: &Slow) -> Vec<DiskState> {
        // Plugging in or removing a drive changes this mask.
        let drives = unsafe { GetLogicalDrives() };
        if drives != self.drives || self.disks.is_empty() {
            self.drives = drives;
            self.disks = disk::open_all();
        }
        self.disks
            .iter_mut()
            .map(|d| DiskState {
                sample: d.sample(),
                health: slow.health.get(&d.info.index).copied().unwrap_or_default(),
                info: d.info.clone(),
            })
            .collect()
    }

    /// Which services live in which process, redone only when the list was read again.
    fn map_services(&mut self, slow: &Slow) {
        if self.hosted_from.as_ref().is_some_and(|s| Arc::ptr_eq(s, &slow.services)) {
            return;
        }
        self.hosted_from = Some(slow.services.clone());
        let mut hosted: HashMap<u32, Vec<&Service>> = HashMap::new();
        for s in slow.services.iter().filter(|s| s.pid != 0) {
            hosted.entry(s.pid).or_default().push(s);
        }
        for (key, t) in &mut self.tracked {
            // Without admin rights Windows hides who runs a service and how, but the service
            // settings say the same thing openly.
            if t.info.restricted
                && t.info.cmdline.is_none()
                && let Some(s) = hosted.get(&key.pid).and_then(|s| s.first())
                && !s.config.command.is_empty()
            {
                t.info = Arc::new(ProcInfo {
                    cmdline: Some(s.config.command.clone()),
                    user: Some(account_label(&s.config.account)),
                    ..(*t.info).clone()
                });
            }
        }
        self.hosted = hosted
            .into_iter()
            .map(|(pid, list)| (pid, list.iter().map(|s| s.display.clone()).collect()))
            .collect();
    }

    fn refresh_folders(&mut self) {
        let turn = self.seq % FOLDER_ROUNDS;
        for (key, t) in &mut self.tracked {
            if (key.pid as u64 / 4) % FOLDER_ROUNDS != turn || t.info.cwd.is_none() {
                continue;
            }
            let folder = procinfo::current_folder(*key);
            if folder.is_some() && folder != t.info.cwd {
                Arc::make_mut(&mut t.info).cwd = folder;
            }
        }
    }
}

/// The names Windows itself shows for the built-in service accounts.
fn account_label(account: &str) -> Arc<str> {
    match account.to_ascii_lowercase().as_str() {
        "" | "localsystem" | r"nt authority\system" => "SYSTEM".into(),
        r"nt authority\localservice" => "LOCAL SERVICE".into(),
        r"nt authority\networkservice" => "NETWORK SERVICE".into(),
        _ => account.rsplit('\\').next().unwrap_or(account).into(),
    }
}

fn share_or<T: PartialEq + Clone>(old: &Arc<[T]>, new: &[T], none: &Arc<[T]>) -> Arc<[T]> {
    if new.is_empty() { none.clone() } else { share(old, new) }
}

fn rate32(first: bool, now: u32, then: u32, seconds: f64) -> f64 {
    if first { 0.0 } else { now.wrapping_sub(then) as f64 / seconds }
}

/// Listening TCP ports and the number of open connections, by process.
fn sockets_by_pid(conns: &[Conn]) -> HashMap<u32, (Vec<u16>, u32)> {
    let mut map: HashMap<u32, (Vec<u16>, u32)> = HashMap::new();
    for c in conns {
        let entry = map.entry(c.pid).or_default();
        if c.listening() {
            entry.0.push(c.local.port());
        } else if c.remote.is_some() {
            entry.1 += 1;
        }
    }
    for (ports, _) in map.values_mut() {
        ports.sort_unstable();
        ports.dedup();
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    const NO_WINDOW: u32 = 0x0800_0000;

    fn sampler() -> Sampler {
        Sampler::new(&CpuTopology::read())
    }

    /// A child that sits still until its input closes.
    fn quiet_child() -> Child {
        Command::new("cmd.exe")
            .args(["/d", "/k", "rem"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .creation_flags(NO_WINDOW)
            .spawn()
            .unwrap()
    }

    #[test]
    fn a_failed_read_does_not_start_a_new_interval_or_end_every_process() {
        let mut s = sampler();
        let slow = Slow::default();
        let raw = ProcessReader::default().read().unwrap();
        let one = s.tick_with(None, &slow, None, |_| Ok(raw.clone())).unwrap();
        let previous = Some(&one.snapshot);
        let baseline = s.last;
        assert!(s.tick_with(previous, &slow, None, |_| Err(-1)).is_err());
        assert!(s.tick_with(previous, &slow, None, |_| Ok(vec![])).is_err());
        assert_eq!(s.last, baseline);
        assert_eq!(s.seq, one.snapshot.seq);
        let two = s.tick_with(previous, &slow, None, |_| Ok(raw)).unwrap();
        assert!(two.started.is_empty() && two.ended.is_empty());
        assert_eq!(two.snapshot.seq, one.snapshot.seq + 1);
        assert_eq!(two.snapshot.procs.len(), one.snapshot.procs.len());
        assert!(two.snapshot.procs.windows(2).all(|p| p[0].key != p[1].key));
    }

    #[test]
    fn a_process_is_followed_from_start_to_exit_code() {
        let mut s = sampler();
        let slow = Slow::default();
        let one = s.tick(None, &slow, None).unwrap();
        assert!(one.started.is_empty() && one.ended.is_empty(), "the first look has no changes");
        let mut child = quiet_child();
        let two = s.tick(Some(&one.snapshot), &slow, None).unwrap();
        let key = *two.started.iter().find(|k| k.pid == child.id()).expect("noticed the start");
        let p = two.snapshot.get(key).unwrap();
        assert_eq!(p.parent.map(|k| k.pid), Some(std::process::id()));
        assert_eq!(p.status, Status::Running);
        assert!(p.usage.memory > 0 && p.usage.threads > 0);
        assert!(p.fresh && !p.is_orphan());
        assert!(!two.snapshot.by_pid(std::process::id()).unwrap().fresh, "was there before us");

        let mut input = child.stdin.take().unwrap();
        std::io::Write::write_all(&mut input, b"exit 7\r\n").unwrap();
        child.wait().unwrap();
        let three = s.tick(Some(&two.snapshot), &slow, None).unwrap();
        let end = three.ended.iter().find(|e| e.key == key).expect("noticed the end");
        assert_eq!(end.code, Some(7));
        assert_eq!(&*end.name, "cmd.exe");
        assert!(end.at >= key.start);
        let p = three.snapshot.get(key).expect("still listed for a moment");
        assert_eq!((p.status, p.usage.cpu), (Status::Exited, 0.0));
        // It must not come back or be reported twice.
        let four = s.tick(Some(&three.snapshot), &slow, None).unwrap();
        assert!(!four.started.contains(&key));
        assert!(four.ended.iter().all(|e| e.key != key));
        assert_eq!(four.snapshot.get(key).unwrap().status, Status::Exited);
    }

    /// For how long this thread has had a processor.
    fn worked() -> Duration {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let mut times = [FILETIME::default(); 4];
        let [made, ended, kernel, user] = &mut times;
        unsafe { GetThreadTimes(GetCurrentThread(), made, ended, kernel, user) }.unwrap();
        let ticks = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
    }

    #[test]
    fn a_busy_thread_counts_as_one_processor() {
        let mut s = sampler();
        let slow = Slow::default();
        let mut seen = Vec::new();
        // While others keep the PC busy, the clock can be read late. That does not happen each time.
        for _ in 0..5 {
            let one = s.tick(None, &slow, None).unwrap();
            let (begin, before) = (Instant::now(), worked());
            while begin.elapsed() < Duration::from_millis(700) {
                std::hint::spin_loop();
            }
            let two = s.tick(Some(&one.snapshot), &slow, None).unwrap().snapshot;
            // One processor, unless this thread had to share it.
            let share = (worked() - before).as_secs_f64() / begin.elapsed().as_secs_f64();
            let me = two.by_pid(std::process::id()).unwrap();
            // Other tests run beside this one, so there may be more, but not less.
            let processors = me.usage.cpu as f64 / 100.0 * s.logical;
            assert!(processors <= s.logical);
            // The processes can never add up to more than the machine has.
            let sum: f32 = two.alive().map(|p| p.usage.cpu).sum();
            if processors > share - 0.15 && sum < 104.0 {
                return;
            }
            seen.push(format!("{processors:.2} processors, had {share:.2}, all have {sum:.1} %"));
        }
        panic!("{seen:#?}");
    }

    #[test]
    fn listening_ports_are_credited_to_their_process() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let s = sampler().tick(None, &Slow::default(), None).unwrap().snapshot;
        let me = s.by_pid(std::process::id()).unwrap();
        assert!(me.ports.contains(&port), "{:?}", me.ports);
    }

    #[test]
    fn service_accounts_read_like_windows_shows_them() {
        assert_eq!(&*account_label("LocalSystem"), "SYSTEM");
        assert_eq!(&*account_label(r"NT AUTHORITY\LocalService"), "LOCAL SERVICE");
        assert_eq!(&*account_label(r".\builder"), "builder");
    }
}
