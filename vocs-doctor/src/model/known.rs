//! What is known about codes, products and dates. Everything here comes from whoever makes the thing,
//! or is marked as experience.

use crate::sys::filetime_of;

/// What a blue screen is usually about. The names are from Microsoft's bug check code reference:
/// <https://learn.microsoft.com/windows-hardware/drivers/debugger/bug-check-code-reference2>.
/// The kinds sum up the causes that the page of each code gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Something in memory was not what it should have been. A bad driver does that, and so does
    /// bad memory or a bad processor.
    Memory,
    /// A driver did something it must not do.
    Driver,
    /// The hardware itself reported an error.
    Hardware,
    Drive,
    Graphics,
    Power,
    System,
}

pub struct StopCode {
    pub code: u32,
    pub name: &'static str,
    pub kind: Kind,
}

const fn stop(code: u32, name: &'static str, kind: Kind) -> StopCode {
    StopCode { code, name, kind }
}

const STOP_CODES: [StopCode; 58] = [
    stop(0x0A, "IRQL_NOT_LESS_OR_EQUAL", Kind::Driver),
    stop(0x18, "REFERENCE_BY_POINTER", Kind::Driver),
    stop(0x19, "BAD_POOL_HEADER", Kind::Memory),
    stop(0x1A, "MEMORY_MANAGEMENT", Kind::Memory),
    stop(0x1E, "KMODE_EXCEPTION_NOT_HANDLED", Kind::Driver),
    stop(0x24, "NTFS_FILE_SYSTEM", Kind::Drive),
    stop(0x3B, "SYSTEM_SERVICE_EXCEPTION", Kind::Driver),
    stop(0x4E, "PFN_LIST_CORRUPT", Kind::Memory),
    stop(0x50, "PAGE_FAULT_IN_NONPAGED_AREA", Kind::Memory),
    stop(0x51, "REGISTRY_ERROR", Kind::Drive),
    stop(0x74, "BAD_SYSTEM_CONFIG_INFO", Kind::Drive),
    stop(0x77, "KERNEL_STACK_INPAGE_ERROR", Kind::Drive),
    stop(0x7A, "KERNEL_DATA_INPAGE_ERROR", Kind::Drive),
    stop(0x7B, "INACCESSIBLE_BOOT_DEVICE", Kind::Drive),
    stop(0x7E, "SYSTEM_THREAD_EXCEPTION_NOT_HANDLED", Kind::Driver),
    stop(0x7F, "UNEXPECTED_KERNEL_MODE_TRAP", Kind::Memory),
    stop(0x80, "NMI_HARDWARE_FAILURE", Kind::Hardware),
    stop(0x8E, "KERNEL_MODE_EXCEPTION_NOT_HANDLED", Kind::Driver),
    stop(0x9C, "MACHINE_CHECK_EXCEPTION", Kind::Hardware),
    stop(0x9F, "DRIVER_POWER_STATE_FAILURE", Kind::Power),
    stop(0xA0, "INTERNAL_POWER_ERROR", Kind::Power),
    stop(0xBE, "ATTEMPTED_WRITE_TO_READONLY_MEMORY", Kind::Driver),
    stop(0xC1, "SPECIAL_POOL_DETECTED_MEMORY_CORRUPTION", Kind::Driver),
    stop(0xC2, "BAD_POOL_CALLER", Kind::Driver),
    stop(0xC4, "DRIVER_VERIFIER_DETECTED_VIOLATION", Kind::Driver),
    stop(0xC5, "DRIVER_CORRUPTED_EXPOOL", Kind::Driver),
    stop(0xD1, "DRIVER_IRQL_NOT_LESS_OR_EQUAL", Kind::Driver),
    stop(0xDA, "SYSTEM_PTE_MISUSE", Kind::Driver),
    stop(0xDE, "POOL_CORRUPTION_IN_FILE_AREA", Kind::Driver),
    stop(0xE3, "RESOURCE_NOT_OWNED", Kind::Driver),
    stop(0xEF, "CRITICAL_PROCESS_DIED", Kind::System),
    stop(0xF4, "CRITICAL_OBJECT_TERMINATION", Kind::Drive),
    stop(0xF5, "FLTMGR_FILE_SYSTEM", Kind::Driver),
    stop(0xF7, "DRIVER_OVERRAN_STACK_BUFFER", Kind::Driver),
    stop(0xFC, "ATTEMPTED_EXECUTE_OF_NOEXECUTE_MEMORY", Kind::Driver),
    stop(0xFE, "BUGCODE_USB_DRIVER", Kind::Driver),
    stop(0x101, "CLOCK_WATCHDOG_TIMEOUT", Kind::Hardware),
    stop(0x109, "CRITICAL_STRUCTURE_CORRUPTION", Kind::Memory),
    stop(0x10D, "WDF_VIOLATION", Kind::Driver),
    stop(0x10E, "VIDEO_MEMORY_MANAGEMENT_INTERNAL", Kind::Graphics),
    stop(0x113, "VIDEO_DXGKRNL_FATAL_ERROR", Kind::Graphics),
    stop(0x116, "VIDEO_TDR_FAILURE", Kind::Graphics),
    stop(0x117, "VIDEO_TDR_TIMEOUT_DETECTED", Kind::Graphics),
    stop(0x119, "VIDEO_SCHEDULER_INTERNAL_ERROR", Kind::Graphics),
    stop(0x122, "WHEA_INTERNAL_ERROR", Kind::Hardware),
    stop(0x124, "WHEA_UNCORRECTABLE_ERROR", Kind::Hardware),
    stop(0x12B, "FAULTY_HARDWARE_CORRUPTED_PAGE", Kind::Hardware),
    stop(0x133, "DPC_WATCHDOG_VIOLATION", Kind::Driver),
    stop(0x139, "KERNEL_SECURITY_CHECK_FAILURE", Kind::Memory),
    stop(0x13A, "KERNEL_MODE_HEAP_CORRUPTION", Kind::Memory),
    stop(0x144, "BUGCODE_USB3_DRIVER", Kind::Driver),
    stop(0x14F, "PDC_WATCHDOG_TIMEOUT", Kind::Power),
    stop(0x154, "UNEXPECTED_STORE_EXCEPTION", Kind::Drive),
    stop(0x164, "WIN32K_CRITICAL_FAILURE", Kind::System),
    stop(0x1CA, "SYNTHETIC_WATCHDOG_TIMEOUT", Kind::System),
    stop(0x1CE, "INVALID_KERNEL_STACK_ADDRESS", Kind::Driver),
    stop(0xC000_021A, "WINLOGON_FATAL_ERROR", Kind::System),
    stop(0xC000_0221, "STATUS_IMAGE_CHECKSUM_MISMATCH", Kind::System),
];

