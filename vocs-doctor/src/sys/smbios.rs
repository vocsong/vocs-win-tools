//! What the firmware says about this PC: maker, motherboard, BIOS and memory. No admin needed.

use super::filetime_of;
use windows::Win32::System::SystemInformation::{FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryModule {
    pub slot: String,
    pub bytes: u64,
    pub kind: &'static str,
    /// What it is running at, in MT/s.
    pub speed: u32,
    /// What it says it can do, in MT/s. Often without the profiles for overclocking.
    pub rated: u32,
    pub maker: String,
    pub part: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hardware {
    pub maker: String,
    pub model: String,
    pub board_maker: String,
    pub board: String,
    pub bios: String,
    /// FILETIME, 0 if it does not say.
    pub bios_date: i64,
    pub laptop: bool,
    pub modules: Vec<MemoryModule>,
    pub slots: u32,
}

pub fn read() -> Hardware {
    let provider = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));
    let len = unsafe { GetSystemFirmwareTable(provider, 0, None) };
    if len == 0 {
        return Hardware::default();
    }
    let mut buf = vec![0u8; len as usize];
    let len = unsafe { GetSystemFirmwareTable(provider, 0, Some(&mut buf)) } as usize;
    // An 8-byte RawSMBIOSData header precedes the tables.
    parse(buf.get(8..len.min(buf.len())).unwrap_or_default())
}

struct Table<'a> {
    kind: u8,
    data: &'a [u8],
    strings: &'a [u8],
}

impl Table<'_> {
    fn u8(&self, at: usize) -> u8 {
        self.data.get(at).copied().unwrap_or(0)
    }

    fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.u8(at), self.u8(at + 1)])
    }

    fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes([self.u8(at), self.u8(at + 1), self.u8(at + 2), self.u8(at + 3)])
    }

    /// Strings are numbered from 1; 0 means "not given". So does what many makers leave in.
    fn string(&self, at: usize) -> String {
        const FILLERS: [&str; 6] = [
            "to be filled by o.e.m.",
            "default string",
            "system manufacturer",
            "system product name",
            "not specified",
            "unknown",
        ];
        let index = self.u8(at) as usize;
        if index == 0 {
            return String::new();
        }
        let raw = self.strings.split(|&b| b == 0).nth(index - 1).unwrap_or_default();
        let text = String::from_utf8_lossy(raw).trim().to_owned();
        if FILLERS.contains(&text.to_lowercase().as_str()) { String::new() } else { text }
    }
}

fn tables(mut bytes: &[u8]) -> Vec<Table<'_>> {
    let mut out = Vec::new();
    while bytes.len() >= 4 {
        let len = bytes[1] as usize;
        if len < 4 || len > bytes.len() {
            break;
        }
        let (data, rest) = bytes.split_at(len);
        // The string area ends with a double NUL.
        let Some(end) = rest.windows(2).position(|w| w == [0, 0]) else {
            break;
        };
        out.push(Table { kind: data[0], data, strings: &rest[..end] });
        if data[0] == 127 {
            break;
        }
        bytes = &rest[end + 2..];
    }
    out
}

pub fn parse(bytes: &[u8]) -> Hardware {
    let mut hw = Hardware::default();
    for t in tables(bytes) {
        match t.kind {
            0 => {
                hw.bios = t.string(0x05);
                hw.bios_date = american_date(&t.string(0x08)).unwrap_or(0);
            }
            1 => (hw.maker, hw.model) = (t.string(0x04), t.string(0x05)),
            2 if hw.board.is_empty() => {
                (hw.board_maker, hw.board) = (t.string(0x04), t.string(0x05));
            }
            // Portable, laptop, notebook, handheld, sub notebook, tablet, convertible, detachable.
            3 => hw.laptop |= matches!(t.u8(0x05) & 0x7F, 8..=11 | 14 | 30..=32),
            17 => {
                hw.slots += 1;
                hw.modules.extend(module(&t));
            }
            _ => {}
        }
    }
    hw
}

/// `05/27/2025`, which is always month first.
fn american_date(text: &str) -> Option<i64> {
    let mut parts = text.split('/').map(|n| n.trim().parse::<i64>().ok());
    let (month, day, year) = (parts.next()??, parts.next()??, parts.next()??);
    let year = if year < 100 { year + if year < 80 { 2000 } else { 1900 } } else { year };
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then(|| filetime_of(year, month, day, 0))
}

