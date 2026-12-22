//! What the PC itself can do, the pages of Windows Settings, and tools that are in no menu.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
    EmptyBin,
    DarkMode,
    Screenshot,
    Settings,
    Reindex,
    Quit,
}

impl Command {
    pub const ALL: [Self; 11] = [
        Self::Lock,
        Self::Sleep,
        Self::SignOut,
        Self::Restart,
        Self::ShutDown,
        Self::EmptyBin,
        Self::DarkMode,
        Self::Screenshot,
        Self::Settings,
        Self::Reindex,
        Self::Quit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Lock => "Lock",
            Self::Sleep => "Sleep",
            Self::SignOut => "Sign out",
            Self::Restart => "Restart",
            Self::ShutDown => "Shut down",
            Self::EmptyBin => "Empty Recycle Bin",
            Self::DarkMode => "Switch between dark and light",
            Self::Screenshot => "Take a screenshot",
            Self::Settings => "Spotlight settings",
            Self::Reindex => "Look through all drives again",
            Self::Quit => "Quit spotlight",
        }
    }

    /// Other words people look for.
    pub fn words(self) -> &'static str {
        match self {
            Self::Lock => "lock screen",
            Self::Sleep => "standby suspend",
            Self::SignOut => "log out log off logout",
            Self::Restart => "reboot",
            Self::ShutDown => "shutdown power off turn off",
            Self::EmptyBin => "trash delete",
            Self::DarkMode => "theme mode toggle",
            Self::Screenshot => "snip capture",
            Self::Settings => "preferences options",
            Self::Reindex => "reindex rebuild index",
            Self::Quit => "exit close",
        }
    }

    /// Cannot be taken back, so it asks for a second Enter.
    pub fn asks(self) -> Option<&'static str> {
        match self {
            Self::SignOut => Some("Press Enter again to sign out"),
            Self::Restart => Some("Press Enter again to restart"),
            Self::ShutDown => Some("Press Enter again to shut down"),
            Self::EmptyBin => Some("Press Enter again to delete everything in it for good"),
            _ => None,
        }
    }
}

pub struct Page {
    pub name: &'static str,
    pub words: &'static str,
    pub uri: &'static str,
}

const fn page(name: &'static str, words: &'static str, uri: &'static str) -> Page {
    Page { name, words, uri }
}

impl Page {
    /// A program rather than a page of Windows Settings.
    pub fn is_tool(uri: &str) -> bool {
        !uri.contains(':')
    }
}

