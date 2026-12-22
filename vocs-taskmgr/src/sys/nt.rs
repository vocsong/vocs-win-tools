//! NT structures and calls that the `windows` crate leaves out or hides behind `Reserved` fields.
//!
//! These layouts have been stable since Windows 7 and are what every process viewer relies on.
//! The size checks at the bottom stop a bad edit from compiling.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use windows::Win32::Foundation::HANDLE;

#[cfg(not(target_pointer_width = "64"))]
compile_error!("vocs-taskmgr only supports 64-bit Windows");

pub const SYSTEM_PERFORMANCE: u32 = 2;
pub const SYSTEM_PROCESS: u32 = 5;
pub const SYSTEM_PROCESSOR_PERFORMANCE: u32 = 8;
pub const SYSTEM_EXTENDED_HANDLE: u32 = 64;
pub const SYSTEM_MEMORY_LIST: u32 = 80;
pub const SYSTEM_PROCESS_ID: u32 = 88;

pub const THREAD_WIN32_START_ADDRESS: u32 = 9;
pub const THREAD_SUSPEND_COUNT: u32 = 35;

pub const PROCESS_BASIC: u32 = 0;
pub const PROCESS_WOW64: u32 = 26;
pub const PROCESS_BREAK_ON_TERMINATION: u32 = 29;
pub const PROCESS_IO_PRIORITY: u32 = 33;
pub const PROCESS_COMMAND_LINE: u32 = 60;
pub const PROCESS_ENERGY_VALUES: u32 = 76;

pub const FILE_PROCESS_IDS_USING_FILE: u32 = 47;

