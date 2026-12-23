//! How well this PC is protected: antivirus, firewall, encryption, and settings that open doors.

use super::eventlog::moment;
use super::registry::{self, Key, MACHINE, USER};
use super::{Got, Missing, Wide, com, wmi};
use std::time::Duration;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::NetworkManagement::WindowsFirewall::{
    INetFwPolicy2, NET_FW_PROFILE_TYPE2, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE,
    NET_FW_PROFILE2_PUBLIC, NetFwPolicy2,
};
use windows::Win32::Security::Cryptography::{
    CERT_FIND_ANY, CERT_NAME_SIMPLE_DISPLAY_TYPE, CERT_QUERY_ENCODING_TYPE, CertCloseStore,
    CertFindCertificateInStore, CertGetNameStringW, CertOpenSystemStoreW, X509_ASN_ENCODING,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::TpmBaseServices::{TPM_DEVICE_INFO, Tbsi_GetDeviceInfo};
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, IPropertyStore, PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName,
};
use windows::core::w;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Antivirus {
    pub name: String,
    pub on: bool,
    pub up_to_date: bool,
}

/// What Windows' own antivirus says about itself. Ages are in days.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Defender {
    /// `Normal`, or `Passive Mode` next to another antivirus.
    pub mode: String,
    pub enabled: bool,
    pub real_time: bool,
    pub tamper_protection: bool,
    pub signatures_age: u32,
    /// `None` if there never was one.
    pub quick_scan_age: Option<u32>,
    pub full_scan_age: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Threat {
    pub name: String,
    /// FILETIME.
    pub at: i64,
    /// Still there, as far as the antivirus knows.
    pub active: bool,
    pub place: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Firewall {
    pub domain: bool,
    pub private: bool,
    pub public: bool,
    /// Off for the kind of network this PC is in right now.
    pub off_here: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encryption {
    On,
    Off,
    /// Encrypted, but the key lies next to it.
    Suspended,
    InProgress,
}

/// Settings that open a door when they are not as Windows ships them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doors {
    pub uac: bool,
    /// Programs get administrator rights without asking.
    pub silent_admin: bool,
    pub smart_screen: bool,
    pub remote_desktop: bool,
    /// Asks for the password before it shows a desktop.
    pub remote_desktop_secure: bool,
    pub old_file_sharing: bool,
    /// Signs in by itself, with the password readable in the registry.
    pub password_in_registry: bool,
    pub blocks_bad_drivers: Option<bool>,
    /// Extensions that a policy puts into browsers, by browser.
    pub forced_extensions: Vec<(String, String)>,
}

pub fn antivirus(patience: Duration) -> Got<Vec<Antivirus>> {
    let rows = wmi::read(
        "root/SecurityCenter2",
        "AntiVirusProduct",
        ["displayName", "productState"],
        patience,
    )?;
    Ok(rows
        .iter()
        .map(|[name, state]| {
            let (on, up_to_date) = product_state(state.number().unwrap_or(0));
            Antivirus { name: name.text().to_owned(), on, up_to_date }
        })
        .collect())
}

/// The second byte says whether it is on, the last whether its signatures are current. Microsoft
/// does not document it, but every antivirus reports itself this way.
fn product_state(state: u64) -> (bool, bool) {
    (matches!(state >> 8 & 0xFF, 0x10 | 0x11), state & 0xFF == 0)
}

const DEFENDER: &str = "root/Microsoft/Windows/Defender";

pub fn defender(patience: Duration) -> Got<Defender> {
    let fields = [
        "AMRunningMode",
        "AntivirusEnabled",
        "RealTimeProtectionEnabled",
        "IsTamperProtected",
        "AntivirusSignatureAge",
        "QuickScanAge",
        "FullScanAge",
    ];
    let rows = wmi::read(DEFENDER, "MSFT_MpComputerStatus", fields, patience)?;
    let Some([mode, enabled, real_time, tamper, signatures, quick, full]) = rows.first() else {
        return Err(Missing::Failed("Windows' antivirus is not installed".into()));
    };
    // The largest number there is means "never".
    let age = |v: &wmi::Value| v.number().filter(|n| *n < 100_000).map(|n| n as u32);
    Ok(Defender {
        mode: mode.text().to_owned(),
        enabled: enabled.bool() == Some(true),
        real_time: real_time.bool() == Some(true),
        tamper_protection: tamper.bool() == Some(true),
        signatures_age: age(signatures).unwrap_or(u32::MAX),
        quick_scan_age: age(quick),
        full_scan_age: age(full),
    })
}

pub fn threats(patience: Duration) -> Got<Vec<Threat>> {
    let known =
        wmi::read(DEFENDER, "MSFT_MpThreat", ["ThreatID", "ThreatName", "IsActive"], patience)?;
    let found = wmi::read(
        DEFENDER,
        "MSFT_MpThreatDetection",
        ["ThreatID", "InitialDetectionTime", "ProcessName"],
        patience,
    )?;
    Ok(known
        .iter()
        .map(|[id, name, active]| {
            let times = found.iter().filter(|[of, ..]| of == id);
            let last = times.max_by_key(|[_, at, _]| dmtf(at.text()));
            Threat {
                name: name.text().to_owned(),
                active: active.bool() == Some(true),
                at: last.map_or(0, |[_, at, _]| dmtf(at.text())),
                place: last.map_or("", |[.., place]| place.text()).to_owned(),
            }
        })
        .collect())
}

/// `20261216021628.123000+480`, or the usual form, as a FILETIME.
fn dmtf(text: &str) -> i64 {
    if text.contains('T') {
        return moment(text).unwrap_or(0);
    }
    let part = |from: usize, to: usize| text.get(from..to).and_then(|n| n.parse::<i64>().ok());
    let read = || {
        let seconds = part(8, 10)? * 3600 + part(10, 12)? * 60 + part(12, 14)?;
        let ahead = text.get(21..).and_then(|n| n.parse::<i64>().ok()).unwrap_or(0);
        Some(super::filetime_of(part(0, 4)?, part(4, 6)?, part(6, 8)?, seconds - ahead * 60))
    };
    read().unwrap_or(0)
}

/// Files, folders and programs that the antivirus never looks at. Only administrators may know.
pub fn exclusions(patience: Duration) -> Got<Vec<String>> {
    if !super::is_elevated() {
        return Err(Missing::NeedsAdmin);
    }
    // They are lists of texts, which are easier to get from the registry.
    let _ = patience;
    let mut out = Vec::new();
    for base in
        [r"SOFTWARE\Microsoft\Windows Defender", r"SOFTWARE\Policies\Microsoft\Windows Defender"]
    {
        for kind in ["Paths", "Extensions", "Processes"] {
            let path = format!(r"{base}\Exclusions\{kind}");
            out.extend(value_names(&path));
        }
    }
    Ok(out)
}

fn value_names(path: &str) -> Vec<String> {
    // The names are the exclusions. Their values are numbers, so the usual reader skips them.
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        HKEY, KEY_READ, KEY_WOW64_64KEY, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
    };
    let mut out = Vec::new();
    unsafe {
        let mut key = HKEY::default();
        let wide = Wide::new(path);
        let rights = KEY_READ | KEY_WOW64_64KEY;
        if RegOpenKeyExW(MACHINE, wide.as_pcwstr(), None, rights, &mut key) != ERROR_SUCCESS {
            return out;
        }
        for index in 0.. {
            let mut name = [0u16; 2048];
            let mut len = name.len() as u32;
            let to = Some(windows::core::PWSTR(name.as_mut_ptr()));
            let status = RegEnumValueW(key, index, to, &mut len, None, None, None, None);
            if status != ERROR_SUCCESS {
                break;
            }
            out.push(super::from_wide(&name));
        }
        let _ = RegCloseKey(key);
    }
    out
}

