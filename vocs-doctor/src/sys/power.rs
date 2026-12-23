//! The power plan, and how worn the battery is.

use super::registry::{self, MACHINE};
use super::{Got, Handle, Wide, from_wide};
use std::marker::PhantomData;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces,
    SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
};
use windows::Win32::Foundation::{GENERIC_READ, HLOCAL, LocalFree};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Power::{
    BATTERY_INFORMATION, BATTERY_QUERY_INFORMATION, BatteryInformation, ES_CONTINUOUS,
    ES_SYSTEM_REQUIRED, IOCTL_BATTERY_QUERY_INFORMATION, IOCTL_BATTERY_QUERY_TAG,
    PowerGetActiveScheme, PowerReadACValueIndex, PowerReadFriendlyName, SetThreadExecutionState,
};
use windows::core::GUID;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// `381b4222-f694-41f0-9685-ff5bb260df2e`
    pub id: String,
    pub name: String,
    /// How fast the processor may go when plugged in, in percent.
    pub most_speed: Option<u32>,
}

/// What Windows calls "Balanced", on every PC.
pub const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub const SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Battery {
    /// What it could hold when it was new, and what it holds now. In milliwatt-hours.
    pub designed: u32,
    pub full: u32,
    pub cycles: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Power {
    pub plan: Plan,
    pub batteries: Vec<Battery>,
    /// Shutting down only puts Windows to sleep, to start faster.
    pub fast_startup: bool,
}

/// Keeps the PC from going to sleep while this lives. The screen may still go dark.
pub struct Awake {
    /// Windows remembers it for the thread, so it has to end on the same one.
    _here: PhantomData<*const ()>,
}

impl Awake {
    pub fn keep() -> Self {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        Self { _here: PhantomData }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

pub fn read() -> Got<Power> {
    let session = r"SYSTEM\CurrentControlSet\Control\Session Manager\Power";
    let control = r"SYSTEM\CurrentControlSet\Control\Power";
    Ok(Power {
        plan: plan()?,
        batteries: batteries(),
        fast_startup: registry::read_u32(MACHINE, session, "HiberbootEnabled") == Some(1)
            && registry::read_u32(MACHINE, control, "HibernateEnabled") != Some(0),
    })
}

fn plan() -> Got<Plan> {
    const PROCESSOR: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);
    const MOST_SPEED: GUID = GUID::from_u128(0xbc5038f7_23e0_4960_96da_33abaf5935ec);
    unsafe {
        let mut active: *mut GUID = std::ptr::null_mut();
        PowerGetActiveScheme(None, &mut active).ok()?;
        let id = *active;
        let _ = LocalFree(Some(HLOCAL(active.cast())));
        let mut name = [0u16; 256];
        let mut size = size_of_val(&name) as u32;
        let to = Some(name.as_mut_ptr().cast());
        let _ = PowerReadFriendlyName(None, Some(&id), None, None, to, &mut size);
        let mut speed = 0;
        let read =
            PowerReadACValueIndex(None, Some(&id), Some(&PROCESSOR), Some(&MOST_SPEED), &mut speed);
        Ok(Plan {
            id: format!("{id:?}").to_lowercase(),
            name: from_wide(&name),
            most_speed: read.is_ok().then_some(speed),
        })
    }
}

fn batteries() -> Vec<Battery> {
    const BATTERY: GUID = GUID::from_u128(0x72631e54_78a4_11d0_bcf7_00aa00b7b32a);
    let mut out = Vec::new();
    unsafe {
        let flags = DIGCF_PRESENT | DIGCF_DEVICEINTERFACE;
        let Ok(set) = SetupDiGetClassDevsW(Some(&BATTERY), None, None, flags) else { return out };
        for index in 0..8 {
            let mut interface = SP_DEVICE_INTERFACE_DATA {
                cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(set, None, &BATTERY, index, &mut interface).is_err() {
                break;
            }
            let mut buffer = [0u32; 512];
            let detail = buffer.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let size = size_of_val(&buffer) as u32;
            let told =
                SetupDiGetDeviceInterfaceDetailW(set, &interface, Some(detail), size, None, None);
            if told.is_ok() {
                let path = super::from_pwstr((&raw const (*detail).DevicePath).cast());
                out.extend(ask(&path));
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

unsafe fn ask(path: &str) -> Option<Battery> {
    unsafe {
        let path = Wide::new(path);
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let device = CreateFileW(
            path.as_pcwstr(),
            GENERIC_READ.0,
            share,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        );
        let device = Handle(device.ok()?);
        let (wait, mut tag) = (0u32, 0u32);
        DeviceIoControl(
            device.0,
            IOCTL_BATTERY_QUERY_TAG,
            Some((&raw const wait).cast()),
            4,
            Some((&raw mut tag).cast()),
            4,
            None,
            None,
        )
        .ok()?;
        let question = BATTERY_QUERY_INFORMATION {
            BatteryTag: tag,
            InformationLevel: BatteryInformation,
            ..Default::default()
        };
        let mut info = BATTERY_INFORMATION::default();
        DeviceIoControl(
            device.0,
            IOCTL_BATTERY_QUERY_INFORMATION,
            Some((&raw const question).cast()),
            size_of::<BATTERY_QUERY_INFORMATION>() as u32,
            Some((&raw mut info).cast()),
            size_of::<BATTERY_INFORMATION>() as u32,
            None,
            None,
        )
        .ok()?;
        // Batteries of a UPS or a mouse do not know what they hold.
        const UNKNOWN: u32 = u32::MAX;
        let known = |n: u32| n != 0 && n != UNKNOWN;
        (known(info.DesignedCapacity) && known(info.FullChargedCapacity)).then_some(Battery {
            designed: info.DesignedCapacity,
            full: info.FullChargedCapacity,
            cycles: info.CycleCount,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_has_a_plan() {
        let power = read().unwrap();
        assert_eq!(power.plan.id.len(), BALANCED.len(), "{:?}", power.plan);
        assert!(!power.plan.name.is_empty());
        assert!(power.plan.most_speed.is_none_or(|p| p <= 100));
        for b in &power.batteries {
            assert!(b.designed > 1000, "{b:?}");
        }
    }
}
