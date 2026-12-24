//! Well-known folders and drives.

use super::{Wide, from_wide};
use std::path::{Path, PathBuf};
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetLongPathNameW, GetVolumeInformationW,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::GUID;

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0.cast()));
        path
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Known {
    Home,
    Desktop,
    Downloads,
    Documents,
    Pictures,
    Videos,
    Music,
}

/// The folders of this user, wherever they were moved to.
pub fn known_folders() -> Vec<(Known, PathBuf)> {
    [
        (Known::Home, FOLDERID_Profile),
        (Known::Desktop, FOLDERID_Desktop),
        (Known::Downloads, FOLDERID_Downloads),
        (Known::Documents, FOLDERID_Documents),
        (Known::Pictures, FOLDERID_Pictures),
        (Known::Videos, FOLDERID_Videos),
        (Known::Music, FOLDERID_Music),
    ]
    .into_iter()
    .filter_map(|(what, id)| Some((what, known(&id)?)))
    .filter(|(_, path)| path.is_dir())
    .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub root: PathBuf,
    pub label: String,
    pub total: u64,
    pub free: u64,
}

impl Drive {
    pub fn letter(&self) -> String {
        self.root.to_string_lossy().trim_end_matches('\\').to_owned()
    }

    pub fn name(&self) -> String {
        match self.label.as_str() {
            "" => self.letter(),
            label => format!("{label} ({})", self.letter()),
        }
    }

    pub fn used_share(&self) -> f32 {
        if self.total == 0 { 0.0 } else { 1.0 - self.free as f32 / self.total as f32 }
    }
}

/// `C:`, `D:` and so on. Only drives that are always there.
pub fn fixed_drives() -> Vec<String> {
    const FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:", (b'A' + i) as char))
        .filter(|d| unsafe { GetDriveTypeW(Wide::new(format!("{d}\\")).as_pcwstr()) } == FIXED)
        .collect()
}

/// Can take seconds when a network drive is away, so never call it while drawing.
pub fn drives() -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let root = format!("{}:\\", (b'A' + i) as char);
            let name = Wide::new(&root);
            const NO_ROOT: u32 = 1;
            if unsafe { GetDriveTypeW(name.as_pcwstr()) } == NO_ROOT {
                return None;
            }
            let (mut free, mut total) = (0, 0);
            let mut label = [0u16; 261];
            unsafe {
                // Fails for a card reader without a card.
                GetDiskFreeSpaceExW(name.as_pcwstr(), Some(&mut free), Some(&mut total), None)
                    .ok()?;
                let _ = GetVolumeInformationW(
                    name.as_pcwstr(),
                    Some(&mut label),
                    None,
                    None,
                    None,
                    None,
                );
            }
            Some(Drive { root: root.into(), label: from_wide(&label), total, free })
        })
        .collect()
}

/// Turns what was typed into a path: quotes, `%VARIABLES%`, `~` and `/` are all fine.
pub fn typed(text: &str, from: &Path) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"').trim();
    if text.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('%') {
        let Some(close) = rest[open + 1..].find('%').map(|c| open + 1 + c) else { break };
        out.push_str(&rest[..open]);
        match std::env::var(&rest[open + 1..close]) {
            Ok(value) => out.push_str(&value),
            Err(_) => out.push_str(&rest[open..=close]),
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    let mut text = out.replace('/', "\\");
    if (text == "~" || text.starts_with("~\\"))
        && let Ok(home) = std::env::var("USERPROFILE")
    {
        text.replace_range(..1, &home);
    }
    // `C:` alone would mean wherever this program was last on C.
    if text.len() == 2 && text.ends_with(':') {
        text.push('\\');
    }
    let path = from.join(&text);
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                clean.pop();
            }
            std::path::Component::CurDir => {}
            part => clean.push(part),
        }
    }
    Some(whole(clean))
}

/// `C:\PROGRA~1` as `C:\Program Files`. Windows tells the whole name of everything it changed, so
/// with the short one, nothing could be selected afterwards, or taken back.
pub fn whole(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    // A server would have to be asked, which can take long.
    if !text.contains('~') || text.starts_with(r"\\") {
        return path;
    }
    let mut buffer = [0; 1024];
    let length = unsafe { GetLongPathNameW(Wide::new(&path).as_pcwstr(), Some(&mut buffer)) };
    match buffer.get(..length as usize) {
        // It is not there.
        None | Some([]) => path,
        Some(name) => PathBuf::from(from_wide(name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_has_a_home_and_a_system_drive() {
        let folders = known_folders();
        assert!(folders.iter().any(|(k, p)| *k == Known::Home && p.is_dir()));
        let system = std::env::var("SystemDrive").unwrap();
        let drive = drives().into_iter().find(|d| d.letter() == system).unwrap();
        assert!(drive.total > drive.free && drive.used_share() > 0.0);
    }

    #[test]
    fn typed_paths_are_forgiving() {
        let from = Path::new(r"C:\Windows\System32");
        let is = |t: &str| typed(t, from).unwrap();
        assert_eq!(is("\"C:/Users\""), Path::new(r"C:\Users"));
        assert_eq!(is(".."), Path::new(r"C:\Windows"));
        assert_eq!(is("drivers"), Path::new(r"C:\Windows\System32\drivers"));
        assert_eq!(is("d:"), Path::new(r"d:\"));
        assert_eq!(
            is("%SystemRoot%\\Fonts"),
            PathBuf::from(std::env::var("SystemRoot").unwrap()).join("Fonts")
        );
        assert_eq!(is("~"), PathBuf::from(std::env::var("USERPROFILE").unwrap()));
        assert_eq!(is("%nope"), from.join("%nope"));
        assert_eq!(typed("  ", from), None);
    }

    /// Windows reports what it did with whole names, and would seem to talk about other files.
    #[test]
    fn short_names_become_whole_ones() {
        let from = Path::new(r"C:\Windows");
        let is = |t: &str| typed(t, from).unwrap();
        assert_eq!(is("no such~1.txt"), from.join("no such~1.txt"));
        assert_eq!(is(r"\\server\share\a~1"), Path::new(r"\\server\share\a~1"));
        // Every drive with Windows on it has this one, unless somebody switched that off.
        if Path::new(r"C:\PROGRA~1").exists() {
            assert_eq!(is(r"C:\PROGRA~1\COMMON~1"), Path::new(r"C:\Program Files\Common Files"));
        }
    }
}
