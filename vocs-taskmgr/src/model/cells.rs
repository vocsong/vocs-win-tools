//! What each column says about a process. Used by the table, by copy and export, and by `vtm`.

use super::format::{bytes, count, cpu_time, duration, percent, rate};
use super::rows::Column;
use super::snapshot::{Proc, Usage};
use crate::sys::actions::Priority;
use crate::sys::procinfo::Integrity;
use std::borrow::Cow;

/// Numbers that can be added up, for one process or a whole group.
pub fn usage_text(u: &Usage, column: Column) -> Option<String> {
    let size = |n: u64| if n == 0 { String::new() } else { bytes(n) };
    Some(match column {
        Column::Cpu => percent(u.cpu_smooth),
        Column::Memory => size(u.memory),
        Column::Commit => size(u.commit),
        Column::Disk => rate(u.disk()),
        Column::DiskRead => rate(u.read),
        Column::DiskWrite => rate(u.write),
        Column::Network => u.net.map(rate).unwrap_or_else(|| "–".into()),
        Column::Gpu => percent(u.gpu),
        Column::GpuMemory => size(u.gpu_memory),
        Column::Threads => count(u.threads as u64),
        Column::Handles => count(u.handles as u64),
        _ => return None,
    })
}

/// `at` is the time of the snapshot.
pub fn text<'a>(p: &'a Proc, u: &Usage, column: Column, at: i64) -> Cow<'a, str> {
    if let Some(text) = usage_text(u, column) {
        return text.into();
    }
    let known = |t: &'a Option<std::sync::Arc<str>>| Cow::Borrowed(t.as_deref().unwrap_or(""));
    let per_second = |v: f64| if v < 0.5 { String::new() } else { count(v as u64) };
    match column {
        Column::Name => Cow::Borrowed(&p.name),
        Column::Pid => p.key.pid.to_string().into(),
        Column::ParentPid => p.ppid.to_string().into(),
        Column::CpuTime => cpu_time(p.cpu_time).into(),
        Column::WorkingSet => bytes(p.ws).into(),
        Column::PeakMemory => bytes(p.ws_peak).into(),
        Column::DiskTotal => bytes(p.read_total + p.write_total).into(),
        Column::NetworkTotal => p.net_total.map_or("–".into(), |n| bytes(n).into()),
        Column::GpuEngine => p.gpu_engine.map_or("", |e| e.label()).into(),
        Column::Ports => {
            let ports: Vec<String> = p.ports.iter().map(|p| p.to_string()).collect();
            ports.join(" ").into()
        }
        Column::Connections if p.connections == 0 => "".into(),
        Column::Connections => count(p.connections as u64).into(),
        Column::Started if p.key.start <= 0 => "".into(),
        Column::Started => duration(p.age(at)).into(),
        Column::Status => p.status.label().into(),
        Column::User => known(&p.info.user),
        Column::Priority => Priority::from_base(p.base_priority).into(),
        Column::Elevated => match p.info.integrity {
            Integrity::High => "Administrator",
            Integrity::System => "System",
            Integrity::Low | Integrity::Untrusted => "Sandboxed",
            Integrity::Medium => "Normal",
            Integrity::Unknown => "",
        }
        .into(),
        Column::Arch => p.info.arch.label().into(),
        Column::Session => p.session.to_string().into(),
        Column::CommandLine => known(&p.info.cmdline),
        Column::Folder => known(&p.info.cwd),
        Column::Path => known(&p.info.path),
        Column::Package => known(&p.info.package),
        Column::Description => p.description().into(),
        Column::Company => p.company().into(),
        Column::Title => p.titles.first().map_or("", |t| t).into(),
        Column::Services => p.services.join(", ").into(),
        Column::ContextSwitches => per_second(p.context_switches).into(),
        Column::PageFaults => per_second(p.page_faults).into(),
        Column::HardFaults => per_second(p.hard_faults).into(),
        Column::PagedPool => bytes(p.paged_pool).into(),
        Column::NonPagedPool => bytes(p.nonpaged_pool).into(),
        _ => "".into(),
    }
}

/// The quiet second half of the name: what this particular instance is.
pub fn hint(p: &Proc) -> Cow<'_, str> {
    if let Some(title) = p.titles.first() {
        return Cow::Borrowed(title);
    }
    if !p.services.is_empty() {
        return p.services.join(", ").into();
    }
    if let Some(role) = p.info.cmdline.as_deref().and_then(role) {
        return Cow::Borrowed(role);
    }
    let described = p.description();
    let stem = p.name.strip_suffix(".exe").unwrap_or(&p.name);
    if described.eq_ignore_ascii_case(stem) || described.eq_ignore_ascii_case(&p.name) {
        return "".into();
    }
    Cow::Borrowed(described)
}

