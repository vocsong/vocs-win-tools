//! What this PC is: its hardware, and the Windows on it.

use super::cpu::Cpu;
use super::registry::{self, MACHINE};
use super::smbios::{self, Hardware};
use super::{TICKS_PER_SEC, is_elevated, now};
use windows::Win32::System::SystemInformation::{
    GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Windows {
    /// `Windows 11 Pro`
    pub name: String,
    /// `25H2`
    pub version: String,
    pub build: u32,
    pub revision: u32,
    /// `Professional`, `Core`, `Enterprise`…
    pub edition: String,
    /// FILETIME of the installation or the last large upgrade.
    pub installed: i64,
    /// Takes part in tests of unfinished versions of Windows.
    pub insider: bool,
    /// Accepts drivers that nobody signed.
    pub test_mode: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machine {
    pub hardware: Hardware,
    pub cpu: Cpu,
    pub windows: Windows,
    pub memory: u64,
    /// FILETIME of the last real start. Shutting down with fast startup does not count.
    pub booted: i64,
    pub laptop: bool,
    pub virtual_machine: bool,
    /// Looked after by a company or school, which sets some things on purpose.
    pub managed: bool,
    pub elevated: bool,
}

const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

impl Machine {
    pub fn read() -> Self {
        let hardware = smbios::read();
        let mut memory =
            MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe {
            let _ = GlobalMemoryStatusEx(&mut memory);
        }
        Self {
            cpu: Cpu::read(),
            windows: windows(),
            memory: memory.ullTotalPhys,
            booted: now() - unsafe { GetTickCount64() } as i64 * (TICKS_PER_SEC / 1000),
            laptop: hardware.laptop,
            virtual_machine: is_virtual(&hardware),
            managed: is_managed(),
            elevated: is_elevated(),
            hardware,
        }
    }
}

fn windows() -> Windows {
    let text = |name| registry::read_string(MACHINE, VERSION, name).unwrap_or_default();
    let build = text("CurrentBuild").parse().unwrap_or(0);
    let edition = text("EditionID");
    let installed = registry::read_u32(MACHINE, VERSION, "InstallDate").unwrap_or(0);
    let options =
        registry::read_string(MACHINE, r"SYSTEM\CurrentControlSet\Control", "SystemStartOptions");
    let insider = r"SOFTWARE\Microsoft\WindowsSelfHost\Applicability";
    Windows {
        name: name(&text("ProductName"), build),
        version: text("DisplayVersion"),
        build,
        revision: registry::read_u32(MACHINE, VERSION, "UBR").unwrap_or(0),
        edition,
        installed: super::filetime_of(1970, 1, 1, installed as i64),
        insider: registry::read_string(MACHINE, insider, "BranchName")
            .is_some_and(|branch| !branch.is_empty())
            && registry::read_u32(MACHINE, insider, "EnablePreviewBuilds").unwrap_or(0) != 0,
        test_mode: options.unwrap_or_default().to_uppercase().contains("TESTSIGNING"),
    }
}

/// Windows 11 still calls itself Windows 10 here.
fn name(product: &str, build: u32) -> String {
    const ELEVEN: u32 = 22_000;
    if build >= ELEVEN { product.replacen("Windows 10", "Windows 11", 1) } else { product.into() }
}

fn is_virtual(h: &Hardware) -> bool {
    let what = format!("{} {}", h.maker, h.model).to_lowercase();
    ["virtual machine", "vmware", "virtualbox", "qemu", "kvm", "parallels", "xen"]
        .iter()
        .any(|name| what.contains(name))
}

/// Part of a domain, or joined to one in the cloud.
fn is_managed() -> bool {
    let cloud = r"SYSTEM\CurrentControlSet\Control\CloudDomainJoin\JoinInfo";
    let joined = registry::Key::open(MACHINE, cloud).is_some_and(|k| !k.subkeys().is_empty());
    let domain = r"SYSTEM\CurrentControlSet\Services\Netlogon\Parameters";
    joined
        || registry::read_string(
            MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Group Policy\DataStore\Machine\0",
            "DCName",
        )
        .is_some_and(|n| !n.is_empty())
        || registry::read_string(MACHINE, domain, "DynamicSiteName").is_some_and(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_11_gets_its_name() {
        assert_eq!(name("Windows 10 Pro", 26_200), "Windows 11 Pro");
        assert_eq!(name("Windows 10 Home", 19_045), "Windows 10 Home");
        assert_eq!(name("Windows Server 2025 Standard", 26_100), "Windows Server 2025 Standard");
    }

    #[test]
    fn virtual_machines_say_so() {
        let of = |maker: &str, model: &str| {
            is_virtual(&Hardware { maker: maker.into(), model: model.into(), ..Default::default() })
        };
        assert!(of("Microsoft Corporation", "Virtual Machine") && of("QEMU", ""));
        assert!(!of("Microsoft Corporation", "Surface Laptop") && !of("", ""));
    }

    #[test]
    fn describes_this_pc() {
        let m = Machine::read();
        assert!(m.windows.name.contains("Windows"), "{:?}", m.windows);
        assert!(m.windows.build >= 10_240 && !m.windows.edition.is_empty());
        assert!(m.memory > 1 << 30);
        assert!(m.booted < now() && m.booted > now() - 400 * super::super::DAY);
        assert!(m.windows.installed < now());
    }
}