const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
const STATUS_BUFFER_OVERFLOW: i32 = 0x8000_0005_u32 as i32;
const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023_u32 as i32;

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    pub fn NtQuerySystemInformation(class: u32, buf: *mut c_void, len: u32, ret: *mut u32) -> i32;
    pub fn NtQuerySystemInformationEx(
        class: u32,
        input: *const c_void,
        input_len: u32,
        buf: *mut c_void,
        len: u32,
        ret: *mut u32,
    ) -> i32;
    pub fn NtQueryInformationProcess(
        process: HANDLE,
        class: u32,
        buf: *mut c_void,
        len: u32,
        ret: *mut u32,
    ) -> i32;
    pub fn NtSetInformationProcess(
        process: HANDLE,
        class: u32,
        buf: *const c_void,
        len: u32,
    ) -> i32;
    pub fn NtQueryInformationFile(
        file: HANDLE,
        io: *mut [usize; 2],
        buf: *mut c_void,
        len: u32,
        class: u32,
    ) -> i32;
    pub fn NtQueryVolumeInformationFile(
        file: HANDLE,
        io: *mut [usize; 2],
        buf: *mut c_void,
        len: u32,
        class: u32,
    ) -> i32;
    pub fn NtQueryInformationThread(
        thread: HANDLE,
        class: u32,
        buf: *mut c_void,
        len: u32,
        ret: *mut u32,
    ) -> i32;
    pub fn NtQueryObject(
        handle: HANDLE,
        class: u32,
        buf: *mut c_void,
        len: u32,
        ret: *mut u32,
    ) -> i32;
    pub fn NtSuspendProcess(process: HANDLE) -> i32;
    pub fn NtResumeProcess(process: HANDLE) -> i32;
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UnicodeString {
    pub length: u16,
    pub maximum_length: u16,
    pub buffer: *const u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemProcessInformation {
    pub next_entry_offset: u32,
    pub number_of_threads: u32,
    pub working_set_private_size: i64,
    pub hard_fault_count: u32,
    pub number_of_threads_high_watermark: u32,
    pub cycle_time: u64,
    pub create_time: i64,
    pub user_time: i64,
    pub kernel_time: i64,
    pub image_name: UnicodeString,
    pub base_priority: i32,
    pub unique_process_id: usize,
    pub inherited_from_unique_process_id: usize,
    pub handle_count: u32,
    pub session_id: u32,
    pub unique_process_key: usize,
    pub peak_virtual_size: usize,
    pub virtual_size: usize,
    pub page_fault_count: u32,
    pub peak_working_set_size: usize,
    pub working_set_size: usize,
    pub quota_peak_paged_pool_usage: usize,
    pub quota_paged_pool_usage: usize,
    pub quota_peak_non_paged_pool_usage: usize,
    pub quota_non_paged_pool_usage: usize,
    pub pagefile_usage: usize,
    pub peak_pagefile_usage: usize,
    pub private_page_count: usize,
    pub read_operation_count: i64,
    pub write_operation_count: i64,
    pub other_operation_count: i64,
    pub read_transfer_count: i64,
    pub write_transfer_count: i64,
    pub other_transfer_count: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemThreadInformation {
    pub kernel_time: i64,
    pub user_time: i64,
    pub create_time: i64,
    pub wait_time: u32,
    pub start_address: usize,
    pub process_id: usize,
    pub thread_id: usize,
    pub priority: i32,
    pub base_priority: i32,
    pub context_switches: u32,
    pub thread_state: u32,
    pub wait_reason: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SystemProcessorPerformanceInformation {
    pub idle_time: i64,
    /// Includes idle time.
    pub kernel_time: i64,
    pub user_time: i64,
    pub dpc_time: i64,
    pub interrupt_time: i64,
    pub interrupt_count: u32,
}

/// The leading part of `SYSTEM_PERFORMANCE_INFORMATION`; newer builds append to it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemPerformanceInformation {
    pub idle_process_time: i64,
    pub io_read_transfer_count: i64,
    pub io_write_transfer_count: i64,
    pub io_other_transfer_count: i64,
    pub io_read_operation_count: u32,
    pub io_write_operation_count: u32,
    pub io_other_operation_count: u32,
    pub available_pages: u32,
    pub committed_pages: u32,
    pub commit_limit: u32,
    pub peak_commitment: u32,
    pub page_fault_count: u32,
    pub copy_on_write_count: u32,
    pub transition_count: u32,
    pub cache_transition_count: u32,
    pub demand_zero_count: u32,
    pub page_read_count: u32,
    pub page_read_io_count: u32,
    pub cache_read_count: u32,
    pub cache_io_count: u32,
    pub dirty_pages_write_count: u32,
    pub dirty_write_io_count: u32,
    pub mapped_pages_write_count: u32,
    pub mapped_write_io_count: u32,
    pub paged_pool_pages: u32,
    pub non_paged_pool_pages: u32,
    /// Pool, page table and cache manager counters this app does not use.
    pub unused: [u32; 44],
    pub context_switches: u32,
    pub first_level_tb_fills: u32,
    pub second_level_tb_fills: u32,
    pub system_calls: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SystemMemoryListInformation {
    pub zero_page_count: usize,
    pub free_page_count: usize,
    pub modified_page_count: usize,
    pub modified_no_write_page_count: usize,
    pub bad_page_count: usize,
    pub page_count_by_priority: [usize; 8],
    pub repurposed_pages_by_priority: [usize; 8],
    pub modified_page_count_page_file: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SystemHandleEntry {
    pub object: usize,
    pub process_id: usize,
    pub handle: usize,
    pub granted_access: u32,
    pub creator_back_trace_index: u16,
    pub object_type_index: u16,
    pub handle_attributes: u32,
    pub reserved: u32,
}

const _: () = {
    assert!(size_of::<SystemProcessInformation>() == 0x100);
    assert!(offset_of!(SystemProcessInformation, unique_process_id) == 0x50);
    assert!(offset_of!(SystemProcessInformation, working_set_size) == 0x90);
    assert!(offset_of!(SystemProcessInformation, read_transfer_count) == 0xE8);
    assert!(size_of::<SystemThreadInformation>() == 0x50);
    assert!(size_of::<SystemProcessorPerformanceInformation>() == 0x30);
    // Checked against the raw values behind Windows' own performance counters.
    assert!(offset_of!(SystemPerformanceInformation, page_fault_count) == 0x3C);
    assert!(offset_of!(SystemPerformanceInformation, page_read_count) == 0x50);
    assert!(offset_of!(SystemPerformanceInformation, dirty_pages_write_count) == 0x60);
    assert!(offset_of!(SystemPerformanceInformation, context_switches) == 0x128);
    assert!(offset_of!(SystemPerformanceInformation, system_calls) == 0x134);
    assert!(size_of::<SystemHandleEntry>() == 0x28);
};

/// An 8-byte aligned buffer reused between calls, so a steady-state sample allocates nothing.
#[derive(Default)]
pub struct QueryBuf {
    words: Vec<u64>,
    len: usize,
}

impl QueryBuf {
    pub fn with_capacity(bytes: usize) -> Self {
        Self { words: vec![0; bytes.div_ceil(8)], len: 0 }
    }

    /// Runs `call(ptr, capacity, &mut needed)`, growing the buffer until the result fits.
    pub fn fill(
        &mut self,
        mut call: impl FnMut(*mut c_void, u32, &mut u32) -> i32,
    ) -> Result<&[u8], i32> {
        if self.words.is_empty() {
            self.words.resize(512, 0);
        }
        // The list can grow between two calls, so leave slack and retry a few times.
        for _ in 0..10 {
            let capacity = self.words.len() * 8;
            let mut needed = 0u32;
            let status = call(self.words.as_mut_ptr().cast(), capacity as u32, &mut needed);
            match status {
                STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_OVERFLOW | STATUS_BUFFER_TOO_SMALL => {
                    let want = (needed as usize).max(capacity) + capacity / 4 + 4096;
                    self.words.resize(want.div_ceil(8), 0);
                }
                s if s < 0 => return Err(s),
                _ => {
                    self.len = (needed as usize).min(capacity);
                    return Ok(self.bytes());
                }
            }
        }
        Err(STATUS_INFO_LENGTH_MISMATCH)
    }

    pub fn query_system(&mut self, class: u32) -> Result<&[u8], i32> {
        self.fill(|ptr, len, needed| unsafe { NtQuerySystemInformation(class, ptr, len, needed) })
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `len` never exceeds the initialised word buffer.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast(), self.len) }
    }
}

/// Reads a `T` at `offset`, or `None` when it would run past the end.
pub fn read_at<T: Copy>(bytes: &[u8], offset: usize) -> Option<T> {
    let end = offset.checked_add(size_of::<T>())?;
    if end > bytes.len() {
        return None;
    }
    // SAFETY: bounds were just checked, and `T` is plain data copied out unaligned.
    Some(unsafe { bytes.as_ptr().add(offset).cast::<T>().read_unaligned() })
}

/// Reads a string whose pointer refers into `bytes` itself (how NT returns names inline).
pub fn string_within(bytes: &[u8], s: &UnicodeString) -> Option<String> {
    let start = (s.buffer as usize).checked_sub(bytes.as_ptr() as usize)?;
    let raw = bytes.get(start..start.checked_add(s.length as usize)?)?;
    let units: Vec<u16> =
        raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&units))
}

