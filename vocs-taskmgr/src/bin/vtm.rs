//! `vtm`: the same engine as the app, for terminals and scripts.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};
use taskmgr::model::config::Config;
use taskmgr::model::engine::{Engine, Settings};
use taskmgr::model::format::{bits, bytes, duration, ghz, plural};
use taskmgr::model::insights::Remedy;
use taskmgr::model::machine::Machine;
use taskmgr::model::query::Query;
use taskmgr::model::rows::{self, Column, Expansion, GroupBy, View};
use taskmgr::model::sampler::{Sampler, Slow};
use taskmgr::model::snapshot::{Proc, Snapshot};
use taskmgr::model::{cells, config};
use taskmgr::sys::actions::Action;
use taskmgr::sys::gpu::GpuSampler;
use taskmgr::sys::process::ProcKey;
use taskmgr::sys::{LocalTime, disk, locks, services, startup};

const HELP: &str = "\
vtm - the vocs-taskmgr command line

  vtm [ps] [search]       Processes, busiest first          vtm ps node cpu>1
  vtm top [search]        The same, refreshed until Ctrl+C
  vtm tree [search]       Who started whom
  vtm ports [port]        Which process listens on what     vtm ports 3000
  vtm kill-port <port>    End whatever listens on a port
  vtm kill <search>       End matching processes, after asking
  vtm locks <path>        Who is using a file or folder
  vtm conns [search]      Open network connections
  vtm services [text]     Windows services
  vtm startup             What starts with Windows
  vtm insights            Watch for 30 seconds, then say what is wrong
  vtm info                What this PC is and how busy it is
  vtm bench               How long a refresh takes here

  -s, --sort <column>     cpu, mem, disk, net, gpu, pid, name, age, handles, threads...
  -n, --lines <count>     How many rows (default: 30 on a screen, all in a pipe)
  -y, --yes               Do not ask before ending something
      --json              Machine-readable output

  Search: words match names, paths, folders and command lines. Fields narrow it down:
  port:3000  cpu>5  mem>500m  cwd:shop  user:me  age<10m  is:orphan  -exclude  a | b
";

struct Options {
    json: bool,
    yes: bool,
    lines: Option<usize>,
    sort: Column,
    words: Vec<String>,
}

fn main() -> ExitCode {
    enable_colors();
    let options = match parse(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(message) => {
            eprintln!("{message}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("vtm: {message}");
            ExitCode::FAILURE
        }
    }
}

fn parse(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut out =
        Options { json: false, yes: false, lines: None, sort: Column::Cpu, words: Vec::new() };
    let mut args = args;
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value."));
        match arg.as_str() {
            "--json" => out.json = true,
            "-y" | "--yes" => out.yes = true,
            "-n" | "--lines" => {
                out.lines = Some(value("--lines")?.parse().map_err(|_| "--lines needs a number.")?)
            }
            "-s" | "--sort" => out.sort = column_named(&value("--sort")?)?,
            _ => out.words.push(arg),
        }
    }
    Ok(out)
}

fn column_named(name: &str) -> Result<Column, String> {
    let name = name.to_lowercase();
    let short = match name.as_str() {
        "mem" | "ram" => Some(Column::Memory),
        "net" => Some(Column::Network),
        "io" => Some(Column::Disk),
        "vram" => Some(Column::GpuMemory),
        "port" => Some(Column::Ports),
        "cmd" => Some(Column::CommandLine),
        "cwd" => Some(Column::Folder),
        _ => None,
    };
    short
        .or_else(|| Column::ALL.into_iter().find(|c| c.title().to_lowercase() == name))
        .ok_or(format!("There is no column called \"{name}\"."))
}

fn run(mut o: Options) -> Result<(), String> {
    let command = match o.words.first().map(String::as_str) {
        None => "ps".to_owned(),
        Some("help" | "-h" | "--help" | "/?") => {
            print!("{HELP}");
            return Ok(());
        }
        Some(
            "ps" | "top" | "tree" | "ports" | "port" | "kill-port" | "kill" | "locks" | "conns"
            | "services" | "startup" | "insights" | "info" | "bench",
        ) => o.words.remove(0),
        // `vtm node` is what people will type.
        Some(_) => "ps".to_owned(),
    };
    match command.as_str() {
        "ps" => list(&o, false),
        "tree" => list(&o, true),
        "top" => top(&o),
        "ports" | "port" => ports(&o),
        "kill-port" => kill_port(&o),
        "kill" => kill(&o),
        "locks" => find_locks(&o),
        "conns" => conns(&o),
        "services" => list_services(&o),
        "startup" => list_startup(&o),
        "insights" => insights(&o),
        "info" => info(&o),
        _ => bench(),
    }
}

