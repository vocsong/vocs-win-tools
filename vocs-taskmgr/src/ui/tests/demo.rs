//! A made-up developer PC. Tests get the same numbers every time, and pictures show nothing
//! from a real one.

use crate::model::engine::Engine;
use crate::model::events::{Event, EventKind};
use crate::model::machine::Machine;
use crate::model::snapshot::{Cost, DiskState, GpuState, NetState, Proc, Snapshot, Status, Usage};
use crate::sys::TICKS_PER_SEC;
use crate::sys::conns::{Conn, Proto, TcpState};
use crate::sys::cpu::{CoreLoad, CpuSample, CpuTopology, LogicalCpu};
use crate::sys::disk::{DiskHealth, DiskInfo, DiskSample, Volume};
use crate::sys::gpu::{Engine as GpuEngine, GpuInfo, GpuSample, GpuSensors};
use crate::sys::memory::MemorySample;
use crate::sys::netif::{AdapterAddresses, AdapterSample};
use crate::sys::process::ProcKey;
use crate::sys::procinfo::{Arch, Integrity, ProcInfo};
use crate::sys::services::{Service, ServiceConfig, ServiceState, StartType};
use crate::sys::signature::Signature;
use crate::sys::smbios::{Hardware, MemoryModule};
use crate::sys::startup::{Source, StartupEntry};
use crate::sys::version::VersionInfo;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MB: u64 = 1 << 20;
const GB: u64 = 1 << 30;
/// 20 March 2026, 15:00 UTC.
const NOW: i64 = 134_184_924_000_000_000;

const CHROME: &str = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
const NODE: &str = r"C:\Program Files\nodejs\node.exe";
const CODE: &str = r"C:\Program Files\Microsoft VS Code\Code.exe";
const PYTHON: &str = r"C:\code\forecast\.venv\Scripts\python.exe";
const POSTGRES: &str = r"C:\Program Files\PostgreSQL\18\bin\postgres.exe";
const SVCHOST: &str = r"C:\Windows\System32\svchost.exe";
const EXPLORER: &str = r"C:\Windows\explorer.exe";
const TERMINAL: &str =
    r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal\WindowsTerminal.exe";
const PWSH: &str = r"C:\Program Files\PowerShell\7\pwsh.exe";
const RUSTC: &str = r"C:\Users\sam\.rustup\toolchains\stable\bin\rustc.exe";
const CARGO: &str = r"C:\Users\sam\.cargo\bin\cargo.exe";
const DOCKER: &str = r"C:\Program Files\Docker\Docker\resources\com.docker.backend.exe";
const EXCEL: &str = r"C:\Program Files\Microsoft Office\root\Office16\EXCEL.EXE";
const SPOTIFY: &str = r"C:\Users\sam\AppData\Roaming\Spotify\Spotify.exe";

/// One line of the made-up process list. What is left out is zero or empty.
#[derive(Default)]
struct P {
    pid: u32,
    parent: u32,
    path: &'static str,
    args: &'static str,
    folder: &'static str,
    title: &'static str,
    about: (&'static str, &'static str),
    /// Average load in percent of the whole PC.
    cpu: f32,
    memory: u64,
    disk: f64,
    net: f64,
    gpu: f32,
    gpu_memory: u64,
    ports: &'static [u16],
    minutes: i64,
    status: Status,
    admin: bool,
}