fn module(t: &Table<'_>) -> Option<MemoryModule> {
    const MIB: u64 = 1 << 20;
    let bytes = match t.u16(0x0C) {
        0 | 0xFFFF => return None,
        // Too big for 16 bits: the real size is in the extended field, in MiB.
        0x7FFF => (t.u32(0x1C) & 0x7FFF_FFFF) as u64 * MIB,
        n if n & 0x8000 != 0 => (n & 0x7FFF) as u64 * 1024,
        n => n as u64 * MIB,
    };
    let rated = t.u16(0x15) as u32;
    let speed = match t.u16(0x20) {
        0 => rated,
        n => n as u32,
    };
    Some(MemoryModule {
        slot: t.string(0x10),
        bytes,
        kind: match t.u8(0x12) {
            0x18 => "DDR3",
            0x1A => "DDR4",
            0x1B..=0x1E => "LPDDR",
            0x22 => "DDR5",
            0x23 => "LPDDR5",
            _ => "",
        },
        speed,
        rated,
        maker: t.string(0x17),
        part: t.string(0x1A),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(kind: u8, len: usize, fields: &[(usize, &[u8])], strings: &[&str]) -> Vec<u8> {
        let mut out = vec![0u8; len];
        out[0] = kind;
        out[1] = len as u8;
        for (at, bytes) in fields {
            out[*at..*at + bytes.len()].copy_from_slice(bytes);
        }
        for s in strings {
            out.extend(s.as_bytes());
            out.push(0);
        }
        if strings.is_empty() {
            out.push(0);
        }
        out.push(0);
        out
    }

    #[test]
    fn parses_the_board_the_bios_and_the_memory() {
        let mut raw = table(0, 0x18, &[(0x05, &[1]), (0x08, &[2])], &["F6g", "05/27/2025"]);
        raw.extend(table(1, 0x1B, &[(0x04, &[1]), (0x05, &[2])], &["Acme", "Default string"]));
        raw.extend(table(2, 0x0F, &[(0x04, &[1]), (0x05, &[2])], &["Acme", "Z790"]));
        raw.extend(table(3, 0x15, &[(0x05, &[0x80 | 10])], &[]));
        // 32 GiB DDR5 rated 6000, running at 5600, in the extended size field.
        raw.extend(table(
            17,
            0x28,
            &[
                (0x0C, &0x7FFFu16.to_le_bytes()),
                (0x10, &[1]),
                (0x12, &[0x22]),
                (0x15, &6000u16.to_le_bytes()),
                (0x17, &[2]),
                (0x1A, &[3]),
                (0x1C, &32768u32.to_le_bytes()),
                (0x20, &5600u16.to_le_bytes()),
            ],
            &["DIMM_A2", "Kingston", "KF560 "],
        ));
        raw.extend(table(17, 0x28, &[], &[]));
        raw.extend(table(127, 4, &[], &[]));
        let hw = parse(&raw);
        assert_eq!((hw.maker.as_str(), hw.model.as_str()), ("Acme", ""), "a filler is no name");
        assert_eq!((hw.board.as_str(), hw.bios.as_str()), ("Z790", "F6g"));
        assert_eq!(hw.bios_date, filetime_of(2025, 5, 27, 0));
        assert!(hw.laptop);
        assert_eq!(hw.slots, 2);
        assert_eq!(
            hw.modules,
            [MemoryModule {
                slot: "DIMM_A2".into(),
                bytes: 32 << 30,
                kind: "DDR5",
                speed: 5600,
                rated: 6000,
                maker: "Kingston".into(),
                part: "KF560".into(),
            }]
        );
    }

    #[test]
    fn dates_of_a_bios() {
        assert_eq!(american_date("12/01/99"), Some(filetime_of(1999, 12, 1, 0)));
        assert_eq!(american_date("13/01/2020"), None);
        assert_eq!(american_date("soon"), None);
    }

    #[test]
    fn truncated_tables_do_not_panic() {
        let raw = table(17, 0x28, &[(0x0C, &[0, 1])], &["A"]);
        for n in 0..raw.len() {
            parse(&raw[..n]);
        }
        parse(&[17, 0, 0, 0]);
    }

    #[test]
    fn reads_this_machine() {
        let hw = read();
        let installed: u64 = hw.modules.iter().map(|m| m.bytes).sum();
        // Virtual machines may not report modules, but reported ones must be plausible.
        assert!(hw.modules.is_empty() || installed >= 1 << 30, "{hw:?}");
        assert!(hw.bios_date == 0 || hw.bios_date > filetime_of(2005, 1, 1, 0), "{hw:?}");
    }
}