pub fn stop_code(code: u32) -> Option<&'static StopCode> {
    STOP_CODES.iter().find(|s| s.code == code)
}

pub fn stop_name(code: u32) -> String {
    stop_code(code).map_or_else(|| format!("0x{code:X}"), |s| s.name.to_owned())
}

pub fn stop_meaning(kind: Kind) -> &'static str {
    match kind {
        Kind::Memory => "something in memory was damaged",
        Kind::Driver => "a driver did something it must not do",
        Kind::Hardware => "the hardware reported an error",
        Kind::Drive => "Windows could not read from its drive",
        Kind::Graphics => "the graphics card or its driver stopped",
        Kind::Power => "a device did not wake up or go to sleep",
        Kind::System => "a part of Windows ended",
    }
}

/// Processors of Intel's 13th and 14th generation that can wear out from too high a voltage.
///
/// Intel: "Intel Core 13th and 14th Gen i5 (non-K) & i3 desktop processors" and all mobile ones,
/// "including HX-series processors", are not affected. That leaves the i5 K models, i7 and i9.
/// <https://community.intel.com/t/intel-core-13th-and-14th-gen-desktop-instability-root-cause-update/127016>
pub fn wears_out(cpu: &str) -> bool {
    let Some((family, model)) = cpu
        .split_whitespace()
        .find(|w| w.starts_with("i5-") || w.starts_with("i7-") || w.starts_with("i9-"))
        .and_then(|w| w.split_once('-'))
    else {
        return false;
    };
    let digits: String = model.chars().take_while(char::is_ascii_digit).collect();
    let suffix = &model[digits.len()..];
    let generation = digits.len() == 5 && (digits.starts_with("13") || digits.starts_with("14"));
    // Low-power T models are not mentioned anywhere, so they are left out.
    let kind = match family {
        "i5" => matches!(suffix, "K" | "KF"),
        _ => matches!(suffix, "" | "F" | "K" | "KF" | "KS"),
    };
    generation && kind
}