/// Two pictures a moment apart, so rates are real.
struct Live {
    sampler: Sampler,
    slow: Slow,
    last: Snapshot,
}

impl Live {
    fn start(machine: &Machine) -> Result<Self, String> {
        let mut sampler = Sampler::new(&machine.cpu);
        let slow = Slow {
            services: Arc::new(services::list(|name| Arc::new(services::config_of(name)))),
            volumes: Arc::new(disk::volumes()),
            ..Default::default()
        };
        let last = sampler.tick(None, &slow, None)?.snapshot;
        Ok(Self { sampler, slow, last })
    }

    fn next(&mut self, wait: Duration) -> Result<&Snapshot, String> {
        std::thread::sleep(wait);
        self.last = self.sampler.tick(Some(&self.last), &self.slow, None)?.snapshot;
        Ok(&self.last)
    }
}

fn query(o: &Options) -> Result<Query, String> {
    let q = Query::parse(&o.words.join(" "));
    match q.problem {
        Some(problem) => Err(problem),
        None => Ok(q),
    }
}

fn process_json(p: &Proc) -> Value {
    json!({
        "pid": p.key.pid,
        "ppid": p.ppid,
        "name": p.name,
        "status": p.status.label(),
        "started": LocalTime::from_filetime(p.key.start).map(|t| t.full()),
        "cpu_percent": p.usage.cpu,
        "cpu_seconds": p.cpu_time as f64 / taskmgr::sys::TICKS_PER_SEC,
        "memory_bytes": p.usage.memory,
        "working_set_bytes": p.ws,
        "commit_bytes": p.usage.commit,
        "read_bytes_per_second": p.usage.read,
        "write_bytes_per_second": p.usage.write,
        "network_bytes_per_second": p.usage.net,
        "gpu_percent": p.usage.gpu,
        "gpu_memory_bytes": p.usage.gpu_memory,
        "threads": p.usage.threads,
        "handles": p.usage.handles,
        "ports": p.ports,
        "user": p.info.user,
        "path": p.info.path,
        "command_line": p.info.cmdline,
        "folder": p.info.cwd,
        "services": p.services,
        "windows": p.titles,
    })
}

const COLUMNS: [Column; 9] = [
    Column::Pid,
    Column::Cpu,
    Column::Memory,
    Column::Disk,
    Column::Network,
    Column::Gpu,
    Column::Ports,
    Column::Started,
    Column::Name,
];

fn list(o: &Options, tree: bool) -> Result<(), String> {
    let q = query(o)?;
    let mut live = Live::start(&Machine::read())?;
    let s = live.next(Duration::from_millis(500))?;
    if o.json {
        let found: Vec<Value> = built(s, &q, o, tree)
            .rows
            .iter()
            .filter(|r| !r.dimmed)
            .take(o.lines.unwrap_or(usize::MAX))
            .map(|r| process_json(&s.procs[r.index]))
            .collect();
        return print_json(&Value::Array(found));
    }
    let lines = limit(o);
    print_processes(s, &q, o, tree, lines);
    Ok(())
}

fn built(s: &Snapshot, q: &Query, o: &Options, tree: bool) -> rows::Rows {
    rows::build(
        s,
        &View {
            query: q,
            group: if tree { GroupBy::Tree } else { GroupBy::None },
            sort: o.sort,
            descending: o.sort.starts_descending(),
            expansion: &Expansion::default(),
            hold: None,
        },
    )
}

