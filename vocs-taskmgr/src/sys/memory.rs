//! Physical memory, commit charge and the page lists behind "cached".

use super::nt::{self, QueryBuf, SystemMemoryListInformation, SystemPerformanceInformation};
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::SystemInformation::GetPhysicallyInstalledSystemMemory;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MemorySample {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    /// Changed pages waiting to be written to disk.
    pub modified: u64,
    /// Cached file data that is given back instantly when a program needs memory.
    pub standby: u64,
    pub free: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
    pub system_cache: u64,
    pub hardware_reserved: u64,
    /// Bytes per second read back from disk to satisfy page faults. Sustained high values mean
    /// the PC is short on memory.
    pub page_in: f64,
    pub page_out: f64,
    pub faults: f64,
    pub handles: u32,
    pub processes: u32,
    pub threads: u32,
}

impl MemorySample {
    pub fn used_percent(&self) -> f32 {
        percent(self.used, self.total)
    }

    pub fn commit_percent(&self) -> f32 {
        percent(self.commit, self.commit_limit)
    }
}

pub fn percent(part: u64, whole: u64) -> f32 {
    if whole == 0 { 0.0 } else { (part as f64 * 100.0 / whole as f64) as f32 }
}

#[derive(Default)]
pub struct MemorySampler {
    buf: QueryBuf,
    last: Option<(u32, u32, u32)>,
    installed: u64,
}

impl MemorySampler {
    pub fn sample(&mut self, seconds: f64) -> MemorySample {
        let mut out = MemorySample::default();
        let mut info = PERFORMANCE_INFORMATION {
            cb: size_of::<PERFORMANCE_INFORMATION>() as u32,
            ..Default::default()
        };
        if unsafe { GetPerformanceInfo(&mut info, info.cb) }.is_err() {
            return out;
        }
        let page = info.PageSize as u64;
        out.total = info.PhysicalTotal as u64 * page;
        out.available = info.PhysicalAvailable as u64 * page;
        out.used = out.total.saturating_sub(out.available);
        out.commit = info.CommitTotal as u64 * page;
        out.commit_limit = info.CommitLimit as u64 * page;
        out.commit_peak = info.CommitPeak as u64 * page;
        out.paged_pool = info.KernelPaged as u64 * page;
        out.nonpaged_pool = info.KernelNonpaged as u64 * page;
        out.system_cache = info.SystemCache as u64 * page;
        out.handles = info.HandleCount;
        out.processes = info.ProcessCount;
        out.threads = info.ThreadCount;

        if self.installed == 0 {
            let mut kib = 0;
            if unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) }.is_ok() {
                self.installed = kib * 1024;
            }
        }
        out.hardware_reserved = self.installed.saturating_sub(out.total);

        if let Ok(bytes) = self.buf.query_system(nt::SYSTEM_MEMORY_LIST)
            && let Some(lists) = nt::read_at::<SystemMemoryListInformation>(bytes, 0)
        {
            let standby: usize = lists.page_count_by_priority.iter().sum();
            out.standby = standby as u64 * page;
            out.modified =
                (lists.modified_page_count + lists.modified_no_write_page_count) as u64 * page;
            out.free = (lists.zero_page_count + lists.free_page_count) as u64 * page;
        }
        if let Ok(bytes) = self.buf.query_system(nt::SYSTEM_PERFORMANCE)
            && let Some(p) = nt::read_at::<SystemPerformanceInformation>(bytes, 0)
        {
            if let Some((reads, writes, faults)) = self.last {
                let rate = |now: u32, then: u32| now.wrapping_sub(then) as f64 / seconds;
                out.page_in = rate(p.page_read_count, reads) * page as f64;
                out.page_out = rate(p.dirty_pages_write_count, writes) * page as f64;
                out.faults = rate(p.page_fault_count, faults);
            }
            self.last = Some((p.page_read_count, p.dirty_pages_write_count, p.page_fault_count));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::pdh::Pdh;
    use std::time::{Duration, Instant};

    #[test]
    fn parts_add_up_to_the_whole() {
        let m = MemorySampler::default().sample(1.0);
        assert!(m.total > 1 << 30);
        assert_eq!(m.used + m.available, m.total);
        assert!(m.commit <= m.commit_limit);
        // Available is standby plus free, read microseconds apart.
        let sum = m.standby + m.free;
        let gap = sum.abs_diff(m.available);
        assert!(gap < m.total / 20, "standby+free {sum} vs available {}", m.available);
        assert!(m.hardware_reserved < m.total);
        assert_eq!(percent(1, 0), 0.0);
    }

    #[test]
    fn page_faults_agree_with_windows() {
        let mut windows = Pdh::open().unwrap();
        let faults = windows.add(r"\Memory\Page Faults/sec").unwrap();
        let mut sampler = MemorySampler::default();
        windows.collect();
        sampler.sample(1.0);
        let started = Instant::now();
        // Touching fresh memory guarantees there is something to count.
        for _ in 0..50 {
            std::hint::black_box(vec![1u8; 4 << 20]);
            std::thread::sleep(Duration::from_millis(20));
        }
        windows.collect();
        let ours = sampler.sample(started.elapsed().as_secs_f64()).faults;
        let theirs = windows.value(faults).unwrap();
        let ratio = ours / theirs;
        assert!((0.7..1.4).contains(&ratio), "{ours:.0} against {theirs:.0}");
    }
}