/// The microcode that stops the damage, and the newest addition to it.
/// <https://community.intel.com/t/intel-core-13th-and-14th-gen-vmin-shift-instabilty-update-new-microcode-update-0x12f/132113>
pub const INTEL_FIX: u32 = 0x12B;
pub const INTEL_LATEST: u32 = 0x12F;

/// The fastest memory that makers specify for their processors. Anything above is overclocking,
/// even if the memory is sold for it. Intel's pages of the Core i7-14700K and the Core Ultra 9 285K
/// say 5600 and 6400 for DDR5, and 3200 for DDR4.
pub fn standard_speed(cpu: &str, kind: &str) -> Option<u32> {
    // Intel ARK SKU 230495 (i5-13400); AMD Ryzen 7 7800X3D specifications,
    // Max Memory Speed (highest supported configuration, not a promise for four DIMMs).
    let model = |name| cpu.split_whitespace().any(|word| word == name);
    match kind {
        "DDR4" if model("i5-13400") || model("i7-14700K") => Some(3200),
        "DDR5" if model("i5-13400") => Some(4800),
        "DDR5" if model("7800X3D") => Some(5200),
        "DDR5" if model("i7-14700K") => Some(5600),
        "DDR5" if model("285K") => Some(6400),
        _ => None,
    }
}

/// The speed that a memory module is sold for, from its part number. The makers have their own ways
/// to write it: `F5-6000J3040G32G`, `CMK32GX5M2B6000C36`, `KF560C36BBEK2-32`.
pub fn sold_speed(part: &str) -> Option<u32> {
    let part = part.trim().to_uppercase();
    let digits = |text: &str| -> Option<u32> {
        let number: String = text.chars().take_while(char::is_ascii_digit).collect();
        (number.len() == 4).then(|| number.parse().ok()).flatten()
    };
    let speed = if let Some(rest) = part.strip_prefix("F4-").or(part.strip_prefix("F5-")) {
        digits(rest)
    } else if part.starts_with("CM") && part.contains('X') {
        // Corsair: `…M2B6000C36`, where a letter and the speed follow the number of modules.
        let (_, rest) = part.split_once('M').and_then(|(_, r)| r.split_once('M'))?;
        digits(rest.get(2..)?)
    } else if let Some(rest) = part.strip_prefix("KF") {
        // Kingston: the kind, then the speed in hundreds.
        let hundreds: u32 = rest.get(1..3)?.parse().ok()?;
        Some(hundreds * 100)
    } else {
        None
    };
    speed.filter(|s| (2133..=9600).contains(s))
}

pub struct Firmware {
    /// Loses data, or the whole drive.
    pub dangerous: bool,
    pub newest: &'static str,
    pub why: &'static str,
}

