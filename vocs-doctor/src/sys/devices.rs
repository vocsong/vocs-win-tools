//! Every device that is plugged in or built in, its driver, and what Windows thinks is wrong with it.

use super::{Got, Missing, Wide, from_wide};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_GETIDLIST_FILTER_PRESENT, CM_Get_DevNode_PropertyW,
    CM_Get_DevNode_Status, CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW,
    CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_PROB, CR_SUCCESS, DN_HAS_PROBLEM,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_Class, DEVPKEY_Device_CompatibleIds,
    DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_DriverDate, DEVPKEY_Device_DriverInfPath,
    DEVPKEY_Device_DriverProvider, DEVPKEY_Device_DriverVersion, DEVPKEY_Device_FriendlyName,
    DEVPKEY_Device_HardwareIds, DEVPKEY_Device_InstallDate, DEVPKEY_Device_LocationInfo,
    DEVPKEY_Device_Service, DEVPROP_TYPE_FILETIME, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
    DEVPROP_TYPE_UINT32, DEVPROPTYPE,
};
use windows::Win32::Foundation::DEVPROPKEY;
use windows::core::{GUID, PCWSTR};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Driver {
    pub provider: String,
    pub version: String,
    /// FILETIME. Windows' own drivers say 2006 here on purpose.
    pub date: i64,
    pub inf: String,
    /// The name of its service, which is also that of the file in most cases.
    pub service: String,
}

/// How a card or drive is connected to the processor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub lanes: u32,
    pub most_lanes: u32,
    pub generation: u32,
    pub best_generation: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    /// `PCI\VEN_8086&DEV_7A23&SUBSYS_…`
    pub id: String,
    pub name: String,
    /// `Display`, `Net`, `USB`… Empty as long as there is no driver.
    pub class: String,
    /// The code that Device Manager shows, such as 28 for "no driver".
    pub problem: Option<u32>,
    pub hardware_ids: Vec<String>,
    pub compatible_ids: Vec<String>,
    pub location: String,
    pub driver: Option<Driver>,
    pub link: Option<Link>,
    /// FILETIME of when its present driver was installed.
    pub installed: i64,
}

const PCI: GUID = GUID::from_u128(0x3ab22e31_8264_4b4e_9af5_a8d2d8e33e62);
const LINK_SPEED: DEVPROPKEY = DEVPROPKEY { fmtid: PCI, pid: 9 };
const LINK_WIDTH: DEVPROPKEY = DEVPROPKEY { fmtid: PCI, pid: 10 };
const MAX_LINK_SPEED: DEVPROPKEY = DEVPROPKEY { fmtid: PCI, pid: 11 };
const MAX_LINK_WIDTH: DEVPROPKEY = DEVPROPKEY { fmtid: PCI, pid: 12 };

pub fn list() -> Got<Vec<Device>> {
    let mut size = 0;
    let flags = CM_GETIDLIST_FILTER_PRESENT;
    for _ in 0..3 {
        if unsafe { CM_Get_Device_ID_List_SizeW(&mut size, PCWSTR::null(), flags) } != CR_SUCCESS {
            break;
        }
        // Something may be plugged in just now.
        let mut ids = vec![0u16; size as usize + 1024];
        if unsafe { CM_Get_Device_ID_ListW(PCWSTR::null(), &mut ids, flags) } != CR_SUCCESS {
            continue;
        }
        let ids = ids.split(|&c| c == 0).filter(|id| !id.is_empty());
        return Ok(ids.filter_map(|id| describe(&String::from_utf16_lossy(id))).collect());
    }
    Err(Missing::Failed("Windows did not list its devices".into()))
}

