//! Drives: what they are, what they say about their own health, and how full they are.
//!
//! The handles are opened with no access rights at all. That is enough for all of this, works
//! without administrator rights, and cannot change anything.

use super::{Handle, Wide, from_wide};
use std::ffi::c_void;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetLogicalDrives, GetVolumeInformationW, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DISK_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_STORAGE_PREDICT_FAILURE,
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    StorageDeviceSeekPenaltyProperty, VOLUME_DISK_EXTENTS,
};

const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const STORAGE_DEVICE_TEMPERATURE: STORAGE_PROPERTY_ID = STORAGE_PROPERTY_ID(52);
const STORAGE_DEVICE_PROTOCOL_SPECIFIC: i32 = 50;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    pub index: u32,
    pub model: String,
    pub firmware: String,
    /// `NVMe`, `SATA`, `USB`…
    pub bus: &'static str,
    /// `None` when the drive does not say.
    pub solid_state: Option<bool>,
    pub bytes: u64,
    /// `C: D:`
    pub letters: String,
    pub health: Health,
}

impl Drive {
    pub fn holds(&self, letter: &str) -> bool {
        self.letters.split(' ').any(|l| l.eq_ignore_ascii_case(letter))
    }

    /// `Samsung SSD 990 PRO 1TB (D: E:)`
    pub fn title(&self) -> String {
        match self.letters.as_str() {
            "" => self.model.clone(),
            letters => format!("{} ({letters})", self.model),
        }
    }
}

/// What the drive says about itself. Everything is `None` when it says nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub temperature: Option<i32>,
    /// Rated lifetime used. May pass 100.
    pub worn: Option<u8>,
    /// Blocks left to replace failing ones, and how few the maker thinks are too few.
    pub spare: Option<u8>,
    pub least_spare: Option<u8>,
    /// Times that data could not be read or written correctly.
    pub errors: Option<u64>,
    pub hours: Option<u64>,
    /// The drive raises an alarm: it expects to fail, or has stopped taking data.
    pub alarm: Option<Alarm>,
    /// Blocks that were replaced, and ones that still wait for that. SATA drives only.
    pub replaced: Option<u64>,
    pub waiting: Option<u64>,
    /// Errors on the way between drive and motherboard. SATA drives only.
    pub cable_errors: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alarm {
    ReadOnly,
    Unreliable,
    SpareUsedUp,
    /// Says only that it expects to fail soon.
    Failing,
}