/// Drives with firmware that has a known fault or is behind.
///
/// 980 PRO: <https://www.pugetsystems.com/support/guides/critical-samsung-ssd-firmware-update/>.
/// Newest versions and what they are for: <https://semiconductor.samsung.com/consumer-storage/support/tools/>.
pub fn firmware(model: &str, version: &str) -> Option<Firmware> {
    let model = model.to_uppercase();
    // Samsung counts up the first character: `3B2QGXA7`, `5B2QGXA7`.
    let step = version.chars().next().and_then(|c| c.to_digit(10));
    if model.contains("SAMSUNG SSD 980 PRO") {
        return match step? {
            3 => Some(Firmware {
                dangerous: true,
                newest: "5B2QGXA7",
                why: "Drives with this version can lock themselves for good, and then nothing on \
                      them can be saved or changed any more. It mostly hit the 2 TB model",
            }),
            0..=4 => Some(Firmware {
                dangerous: false,
                newest: "5B2QGXA7",
                why: "A later version of this firmware had a serious fault, which the newest one \
                      no longer has",
            }),
            _ => None,
        };
    }
    if model.contains("SAMSUNG SSD 990 PRO") && step? < 7 {
        return Some(Firmware {
            dangerous: false,
            newest: "8B2QJXD7",
            why: "Samsung has fixed blue screens and drives that were not found since this version",
        });
    }
    None
}

pub struct Support {
    pub version: &'static str,
    /// FILETIME of the last day with updates.
    pub until: i64,
}

/// The last day with updates, for each version and for the editions of homes and of companies.
/// <https://learn.microsoft.com/windows/release-health/windows11-release-information> and
/// <https://learn.microsoft.com/lifecycle/products/windows-11-home-and-pro>.
pub fn support(build: u32, edition: &str) -> Option<Support> {
    type Day = (i64, i64, i64);
    const VERSIONS: [(u32, &str, Day, Day); 8] = [
        (19_045, "22H2", (2025, 10, 14), (2025, 10, 14)),
        (22_000, "21H2", (2023, 10, 10), (2024, 10, 8)),
        (22_621, "22H2", (2024, 10, 8), (2025, 10, 14)),
        (22_631, "23H2", (2025, 11, 11), (2026, 11, 10)),
        (26_100, "24H2", (2026, 10, 13), (2027, 10, 12)),
        (26_200, "25H2", (2027, 10, 12), (2028, 10, 10)),
        (26_300, "26H2", (2028, 10, 10), (2029, 10, 9)),
        (28_000, "26H1", (2028, 3, 14), (2029, 3, 13)),
    ];
    // Editions with support for ten years are another story.
    if edition.contains("EnterpriseS") || edition.contains("Server") {
        return None;
    }
    let company = edition.starts_with("Enterprise") || edition.starts_with("Education");
    let (_, version, home, work) = VERSIONS.into_iter().find(|v| v.0 == build)?;
    let (year, month, day) = if company { work } else { home };
    Some(Support { version, until: filetime_of(year, month, day, 86_399) })
}

/// Windows 10 can still get updates, if somebody signed up for them.
pub const WINDOWS_10: u32 = 19_045;

/// What Device Manager means by its numbers, for the ones where something is wrong.
/// <https://support.microsoft.com/topic/error-codes-in-device-manager-in-windows-524e9e89-4dee-8883-0afa-6bca0456324e>
pub fn device_problem(code: u32) -> Option<&'static str> {
    Some(match code {
        1 | 3 | 18 | 28 => "has no driver that works",
        9 => "does not say what it is",
        10 => "cannot start",
        12 => "gets in the way of another device",
        14 => "waits for Windows to be restarted",
        16 | 33..=36 => "does not get what it needs from the BIOS",
        19 => "has damaged settings in the registry",
        24 => "is not there, does not work properly, or lacks a part of its driver",
        31 | 37 | 39 | 40 => "has a driver that Windows cannot load",
        38 => "still has an old copy of its driver loaded. Restart Windows",
        41 => "has a driver, but does not answer",
        42 => "is there twice",
        43 => "reported a problem, so Windows stopped it",
        48 => "has a driver that Windows blocks because it causes trouble",
        49 => "does not fit into the registry any more",
        50 => "could not be set up completely",
        52 => "has a driver without a valid signature",
        // Switched off by somebody or in the BIOS, being removed, not plugged in, or waiting for
        // another device: nothing is wrong.
        0 | 22 | 29 | 45 | 47 | 51 => return None,
        32 => "has a disabled driver service",
        _ => "has a problem reported by Windows",
    })
}

