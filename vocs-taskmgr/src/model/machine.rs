//! What this PC is. Read once at startup.

use crate::sys::cpu::CpuTopology;
use crate::sys::registry;
use crate::sys::smbios::{self, Hardware};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;

#[derive(Clone, Debug, Default)]
pub struct Machine {
    pub cpu: CpuTopology,
    pub hardware: Hardware,
    pub os: String,
    pub host: String,
    pub user: String,
    pub elevated: bool,
}

impl Machine {
    pub fn read() -> Self {
        Self {
            cpu: CpuTopology::read(),
            hardware: smbios::read(),
            os: windows_version(),
            host: std::env::var("COMPUTERNAME").unwrap_or_default(),
            user: std::env::var("USERNAME").unwrap_or_default(),
            elevated: crate::sys::is_elevated(),
        }
    }

    pub fn logical(&self) -> usize {
        self.cpu.logical.len().max(1)
    }
}

fn windows_version() -> String {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let text = |name| registry::read_string(HKEY_LOCAL_MACHINE, key, name).unwrap_or_default();
    let build = text("CurrentBuildNumber");
    let mut name = text("ProductName");
    // Windows 11 still calls itself Windows 10 here.
    if build.parse::<u32>().is_ok_and(|b| b >= 22_000) {
        name = name.replace("Windows 10", "Windows 11");
    }
    let revision = registry::read_u32(HKEY_LOCAL_MACHINE, key, "UBR")
        .map(|r| format!(".{r}"))
        .unwrap_or_default();
    format!("{name} {} ({build}{revision})", text("DisplayVersion"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn knows_where_it_runs() {
        let m = super::Machine::read();
        // The last one is what GitHub runs these tests on.
        let known = ["Windows 10", "Windows 11", "Windows Server 20"];
        assert!(known.iter().any(|k| m.os.starts_with(k)), "{}", m.os);
        assert!(m.logical() >= 1 && !m.host.is_empty() && !m.user.is_empty());
    }
}