#[rustfmt::skip] // One line per process is what keeps this readable.
fn list() -> Vec<P> {
    let mut all = vec![
        P { pid: 4, path: "System", cpu: 0.6, disk: 2.1e5, minutes: 4_320, admin: true, ..P::default() },
        P { pid: 1_104, parent: 4, path: r"C:\Windows\System32\services.exe", memory: 9 * MB, minutes: 4_320, admin: true, ..P::default() },
        P { pid: 1_120, parent: 4, path: r"C:\Windows\System32\lsass.exe", memory: 31 * MB, cpu: 0.05, minutes: 4_320, admin: true, ..P::default() },
        P { pid: 1_520, parent: 1_104, path: r"C:\Windows\System32\dwm.exe", memory: 164 * MB, cpu: 1.1, gpu: 6.0, gpu_memory: 420 * MB, minutes: 4_320, about: ("Desktop Window Manager", "Microsoft Corporation"), ..P::default() },
        P { pid: 3_300, parent: 1_104, path: r"C:\ProgramData\Microsoft\Windows Defender\MsMpEng.exe", memory: 318 * MB, cpu: 0.9, disk: 3.4e6, minutes: 4_320, about: ("Antimalware Service Executable", "Microsoft Corporation"), admin: true, ..P::default() },
        P { pid: 6_200, parent: 0, path: EXPLORER, memory: 212 * MB, cpu: 0.4, gpu_memory: 60 * MB, minutes: 4_310, title: "Downloads - File Explorer", about: ("Windows Explorer", "Microsoft Corporation"), ..P::default() },
        P { pid: 7_000, parent: 6_200, path: CHROME, args: "", memory: 402 * MB, cpu: 0.9, net: 2.4e5, minutes: 1_260, title: "Pull request #482 - Google Chrome", about: ("Google Chrome", "Google LLC"), ..P::default() },
        P { pid: 7_010, parent: 7_000, path: CHROME, args: "--type=gpu-process", memory: 288 * MB, cpu: 0.7, gpu: 4.2, gpu_memory: 610 * MB, minutes: 1_260, about: ("Google Chrome", "Google LLC"), ..P::default() },
        P { pid: 8_000, parent: 6_200, path: CODE, memory: 241 * MB, cpu: 0.5, minutes: 350, title: "checkout.ts - shop - Visual Studio Code", about: ("Visual Studio Code", "Microsoft Corporation"), gpu: 0.8, gpu_memory: 190 * MB, ..P::default() },
        P { pid: 8_010, parent: 8_000, path: CODE, args: "--type=renderer", memory: 512 * MB, cpu: 1.4, minutes: 350, about: ("Visual Studio Code", "Microsoft Corporation"), ..P::default() },
        P { pid: 8_020, parent: 8_000, path: CODE, args: "--type=utility --utility-sub-type=node.mojom.NodeService", memory: 688 * MB, cpu: 0.9, minutes: 350, about: ("Visual Studio Code", "Microsoft Corporation"), ..P::default() },
        P { pid: 9_000, parent: 6_200, path: TERMINAL, memory: 96 * MB, cpu: 0.3, gpu: 0.4, gpu_memory: 44 * MB, minutes: 412, title: "pwsh - forecast", about: ("Windows Terminal", "Microsoft Corporation"), ..P::default() },
        P { pid: 9_010, parent: 9_000, path: PWSH, memory: 84 * MB, minutes: 412, folder: r"C:\code\shop", about: ("PowerShell 7", "Microsoft Corporation"), ..P::default() },
        P { pid: 9_020, parent: 9_010, path: NODE, args: r"node_modules\vite\bin\vite.js --port 5173", folder: r"C:\code\shop", memory: 318 * MB, cpu: 2.3, disk: 4.0e5, ports: &[5_173], minutes: 96, about: ("Node.js JavaScript Runtime", "Node.js"), ..P::default() },
        P { pid: 9_030, parent: 9_010, path: NODE, args: "server.js", folder: r"C:\code\shop\api", memory: 142 * MB, cpu: 0.6, net: 5.2e4, ports: &[3_000], minutes: 94, about: ("Node.js JavaScript Runtime", "Node.js"), ..P::default() },
        P { pid: 9_100, parent: 9_000, path: PWSH, memory: 81 * MB, minutes: 200, folder: r"C:\code\forecast", about: ("PowerShell 7", "Microsoft Corporation"), ..P::default() },
        P { pid: 9_110, parent: 9_100, path: PYTHON, args: "train.py --epochs 40", folder: r"C:\code\forecast", memory: 3_480 * MB, cpu: 17.5, disk: 2.6e7, gpu: 71.0, gpu_memory: 6_900 * MB, minutes: 47, about: ("Python", "Python Software Foundation"), ..P::default() },
        P { pid: 9_120, parent: 9_100, path: PYTHON, args: "-m uvicorn main:app --port 8000", folder: r"C:\code\forecast", memory: 188 * MB, cpu: 0.4, ports: &[8_000], minutes: 180, about: ("Python", "Python Software Foundation"), ..P::default() },
        P { pid: 9_200, parent: 9_000, path: PWSH, memory: 79 * MB, minutes: 60, folder: r"C:\code\engine", about: ("PowerShell 7", "Microsoft Corporation"), ..P::default() },
        P { pid: 9_210, parent: 9_200, path: CARGO, args: "build --release", folder: r"C:\code\engine", memory: 64 * MB, cpu: 0.4, minutes: 5, about: ("Cargo", "Rust"), ..P::default() },
        P { pid: 9_900, parent: 1_104, path: DOCKER, memory: 226 * MB, cpu: 0.6, ports: &[6_379, 9_200], minutes: 1_300, about: ("Docker Desktop", "Docker Inc."), ..P::default() },
        P { pid: 9_910, parent: 0, path: "vmmemWSL", memory: 4_350 * MB, cpu: 2.8, disk: 1.6e6, minutes: 1_300, ..P::default() },
        P { pid: 9_950, parent: 6_200, path: EXCEL, memory: 411 * MB, cpu: 3.6, minutes: 130, title: "Forecast 2026.xlsx - Excel", about: ("Microsoft Excel", "Microsoft Corporation"), status: Status::NotResponding, ..P::default() },
        P { pid: 9_960, parent: 6_200, path: SPOTIFY, memory: 304 * MB, cpu: 0.5, net: 4.1e4, minutes: 420, title: "Spotify Premium", about: ("Spotify", "Spotify AB"), ..P::default() },
    ];
    for i in 0..13 {
        all.push(P {
            pid: 7_020 + i * 10,
            parent: 7_000,
            path: CHROME,
            args: "--type=renderer",
            memory: (90 + (i as u64 * 37) % 240) * MB,
            cpu: if i % 4 == 0 { 0.8 } else { 0.1 },
            minutes: 1_200 - i as i64 * 70,
            about: ("Google Chrome", "Google LLC"),
            ..P::default()
        });
    }
    for i in 0..9 {
        all.push(P {
            pid: 9_220 + i * 10,
            parent: 9_210,
            path: RUSTC,
            args: "--crate-name engine --edition=2024 src\\lib.rs --emit=dep-info,link",
            folder: r"C:\code\engine",
            memory: (180 + (i as u64 * 61) % 420) * MB,
            cpu: 3.4,
            disk: 2.2e6,
            minutes: 4,
            about: ("Rust compiler", "Rust"),
            ..P::default()
        });
    }
    // Dev tools whose editor was closed without cleaning up.
    for i in 0..4 {
        all.push(P {
            pid: 5_400 + i * 10,
            parent: 5_390,
            path: NODE,
            args: r"C:\Users\sam\AppData\Local\npm-cache\_npx\mcp-server\index.js",
            folder: r"C:\code\portal",
            memory: (74 + i as u64 * 9) * MB,
            minutes: 2_900,
            about: ("Node.js JavaScript Runtime", "Node.js"),
            ..P::default()
        });
    }
    for i in 0..6 {
        all.push(P {
            pid: 4_800 + i * 10,
            parent: if i == 0 { 1_104 } else { 4_800 },
            path: POSTGRES,
            args: r"-D C:\Program Files\PostgreSQL\18\data",
            memory: (22 + i as u64 * 4) * MB,
            cpu: 0.05,
            ports: if i == 0 { &[5_432] } else { &[] },
            minutes: 4_318,
            about: ("PostgreSQL Server", "PostgreSQL Global Development Group"),
            ..P::default()
        });
    }
    for i in 0..38 {
        all.push(P {
            pid: 1_600 + i * 12,
            parent: 1_104,
            path: SVCHOST,
            args: "-k netsvcs -p",
            memory: (6 + (i as u64 * 7) % 40) * MB,
            cpu: if i % 9 == 0 { 0.1 } else { 0.0 },
            ports: if i == 3 { &[135] } else { &[] },
            minutes: 4_318,
            about: ("Host Process for Windows Services", "Microsoft Corporation"),
            admin: true,
            ..P::default()
        });
    }
    all
}