/// Who makes a device, from the number in `PCI\VEN_8086&…` or `ACPI\VEN_INTC&…`.
pub fn vendor(id: &str) -> Option<&'static str> {
    let (_, rest) = id.split_once("VEN_")?;
    let number = rest.get(..4)?.to_uppercase();
    Some(match number.as_str() {
        "8086" | "8087" | "INTC" => "Intel",
        "1022" | "1002" | "AMDI" => "AMD",
        "10DE" | "NVDA" => "NVIDIA",
        "10EC" => "Realtek",
        "14C3" => "MediaTek",
        "168C" | "17CB" => "Qualcomm",
        "14E4" => "Broadcom",
        "1B21" => "ASMedia",
        "1D6A" => "Marvell",
        "11AB" | "1B4B" => "Marvell",
        "144D" => "Samsung",
        "15B7" => "SanDisk",
        "1CC1" => "ADATA",
        "1344" => "Micron",
        "197B" => "JMicron",
        "1106" => "VIA",
        "15AD" => "VMware",
        "1AF4" => "Red Hat",
        "1414" => "Microsoft",
        _ => return None,
    })
}

/// What a PCI device is for, from the class in `PCI\VEN_8086&CC_0C0500`. The numbers are assigned
/// by the PCI-SIG.
pub fn pci_class(compatible: &[String]) -> Option<&'static str> {
    let class = compatible.iter().find_map(|id| id.split_once("CC_")).map(|(_, c)| c)?;
    let class = class.get(..4)?.to_uppercase();
    Some(match class.as_str() {
        "0100" | "0104" | "0106" | "0107" | "0108" => "storage controller",
        "0200" => "network card",
        "0280" => "Wi-Fi or network card",
        "0300" | "0302" | "0380" => "graphics card",
        "0401" | "0403" => "sound device",
        "0480" => "multimedia device",
        "0500" | "0580" => "memory controller",
        "0601" | "0604" | "0680" => "bridge of the motherboard",
        "0700" => "serial port",
        "0780" => "management interface of the motherboard",
        "0805" | "0501" => "card reader",
        "0880" => "part of the chipset",
        "0C03" => "USB controller",
        "0C05" => "SMBus controller, for sensors and fans",
        "0C80" => "serial bus controller of the chipset",
        "0D11" => "Bluetooth",
        "1080" | "1180" => "part of the chipset",
        "1200" => "AI accelerator",
        _ => return None,
    })
}

/// Why updates fail, for the numbers that people see most.
/// <https://learn.microsoft.com/windows/deployment/update/windows-update-error-reference> and
/// <https://learn.microsoft.com/troubleshoot/windows-client/installing-updates-features-roles/common-windows-update-errors>.
/// Those that start with `0x8007` are ordinary errors of Windows.
pub fn update_error(code: u32) -> Option<&'static str> {
    Some(match code {
        0x8007_3D02 => "the app was open",
        0x8007_0070 => "there was not enough room on the drive",
        0x8007_0020 => "another program was using its files",
        0x8007_0005 => "Windows was refused access to a file",
        0x8024_0017 => "it does not fit this PC",
        0x8024_2006 => "what came with it was damaged",
        0x8007_0643 | 0x8024_200B | 0x800F_0922 => "its installer failed",
        0x8007_3712 | 0x800F_081F | 0x8007_3701 | 0x800F_0831 => {
            "files that Windows needs for it are missing or damaged"
        }
        0x8024_0034 => "it could not be downloaded",
        0x8007_2EE2 | 0x8007_2EFD | 0x8007_2EE7 | 0x8024_402C | 0x8024_401C | 0x8024_4022 => {
            "the server of the updates could not be reached"
        }
        0x8024_000B => "it was cancelled",
        _ => return None,
    })
}