fn print_processes(s: &Snapshot, q: &Query, o: &Options, tree: bool, lines: usize) {
    let found = built(s, q, o, tree);
    let mut table = Table::new(COLUMNS.map(|c| (c.title(), c.numeric())));
    for r in found.rows.iter().take(lines) {
        let p = &s.procs[r.index];
        table.row(COLUMNS.map(|c| match c {
            Column::Name => {
                let hint = cells::hint(p);
                let gap = if hint.is_empty() { "" } else { "  " };
                format!("{}{}{gap}{hint}", "  ".repeat(r.depth as usize), p.name)
            }
            Column::Ports if p.ports.len() > 4 => {
                let some: Vec<String> = p.ports.iter().take(3).map(|p| p.to_string()).collect();
                format!("{} +{}", some.join(" "), p.ports.len() - 3)
            }
            // In the tree every process shows its own numbers, never a sum.
            _ => cells::text(p, &p.usage, c, s.at).into_owned(),
        }));
    }
    table.print();
    let t = &found.total;
    println!(
        "\n{} of {} · CPU {:.1}% · memory {} · disk {}/s",
        plural(found.matched, "process", "processes"),
        s.procs.len() - 1,
        t.cpu,
        bytes(t.memory),
        bytes(t.disk() as u64),
    );
    if found.rows.len() > lines {
        println!("Showing the first {lines}. Use -n for more.");
    }
}

fn top(o: &Options) -> Result<(), String> {
    let q = query(o)?;
    let machine = Machine::read();
    let mut live = Live::start(&machine)?;
    let mut wait = Duration::from_millis(300);
    loop {
        let s = live.next(wait)?;
        print!("\x1b[H\x1b[J");
        summary(&machine, s);
        println!();
        print_processes(s, &q, o, false, o.lines.unwrap_or(terminal_size().1.saturating_sub(12)));
        let _ = std::io::stdout().flush();
        wait = Duration::from_secs(1);
    }
}

fn summary(m: &Machine, s: &Snapshot) {
    println!(
        "CPU {:.0}% at {} · memory {:.0}% of {} · disk {:.0}% · net ↓ {} ↑ {} · GPU {:.0}%",
        s.cpu.total,
        ghz(s.cpu.mhz),
        s.memory.used_percent(),
        bytes(s.memory.total),
        s.disk_active(),
        bits(s.net_in * 8.0),
        bits(s.net_out * 8.0),
        s.gpu_usage(),
    );
    println!("{} · {} · up {}", m.cpu.name, m.os, duration(s.uptime));
}

fn ports(o: &Options) -> Result<(), String> {
    let wanted = o.words.first().map(|w| port_number(w)).transpose()?;
    let live = Live::start(&Machine::read())?;
    let s = &live.last;
    let mut found: Vec<_> = s
        .conns
        .iter()
        .filter(|c| c.listening() && wanted.is_none_or(|w| c.local.port() == w))
        .collect();
    found.sort_by_key(|c| (c.local.port(), c.pid, c.local.is_ipv6()));
    found.dedup_by_key(|c| (c.local.port(), c.pid));
    if o.json {
        let rows = found.iter().map(|c| {
            let p = s.by_pid(c.pid);
            json!({
                "port": c.local.port(),
                "address": c.local.ip().to_string(),
                "pid": c.pid,
                "name": p.map(|p| &p.name),
                "command_line": p.and_then(|p| p.info.cmdline.as_ref()),
                "folder": p.and_then(|p| p.info.cwd.as_ref()),
            })
        });
        return print_json(&rows.collect());
    }
    if found.is_empty() {
        return match wanted {
            Some(port) => Err(format!("Nothing is listening on port {port}.")),
            None => Err("Nothing is listening.".into()),
        };
    }
    let mut table = Table::new([
        ("Port", true),
        ("Reachable from", false),
        ("PID", true),
        ("Process", false),
        ("Folder", false),
    ]);
    for c in found {
        let p = s.by_pid(c.pid);
        table.row([
            c.local.port().to_string(),
            if c.local_only() { "this PC" } else { "the network" }.into(),
            c.pid.to_string(),
            p.map(|p| format!("{}  {}", p.name, cells::hint(p))).unwrap_or_default(),
            p.and_then(|p| p.info.cwd.as_deref()).unwrap_or("").into(),
        ]);
    }
    table.print();
    Ok(())
}

fn port_number(text: &str) -> Result<u16, String> {
    text.trim_start_matches(':').parse().map_err(|_| format!("\"{text}\" is not a port number."))
}

