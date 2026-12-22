//! Physical disks (activity, latency, temperature, wear) and mounted volumes.
//!
//! The handles are opened with no access rights at all, which is enough for statistics and works
//! without administrator rights.

use super::{Handle, Wide, from_wide};
use std::ffi::c_void;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetDriveTypeW,
    GetLogicalDrives, GetVolumeInformationW, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::{
    DISK_GEOMETRY_EX, DISK_PERFORMANCE, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_PERFORMANCE,
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_ID, STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
    StorageDeviceSeekPenaltyProperty, VOLUME_DISK_EXTENTS,
};

const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const STORAGE_DEVICE_TEMPERATURE: STORAGE_PROPERTY_ID = STORAGE_PROPERTY_ID(52);
const STORAGE_DEVICE_PROTOCOL_SPECIFIC: i32 = 50;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiskInfo {
    pub index: u32,
    pub model: String,
    pub bus: &'static str,
    /// `None` when the drive does not say.
    pub solid_state: Option<bool>,
    pub bytes: u64,
    pub letters: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiskSample {
    pub read: f64,
    pub write: f64,
    pub read_ops: f64,
    pub write_ops: f64,
    /// Share of time with at least one request in flight, 0-100.
    pub active: f32,
    /// Average time per request.
    pub latency_ms: f32,
    pub queue: u32,
}

/// NVMe health log.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiskHealth {
    pub temperature: Option<i32>,
    /// Rated lifetime used. May pass 100.
    pub wear_percent: Option<u8>,
    pub spare_percent: Option<u8>,
    pub written: Option<u128>,
    pub power_on_hours: Option<u128>,
    pub unsafe_shutdowns: Option<u128>,
    pub media_errors: Option<u128>,
}