/// What a helper process or script runner is really doing, taken from its command line.
fn role(command: &str) -> Option<&str> {
    // Chrome, Edge, Electron and friends name each helper with --type.
    if let Some((_, rest)) = command.split_once("--utility-sub-type=") {
        let service = rest.split_whitespace().next()?;
        return service.split('.').next();
    }
    if let Some((_, rest)) = command.split_once("--type=") {
        return rest.split_whitespace().next();
    }
    script_of(command)
}

/// The script given to node, python and the like: `server.js`, `-m http.server`.
fn script_of(command: &str) -> Option<&str> {
    const RUNNERS: [&str; 10] =
        ["node", "python", "python3", "pythonw", "py", "bun", "deno", "ruby", "php", "tsx"];
    let (program, mut rest) = split_word(command)?;
    let file = program.rsplit(['\\', '/']).next()?;
    let stem = file.strip_suffix(".exe").unwrap_or(file);
    if !RUNNERS.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        return None;
    }
    while let Some((word, after)) = split_word(rest) {
        match word {
            "-c" if after.contains("multiprocessing.") => return Some("multiprocessing worker"),
            // These say what runs by themselves.
            "-m" | "-c" | "-e" | "-p" => return Some(rest.trim()),
            // Options that are followed by a value.
            "-r" | "--require" | "--import" | "--loader" | "-X" | "-W" => {
                rest = split_word(after)?.1;
            }
            w if w.starts_with('-') => rest = after,
            w => {
                // `node_modules\vite\bin\vite.js` says more than `vite.js` alone.
                let from = w.rfind("node_modules").map(|i| i + "node_modules".len() + 1);
                return Some(match from {
                    Some(i) if i < w.len() => &w[i..],
                    _ => w.rsplit(['\\', '/']).next().unwrap_or(w),
                });
            }
        }
    }
    None
}

/// The first word, honouring quotes, and what follows it.
fn split_word(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if text.is_empty() {
        return None;
    }
    if let Some(inner) = text.strip_prefix('"') {
        let end = inner.find('"').unwrap_or(inner.len());
        return Some((&inner[..end], inner.get(end + 1..).unwrap_or("")));
    }
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    Some((&text[..end], &text[end..]))
}

#[cfg(test)]
mod tests {
    use super::super::snapshot::testing::proc;
    use super::*;
    use crate::sys::procinfo::ProcInfo;
    use std::sync::Arc;

    fn hinted(name: &str, command: &str) -> String {
        let mut p = proc(1, 0, name);
        p.info = Arc::new(ProcInfo { cmdline: Some(command.into()), ..Default::default() });
        hint(&p).into_owned()
    }

    #[test]
    fn hints_say_what_a_generic_process_is_doing() {
        let node = |c: &str| hinted("node.exe", c);
        assert_eq!(
            node(r#""C:\Program Files\nodejs\node.exe" server.js --port 3000"#),
            "server.js"
        );
        assert_eq!(node(r"node --max-old-space-size=8192 C:\work\app\build.js"), "build.js");
        assert_eq!(
            node(r#"node "C:\work\node_modules\vite\bin\vite.js" dev"#),
            r"vite\bin\vite.js"
        );
        assert_eq!(node("node -r dotenv/config index.js"), "index.js");
        assert_eq!(node("node"), "");
        assert_eq!(hinted("python.exe", "python -m http.server 80"), "-m http.server 80");
        assert_eq!(
            hinted("python.exe", r"python -X utf8 -u jobs\backtest.py --fast"),
            "backtest.py"
        );
        assert_eq!(hinted("chrome.exe", "chrome.exe --type=renderer --lang=en"), "renderer");
        assert_eq!(
            hinted(
                "chrome.exe",
                "chrome --type=utility --utility-sub-type=network.mojom.NetworkService"
            ),
            "network"
        );
        assert_eq!(
            hinted("python.exe", r#"python "-c" "from multiprocessing.spawn import spawn_main""#),
            "multiprocessing worker"
        );
        // Ordinary programs are not runners, whatever their arguments look like.
        assert_eq!(hinted("notepad.exe", r"notepad C:\notes.txt"), "");
    }

    #[test]
    fn a_window_title_wins_over_everything() {
        let mut p = proc(1, 0, "node.exe");
        p.titles = vec!["My app".into()].into();
        p.services = vec!["Svc".into()].into();
        assert_eq!(hint(&p), "My app");
        p.titles = Vec::new().into();
        assert_eq!(hint(&p), "Svc");
    }

    #[test]
    fn unknown_network_is_a_dash_and_idle_is_blank() {
        let p = proc(1, 0, "a");
        assert_eq!(text(&p, &p.usage, Column::Network, 0), "–");
        let quiet = Usage { net: Some(0.0), ..Default::default() };
        assert_eq!(text(&p, &quiet, Column::Network, 0), "");
        // Every column has an answer for every process.
        for c in Column::ALL {
            text(&p, &p.usage, c, 0);
        }
    }
}
