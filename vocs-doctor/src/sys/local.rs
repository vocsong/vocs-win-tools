//! Automatic reads must not reconnect a share, even to ask whether a file exists.

use super::{Wide, from_wide};
use std::path::{Component, Path, Prefix};
use windows::Win32::Storage::FileSystem::QueryDosDeviceW;

/// Ask the local DOS device table, not the filesystem or a network provider. Only an
/// absolute drive path backed directly by a disk volume is known to be local.
pub(crate) fn path(path: &Path) -> bool {
    on_disk(path, |drive| {
        let name = Wide::new(format!("{}:", char::from(drive)));
        let mut buf = [0u16; 512];
        let n = unsafe { QueryDosDeviceW(name.as_pcwstr(), Some(&mut buf)) };
        (n != 0).then(|| from_wide(&buf))
    })
}

fn on_disk(path: &Path, device: impl FnOnce(u8) -> Option<String>) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else { return false };
    let Prefix::Disk(drive) = prefix.kind() else { return false };
    if !path.is_absolute() {
        return false;
    }
    let Some(target) = device(drive) else { return false };
    target
        .strip_prefix(r"\Device\HarddiskVolume")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn file(candidate: &Path) -> bool {
    path(candidate) && candidate.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_rejects_shares_and_ambiguous_names_before_drive_lookup() {
        for name in [
            r"\\server\share\a.exe",
            "//server/share/a.exe",
            r"\\?\UNC\server\share\a.exe",
            r"\\.\Mup\server\share\a.exe",
            r"\??\UNC\server\share\a.exe",
            r"X:relative.exe",
            r"\rooted.exe",
            "relative.exe",
        ] {
            assert!(!on_disk(Path::new(name), |_| panic!("looked up {name}")));
        }
    }

    #[test]
    fn offline_rejects_mapped_drives_and_unknown_devices() {
        let mapped = Path::new(r"X:\Programs\a.exe");
        for target in [
            r"\Device\Mup\server\share",
            r"\Device\LanmanRedirector\;X:123\server\share",
            r"\??\Z:\redirected",
        ] {
            assert!(!on_disk(mapped, |_| Some(target.into())));
        }
        assert!(!on_disk(mapped, |_| None));
        assert!(on_disk(mapped, |letter| {
            assert_eq!(letter, b'X');
            Some(r"\Device\HarddiskVolume12".into())
        }));
    }
}