fn describe(id: &str) -> Option<Device> {
    let mut node = 0u32;
    let wide = Wide::new(id);
    unsafe {
        let found = CM_Locate_DevNodeW(&mut node, wide.as_pcwstr(), CM_LOCATE_DEVNODE_NORMAL);
        if found != CR_SUCCESS {
            return None;
        }
    }
    let (mut status, mut problem) = (CM_DEVNODE_STATUS_FLAGS(0), CM_PROB(0));
    let told = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) } == CR_SUCCESS;
    let text = |key: &DEVPROPKEY| Node(node).text(key).unwrap_or_default();
    // What a USB device calls itself says more than "Unknown device".
    let names = [
        text(&DEVPKEY_Device_FriendlyName),
        text(&DEVPKEY_Device_DeviceDesc),
        text(&DEVPKEY_Device_BusReportedDeviceDesc),
    ];
    let version = text(&DEVPKEY_Device_DriverVersion);
    let driver = (!version.is_empty()).then(|| Driver {
        provider: text(&DEVPKEY_Device_DriverProvider),
        date: Node(node).moment(&DEVPKEY_Device_DriverDate),
        inf: text(&DEVPKEY_Device_DriverInfPath),
        service: text(&DEVPKEY_Device_Service),
        version,
    });
    Some(Device {
        name: names.into_iter().find(|n| !n.is_empty()).unwrap_or_default(),
        class: text(&DEVPKEY_Device_Class),
        problem: (told && status.0 & DN_HAS_PROBLEM.0 != 0).then_some(problem.0),
        hardware_ids: Node(node).list(&DEVPKEY_Device_HardwareIds),
        compatible_ids: Node(node).list(&DEVPKEY_Device_CompatibleIds),
        location: text(&DEVPKEY_Device_LocationInfo),
        installed: Node(node).moment(&DEVPKEY_Device_InstallDate),
        link: if id.starts_with(r"PCI\") { Node(node).link() } else { None },
        driver,
        id: id.to_owned(),
    })
}

struct Node(u32);

impl Node {
    fn raw(&self, key: &DEVPROPKEY, wanted: DEVPROPTYPE) -> Option<Vec<u8>> {
        let mut kind = DEVPROPTYPE::default();
        let mut buffer = vec![0u8; 1024];
        for _ in 0..2 {
            let mut size = buffer.len() as u32;
            let to = Some(buffer.as_mut_ptr());
            let status =
                unsafe { CM_Get_DevNode_PropertyW(self.0, key, &mut kind, to, &mut size, 0) };
            if status == CR_SUCCESS {
                buffer.truncate(size as usize);
                return (kind == wanted).then_some(buffer);
            }
            if size as usize <= buffer.len() {
                return None;
            }
            buffer.resize(size as usize, 0);
        }
        None
    }

    fn units(&self, key: &DEVPROPKEY, wanted: DEVPROPTYPE) -> Option<Vec<u16>> {
        let raw = self.raw(key, wanted)?;
        Some(raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect())
    }

    fn text(&self, key: &DEVPROPKEY) -> Option<String> {
        Some(from_wide(&self.units(key, DEVPROP_TYPE_STRING)?).trim().to_owned())
    }

    fn list(&self, key: &DEVPROPKEY) -> Vec<String> {
        let units = self.units(key, DEVPROP_TYPE_STRING_LIST).unwrap_or_default();
        units.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }

    fn number(&self, key: &DEVPROPKEY) -> Option<u32> {
        let raw = self.raw(key, DEVPROP_TYPE_UINT32)?;
        Some(u32::from_le_bytes(*raw.first_chunk::<4>()?))
    }

    fn moment(&self, key: &DEVPROPKEY) -> i64 {
        let raw = self.raw(key, DEVPROP_TYPE_FILETIME).unwrap_or_default();
        raw.first_chunk::<8>().map_or(0, |b| i64::from_le_bytes(*b))
    }

    fn link(&self) -> Option<Link> {
        Some(Link {
            lanes: self.number(&LINK_WIDTH)?,
            most_lanes: self.number(&MAX_LINK_WIDTH)?,
            generation: self.number(&LINK_SPEED)?,
            best_generation: self.number(&MAX_LINK_SPEED)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_devices_of_this_pc() {
        let all = list().unwrap();
        assert!(all.len() > 20, "{}", all.len());
        // On every PC, also a virtual one.
        let computer = all.iter().find(|d| d.class == "Computer").expect("the PC itself");
        assert!(computer.driver.as_ref().is_some_and(|d| d.provider == "Microsoft"));
        assert!(computer.problem.is_none());
        assert!(all.iter().any(|d| !d.hardware_ids.is_empty()));
        for d in &all {
            assert!(!d.id.is_empty());
            if let Some(l) = d.link {
                assert!(l.most_lanes <= 32 && l.lanes <= l.most_lanes.max(32), "{d:?}");
            }
        }
    }
}