/// Damaged files of Windows are behind these.
pub fn needs_repair(code: u32) -> bool {
    matches!(code, 0x8007_3712 | 0x800F_081F | 0x8007_3701 | 0x800F_0831)
}

/// Programs that let somebody else use this PC from afar. They are fine if you installed them, and
/// the first thing that swindlers on the phone ask for.
pub fn remote_control(program: &str) -> Option<&'static str> {
    const KNOWN: [(&str, &str); 16] = [
        ("anydesk", "AnyDesk"),
        ("teamviewer", "TeamViewer"),
        ("screenconnect", "ScreenConnect"),
        ("connectwise control", "ConnectWise Control"),
        ("rustdesk", "RustDesk"),
        ("ultraviewer", "UltraViewer"),
        ("supremo", "Supremo"),
        ("ammyy", "Ammyy Admin"),
        ("aeroadmin", "AeroAdmin"),
        ("logmein", "LogMeIn"),
        ("splashtop streamer", "Splashtop Streamer"),
        ("atera", "Atera"),
        ("remote utilities", "Remote Utilities"),
        ("dwagent", "DWService"),
        ("zoho assist", "Zoho Assist"),
        ("vnc server", "VNC Server"),
    ];
    let name = program.to_lowercase();
    KNOWN.iter().find(|(part, _)| name.contains(part)).map(|(_, title)| *title)
}