fn kill_port(o: &Options) -> Result<(), String> {
    let [word] = o.words.as_slice() else {
        return Err("Specify exactly one port. For example: vtm kill-port 3000".into());
    };
    let port = port_number(word)?;
    let live = Live::start(&Machine::read())?;
    let found: Vec<&Proc> = live.last.procs.iter().filter(|p| p.ports.contains(&port)).collect();
    if found.is_empty() {
        return Err(format!("Nothing is listening on port {port}."));
    }
    end(&found, o)
}

fn termination_query(words: &[String]) -> Result<Query, String> {
    if words.is_empty() || words.iter().any(|w| w.trim().is_empty()) {
        return Err("Say what to end, for example: vtm kill node cwd:shop".into());
    }
    // A bare number means exactly that PID here, not anything that mentions it.
    if let [one] = words
        && let Ok(pid) = one.trim().parse::<u32>()
    {
        return Query::for_termination(&format!("pid:{pid}"));
    }
    Query::for_termination(&words.join(" "))
}

fn kill(o: &Options) -> Result<(), String> {
    let q = termination_query(&o.words)?;
    let mut live = Live::start(&Machine::read())?;
    let s = live.next(Duration::from_millis(300))?;
    let me = std::process::id();
    let found: Vec<&Proc> =
        s.alive().filter(|p| p.key.pid > 4 && p.key.pid != me && q.matches(p, s.at)).collect();
    if found.is_empty() {
        return Err("Nothing matches.".into());
    }
    end(&found, o)
}

fn end(found: &[&Proc], o: &Options) -> Result<(), String> {
    for p in found {
        println!("{:>7}  {}  {}", p.key.pid, p.name, p.info.cmdline.as_deref().unwrap_or_default());
    }
    if !o.yes {
        if !std::io::stdin().is_terminal() {
            return Err("Nothing was ended. Add --yes to do this from a script.".into());
        }
        print!("End {}? [y/N] ", plural(found.len(), "process", "processes"));
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).map_err(|e| e.to_string())?;
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("Nothing was ended.");
            return Ok(());
        }
    }
    let keys: Vec<ProcKey> = found.iter().map(|p| p.key).collect();
    let done = Action::End(keys).run().map_err(|e| e.message)?;
    println!("{done}.");
    Ok(())
}

fn find_locks(o: &Options) -> Result<(), String> {
    let path = o.words.first().ok_or("Which file or folder? For example: vtm locks .\\build")?;
    let path = std::path::absolute(path).map_err(|e| e.to_string())?;
    let found = locks::find(&path.to_string_lossy(), &locks::Progress::default())?;
    if o.json {
        let rows = found.iter().map(|h| json!({"pid": h.pid, "name": h.name, "uses": h.items}));
        return print_json(&rows.collect());
    }
    if found.is_empty() {
        println!("Nothing you can see is using {}.", path.display());
        if !taskmgr::sys::is_elevated() {
            println!("Services and other users' programs are only visible to an administrator.");
        }
    }
    for hit in found {
        println!("{:>7}  {}", hit.pid, hit.name);
        for item in hit.items.iter().take(8) {
            println!("         {item}");
        }
        if hit.items.len() > 8 {
            println!("         and {} more", hit.items.len() - 8);
        }
    }
    Ok(())
}

fn conns(o: &Options) -> Result<(), String> {
    let q = query(o)?;
    let live = Live::start(&Machine::read())?;
    let s = &live.last;
    let mut found: Vec<_> = s
        .conns
        .iter()
        .filter(|c| c.remote.is_some())
        .filter(|c| match s.by_pid(c.pid) {
            Some(p) => q.matches(p, s.at),
            None => q.is_empty(),
        })
        .collect();
    let name = |pid| s.by_pid(pid).map_or("", |p| &*p.name);
    found.sort_by_key(|c| (name(c.pid).to_lowercase(), c.pid, c.remote));
    if o.json {
        let rows = found.iter().map(|c| {
            json!({
                "pid": c.pid,
                "name": name(c.pid),
                "local": c.local.to_string(),
                "remote": c.remote.map(|r| r.to_string()),
                "state": c.state.map(|s| s.label()),
            })
        });
        return print_json(&rows.collect());
    }
    let mut table = Table::new([
        ("PID", true),
        ("Process", false),
        ("Local", false),
        ("Remote", false),
        ("State", false),
    ]);
    for c in found.iter().take(limit(o)) {
        table.row([
            c.pid.to_string(),
            name(c.pid).into(),
            c.local.to_string(),
            c.remote.map(|r| r.to_string()).unwrap_or_default(),
            c.state.map(|s| s.label()).unwrap_or_default().into(),
        ]);
    }
    table.print();
    println!("\n{}", plural(found.len(), "connection", "connections"));
    Ok(())
}