pub fn query_process<T: Copy + Default>(process: HANDLE, class: u32) -> Option<T> {
    let mut value = T::default();
    let mut returned = 0;
    let status = unsafe {
        NtQueryInformationProcess(
            process,
            class,
            (&raw mut value).cast(),
            size_of::<T>() as u32,
            &mut returned,
        )
    };
    (status >= 0).then_some(value)
}

pub fn query_thread<T: Copy + Default>(thread: HANDLE, class: u32) -> Option<T> {
    let mut value = T::default();
    let size = size_of::<T>() as u32;
    let status = unsafe {
        NtQueryInformationThread(thread, class, (&raw mut value).cast(), size, std::ptr::null_mut())
    };
    (status >= 0).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_at_rejects_out_of_bounds() {
        let bytes = [1u8, 0, 0, 0, 2, 0, 0, 0];
        assert_eq!(read_at::<u32>(&bytes, 4), Some(2));
        assert_eq!(read_at::<u32>(&bytes, 5), None);
        assert_eq!(read_at::<u32>(&bytes, usize::MAX), None);
    }

    #[test]
    fn string_within_rejects_foreign_pointers() {
        let elsewhere = [b'x' as u16; 4];
        let bytes = [0u8; 16];
        let s = UnicodeString { length: 8, maximum_length: 8, buffer: elsewhere.as_ptr() };
        // Either before or after our buffer: never read through it.
        assert_eq!(string_within(&bytes, &s), None);
    }

    #[test]
    fn query_buf_grows_until_it_fits() {
        let mut buf = QueryBuf::default();
        let mut calls = 0;
        let out = buf.fill(|_, len, needed| {
            calls += 1;
            *needed = 100_000;
            if len < 100_000 { STATUS_INFO_LENGTH_MISMATCH } else { 0 }
        });
        assert_eq!(out.unwrap().len(), 100_000);
        assert_eq!(calls, 2);
    }
}
