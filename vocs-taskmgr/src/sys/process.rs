//! The process list, read with a single system call.
//!
//! One `NtQuerySystemInformation` returns every process and thread with its counters, without
//! opening any of them. That is what keeps a refresh at a few milliseconds with hundreds of
//! processes running.

use super::nt::{self, QueryBuf, SystemProcessInformation, SystemThreadInformation};
use serde::{Deserialize, Serialize};
use std::mem::size_of;

const THREAD_WAITING: u32 = 5;

/// Identifies a process for its whole life. A PID alone is reused by Windows.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub struct ProcKey {
    pub pid: u32,
    /// Creation time as a FILETIME.
    pub start: i64,
}

#[derive(Clone, Debug)]
pub struct RawProcess {
    pub key: ProcKey,
    pub ppid: u32,
    pub name: String,
    pub session: u32,
    pub base_priority: i32,
    pub threads: u32,
    pub handles: u32,
    pub cycles: u64,
    pub user_time: i64,
    pub kernel_time: i64,
    pub ws: u64,
    pub ws_private: u64,
    pub ws_peak: u64,
    pub private: u64,
    pub private_peak: u64,
    pub virtual_size: u64,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
    pub page_faults: u32,
    pub hard_faults: u32,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub other_bytes: u64,
    pub read_ops: u64,
    pub write_ops: u64,
    pub context_switches: u64,
    /// Every thread is parked in a suspended wait.
    pub suspended: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct RawThread {
    pub tid: u32,
    pub kernel_time: i64,
    pub user_time: i64,
    pub create_time: i64,
    pub priority: i32,
    pub base_priority: i32,
    pub context_switches: u32,
    pub state: u32,
    pub wait_reason: u32,
}

impl RawThread {
    pub fn is_suspended(&self) -> bool {
        is_suspended(self.state, self.wait_reason)
    }
}

fn is_suspended(state: u32, wait_reason: u32) -> bool {
    state == THREAD_WAITING && matches!(wait_reason, 5 | 12)
}

pub struct ProcessReader {
    buf: QueryBuf,
}

impl Default for ProcessReader {
    fn default() -> Self {
        Self { buf: QueryBuf::with_capacity(2 << 20) }
    }
}

impl ProcessReader {
    pub fn read(&mut self) -> Result<Vec<RawProcess>, i32> {
        let bytes = self.buf.query_system(nt::SYSTEM_PROCESS)?;
        let mut out = Vec::with_capacity(1024);
        for_each_process(bytes, |offset, info| {
            out.push(to_raw(bytes, offset, info));
        });
        Ok(out)
    }
}

fn for_each_process(bytes: &[u8], mut visit: impl FnMut(usize, &SystemProcessInformation)) {
    let mut offset = 0usize;
    while let Some(info) = nt::read_at::<SystemProcessInformation>(bytes, offset) {
        visit(offset, &info);
        if info.next_entry_offset == 0 {
            break;
        }
        offset += info.next_entry_offset as usize;
    }
}

fn to_raw(bytes: &[u8], offset: usize, info: &SystemProcessInformation) -> RawProcess {
    let pid = info.unique_process_id as u32;
    let mut context_switches = 0u64;
    let mut suspended = info.number_of_threads > 0 && pid != 0;
    let first = offset + size_of::<SystemProcessInformation>();
    for i in 0..info.number_of_threads as usize {
        let at = first + i * size_of::<SystemThreadInformation>();
        let Some(t) = nt::read_at::<SystemThreadInformation>(bytes, at) else {
            break;
        };
        context_switches += t.context_switches as u64;
        suspended &= is_suspended(t.thread_state, t.wait_reason);
    }
    let name = match pid {
        0 => "System Idle Process".to_owned(),
        _ => nt::string_within(bytes, &info.image_name).unwrap_or_default(),
    };
    RawProcess {
        key: ProcKey { pid, start: info.create_time },
        ppid: info.inherited_from_unique_process_id as u32,
        name,
        session: info.session_id,
        base_priority: info.base_priority,
        threads: info.number_of_threads,
        handles: info.handle_count,
        cycles: info.cycle_time,
        user_time: info.user_time,
        kernel_time: info.kernel_time,
        ws: info.working_set_size as u64,
        ws_private: info.working_set_private_size as u64,
        ws_peak: info.peak_working_set_size as u64,
        private: info.pagefile_usage as u64,
        private_peak: info.peak_pagefile_usage as u64,
        virtual_size: info.virtual_size as u64,
        paged_pool: info.quota_paged_pool_usage as u64,
        nonpaged_pool: info.quota_non_paged_pool_usage as u64,
        page_faults: info.page_fault_count,
        hard_faults: info.hard_fault_count,
        read_bytes: info.read_transfer_count as u64,
        write_bytes: info.write_transfer_count as u64,
        other_bytes: info.other_transfer_count as u64,
        read_ops: info.read_operation_count as u64,
        write_ops: info.write_operation_count as u64,
        context_switches,
        suspended,
    }
}

/// Threads of one process.
pub fn threads_of(pid: u32) -> Result<Vec<RawThread>, i32> {
    let mut buf = QueryBuf::with_capacity(2 << 20);
    let bytes = buf.query_system(nt::SYSTEM_PROCESS)?;
    let mut out = Vec::new();
    for_each_process(bytes, |offset, info| {
        if info.unique_process_id as u32 != pid {
            return;
        }
        let first = offset + size_of::<SystemProcessInformation>();
        for i in 0..info.number_of_threads as usize {
            let at = first + i * size_of::<SystemThreadInformation>();
            let Some(t) = nt::read_at::<SystemThreadInformation>(bytes, at) else {
                break;
            };
            out.push(RawThread {
                tid: t.thread_id as u32,
                kernel_time: t.kernel_time,
                user_time: t.user_time,
                create_time: t.create_time,
                priority: t.priority,
                base_priority: t.base_priority,
                context_switches: t.context_switches,
                state: t.thread_state,
                wait_reason: t.wait_reason,
            });
        }
    });
    Ok(out)
}

pub fn thread_state_label(state: u32, wait_reason: u32) -> &'static str {
    match (state, wait_reason) {
        _ if is_suspended(state, wait_reason) => "Suspended",
        (0, _) => "Initialized",
        (1, _) => "Ready",
        (2, _) => "Running",
        (3, _) => "Standby",
        (4, _) => "Terminated",
        (5, 0 | 7) => "Waiting: executive",
        (5, 1 | 8) => "Waiting: free page",
        (5, 2 | 9) => "Waiting: page in",
        (5, 4 | 11) => "Sleeping",
        (5, 6 | 13) => "Waiting: user request",
        (5, 15) => "Waiting: queue",
        (5, 16) => "Waiting: LPC receive",
        (5, 17) => "Waiting: LPC reply",
        (5, 19) => "Waiting: page out",
        (5, 32..=37) => "Waiting: lock",
        (5, _) => "Waiting",
        (6, _) => "Transition",
        (7, _) => "Deferred ready",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_this_process_with_sane_counters() {
        let me = std::process::id();
        let procs = ProcessReader::default().read().unwrap();
        let p = procs.iter().find(|p| p.key.pid == me).expect("own process");
        assert!(p.name.starts_with("taskmgr"), "{}", p.name);
        assert!(p.threads >= 1);
        assert!(p.ws > 1 << 20, "working set {}", p.ws);
        assert!(p.ws_private <= p.ws);
        assert!(p.key.start > 0);
        assert!(!p.suspended);
    }

    #[test]
    fn lists_the_same_pids_as_toolhelp() {
        use windows::Win32::System::Diagnostics::ToolHelp::*;
        let ours: std::collections::HashSet<u32> =
            ProcessReader::default().read().unwrap().iter().map(|p| p.key.pid).collect();
        let mut theirs = Vec::new();
        unsafe {
            let snap =
                super::super::Handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap());
            let mut e = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut more = Process32FirstW(snap.0, &mut e).is_ok();
            while more {
                theirs.push(e.th32ProcessID);
                more = Process32NextW(snap.0, &mut e).is_ok();
            }
        }
        let missing = theirs.iter().filter(|p| !ours.contains(p)).count();
        // Processes may start between the two calls, but the lists must be nearly identical.
        assert!(theirs.len() > 20);
        assert!(missing <= theirs.len() / 20, "{missing} of {} missing", theirs.len());
    }

    #[test]
    fn lists_the_calling_thread() {
        let threads = threads_of(std::process::id()).unwrap();
        assert!(
            threads.iter().any(
                |t| t.tid == unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
            )
        );
    }
}