fn open_device(path: &str) -> Option<Handle> {
    let path = Wide::new(path);
    unsafe {
        CreateFileW(
            path.as_pcwstr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
    }
    .ok()
    .map(Handle)
}

fn control<I, O>(device: HANDLE, code: u32, input: Option<&I>, output: &mut O) -> Option<u32> {
    let mut returned = 0;
    unsafe {
        DeviceIoControl(
            device,
            code,
            input.map(|i| std::ptr::from_ref(i).cast::<c_void>()),
            input.map_or(0, |_| size_of::<I>() as u32),
            Some(std::ptr::from_mut(output).cast()),
            size_of::<O>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    Some(returned)
}

fn property(device: HANDLE, id: STORAGE_PROPERTY_ID, out: &mut [u64; 128]) -> Option<usize> {
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: id,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    control(device, IOCTL_STORAGE_QUERY_PROPERTY, Some(&query), out).map(|n| n as usize)
}

fn as_bytes(words: &[u64]) -> &[u8] {
    // SAFETY: u64 has no padding and u8 no alignment requirement.
    unsafe { std::slice::from_raw_parts(words.as_ptr().cast(), words.len() * 8) }
}

fn text_at(bytes: &[u8], offset: u32) -> String {
    if offset == 0 || offset as usize >= bytes.len() {
        return String::new();
    }
    let rest = &bytes[offset as usize..];
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    String::from_utf8_lossy(&rest[..end]).trim().to_owned()
}

fn describe(index: u32, device: HANDLE) -> Drive {
    let mut drive = Drive { index, model: format!("Drive {index}"), ..Default::default() };
    let mut out = [0u64; 128];
    if property(device, StorageDeviceProperty, &mut out).is_some() {
        // SAFETY: the buffer is larger than the fixed part and correctly aligned.
        let d = unsafe { &*out.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>() };
        let bytes = as_bytes(&out);
        let model =
            format!("{} {}", text_at(bytes, d.VendorIdOffset), text_at(bytes, d.ProductIdOffset));
        if !model.trim().is_empty() {
            drive.model = model.trim().to_owned();
        }
        drive.firmware = text_at(bytes, d.ProductRevisionOffset);
        drive.bus = match d.BusType.0 {
            1 => "SCSI",
            3 => "ATA",
            7 => "USB",
            8 => "RAID",
            10 => "SAS",
            11 => "SATA",
            12 | 13 => "SD",
            14 | 15 => "Virtual",
            16 => "Storage Spaces",
            17 => "NVMe",
            _ => "",
        };
    }
    let mut out = [0u64; 128];
    if property(device, StorageDeviceSeekPenaltyProperty, &mut out).is_some() {
        drive.solid_state = Some(as_bytes(&out)[8] == 0);
    }
    let mut geometry = [0u64; 32];
    if control(device, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None::<&()>, &mut geometry).is_some() {
        let g = unsafe { &*geometry.as_ptr().cast::<DISK_GEOMETRY_EX>() };
        drive.bytes = g.DiskSize as u64;
    }
    drive.health = health(device, drive.bus);
    drive
}

/// Every drive, with the letters that live on it.
pub fn list() -> Vec<Drive> {
    let mut drives: Vec<Drive> = (0..64)
        .filter_map(|index| {
            let handle = open_device(&format!(r"\\.\PhysicalDrive{index}"))?;
            Some(describe(index, handle.0))
        })
        .collect();
    for letter in letters() {
        let Some(volume) = open_device(&format!(r"\\.\{letter}")) else {
            continue;
        };
        let mut out = [0u64; 64];
        if control(volume.0, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None::<&()>, &mut out).is_none()
        {
            continue;
        }
        let extents = unsafe { &*out.as_ptr().cast::<VOLUME_DISK_EXTENTS>() };
        if extents.NumberOfDiskExtents == 0 {
            continue;
        }
        if let Some(d) = drives.iter_mut().find(|d| d.index == extents.Extents[0].DiskNumber) {
            if !d.letters.is_empty() {
                d.letters.push(' ');
            }
            d.letters.push_str(&letter);
        }
    }
    drives
}

pub fn letters() -> Vec<String> {
    const FIXED: u32 = 3;
    const REMOVABLE: u32 = 2;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:", (b'A' + i) as char))
        .filter(|letter| {
            // Network drives can hang for seconds when the server is away, so leave them out.
            let root = Wide::new(format!("{letter}\\"));
            matches!(unsafe { GetDriveTypeW(root.as_pcwstr()) }, FIXED | REMOVABLE)
        })
        .collect()
}

fn health(device: HANDLE, bus: &str) -> Health {
    let mut health = match bus {
        "NVMe" | "RAID" | "" => nvme_health(device),
        "SATA" | "ATA" | "USB" => ata_health(device),
        _ => None,
    }
    .unwrap_or_default();
    let mut out = [0u64; 128];
    if property(device, STORAGE_DEVICE_TEMPERATURE, &mut out).is_some() {
        let b = as_bytes(&out);
        // STORAGE_TEMPERATURE_DATA_DESCRIPTOR: the count is at 12, the first entry at 24.
        let count = u16::from_le_bytes([b[12], b[13]]);
        let celsius = i16::from_le_bytes([b[26], b[27]]);
        if count > 0 && (-40..=150).contains(&celsius) && celsius != 0 {
            health.temperature = Some(celsius as i32);
        }
    }
    health
}

fn nvme_health(device: HANDLE) -> Option<Health> {
    #[repr(C)]
    struct Request {
        property: i32,
        query: i32,
        protocol: i32,
        data_type: u32,
        log_page: u32,
        sub_value: u32,
        data_offset: u32,
        data_length: u32,
        reserved: [u32; 4],
        log: [u8; 512],
    }
    const NVME: i32 = 3;
    const LOG_PAGE: u32 = 2;
    const HEALTH_LOG: u32 = 2;
    let mut request = Request {
        property: STORAGE_DEVICE_PROTOCOL_SPECIFIC,
        query: 0,
        protocol: NVME,
        data_type: LOG_PAGE,
        log_page: HEALTH_LOG,
        sub_value: 0,
        data_offset: 40,
        data_length: 512,
        reserved: [0; 4],
        log: [0; 512],
    };
    let ptr = (&raw mut request).cast::<c_void>();
    let size = size_of::<Request>() as u32;
    let mut returned = 0;
    unsafe {
        DeviceIoControl(
            device,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(ptr),
            size,
            Some(ptr),
            size,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    parse_nvme_log(&request.log)
}

/// The SMART / Health Information log of the NVMe specification.
fn parse_nvme_log(log: &[u8; 512]) -> Option<Health> {
    let wide = |at: usize| u128::from_le_bytes(log[at..at + 16].try_into().unwrap()) as u64;
    let kelvin = u16::from_le_bytes([log[1], log[2]]);
    if kelvin == 0 {
        // An all-zero log means the driver accepted the request but had nothing to say.
        return None;
    }
    let alarm = match log[0] {
        bits if bits & 0b1000 != 0 => Some(Alarm::ReadOnly),
        bits if bits & 0b0100 != 0 => Some(Alarm::Unreliable),
        bits if bits & 0b0001 != 0 => Some(Alarm::SpareUsedUp),
        // Bit 1 is about the temperature, which is judged by itself.
        _ => None,
    };
    Some(Health {
        alarm,
        temperature: Some(kelvin as i32 - 273),
        spare: Some(log[3]),
        least_spare: Some(log[4]),
        worn: Some(log[5]),
        hours: Some(wide(128)),
        errors: Some(wide(160)),
        ..Health::default()
    })
}

/// SATA drives hand over their SMART table together with their own forecast.
fn ata_health(device: HANDLE) -> Option<Health> {
    let mut out = [0u32; 129];
    control(device, IOCTL_STORAGE_PREDICT_FAILURE, None::<&()>, &mut out)?;
    let raw: Vec<u8> = out[1..].iter().flat_map(|w| w.to_le_bytes()).collect();
    Some(parse_smart(out[0] != 0, &raw))
}

/// Thirty entries of twelve bytes: number, flags, value, worst value and six raw bytes.
fn parse_smart(failing: bool, raw: &[u8]) -> Health {
    let mut out = Health { alarm: failing.then_some(Alarm::Failing), ..Health::default() };
    for entry in raw.get(2..).unwrap_or_default().as_chunks::<12>().0.iter().take(30) {
        let value = entry[3];
        let mut bytes = [0u8; 8];
        bytes[..6].copy_from_slice(&entry[5..11]);
        let count = u64::from_le_bytes(bytes);
        // Some drives keep other things in the upper bytes.
        let low = count & 0xFFFF_FFFF;
        match entry[0] {
            5 => out.replaced = Some(low),
            9 => out.hours = Some(low),
            187 => out.errors = Some(low),
            190 | 194 if out.temperature.is_none() => {
                out.temperature = Some((count & 0xFF) as i32).filter(|t| (1..=100).contains(t));
            }
            197 => out.waiting = Some(low),
            199 => out.cable_errors = Some(low),
            // How much life is left, in the words of different makers.
            177 | 202 | 231 | 233 if value <= 100 && out.worn.is_none() => {
                out.worn = Some(100 - value);
            }
            _ => {}
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Volume {
    pub letter: String,
    pub label: String,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
}

pub fn volumes() -> Vec<Volume> {
    letters()
        .into_iter()
        .filter_map(|letter| {
            let root = Wide::new(format!("{letter}\\"));
            let (mut total, mut free) = (0, 0);
            unsafe {
                GetDiskFreeSpaceExW(root.as_pcwstr(), None, Some(&mut total), Some(&mut free))
            }
            .ok()?;
            let (mut label, mut fs) = ([0u16; 64], [0u16; 32]);
            unsafe {
                let _ = GetVolumeInformationW(
                    root.as_pcwstr(),
                    Some(&mut label),
                    None,
                    None,
                    None,
                    Some(&mut fs),
                );
            }
            Some(Volume {
                letter,
                label: from_wide(&label),
                file_system: from_wide(&fs),
                total,
                free,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvme_log_fields() {
        let mut log = [0u8; 512];
        assert_eq!(parse_nvme_log(&log), None);
        log[1..3].copy_from_slice(&325u16.to_le_bytes());
        (log[3], log[4], log[5]) = (61, 10, 7);
        log[128..144].copy_from_slice(&1234u128.to_le_bytes());
        log[160..176].copy_from_slice(&276u128.to_le_bytes());
        let h = parse_nvme_log(&log).unwrap();
        assert_eq!((h.temperature, h.worn, h.hours), (Some(52), Some(7), Some(1234)));
        assert_eq!((h.spare, h.least_spare, h.errors), (Some(61), Some(10), Some(276)));
        assert_eq!(h.alarm, None);
        for (bits, alarm) in [
            (0b0010, None),
            (0b0001, Some(Alarm::SpareUsedUp)),
            (0b0101, Some(Alarm::Unreliable)),
            (0b1100, Some(Alarm::ReadOnly)),
        ] {
            log[0] = bits;
            assert_eq!(parse_nvme_log(&log).unwrap().alarm, alarm, "{bits:04b}");
        }
    }

    #[test]
    fn smart_table_of_a_sata_drive() {
        let mut raw = vec![0u8; 512];
        let entries: [(u8, u8, [u8; 6]); 7] = [
            (5, 100, [12, 0, 0, 0, 0, 0]),
            (9, 90, [0x10, 0x27, 0, 0, 0xFF, 0]),
            (194, 60, [40, 0, 18, 0, 55, 0]),
            (197, 100, [3, 0, 0, 0, 0, 0]),
            (199, 100, [200, 1, 0, 0, 0, 0]),
            (177, 91, [0; 6]),
            (187, 100, [2, 0, 0, 0, 0, 0]),
        ];
        for (i, (id, value, bytes)) in entries.into_iter().enumerate() {
            let at = 2 + i * 12;
            (raw[at], raw[at + 3]) = (id, value);
            raw[at + 5..at + 11].copy_from_slice(&bytes);
        }
        let h = parse_smart(true, &raw);
        assert_eq!((h.replaced, h.waiting, h.cable_errors), (Some(12), Some(3), Some(456)));
        assert_eq!((h.hours, h.temperature, h.worn), (Some(10_000), Some(40), Some(9)));
        assert_eq!((h.errors, h.alarm), (Some(2), Some(Alarm::Failing)));
        assert_eq!(parse_smart(false, &[]), Health::default());
    }

    #[test]
    fn letters_belong_to_their_drive() {
        let d = Drive { model: "X".into(), letters: "C: D:".into(), ..Drive::default() };
        assert!(d.holds("c:") && d.holds("D:") && !d.holds("E:"));
        assert_eq!(d.title(), "X (C: D:)");
        assert_eq!(Drive { letters: String::new(), ..d }.title(), "X");
    }

    #[test]
    fn finds_the_system_drive() {
        let drives = list();
        let system = drives.iter().find(|d| d.holds("C:")).expect("some drive holds C:");
        assert!(system.bytes > 1 << 30 && !system.model.is_empty(), "{system:?}");
        if system.bus == "NVMe" {
            let h = system.health;
            assert!(h.worn.is_some() && h.spare.is_some_and(|s| s <= 100), "{h:?}");
        }
        let c = volumes().into_iter().find(|v| v.letter == "C:").unwrap();
        assert!(c.free < c.total && c.file_system == "NTFS", "{c:?}");
    }
}