/// A number that wanders between 0.55 and 1.45, always the same way.
fn wander(step: u32, seed: u32) -> f32 {
    let (t, s) = (step as f32, seed as f32);
    1.0 + 0.25 * (t * 0.071 + s * 1.7).sin()
        + 0.14 * (t * 0.313 + s * 0.9).sin()
        + 0.06 * (t * 1.930 + s * 2.3).sin()
}

fn process(p: &P, step: u32) -> Proc {
    // The training job began two minutes into the recording.
    let running = p.gpu < 50.0 || step > 110;
    let load = if running { 1.0 } else { 0.05 };
    let w = |seed: u32| wander(step, p.pid.wrapping_mul(7) + seed);
    let name = p.path.rsplit('\\').next().unwrap_or(p.path);
    let real_file = p.path.contains('\\');
    let quoted = || format!("\"{}\" {}", p.path, p.args);
    let cpu = p.cpu * load * w(1);
    Proc {
        key: ProcKey { pid: p.pid, start: NOW - p.minutes * 60 * TICKS_PER_SEC as i64 },
        ppid: p.parent,
        name: name.into(),
        usage: Usage {
            cpu,
            cpu_smooth: p.cpu * load * (1.0 + (w(1) - 1.0) * 0.7),
            memory: (p.memory as f32 * (0.97 + 0.03 * w(2))) as u64,
            commit: p.memory + p.memory / 3,
            read: p.disk * (load * w(3)) as f64 * 0.7,
            write: p.disk * (load * w(4)) as f64 * 0.3,
            net: (!p.admin).then_some(p.net * w(5) as f64),
            gpu: (p.gpu * load * w(6)).min(99.0),
            gpu_memory: p.gpu_memory,
            threads: 4 + p.pid % 40,
            handles: 120 + p.pid % 900,
        },
        status: p.status,
        fresh: false,
        session: u32::from(!p.admin),
        base_priority: 8,
        cpu_time: (p.cpu as f64 * p.minutes as f64 * 6.0e7) as i64,
        ws: p.memory + p.memory / 5,
        ws_peak: p.memory * 3 / 2,
        commit_peak: p.memory * 2,
        virtual_size: 2_200 * GB,
        paged_pool: 400 << 10,
        nonpaged_pool: 60 << 10,
        read_total: (p.disk * p.minutes as f64 * 40.0) as u64,
        write_total: (p.disk * p.minutes as f64 * 15.0) as u64,
        net_total: (!p.admin).then_some((p.net * p.minutes as f64 * 40.0) as u64),
        gpu_engine: (p.gpu > 0.0).then_some(if p.gpu > 50.0 {
            GpuEngine::Compute
        } else {
            GpuEngine::ThreeD
        }),
        gpu_shared: p.gpu_memory / 12,
        context_switches: p.cpu as f64 * 900.0,
        page_faults: p.cpu as f64 * 300.0,
        info: Arc::new(ProcInfo {
            path: real_file.then(|| p.path.into()),
            cmdline: real_file.then(|| quoted().trim_end().into()),
            cwd: (!p.folder.is_empty()).then(|| p.folder.into()),
            user: Some(if p.admin { r"NT AUTHORITY\SYSTEM" } else { r"DEMO-PC\sam" }.into()),
            integrity: if p.admin { Integrity::System } else { Integrity::Medium },
            elevated: Some(p.admin),
            arch: Arch::X64,
            package: None,
            critical: p.pid < 1_200,
            restricted: false,
        }),
        version: (!p.about.0.is_empty()).then(|| {
            Arc::new(VersionInfo {
                description: p.about.0.into(),
                company: p.about.1.into(),
                product: p.about.0.into(),
                version: "18.2.0".into(),
            })
        }),
        titles: if p.title.is_empty() { [].into() } else { [p.title.into()].into() },
        services: if p.path == SVCHOST {
            [["Dhcp", "Dnscache", "EventLog", "BFE", "Themes", "Audiosrv"][p.pid as usize / 12 % 6]
                .into()]
            .into()
        } else {
            [].into()
        },
        ports: p.ports.into(),
        connections: (p.net / 2.0e4) as u32,
        ..Proc::default()
    }
}

