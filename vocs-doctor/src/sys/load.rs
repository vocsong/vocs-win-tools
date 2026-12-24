//! What the PC is busy with while it is being checked.

use super::nt::{self, QueryBuf, SystemProcessInformation};
use super::pdh::Pdh;
use super::{Got, Handle, Missing, from_wide};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::PWSTR;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    /// `None` when Windows does not tell without administrator rights.
    pub path: Option<String>,
    pub memory: u64,
    /// Of all processors together, from 0 to 100.
    pub cpu: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
    /// What Windows has promised to programs, and the most it can.
    pub commit: u64,
    pub commit_limit: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Load {
    /// Of all processors together, from 0 to 100.
    pub cpu: f32,
    pub memory: Memory,
    pub processes: Vec<Process>,
    /// How fast the firmware lets the processor go. Below 100 it holds it back.
    pub speed_limit: Option<f32>,
}

/// Looks at the start and at the end of `span`.
pub fn watch(span: Duration) -> Got<Load> {
    let mut counters = Pdh::open();
    let limit = counters
        .as_mut()
        .and_then(|c| c.add(r"\Processor Information(_Total)\% Performance Limit"));
    if let Some(c) = &mut counters {
        c.collect();
    }
    let mut buf = QueryBuf::with_capacity(2 << 20);
    let begin = Instant::now();
    let before: HashMap<(u32, i64), i64> =
        processes(&mut buf)?.into_iter().map(|p| (p.key, p.time)).collect();
    std::thread::sleep(span);
    let now = processes(&mut buf)?;
    let seconds = begin.elapsed().as_secs_f64();
    let speed_limit = counters.as_mut().zip(limit).and_then(|(c, limit)| {
        c.collect();
        c.value(limit).map(|v| v as f32)
    });
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let whole = seconds * threads as f64 * super::TICKS_PER_SEC as f64;
    let processes: Vec<Process> = now
        .into_iter()
        .filter(|p| p.key.0 != 0)
        .map(|p| {
            // One that is new worked all of its time in between.
            let spent = p.time - before.get(&p.key).copied().unwrap_or(0);
            Process {
                pid: p.key.0,
                path: path_of(p.key.0),
                cpu: (spent.max(0) as f64 * 100.0 / whole).min(100.0) as f32,
                memory: p.memory,
                name: p.name,
            }
        })
        .collect();
    let cpu = processes.iter().map(|p| p.cpu).sum::<f32>().min(100.0);
    Ok(Load { cpu, memory: memory()?, processes, speed_limit })
}

struct Raw {
    /// Its number and start. Numbers are used again.
    key: (u32, i64),
    name: String,
    time: i64,
    memory: u64,
}

fn processes(buf: &mut QueryBuf) -> Got<Vec<Raw>> {
    let failed = |status: i32| Missing::Failed(format!("error 0x{status:08X}"));
    let bytes = buf.query_system(nt::SYSTEM_PROCESS).map_err(failed)?;
    let mut out = Vec::with_capacity(1024);
    let mut offset = 0usize;
    while let Some(info) = nt::read_at::<SystemProcessInformation>(bytes, offset) {
        out.push(Raw {
            key: (info.unique_process_id as u32, info.create_time),
            name: nt::string_within(bytes, &info.image_name).unwrap_or_default(),
            time: info.user_time + info.kernel_time,
            memory: info.working_set_private_size as u64,
        });
        if info.next_entry_offset == 0 {
            break;
        }
        offset += info.next_entry_offset as usize;
    }
    Ok(out)
}

/// The programs that run, such as `chrome.exe`, in small letters.
pub fn names() -> HashSet<String> {
    let all = processes(&mut QueryBuf::with_capacity(2 << 20));
    all.into_iter().flatten().map(|p| p.name.to_lowercase()).collect()
}

fn path_of(pid: u32) -> Option<String> {
    unsafe {
        let process = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let to = PWSTR(path.as_mut_ptr());
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, to, &mut len).ok()?;
        Some(from_wide(&path))
    }
}

pub fn memory() -> Got<Memory> {
    let mut info = PERFORMANCE_INFORMATION {
        cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
        ..Default::default()
    };
    unsafe { GetPerformanceInfo(&mut info, info.cb) }?;
    let page = info.PageSize as u64;
    Ok(Memory {
        total: info.PhysicalTotal as u64 * page,
        available: info.PhysicalAvailable as u64 * page,
        commit: info.CommitTotal as u64 * page,
        commit_limit: info.CommitLimit as u64 * page,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_who_is_busy() {
        // This test keeps one processor busy itself.
        let stop = std::sync::atomic::AtomicBool::new(false);
        let load = std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::hint::black_box((0..1000u64).sum::<u64>());
                }
            });
            let load = watch(Duration::from_millis(800)).unwrap();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            load
        });
        let me = load.processes.iter().find(|p| p.pid == std::process::id()).unwrap();
        assert!(me.cpu > 0.0 && me.memory > 1 << 20, "{me:?}");
        let path = std::env::current_exe().unwrap();
        assert_eq!(me.path.as_deref(), path.to_str());
        let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(names().contains(&name), "{name}");
        assert!(load.cpu >= me.cpu && load.cpu <= 100.0);
        assert!(load.memory.available < load.memory.total);
        assert!(load.memory.commit < load.memory.commit_limit);
    }
}