/// Name servers that many people choose on purpose.
pub fn name_server(address: &str) -> Option<&'static str> {
    const KNOWN: [(&str, &str); 14] = [
        ("8.8.", "Google"),
        ("2001:4860:4860:", "Google"),
        ("1.1.1.", "Cloudflare"),
        ("1.0.0.", "Cloudflare"),
        ("2606:4700:4700:", "Cloudflare"),
        ("9.9.9.", "Quad9"),
        ("149.112.112.", "Quad9"),
        ("2620:fe:", "Quad9"),
        ("208.67.22", "OpenDNS"),
        ("94.140.1", "AdGuard"),
        ("2a10:50c0:", "AdGuard"),
        ("45.90.", "NextDNS"),
        ("76.76.", "ControlD"),
        ("194.242.2.", "Mullvad"),
    ];
    KNOWN.iter().find(|(start, _)| address.starts_with(start)).map(|(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_codes_are_listed_once() {
        for (i, s) in STOP_CODES.iter().enumerate() {
            assert!(STOP_CODES[..i].iter().all(|o| o.code < s.code), "{} is out of order", s.name);
            assert!(!stop_meaning(s.kind).is_empty());
        }
        assert_eq!(stop_name(0x133), "DPC_WATCHDOG_VIOLATION");
        assert_eq!(stop_name(0x9999), "0x9999");
    }

    #[test]
    fn processors_that_wear_out() {
        for affected in [
            "Intel(R) Core(TM) i7-14700K",
            "13th Gen Intel(R) Core(TM) i9-13900KS",
            "Intel(R) Core(TM) i9-14900",
            "13th Gen Intel(R) Core(TM) i5-13600KF",
        ] {
            assert!(wears_out(affected), "{affected}");
        }
        for fine in [
            "Intel(R) Core(TM) i9-14900HX",
            "13th Gen Intel(R) Core(TM) i5-13400",
            "13th Gen Intel(R) Core(TM) i7-1360P",
            "12th Gen Intel(R) Core(TM) i7-12700K",
            "Intel(R) Core(TM) i3-14100",
            "Intel(R) Core(TM) Ultra 7 265K",
            "AMD Ryzen 7 7800X3D 8-Core Processor",
            "Intel(R) Core(TM) i7-13700T",
            "",
        ] {
            assert!(!wears_out(fine), "{fine}");
        }
    }

    #[test]
    fn speeds_that_memory_is_sold_for() {
        for (part, speed) in [
            ("F5-6000J3040G32G", Some(6000)),
            ("F4-3600C16-16GTZNC", Some(3600)),
            ("CMK32GX5M2B6000C36", Some(6000)),
            ("CMW16GX4M2C3200C16", Some(3200)),
            ("KF560C36BBEK2-32", Some(6000)),
            ("KF436C17BBK2/16", Some(3600)),
            ("CT16G48C40U5.M8A1", None),
            ("M425R1GB4BB0-CQKOL", None),
            ("", None),
        ] {
            assert_eq!(sold_speed(part), speed, "{part}");
        }
        assert_eq!(standard_speed("Intel(R) Core(TM) i7-14700K", "DDR5"), Some(5600));
        assert_eq!(standard_speed("Intel(R) Core(TM) Ultra 9 285K", "DDR5"), Some(6400));
        assert_eq!(standard_speed("x", "LPDDR5"), None);
        assert_eq!(standard_speed("Intel(R) Core(TM) i5-13400", "DDR5"), Some(4800));
        assert_eq!(standard_speed("AMD Ryzen 7 7800X3D 8-Core Processor", "DDR5"), Some(5200));
        assert_eq!(standard_speed("Intel Core i5-13400T", "DDR5"), None);
        assert_eq!(standard_speed("Unknown Ultra", "DDR5"), None);
        assert_eq!(standard_speed("Unknown", "DDR4"), None);
    }

    #[test]
    fn firmware_with_known_faults() {
        let of = |model, version| firmware(model, version).map(|f| f.dangerous);
        assert_eq!(of("Samsung SSD 980 PRO 2TB", "3B2QGXA7"), Some(true));
        assert_eq!(of("Samsung SSD 980 PRO 1TB", "2B2QGXA7"), Some(false));
        assert_eq!(of("Samsung SSD 980 PRO 1TB", "5B2QGXA7"), None);
        assert_eq!(of("Samsung SSD 980 1TB", "3B4QFXO7"), None, "another drive");
        assert_eq!(of("Samsung SSD 990 PRO 1TB", "4B2QJXD7"), Some(false));
        assert_eq!(of("Samsung SSD 990 PRO 1TB", "8B2QJXD7"), None);
        assert_eq!(of("Samsung SSD 980 PRO 1TB", ""), None);
    }

    #[test]
    fn support_ends_later_for_companies() {
        let day = |y, m, d| filetime_of(y, m, d, 86_399);
        assert_eq!(support(26_100, "Professional").unwrap().until, day(2026, 10, 13));
        assert_eq!(support(26_100, "Enterprise").unwrap().until, day(2027, 10, 12));
        assert_eq!(support(26_300, "Core").unwrap().version, "26H2");
        assert!(support(26_100, "EnterpriseS").is_none(), "ten years of support");
        assert!(support(99_999, "Core").is_none(), "newer than this list");
    }

    #[test]
    fn devices_by_their_numbers() {
        assert_eq!(vendor(r"PCI\VEN_8086&DEV_7A23&SUBSYS_50011458"), Some("Intel"));
        assert_eq!(vendor(r"ACPI\VEN_INTC&DEV_1078"), Some("Intel"));
        assert_eq!(vendor(r"USB\VID_3329"), None);
        let ids = [r"PCI\VEN_8086&DEV_7A23".to_owned(), r"PCI\VEN_8086&CC_0C0500".to_owned()];
        assert_eq!(pci_class(&ids), Some("SMBus controller, for sensors and fans"));
        assert_eq!(pci_class(&[]), None);
        assert!(device_problem(28).is_some() && device_problem(43).is_some());
        for fine in [0, 22, 29, 45, 47, 51] {
            assert_eq!(device_problem(fine), None, "{fine}");
        }
    }

    #[test]
    fn programs_and_servers_by_name() {
        assert_eq!(remote_control("AnyDesk MSI"), Some("AnyDesk"));
        assert_eq!(remote_control("Notepad++"), None);
        assert_eq!(name_server("8.8.4.4"), Some("Google"));
        assert_eq!(name_server("192.168.0.1"), None);
    }
}