pub fn machine() -> Machine {
    let mut logical = Vec::new();
    for core in 0..8u8 {
        for thread in 0..2 {
            logical.push(LogicalCpu {
                number: core * 2 + thread,
                core: core.into(),
                smt_sibling: thread == 1,
                ..LogicalCpu::default()
            });
        }
    }
    for core in 0..8u8 {
        logical.push(LogicalCpu {
            number: 16 + core,
            core: (8 + core).into(),
            efficient: true,
            ..LogicalCpu::default()
        });
    }
    let module = |slot: &str| MemoryModule {
        slot: slot.into(),
        bytes: 16 * GB,
        kind: "DDR5",
        form: "DIMM",
        speed: 6_000,
        rated: 6_000,
        maker: "Contoso".into(),
        part: "CT16G60".into(),
    };
    Machine {
        cpu: CpuTopology {
            name: "Contoso 8P+8E 3.4 GHz".into(),
            base_mhz: 3_400,
            sockets: 1,
            cores: 16,
            performance_cores: 8,
            efficient_cores: 8,
            logical,
            l1: 1_408 << 10,
            l2: 24 * MB,
            l3: 30 * MB,
            virtualization: true,
        },
        hardware: Hardware {
            system: "Contoso Workstation".into(),
            board: "Contoso Z790".into(),
            bios: "1.20".into(),
            modules: vec![module("DDR5-A2"), module("DDR5-B2")],
            slots: 4,
        },
        os: "Windows 11 Pro 25H2 (26200.7462)".into(),
        host: "DEMO-PC".into(),
        user: "sam".into(),
        elevated: false,
    }
}