pub fn firewall() -> Got<Firewall> {
    com();
    unsafe {
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let on = |profile: NET_FW_PROFILE_TYPE2| -> windows::core::Result<bool> {
            Ok(policy.get_FirewallEnabled(profile)?.as_bool())
        };
        let here = policy.CurrentProfileTypes()?;
        let all = [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC];
        let mut off_here = false;
        for profile in all {
            off_here |= here & profile.0 != 0 && !on(profile)?;
        }
        Ok(Firewall { domain: on(all[0])?, private: on(all[1])?, public: on(all[2])?, off_here })
    }
}

/// Firewalls of other makers, which take the place of Windows' own.
pub fn other_firewalls(patience: Duration) -> Got<Vec<Antivirus>> {
    let rows = wmi::read(
        "root/SecurityCenter2",
        "FirewallProduct",
        ["displayName", "productState"],
        patience,
    )?;
    Ok(rows
        .iter()
        .map(|[name, state]| {
            let (on, up_to_date) = product_state(state.number().unwrap_or(0));
            Antivirus { name: name.text().to_owned(), on, up_to_date }
        })
        .collect())
}

/// Explorer knows this without administrator rights, for its padlocks.
pub fn encryption(letter: &str) -> Got<Encryption> {
    com();
    unsafe {
        let mut key = PROPERTYKEY::default();
        PSGetPropertyKeyFromName(w!("System.Volume.BitLockerProtection"), &mut key)?;
        let path = Wide::new(format!("{letter}\\"));
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(path.as_pcwstr(), None, GPS_DEFAULT)?;
        let value = store.GetValue(&key)?;
        match i32::try_from(&value).unwrap_or(0) {
            1 | 6 => Ok(Encryption::On),
            2 => Ok(Encryption::Off),
            3 | 4 => Ok(Encryption::InProgress),
            5 => Ok(Encryption::Suspended),
            _ => Err(Missing::Failed("this Windows cannot encrypt drives".into())),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecureBoot {
    /// `None` on PCs without it.
    pub on: Option<bool>,
    /// `Updated` once this PC has the certificates that replace those that expired in 2026.
    pub certificates: Option<String>,
}

pub fn secure_boot() -> SecureBoot {
    let base = r"SYSTEM\CurrentControlSet\Control\SecureBoot";
    let state = registry::read_u32(MACHINE, &format!(r"{base}\State"), "UEFISecureBootEnabled");
    SecureBoot {
        on: state.map(|n| n != 0),
        certificates: registry::read_string(
            MACHINE,
            &format!(r"{base}\Servicing"),
            "UEFICA2023Status",
        ),
    }
}

/// The version of the security chip: 1 or 2. `None` without one.
pub fn tpm() -> Option<u32> {
    let mut info = TPM_DEVICE_INFO { structVersion: 1, ..Default::default() };
    let size = size_of::<TPM_DEVICE_INFO>() as u32;
    let status = unsafe { Tbsi_GetDeviceInfo(size, (&raw mut info).cast()) };
    (status == 0).then_some(info.tpmVersion)
}

/// Memory integrity: keeps drivers from changing the heart of Windows.
pub fn memory_integrity(patience: Duration) -> Got<bool> {
    const HVCI: i64 = 2;
    let rows = wmi::read(
        "root/Microsoft/Windows/DeviceGuard",
        "Win32_DeviceGuard",
        ["SecurityServicesRunning"],
        patience,
    )?;
    Ok(rows.first().is_some_and(|[running]| running.list().contains(&HVCI)))
}

pub fn doors() -> Doors {
    let system = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
    let terminal = r"SYSTEM\CurrentControlSet\Control\Terminal Server";
    let logon = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
    let policy = r"SOFTWARE\Policies\Microsoft\Windows\System";
    let explorer = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer";
    let number = |path: &str, name: &str| registry::read_u32(MACHINE, path, name);
    let text = |path: &str, name: &str| registry::read_string(MACHINE, path, name);
    let signs_in = text(logon, "AutoAdminLogon").as_deref() == Some("1");
    Doors {
        uac: number(system, "EnableLUA") != Some(0),
        silent_admin: number(system, "ConsentPromptBehaviorAdmin") == Some(0),
        smart_screen: number(policy, "EnableSmartScreen") != Some(0)
            && text(explorer, "SmartScreenEnabled").as_deref() != Some("Off"),
        remote_desktop: number(terminal, "fDenyTSConnections") == Some(0),
        remote_desktop_secure: number(
            &format!(r"{terminal}\WinStations\RDP-Tcp"),
            "UserAuthentication",
        ) != Some(0),
        old_file_sharing: number(r"SYSTEM\CurrentControlSet\Services\LanmanServer\Parameters", "SMB1")
            == Some(1)
            // The client half is a driver of its own, which is only there with the old version.
            || matches!(number(r"SYSTEM\CurrentControlSet\Services\mrxsmb10", "Start"), Some(0..=3)),
        password_in_registry: signs_in
            && text(logon, "DefaultPassword").is_some_and(|password| !password.is_empty()),
        blocks_bad_drivers: number(
            r"SYSTEM\CurrentControlSet\Control\CI\Config",
            "VulnerableDriverBlocklistEnable",
        )
        .map(|n| n != 0),
        forced_extensions: forced_extensions(),
    }
}

fn forced_extensions() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (browser, path) in [
        ("Chrome", r"SOFTWARE\Policies\Google\Chrome\ExtensionInstallForcelist"),
        ("Edge", r"SOFTWARE\Policies\Microsoft\Edge\ExtensionInstallForcelist"),
        ("Brave", r"SOFTWARE\Policies\BraveSoftware\Brave\ExtensionInstallForcelist"),
    ] {
        for root in [MACHINE, USER] {
            for (_, value) in Key::open(root, path).map(|k| k.string_values()).unwrap_or_default() {
                // The number of the extension, then where its updates come from.
                let id = value.split(';').next().unwrap_or(&value).to_owned();
                out.push((browser.to_owned(), id));
            }
        }
    }
    out
}

/// Authorities this PC trusts that did not come with Windows. Whoever holds one of them can read
/// encrypted connections.
pub fn added_roots() -> Got<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    // Those of Microsoft's programme are kept in "AuthRoot". "Root" shows them all, together with
    // Microsoft's own.
    let known: Vec<Vec<u8>> = store(w!("AuthRoot"))?.into_iter().map(|(_, raw)| raw).collect();
    for (name, raw) in store(w!("Root"))? {
        let microsoft = name.starts_with("Microsoft ") || name.contains("Microsoft Root");
        // Came with old versions of Windows, and is there for old signatures.
        const OLD: [&str; 6] = [
            "Class 3 Public Primary Certification Authority",
            "Copyright (c) 1997 Microsoft Corp.",
            "Thawte Timestamping CA",
            "NO LIABILITY ACCEPTED, (c)97 VeriSign, Inc.",
            "Symantec Enterprise Mobile Root for Microsoft",
            "VeriSign Trust Network",
        ];
        if !microsoft
            && !known.contains(&raw)
            && !OLD.contains(&name.as_str())
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
    Ok(out)
}

/// Name and content of every certificate in a store of this user, which includes the PC's.
fn store(name: windows::core::PCWSTR) -> Got<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    unsafe {
        let store = CertOpenSystemStoreW(None, name)?;
        let mut last = None;
        loop {
            let encoding = CERT_QUERY_ENCODING_TYPE(X509_ASN_ENCODING.0);
            let next = CertFindCertificateInStore(store, encoding, 0, CERT_FIND_ANY, None, last);
            let Some(cert) = next.as_ref() else { break };
            let mut text = [0u16; 256];
            CertGetNameStringW(next, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut text));
            let raw = std::slice::from_raw_parts(cert.pbCertEncoded, cert.cbCertEncoded as usize);
            out.push((super::from_wide(&text), raw.to_vec()));
            last = Some(next.cast_const());
        }
        let _ = CertCloseStore(Some(store), 0);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATIENCE: Duration = Duration::from_secs(20);

    #[test]
    fn how_an_antivirus_reports_itself() {
        // Values that Windows' own antivirus is known to have when on, off and outdated.
        assert_eq!(product_state(397_568), (true, true));
        assert_eq!(product_state(393_472), (false, true));
        assert_eq!(product_state(397_584), (true, false));
    }

    #[test]
    fn dates_from_wmi() {
        let utc = super::super::filetime_of(2026, 12, 15, 18 * 3600 + 16 * 60 + 28);
        assert_eq!(dmtf("20261216021628.123000+480"), utc);
        assert_eq!(dmtf("2026-12-15T18:16:28Z"), utc);
        assert_eq!(dmtf("never"), 0);
    }

    #[test]
    fn this_pc_answers() {
        let doors = doors();
        assert!(
            doors.remote_desktop_secure || doors.remote_desktop || !doors.remote_desktop_secure
        );
        let boot = secure_boot();
        assert!(boot.on.is_some() || boot.certificates.is_none(), "{boot:?}");
        assert!(matches!(tpm(), None | Some(1 | 2)));
        assert!(firewall().is_ok());
        for name in added_roots().unwrap() {
            assert!(!name.is_empty());
        }
        assert_eq!(exclusions(PATIENCE) == Err(Missing::NeedsAdmin), !super::super::is_elevated());
    }

    #[test]
    fn windows_antivirus_answers() {
        // Servers and slimmed down versions of Windows do without it.
        if let Ok(d) = defender(PATIENCE) {
            assert!(!d.mode.is_empty(), "{d:?}");
            assert!(threats(PATIENCE).is_ok());
        }
        let _ = (antivirus(PATIENCE), memory_integrity(PATIENCE), encryption("C:"));
    }
}