fn list_services(o: &Options) -> Result<(), String> {
    let text = o.words.join(" ").to_lowercase();
    let found: Vec<_> = services::list(|name| Arc::new(services::config_of(name)))
        .into_iter()
        .filter(|s| {
            s.name.to_lowercase().contains(&text) || s.display.to_lowercase().contains(&text)
        })
        .collect();
    if o.json {
        return print_json(&json!(found));
    }
    let mut table = Table::new([
        ("PID", true),
        ("State", false),
        ("Start", false),
        ("Name", false),
        ("Service", false),
    ]);
    for s in &found {
        table.row([
            if s.pid == 0 { String::new() } else { s.pid.to_string() },
            s.state.label().into(),
            s.config.start.label().into(),
            s.name.to_string(),
            s.display.to_string(),
        ]);
    }
    table.print();
    Ok(())
}

fn list_startup(o: &Options) -> Result<(), String> {
    let found = startup::list();
    if o.json {
        return print_json(&json!(found));
    }
    let mut table =
        Table::new([("State", false), ("Name", false), ("From", false), ("Command", false)]);
    for e in &found {
        let state = match (e.missing, e.enabled) {
            (true, _) => "Missing",
            (_, true) => "On",
            _ => "Off",
        };
        table.row([state.into(), e.name.clone(), e.source.label().into(), e.command.clone()]);
    }
    table.print();
    Ok(())
}