pub struct Disk {
    pub info: DiskInfo,
    handle: Handle,
    last: Option<DISK_PERFORMANCE>,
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

fn describe(index: u32, device: HANDLE) -> DiskInfo {
    let mut info = DiskInfo { index, model: format!("Disk {index}"), ..Default::default() };
    let mut out = [0u64; 128];
    if property(device, StorageDeviceProperty, &mut out).is_some() {
        // SAFETY: the buffer is larger than the fixed part and correctly aligned.
        let d = unsafe { &*out.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>() };
        let bytes = as_bytes(&out);
        let vendor = text_at(bytes, d.VendorIdOffset);
        let product = text_at(bytes, d.ProductIdOffset);
        let model = format!("{vendor} {product}");
        if !model.trim().is_empty() {
            info.model = model.trim().to_owned();
        }
        info.bus = match d.BusType.0 {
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
        info.solid_state = Some(as_bytes(&out)[8] == 0);
    }
    let mut geometry = [0u64; 32];
    if control(device, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None::<&()>, &mut geometry).is_some() {
        let g = unsafe { &*geometry.as_ptr().cast::<DISK_GEOMETRY_EX>() };
        info.bytes = g.DiskSize as u64;
    }
    info
}

/// Every physical disk, with the drive letters that live on it.
pub fn open_all() -> Vec<Disk> {
    let mut disks: Vec<Disk> = (0..64)
        .filter_map(|index| {
            let handle = open_device(&format!(r"\\.\PhysicalDrive{index}"))?;
            Some(Disk { info: describe(index, handle.0), handle, last: None })
        })
        .collect();
    for letter in drive_letters() {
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
        if let Some(d) = disks.iter_mut().find(|d| d.info.index == extents.Extents[0].DiskNumber) {
            if !d.info.letters.is_empty() {
                d.info.letters.push(' ');
            }
            d.info.letters.push_str(&letter);
        }
    }
    disks
}

fn drive_letters() -> Vec<String> {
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

impl Disk {
    pub fn sample(&mut self) -> DiskSample {
        let mut now = DISK_PERFORMANCE::default();
        if control(self.handle.0, IOCTL_DISK_PERFORMANCE, None::<&()>, &mut now).is_none() {
            return DiskSample::default();
        }
        let out = self.last.map(|p| rates(&p, &now)).unwrap_or_default();
        self.last = Some(now);
        out
    }

    pub fn health(&self) -> DiskHealth {
        let mut health = nvme_health(self.handle.0).unwrap_or_default();
        let mut out = [0u64; 128];
        if property(self.handle.0, STORAGE_DEVICE_TEMPERATURE, &mut out).is_some() {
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
}

fn rates(p: &DISK_PERFORMANCE, n: &DISK_PERFORMANCE) -> DiskSample {
    // The driver stamps each reading itself, so scheduling delays do not skew the rate.
    let elapsed = (n.QueryTime - p.QueryTime).max(1) as f64;
    let seconds = elapsed / super::TICKS_PER_SEC;
    let reads = n.ReadCount.wrapping_sub(p.ReadCount) as f64;
    let writes = n.WriteCount.wrapping_sub(p.WriteCount) as f64;
    let busy = (n.ReadTime - p.ReadTime + n.WriteTime - p.WriteTime).max(0) as f64;
    let idle = (n.IdleTime - p.IdleTime).max(0) as f64;
    DiskSample {
        read: (n.BytesRead - p.BytesRead).max(0) as f64 / seconds,
        write: (n.BytesWritten - p.BytesWritten).max(0) as f64 / seconds,
        read_ops: reads / seconds,
        write_ops: writes / seconds,
        active: (100.0 * (1.0 - idle / elapsed)).clamp(0.0, 100.0) as f32,
        latency_ms: if reads + writes > 0.0 {
            (busy / (reads + writes) / 10_000.0) as f32
        } else {
            0.0
        },
        queue: n.QueueDepth,
    }
}

fn nvme_health(device: HANDLE) -> Option<DiskHealth> {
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

fn parse_nvme_log(log: &[u8; 512]) -> Option<DiskHealth> {
    let wide = |at: usize| u128::from_le_bytes(log[at..at + 16].try_into().unwrap());
    let kelvin = u16::from_le_bytes([log[1], log[2]]);
    if kelvin == 0 {
        // An all-zero log means the driver accepted the request but had nothing to say.
        return None;
    }
    Some(DiskHealth {
        temperature: Some(kelvin as i32 - 273),
        spare_percent: Some(log[3]),
        wear_percent: Some(log[5]),
        // One unit is 1000 blocks of 512 bytes.
        written: Some(wide(48).saturating_mul(512_000)),
        power_on_hours: Some(wide(128)),
        unsafe_shutdowns: Some(wide(144)),
        media_errors: Some(wide(160)),
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Volume {
    pub letter: String,
    pub label: String,
    pub file_system: String,
    pub total: u64,
    pub free: u64,
}

impl Volume {
    pub fn used_percent(&self) -> f32 {
        super::memory::percent(self.total.saturating_sub(self.free), self.total)
    }
}

pub fn volumes() -> Vec<Volume> {
    drive_letters()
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
    fn rates_come_from_the_drivers_clock() {
        let p = DISK_PERFORMANCE::default();
        let n = DISK_PERFORMANCE {
            BytesRead: 20_000_000,
            ReadCount: 10,
            ReadTime: 400_000,
            IdleTime: 15_000_000,
            QueryTime: 20_000_000, // two seconds
            ..Default::default()
        };
        let s = rates(&p, &n);
        assert_eq!(s.read, 10_000_000.0);
        assert_eq!(s.read_ops, 5.0);
        assert_eq!(s.active, 25.0);
        assert_eq!(s.latency_ms, 4.0);
        // Counters may wrap or reset; nothing may go negative or divide by zero.
        let odd = rates(&n, &p);
        assert!(odd.read >= 0.0 && odd.latency_ms.is_finite());
    }

    #[test]
    fn nvme_log_fields() {
        let mut log = [0u8; 512];
        assert_eq!(parse_nvme_log(&log), None);
        log[1..3].copy_from_slice(&325u16.to_le_bytes());
        log[3] = 100;
        log[5] = 7;
        log[48..64].copy_from_slice(&2_000_000u128.to_le_bytes());
        log[128..144].copy_from_slice(&1234u128.to_le_bytes());
        let h = parse_nvme_log(&log).unwrap();
        assert_eq!(h.temperature, Some(52));
        assert_eq!(h.wear_percent, Some(7));
        assert_eq!(h.written, Some(1_024_000_000_000));
        assert_eq!(h.power_on_hours, Some(1234));
    }

    #[test]
    fn finds_the_system_drive() {
        let mut disks = open_all();
        assert!(!disks.is_empty());
        assert!(disks.iter().any(|d| d.info.letters.contains("C:")), "no disk holds C:");
        for d in &mut disks {
            assert!(d.info.bytes > 0, "{:?}", d.info);
            d.sample();
            let s = d.sample();
            assert!((0.0..=100.0).contains(&s.active));
        }
        let c = volumes().into_iter().find(|v| v.letter == "C:").unwrap();
        assert!(c.free < c.total);
    }
}
