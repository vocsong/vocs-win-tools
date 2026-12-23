//! The processor: what it is, how its cores are laid out, and the microcode it runs.

use super::registry::{self, MACHINE};
use windows::Win32::System::SystemInformation::{
    GROUP_AFFINITY, GetLogicalProcessorInformationEx, PROCESSOR_RELATIONSHIP,
    RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Logical {
    pub group: u16,
    pub number: u8,
    pub core: u16,
    /// An efficiency core on a hybrid processor.
    pub efficient: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cpu {
    pub name: String,
    /// `GenuineIntel` or `AuthenticAMD`.
    pub vendor: String,
    /// `None` where Windows does not tell.
    pub microcode: Option<u32>,
    pub cores: u32,
    pub efficient_cores: u32,
    pub logical: Vec<Logical>,
}

impl Cpu {
    pub fn read() -> Self {
        let key = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0";
        let text = |name| registry::read_string(MACHINE, key, name).unwrap_or_default();
        let mut out = Self {
            name: text("ProcessorNameString").split_whitespace().collect::<Vec<_>>().join(" "),
            vendor: text("VendorIdentifier"),
            microcode: registry::read_binary(MACHINE, key, "Update Revision")
                .and_then(|raw| microcode(&raw)),
            ..Self::default()
        };
        out.read_cores();
        out
    }

    fn read_cores(&mut self) {
        let mut len = 0u32;
        unsafe {
            let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len);
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ptr = buf.as_mut_ptr().cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
        let read =
            unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, Some(ptr), &mut len) };
        if len == 0 || read.is_err() {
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
                let core = &record.Anonymous.Processor;
                self.add_core(core, classes.len() as u16);
                classes.push(core.EfficiencyClass);
            }
            if record.Size == 0 {
                break;
            }
            offset += record.Size as usize;
        }
        let best = classes.iter().copied().max().unwrap_or(0);
        for l in &mut self.logical {
            l.efficient = classes[l.core as usize] < best;
        }
        self.cores = classes.len() as u32;
        self.efficient_cores = classes.iter().filter(|&&c| c < best).count() as u32;
        self.logical.sort_by_key(|l| (l.group, l.number));
    }

    unsafe fn add_core(&mut self, core: &PROCESSOR_RELATIONSHIP, index: u16) {
        let groups = unsafe {
            std::slice::from_raw_parts(core.GroupMask.as_ptr(), core.GroupCount as usize)
        };
        for GROUP_AFFINITY { Mask, Group, .. } in groups {
            for number in 0..usize::BITS as u8 {
                if *Mask & (1usize << number) != 0 {
                    let of = Logical { group: *Group, number, core: index, efficient: false };
                    self.logical.push(of);
                }
            }
        }
    }
}

/// Older versions of Windows put four empty bytes in front.
fn microcode(raw: &[u8]) -> Option<u32> {
    let last = raw.last_chunk::<4>()?;
    Some(u32::from_le_bytes(*last)).filter(|n| *n != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microcode_in_both_layouts() {
        assert_eq!(microcode(&[0x2F, 1, 0, 0]), Some(0x12F));
        assert_eq!(microcode(&[0, 0, 0, 0, 0x2F, 1, 0, 0]), Some(0x12F));
        assert_eq!(microcode(&[0; 8]), None);
        assert_eq!(microcode(&[1, 2]), None);
    }

    #[test]
    fn describes_this_one() {
        let cpu = Cpu::read();
        assert!(!cpu.name.is_empty() && !cpu.name.contains("  "), "{cpu:?}");
        let threads = std::thread::available_parallelism().unwrap().get();
        assert!(cpu.logical.len() >= threads, "{} and {threads}", cpu.logical.len());
        assert!(cpu.cores >= 1 && cpu.cores as usize <= cpu.logical.len());
        assert!(cpu.efficient_cores < cpu.cores);
        assert!(cpu.logical.iter().all(|l| (l.core as u32) < cpu.cores));
    }
}