fn insights(o: &Options) -> Result<(), String> {
    let ignored = Config::path().map(|p| Config::load(&p)).unwrap_or_default().ignored;
    let engine = Engine::start(
        Settings {
            interval: Duration::from_millis(500),
            paused: false,
            rules: Arc::default(),
            ignored: Arc::new(ignored.into_iter().collect()),
        },
        16,
        Arc::new(|| {}),
    );
    let watch = Duration::from_secs(33);
    let begin = Instant::now();
    while begin.elapsed() < watch {
        if !o.json && std::io::stderr().is_terminal() {
            eprint!("\rWatching… {} s ", (watch - begin.elapsed()).as_secs());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if !o.json && std::io::stderr().is_terminal() {
        eprint!("\r                    \r");
    }
    if let Some(error) = engine.sample_error() {
        return Err(error);
    }
    let found = engine.insights();
    if o.json {
        let rows = found.iter().map(|i| {
            json!({"id": i.id, "severity": i.severity.label(), "title": i.title, "detail": i.detail})
        });
        return print_json(&rows.collect());
    }
    if found.is_empty() {
        println!("Nothing looks wrong. Leaks and leftovers need the app to watch for longer.");
    }
    for i in found.iter() {
        println!("{}: {}", i.severity.label(), i.title);
        println!("  {}", i.detail);
        for r in &i.remedies {
            match r {
                Remedy::Search(q) => println!("  See them: vtm \"{q}\""),
                Remedy::Show(k) => println!("  See it: vtm pid:{}", k.pid),
                _ => {}
            }
        }
        println!();
    }
    Ok(())
}

fn info(o: &Options) -> Result<(), String> {
    let m = Machine::read();
    let mut live = Live::start(&m)?;
    live.slow.sensors = Arc::new(GpuSampler::open().sensors());
    let s = live.next(Duration::from_secs(1))?;
    if o.json {
        return print_json(&json!({
            "os": m.os,
            "cpu": m.cpu.name,
            "cores": m.cpu.cores,
            "logical_processors": m.logical(),
            "cpu_percent": s.cpu.total,
            "cpu_mhz": s.cpu.mhz,
            "memory_total_bytes": s.memory.total,
            "memory_used_bytes": s.memory.used,
            "commit_bytes": s.memory.commit,
            "commit_limit_bytes": s.memory.commit_limit,
            "processes": s.memory.processes,
            "threads": s.memory.threads,
            "handles": s.memory.handles,
            "uptime_seconds": s.uptime,
            "disks": s.disks.iter().map(|d| json!({
                "model": d.info.model,
                "letters": d.info.letters,
                "active_percent": d.sample.active,
                "read_bytes_per_second": d.sample.read,
                "write_bytes_per_second": d.sample.write,
                "latency_ms": d.sample.latency_ms,
            })).collect::<Vec<_>>(),
            "gpus": s.gpus.iter().map(|g| json!({
                "name": g.info.name,
                "usage_percent": g.sample.usage,
                "memory_used_bytes": g.sample.dedicated_used,
                "memory_total_bytes": g.info.dedicated_total,
                "temperature_c": g.sensors.temperature,
            })).collect::<Vec<_>>(),
        }));
    }
    summary(&m, s);
    if m.hardware.system == m.hardware.board {
        println!("{} · {}", m.hardware.system, m.hardware.bios);
    } else {
        println!("{} · {} · {}", m.hardware.system, m.hardware.board, m.hardware.bios);
    }
    println!(
        "{} cores ({} performance, {} efficiency), {} logical processors",
        m.cpu.cores,
        m.cpu.performance_cores,
        m.cpu.efficient_cores,
        m.logical()
    );
    let mem = &s.memory;
    println!(
        "Memory: {} in use, {} available, {} compressed · committed {} of {}",
        bytes(mem.used),
        bytes(mem.available),
        bytes(s.compressed),
        bytes(mem.commit),
        bytes(mem.commit_limit)
    );
    for module in &m.hardware.modules {
        println!(
            "  {}: {} {} at {} MT/s ({} {})",
            module.slot,
            bytes(module.bytes),
            module.kind,
            module.speed,
            module.maker,
            module.part
        );
    }
    for d in disk::open_all() {
        let now = s.disks.iter().find(|x| x.info.index == d.info.index);
        let h = d.health();
        println!(
            "Disk {} {} {} {}: {:.0}% busy{}{}",
            d.info.index,
            d.info.letters,
            d.info.model,
            bytes(d.info.bytes),
            now.map_or(0.0, |n| n.sample.active),
            h.temperature.map(|t| format!(", {t} °C")).unwrap_or_default(),
            h.wear_percent.map(|w| format!(", {w}% worn")).unwrap_or_default(),
        );
    }
    for g in &s.gpus {
        println!(
            "GPU {}: {:.0}%, {} of {}{}{}",
            g.info.name,
            g.sample.usage,
            bytes(g.sample.dedicated_used),
            bytes(g.info.dedicated_total),
            g.sensors.temperature.map(|t| format!(", {t:.0} °C")).unwrap_or_default(),
            g.sensors.power_percent.map(|p| format!(", {p:.0}% power")).unwrap_or_default(),
        );
    }
    println!("{} processes, {} threads, {} handles", mem.processes, mem.threads, mem.handles);
    Ok(())
}

fn bench() -> Result<(), String> {
    let begin = Instant::now();
    let machine = Machine::read();
    let facts = begin.elapsed();
    let begin = Instant::now();
    let mut sampler = Sampler::new(&machine.cpu);
    let opened = begin.elapsed();
    let first = sampler.tick(None, &Slow::default(), None)?.snapshot;
    let c = first.cost;
    println!("What this PC is:   {facts:.1?}");
    println!("Opening counters:  {opened:.1?}");
    println!(
        "First picture:     {:.1} ms, of which {:.1} ms for the details of every process",
        c.total as f64 / 1000.0,
        c.details as f64 / 1000.0
    );
    drop(sampler);
    let begin = Instant::now();
    let mut live = Live::start(&machine)?;
    println!("With services:     {:.1?} (read on their own thread in the app)", begin.elapsed());
    let mut costs = Vec::new();
    for _ in 0..20 {
        costs.push(live.next(Duration::from_millis(100))?.cost);
    }
    let mut each: HashMap<&str, Vec<u32>> = HashMap::new();
    for c in &costs {
        for (name, value) in [
            ("process list", c.list),
            ("new processes", c.details),
            ("GPU", c.gpu),
            ("CPU, memory, disks", c.system),
            ("network", c.network),
            ("windows", c.windows),
            ("everything", c.total),
        ] {
            each.entry(name).or_default().push(value);
        }
    }
    println!("\nOne refresh with {} processes, over 20 runs:", live.last.procs.len());
    let mut each: Vec<_> = each.into_iter().collect();
    for (_, v) in &mut each {
        v.sort_unstable();
    }
    each.sort_by_key(|(_, v)| v[v.len() / 2]);
    for (name, v) in each {
        println!(
            "  {name:<20} {:>6.2} ms typical, {:>6.2} ms worst",
            v[v.len() / 2] as f64 / 1000.0,
            v[v.len() - 1] as f64 / 1000.0
        );
    }
    let s = &live.last;
    let begin = Instant::now();
    let columns = config::default_columns();
    let mut size = 0;
    for _ in 0..100 {
        let q = Query::parse("e");
        let r = rows::build(
            s,
            &View {
                query: &q,
                group: GroupBy::Tree,
                sort: Column::Cpu,
                descending: true,
                expansion: &Expansion::default(),
                hold: None,
            },
        );
        size += r.rows.len() * columns.len();
    }
    println!(
        "  search, sort and tree {:>5.2} ms ({} cells)",
        begin.elapsed().as_secs_f64() * 10.0,
        size / 100
    );
    Ok(())
}

fn print_json(value: &Value) -> Result<(), String> {
    println!("{}", serde_json::to_string_pretty(value).map_err(|e| e.to_string())?);
    Ok(())
}

fn limit(o: &Options) -> usize {
    o.lines.unwrap_or(if std::io::stdout().is_terminal() { 30 } else { usize::MAX })
}

/// Columns sized to their content, cut at the edge of the terminal.
struct Table<const N: usize> {
    numeric: [bool; N],
    rows: Vec<[String; N]>,
}

impl<const N: usize> Table<N> {
    fn new(columns: [(&str, bool); N]) -> Self {
        Self { numeric: columns.map(|c| c.1), rows: vec![columns.map(|c| c.0.to_owned())] }
    }

    fn row(&mut self, cells: [String; N]) {
        self.rows.push(cells);
    }

    fn print(&self) {
        let edge = std::io::stdout().is_terminal().then(|| terminal_size().0);
        let width = |s: &str| s.chars().count();
        let widths: [usize; N] =
            std::array::from_fn(|i| self.rows.iter().map(|r| width(&r[i])).max().unwrap_or(0));
        for (n, row) in self.rows.iter().enumerate() {
            let mut line = String::new();
            for (i, cell) in row.iter().enumerate() {
                if i > 0 {
                    line.push_str("  ");
                }
                let pad = " ".repeat(widths[i] - width(cell));
                if self.numeric[i] {
                    line.push_str(&pad);
                }
                line.push_str(cell);
                if !self.numeric[i] && i + 1 < N {
                    line.push_str(&pad);
                }
            }
            let line: String = match edge {
                Some(edge) => line.chars().take(edge.saturating_sub(1)).collect(),
                None => line,
            };
            if n == 0 && edge.is_some() {
                println!("\x1b[4m{line}\x1b[0m");
            } else {
                println!("{}", line.trim_end());
            }
        }
    }
}

fn terminal_size() -> (usize, usize) {
    use windows::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    let known = unsafe {
        GetStdHandle(STD_OUTPUT_HANDLE)
            .and_then(|h| GetConsoleScreenBufferInfo(h, &mut info))
            .is_ok()
    };
    if !known {
        return (120, 40);
    }
    let w = info.srWindow;
    ((w.Right - w.Left + 1).max(20) as usize, (w.Bottom - w.Top + 1).max(5) as usize)
}

/// Older console windows need to be told to understand colour codes.
fn enable_colors() {
    use windows::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle,
        STD_OUTPUT_HANDLE, SetConsoleMode,
    };
    unsafe {
        let mut mode = CONSOLE_MODE::default();
        if let Ok(h) = GetStdHandle(STD_OUTPUT_HANDLE)
            && GetConsoleMode(h, &mut mode).is_ok()
        {
            let _ = SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
        }
    }
}

#[cfg(test)]
#[test]
fn kill_validation_is_strict_even_for_a_bare_number() {
    assert!(termination_query(&[]).is_err());
    for incomplete in ["name:", " ", "or", "cpu>", ""] {
        assert!(termination_query(&[incomplete.into()]).is_err());
        assert!(termination_query(&["node".into(), incomplete.into()]).is_err());
    }
    for pid in ["42", "+42", " 42 "] {
        assert_eq!(termination_query(&[pid.into()]).unwrap(), Query::parse("pid:42"));
    }
}