pub static PAGES: &[Page] = &[
    page("Task Manager", "taskmgr processes", "taskmgr.exe"),
    page("Device Manager", "drivers hardware devmgmt", "devmgmt.msc"),
    page("Disk Management", "partition volume diskmgmt", "diskmgmt.msc"),
    page("Registry Editor", "regedit", "regedit.exe"),
    page("Services", "", "services.msc"),
    page("Event Viewer", "log errors eventvwr", "eventvwr.msc"),
    page("Task Scheduler", "scheduled tasks taskschd", "taskschd.msc"),
    page("Computer Management", "compmgmt", "compmgmt.msc"),
    page("Resource Monitor", "resmon", "resmon.exe"),
    page("System Information", "msinfo32", "msinfo32.exe"),
    page("Advanced system settings", "environment variables path", "SystemPropertiesAdvanced.exe"),
    page("System Configuration", "msconfig boot", "msconfig.exe"),
    page("Performance Monitor", "perfmon counters", "perfmon.msc"),
    page("Disk Cleanup", "cleanmgr free space", "cleanmgr.exe"),
    page("Firewall rules", "windows defender firewall advanced", "wf.msc"),
    page("Memory Diagnostic", "ram test mdsched", "MdSched.exe"),
    page("Character Map", "charmap symbols special characters", "charmap.exe"),
    page("Network connections", "adapter ncpa", "ncpa.cpl"),
    page("Programs and Features", "uninstall appwiz", "appwiz.cpl"),
    page("Sound devices", "recording playback mmsys", "mmsys.cpl"),
    page("Settings", "windows preferences control panel", "ms-settings:"),
    page("Display", "screen resolution brightness scale monitor", "ms-settings:display"),
    page("Night light", "blue warm colour", "ms-settings:nightlight"),
    page("Sound", "audio volume speaker microphone output input", "ms-settings:sound"),
    page("Volume mixer", "audio app sound", "ms-settings:apps-volume"),
    page("Notifications", "do not disturb alerts", "ms-settings:notifications"),
    page("Focus", "assist quiet", "ms-settings:quiethours"),
    page("Power & battery", "sleep energy saver screen timeout", "ms-settings:powersleep"),
    page("Storage", "disk space cleanup", "ms-settings:storagesense"),
    page("Multitasking", "snap windows desktops alt tab", "ms-settings:multitasking"),
    page("Remote desktop", "rdp", "ms-settings:remotedesktop"),
    page("Clipboard", "history copy paste", "ms-settings:clipboard"),
    page("About this PC", "system info specs name version", "ms-settings:about"),
    page("Bluetooth & devices", "headphones pair", "ms-settings:bluetooth"),
    page("Printers & scanners", "print", "ms-settings:printers"),
    page("Mouse", "pointer speed scroll", "ms-settings:mousetouchpad"),
    page("Touchpad", "gestures", "ms-settings:devices-touchpad"),
    page("AutoPlay", "usb", "ms-settings:autoplay"),
    page("Network & internet", "connection status", "ms-settings:network-status"),
    page("Wi-Fi", "wifi wireless", "ms-settings:network-wifi"),
    page("Ethernet", "lan cable", "ms-settings:network-ethernet"),
    page("VPN", "", "ms-settings:network-vpn"),
    page("Mobile hotspot", "tethering share", "ms-settings:network-mobilehotspot"),
    page("Proxy", "", "ms-settings:network-proxy"),
    page("Airplane mode", "flight", "ms-settings:network-airplanemode"),
    page("Personalisation", "personalization", "ms-settings:personalization"),
    page("Background", "wallpaper desktop picture", "ms-settings:personalization-background"),
    page("Colours", "colors accent dark light mode theme", "ms-settings:colors"),
    page("Themes", "", "ms-settings:themes"),
    page("Lock screen", "screen saver", "ms-settings:lockscreen"),
    page("Start", "menu", "ms-settings:personalization-start"),
    page("Taskbar", "", "ms-settings:taskbar"),
    page("Fonts", "", "ms-settings:fonts"),
    page("Installed apps", "uninstall remove programs add", "ms-settings:appsfeatures"),
    page("Default apps", "open with file type browser", "ms-settings:defaultapps"),
    page("Startup apps", "autostart boot", "ms-settings:startupapps"),
    page("Optional features", "", "ms-settings:optionalfeatures"),
    page("Your info", "account picture", "ms-settings:yourinfo"),
    page("Sign-in options", "password pin hello fingerprint", "ms-settings:signinoptions"),
    page("Other users", "family account", "ms-settings:otherusers"),
    page("Date & time", "clock timezone", "ms-settings:dateandtime"),
    page("Language & region", "keyboard layout locale", "ms-settings:regionlanguage"),
    page("Typing", "keyboard autocorrect", "ms-settings:typing"),
    page("Game Mode", "", "ms-settings:gaming-gamemode"),
    page("Accessibility", "ease of access", "ms-settings:easeofaccess"),
    page("Text size", "bigger font", "ms-settings:easeofaccess-display"),
    page("Camera privacy", "webcam", "ms-settings:privacy-webcam"),
    page("Microphone privacy", "", "ms-settings:privacy-microphone"),
    page("Location", "gps privacy", "ms-settings:privacy-location"),
    page("Windows Update", "updates upgrade patch", "ms-settings:windowsupdate"),
    page("Windows Security", "defender antivirus firewall", "windowsdefender:"),
    page("Troubleshoot", "fix problems", "ms-settings:troubleshoot"),
    page("Recovery", "reset pc", "ms-settings:recovery"),
    page("Activation", "licence license key", "ms-settings:activation"),
    page("For developers", "developer mode", "ms-settings:developers"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn nothing_is_listed_twice() {
        let mut seen = HashSet::new();
        assert!(PAGES.iter().all(|p| seen.insert(p.uri) && seen.insert(p.name)));
        assert!(Command::ALL.iter().all(|c| seen.insert(c.name())));
    }

    #[test]
    fn every_tool_exists() {
        let system = std::env::var("SystemRoot").unwrap();
        for tool in PAGES.iter().map(|p| p.uri).filter(|uri| Page::is_tool(uri)) {
            let there = [r"System32\", ""]
                .iter()
                .any(|folder| std::path::Path::new(&format!(r"{system}\{folder}{tool}")).exists());
            assert!(there, "{tool}");
        }
    }

    #[test]
    fn whatever_loses_work_asks_first() {
        let asks: Vec<_> = Command::ALL.into_iter().filter(|c| c.asks().is_some()).collect();
        let loses = [Command::SignOut, Command::Restart, Command::ShutDown, Command::EmptyBin];
        assert_eq!(asks, loses);
    }
}
