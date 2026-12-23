//! What Windows saves about a blue screen: the small dumps in `C:\Windows\Minidump`.
//!
//! The format is not documented, but has been the same for 64-bit Windows since Vista. The tests
//! compare what is read here with what rizin and Windows' debugger say about a real dump.

use super::nt::read_at;
use super::{Got, Missing};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dump {
    pub code: u32,
    pub params: [u64; 4],
    /// FILETIME.
    pub at: i64,
    /// Everything that was loaded into the heart of Windows, Windows itself first.
    pub modules: Vec<Module>,
    /// Addresses on the stack that lie in a module, from the crash outwards. Not every one of them
    /// is a real caller: old values stay on the stack.
    pub stack: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Module {
    /// `\SystemRoot\System32\drivers\nvlddmkm.sys`
    pub path: String,
    pub base: u64,
    pub size: u32,
}

impl Module {
    /// `nvlddmkm.sys`
    pub fn name(&self) -> &str {
        self.path.rsplit('\\').next().unwrap_or(&self.path)
    }

    /// Where the file is now. It may have been replaced since.
    pub fn file(&self) -> String {
        super::services::driver_file(&self.path, self.name())
    }
}

impl Dump {
    /// The driver an address belongs to.
    pub fn module_at(&self, address: u64) -> Option<&Module> {
        self.modules.iter().find(|m| (m.base..m.base + m.size as u64).contains(&address))
    }

    /// Where the crash happened, for the codes that say so. From Microsoft's bug check reference.
    pub fn address(&self) -> Option<u64> {
        let address = match self.code & 0x0FFF_FFFF {
            0x0A | 0xD1 => self.params[3],
            0x1E | 0x3B | 0x7E | 0x8E => self.params[1],
            0x50 => self.params[2],
            // 0x133 and others only have a stack.
            _ => 0,
        };
        (address != 0).then_some(address)
    }
}

const HEADER: usize = 0x2000;
const KIND_TRIAGE: u32 = 4;

pub fn read(path: &Path) -> Got<Dump> {
    // A small dump is a few megabytes at most. Anything else is not one.
    let size = std::fs::metadata(path)?.len();
    if size > 64 << 20 {
        return Err(Missing::Failed("this is not a small dump".into()));
    }
    parse(&std::fs::read(path)?).ok_or_else(|| Missing::Failed("the dump is damaged".into()))
}

pub fn parse(bytes: &[u8]) -> Option<Dump> {
    let u32_at = |at: usize| read_at::<u32>(bytes, at);
    let u64_at = |at: usize| read_at::<u64>(bytes, at);
    if bytes.get(..8)? != b"PAGEDU64" {
        return None;
    }
    let mut out = Dump {
        code: u32_at(0x38)?,
        params: [u64_at(0x40)?, u64_at(0x48)?, u64_at(0x50)?, u64_at(0x58)?],
        at: u64_at(0xFA8)? as i64,
        ..Dump::default()
    };
    if u32_at(0xF98)? != KIND_TRIAGE {
        // Larger dumps keep their drivers elsewhere. The code still says something.
        return Some(out);
    }
    let field = |at: usize| u32_at(HEADER + at).map(|n| n as usize);
    let (stack, stack_size) = (field(0x28)?, field(0x2C)?);
    let (drivers, count, names) = (field(0x30)?, field(0x34)?, field(0x38)?);

    // Each entry: where its name is, then a loader entry with base, size and more names. That one
    // has grown over time, but the names follow right behind the list, so its size can be told.
    const USUAL: usize = 0x90;
    const BASE: usize = 0x38;
    const SIZE: usize = 0x48;
    let room = names.saturating_sub(drivers);
    let entry = match room.checked_div(count) {
        Some(size) if (USUAL..=0x100).contains(&size) && room % count == 0 => size,
        _ => USUAL,
    };
    for i in 0..count.min(2000) {
        let at = drivers.checked_add(i * entry)?;
        let Some(name) = u32_at(at).and_then(|name| text(bytes, name as usize)) else { continue };
        let (Some(base), Some(size)) = (u64_at(at + BASE), u32_at(at + SIZE)) else { continue };
        out.modules.push(Module { path: name, base, size });
    }
    let end = stack.checked_add(stack_size)?.min(bytes.len());
    let words = bytes.get(stack..end).unwrap_or_default().as_chunks::<8>().0;
    let addresses = words.iter().map(|w| u64::from_le_bytes(*w));
    let known: Vec<u64> = addresses.filter(|a| out.module_at(*a).is_some()).collect();
    out.stack = known;
    Some(out)
}

/// A length in characters, then the characters.
fn text(bytes: &[u8], at: usize) -> Option<String> {
    let length = read_at::<u32>(bytes, at)? as usize;
    if length > 1024 {
        return None;
    }
    let raw = bytes.get(at + 4..at + 4 + length * 2)?;
    let units: Vec<u16> = raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
    Some(super::from_wide(&units))
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// The bytes of a small dump with these drivers and this stack.
    pub fn bytes(
        code: u32,
        params: [u64; 4],
        at: i64,
        modules: &[Module],
        stack: &[u64],
    ) -> Vec<u8> {
        sized(0x90, code, params, at, modules, stack)
    }

    pub fn sized(
        entry_size: usize,
        code: u32,
        params: [u64; 4],
        at: i64,
        modules: &[Module],
        stack: &[u64],
    ) -> Vec<u8> {
        let mut out = vec![0u8; HEADER + 0x100];
        let mut put = |at: usize, value: &[u8]| out[at..at + value.len()].copy_from_slice(value);
        put(0, b"PAGEDU64");
        put(0x38, &code.to_le_bytes());
        for (i, p) in params.iter().enumerate() {
            put(0x40 + i * 8, &p.to_le_bytes());
        }
        put(0xF98, &KIND_TRIAGE.to_le_bytes());
        put(0xFA8, &at.to_le_bytes());
        let (stack_at, list) = (HEADER + 0x100, HEADER + 0x100 + stack.len() * 8);
        put(HEADER + 0x28, &(stack_at as u32).to_le_bytes());
        put(HEADER + 0x2C, &(stack.len() as u32 * 8).to_le_bytes());
        put(HEADER + 0x30, &(list as u32).to_le_bytes());
        put(HEADER + 0x34, &(modules.len() as u32).to_le_bytes());
        let names_at = list + modules.len() * entry_size;
        put(HEADER + 0x38, &(names_at as u32).to_le_bytes());
        out.extend(stack.iter().flat_map(|a| a.to_le_bytes()));
        let mut names = Vec::new();
        for m in modules {
            let mut entry = vec![0u8; entry_size];
            entry[..4].copy_from_slice(&((names_at + names.len()) as u32).to_le_bytes());
            entry[0x38..0x40].copy_from_slice(&m.base.to_le_bytes());
            entry[0x48..0x4C].copy_from_slice(&m.size.to_le_bytes());
            out.extend(entry);
            names.extend((m.path.len() as u32).to_le_bytes());
            names.extend(m.path.encode_utf16().flat_map(u16::to_le_bytes));
        }
        out.extend(names);
        out
    }

    pub fn module(name: &str, base: u64) -> Module {
        Module { path: format!(r"\SystemRoot\System32\drivers\{name}"), base, size: 0x1000 }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{bytes, module, sized};
    use super::*;

    #[test]
    fn finds_the_driver_behind_an_address() {
        let modules = [module("ntoskrnl.exe", 0x10_0000), module("bad.sys", 0x20_0000)];
        let raw =
            bytes(0xD1, [0, 2, 0, 0x20_0123], 5, &modules, &[0x1, 0x20_0123, 0x10_0001, 0x30_0000]);
        let d = parse(&raw).unwrap();
        assert_eq!((d.code, d.at), (0xD1, 5));
        assert_eq!(d.modules, modules);
        assert_eq!(d.stack, [0x20_0123, 0x10_0001], "only what lies in a module");
        assert_eq!(d.module_at(d.address().unwrap()).unwrap().name(), "bad.sys");
        assert_eq!(d.module_at(0x20_1000), None, "one byte behind its end");
    }

    #[test]
    fn newer_windows_may_say_more_about_each_driver() {
        let modules = [module("ntoskrnl.exe", 0x10_0000), module("bad.sys", 0x20_0000)];
        for size in [0x90, 0xA8] {
            let d = parse(&sized(size, 0xD1, [0; 4], 5, &modules, &[0x20_0001])).unwrap();
            assert_eq!((d.modules.as_slice(), d.stack.len()), (&modules[..], 1), "{size:#x}");
        }
    }

    #[test]
    fn codes_say_where_in_different_places() {
        let at = |code, params| Dump { code, params, ..Dump::default() }.address();
        assert_eq!(at(0x1000_007E, [1, 2, 3, 4]), Some(2), "the variant for small dumps");
        assert_eq!(at(0x50, [1, 2, 3, 4]), Some(3));
        assert_eq!(at(0x50, [1, 2, 0, 4]), None, "not known");
        assert_eq!(at(0x133, [1, 2, 3, 4]), None);
    }

    #[test]
    fn damaged_dumps_do_no_harm() {
        let raw = bytes(0xD1, [0; 4], 5, &[module("a.sys", 1), module("b.sys", 2)], &[1, 2, 3]);
        for length in (0..raw.len()).step_by(7) {
            let _ = parse(&raw[..length]);
        }
        let mut wild = raw.clone();
        for at in (HEADER..HEADER + 0x40).step_by(4) {
            wild[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            let _ = parse(&wild);
        }
        assert_eq!(parse(b"MDMP and more"), None);
    }

    /// A real one, with the values rizin's own tests expect of it. Get it from
    /// `dmp/triage_x64.dmp` in <https://github.com/rizinorg/rizin-testbins>.
    #[test]
    #[ignore = "needs VDR_DUMP, a dump that is too large for this repo"]
    fn a_real_dump() {
        let path = std::env::var("VDR_DUMP").expect("VDR_DUMP names the dump");
        let d = read(Path::new(&path)).unwrap();
        assert_eq!(d.code, 0x1000_007E);
        assert_eq!(d.params[0], 0xffff_ffff_c000_0005);
        assert_eq!(d.modules.len(), 0x97);
        assert_eq!(d.modules[0].name().to_lowercase(), "ntoskrnl.exe");
        // The debugger names amdppm at this address, and the same frames below it.
        assert_eq!(d.address(), Some(0xffff_f804_8b58_334c));
        assert_eq!(d.module_at(d.address().unwrap()).unwrap().name(), "amdppm.sys");
        let on_stack = |address| d.stack.contains(&address);
        assert!(on_stack(0xffff_f804_8b58_313f) && on_stack(0xffff_f804_7bd1_7e25));
        let wdf = d.module_at(0xffff_f804_799c_c027).unwrap();
        assert_eq!(wdf.name().to_lowercase(), "wdf01000.sys");
    }
}