fn conns(procs: &[Proc]) -> Vec<Conn> {
    let mut all = Vec::new();
    for p in procs {
        for port in p.ports.iter() {
            let everywhere = matches!(port, 135 | 3_000 | 5_173 | 5_432);
            let ip = if everywhere { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
            all.push(Conn {
                proto: Proto::Tcp,
                local: (ip, *port).into(),
                remote: None,
                state: Some(TcpState::Listening),
                pid: p.key.pid,
                created: p.key.start,
            });
        }
        for i in 0..p.connections {
            all.push(Conn {
                proto: Proto::Tcp,
                local: ([192, 168, 1, 20], 50_000 + (p.key.pid as u16 % 1_000) * 8 + i as u16)
                    .into(),
                remote: Some(([203, 0, 113, 10 + i as u8], 443).into()),
                state: Some(TcpState::Established),
                pid: p.key.pid,
                created: p.key.start,
            });
        }
    }
    all.push(Conn {
        proto: Proto::Udp,
        local: ([0, 0, 0, 0], 5_353).into(),
        remote: None,
        state: None,
        pid: 7_000,
        created: 0,
    });
    all
}

fn services() -> Vec<Service> {
    let service = |name: &str, display: &str, state, pid, start, about: &str| Service {
        name: name.into(),
        display: display.into(),
        state,
        pid,
        config: Arc::new(ServiceConfig {
            start,
            command: format!(r"{SVCHOST} -k netsvcs -p").into(),
            account: "LocalSystem".into(),
            description: about.into(),
            friendly: None,
        }),
    };
    use ServiceState::*;
    use StartType::*;
    vec![
        service(
            "Audiosrv",
            "Windows Audio",
            Running,
            1_660,
            Automatic,
            "Manages audio for Windows-based programs.",
        ),
        service(
            "Dhcp",
            "DHCP Client",
            Running,
            1_600,
            Automatic,
            "Registers and updates IP addresses for this computer.",
        ),
        service("Fax", "Fax", Stopped, 0, Manual, "Enables you to send and receive faxes."),
        service(
            "postgresql-x64-18",
            "PostgreSQL Server 18",
            Running,
            4_800,
            Automatic,
            "Provides relational database storage.",
        ),
        service(
            "RemoteRegistry",
            "Remote Registry",
            Stopped,
            0,
            Disabled,
            "Lets remote users change registry settings on this computer.",
        ),
        service(
            "wuauserv",
            "Windows Update",
            Starting,
            1_612,
            Manual,
            "Finds, downloads and installs updates for Windows.",
        ),
    ]
}

/// The PC `step` seconds into the recording.
pub fn snapshot(step: u32, steps: u32) -> Snapshot {
    let at = NOW - (steps as i64 - step as i64) * TICKS_PER_SEC as i64;
    let mut procs: Vec<Proc> = list().iter().map(|p| process(p, step)).collect();
    procs.sort_by_key(|p| p.key);
    let keys: Vec<ProcKey> = procs.iter().map(|p| p.key).collect();
    for p in &mut procs {
        p.parent = keys.iter().copied().find(|k| k.pid == p.ppid && k.pid != 0);
    }
    let machine = machine();
    let sum = |f: &dyn Fn(&Usage) -> f64| procs.iter().map(|p| f(&p.usage)).sum::<f64>();
    let total = (sum(&|u| u.cpu as f64) as f32).min(100.0);
    let used = sum(&|u| u.memory as f64) as u64 + 3 * GB;
    let (read, write) = (sum(&|u| u.read), sum(&|u| u.write));
    let net = sum(&|u| u.net.unwrap_or(0.0));
    let gpu = (sum(&|u| u.gpu as f64) as f32).min(99.0);
    let gpu_memory = sum(&|u| u.gpu_memory as f64) as u64 + 700 * MB;
    let threads = procs.iter().map(|p| p.usage.threads).sum();
    let handles = procs.iter().map(|p| p.usage.handles).sum();
    let cores = machine.cpu.logical.iter().map(|c| {
        let share = if c.efficient { 0.8 } else { 1.15 };
        let load = (total * share * wander(step * 3, 31 * c.number as u32)).clamp(1.0, 100.0);
        CoreLoad { total: load, kernel: load * 0.18, mhz: if c.efficient { 4_100 } else { 5_200 } }
    });
    let disk = |index, model: &str, letters: &str, gb: u64, active, share, health| DiskState {
        info: DiskInfo {
            index,
            model: model.into(),
            bus: "NVMe",
            solid_state: Some(true),
            bytes: gb * 1_000_000_000,
            letters: letters.into(),
        },
        sample: DiskSample {
            read: read * share,
            write: write * share,
            read_ops: 420.0 * share,
            write_ops: 130.0 * share,
            active,
            latency_ms: 0.21,
            queue: 0,
        },
        health,
    };
    let healthy = DiskHealth {
        temperature: Some(47),
        wear_percent: Some(6),
        spare_percent: Some(100),
        written: Some(48_000_000_000_000),
        power_on_hours: Some(9_120),
        unsafe_shutdowns: Some(14),
        media_errors: Some(0),
    };
    let busy = ((read + write) / 1.4e6) as f32;
    let volume = |letter: &str, label: &str, total: u64, free: u64| Volume {
        letter: letter.into(),
        label: label.into(),
        file_system: "NTFS".into(),
        total: total * GB,
        free: free * GB,
    };
    Snapshot {
        seq: step as u64 + 1,
        at,
        seconds: 1.0,
        cpu: CpuSample {
            total,
            kernel: total * 0.16,
            interrupt: 0.4,
            cores: cores.collect(),
            mhz: 4_830,
            max_core_mhz: 5_400,
            limit_percent: Some(100.0),
            context_switches: 61_200.0 * wander(step, 3) as f64,
            system_calls: 412_000.0 * wander(step, 4) as f64,
            interrupts: 38_000.0,
        },
        memory: MemorySample {
            total: 32 * GB,
            used,
            available: 32 * GB - used,
            modified: 180 * MB,
            standby: (32 * GB - used) * 3 / 4,
            free: (32 * GB - used) / 4,
            commit: used + 6 * GB,
            commit_limit: 46 * GB,
            commit_peak: 33 * GB,
            paged_pool: 1_300 * MB,
            nonpaged_pool: 900 * MB,
            system_cache: 9 * GB,
            hardware_reserved: 210 * MB,
            page_in: 1.2e5,
            page_out: 0.0,
            faults: 21_000.0,
            handles,
            processes: procs.len() as u32,
            threads,
        },
        compressed: 640 * MB,
        disks: vec![
            disk(0, "Contoso NVMe 2TB", "C:", 2_000, busy.min(100.0), 0.92, healthy),
            disk(1, "Fabrikam SSD 1TB", "D:", 1_000, busy * 0.1, 0.08, healthy),
        ],
        volumes: Arc::new(vec![volume("C:", "", 1_862, 611), volume("D:", "Data", 931, 24)]),
        gpus: vec![GpuState {
            info: GpuInfo {
                name: "Contoso GPU 12GB".into(),
                driver: "32.0.15.9186".into(),
                dedicated_total: 12 * GB,
                shared_total: 16 * GB,
            },
            sample: GpuSample {
                usage: gpu,
                engines: vec![
                    (GpuEngine::Compute, gpu),
                    (GpuEngine::ThreeD, gpu * 0.12),
                    (GpuEngine::Copy, 1.5),
                ],
                dedicated_used: gpu_memory,
                shared_used: 300 * MB,
            },
            sensors: GpuSensors {
                temperature: Some(38.0 + gpu * 0.33),
                power_percent: Some(12.0 + gpu * 0.7),
                fan_rpm: Some(1_240),
                core_mhz: Some(2_610),
                memory_mhz: Some(10_500),
            },
        }],
        nets: vec![NetState {
            sample: AdapterSample {
                luid: 7,
                name: "Ethernet".into(),
                description: "Contoso 2.5GbE".into(),
                kind: "Ethernet",
                hardware: true,
                received: net * 0.86,
                sent: net * 0.14,
                total_received: 48 * GB,
                total_sent: 6 * GB,
                link_bps: 2_500_000_000,
                errors: 0,
            },
            addresses: AdapterAddresses {
                ips: vec![[192, 168, 1, 20].into()],
                gateways: vec![[192, 168, 1, 1].into()],
                dns: vec![[192, 168, 1, 1].into()],
                mac: "02-00-5E-00-53-01".into(),
            },
        }],
        net_in: net * 0.86,
        net_out: net * 0.14,
        conns: Arc::new(conns(&procs)),
        services: Arc::new(services()),
        uptime: 4_320.0 * 60.0,
        cost: Cost {
            total: 9_400,
            list: 2_100,
            details: 3_900,
            gpu: 1_800,
            system: 900,
            network: 600,
            windows: 100,
            services: 0,
        },
        procs,
    }
}

pub fn startup() -> Vec<StartupEntry> {
    let entry = |name: &str, publisher: &str, exe: &str, source, enabled| StartupEntry {
        name: name.into(),
        publisher: Some(publisher.into()),
        command: format!("\"{exe}\" --minimized"),
        exe: Some(exe.into()),
        source,
        id: name.into(),
        enabled,
        missing: false,
    };
    vec![
        entry("Docker Desktop", "Docker Inc.", DOCKER, Source::RunUser, true),
        entry("Google Chrome", "Google LLC", CHROME, Source::RunMachine, true),
        entry("Spotify", "Spotify AB", SPOTIFY, Source::Store, false),
        StartupEntry {
            missing: true,
            ..entry("Old updater", "", r"C:\Old\update.exe", Source::Task, true)
        },
    ]
}

/// Plays `steps` seconds of history into the engine.
pub fn play(engine: &Engine, steps: u32) {
    for p in list().iter().filter(|p| p.path.contains('\\')) {
        let signature = match p.about.1 {
            "" => Signature::Unsigned,
            company => Signature::Signed(company.into()),
        };
        engine.files.signatures.set(&p.path.into(), signature);
    }
    let log = |at_step: u32, kind, name: &str, pid, parent: &str, command: &str| Event {
        seq: 0,
        at: NOW - (steps - at_step) as i64 * TICKS_PER_SEC as i64,
        kind,
        key: ProcKey { pid, start: NOW - 60 * TICKS_PER_SEC as i64 },
        name: name.into(),
        parent: Some(parent.into()),
        command: Some(command.into()),
    };
    let crash = EventKind::Exited { code: Some(0xC000_0005), seconds: 312.0 };
    let done = EventKind::Exited { code: Some(0), seconds: 4.0 };
    let events = [
        log(20, EventKind::Started, "node.exe", 9_020, "pwsh.exe", "node vite --port 5173"),
        log(
            60,
            crash,
            "imgconv.exe",
            4_410,
            "node.exe",
            r"C:\code\shop\tools\imgconv.exe hero.png",
        ),
        log(
            111,
            EventKind::Started,
            "python.exe",
            9_110,
            "pwsh.exe",
            "python train.py --epochs 40",
        ),
        log(180, done, "git.exe", 9_700, "Code.exe", "git status -z -uall"),
        log(steps.saturating_sub(9), EventKind::Froze, "EXCEL.EXE", 9_950, "explorer.exe", EXCEL),
    ];
    for e in events {
        engine.events().push(e);
    }
    let end = Instant::now();
    for step in 0..=steps {
        engine.show(snapshot(step, steps), end - Duration::from_secs((steps - step) as u64));
    }
}
