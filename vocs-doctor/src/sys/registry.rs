//! Small helpers for reading, and for a few fixes writing, registry values.

use super::{Wide, from_wide};
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY,
    REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RRF_RT_ANY,
    RRF_RT_REG_DWORD, RRF_RT_REG_MULTI_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegGetValueW, RegOpenKeyExW,
    RegSetValueExW,
};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::{PCWSTR, PWSTR};

pub const MACHINE: HKEY = HKEY_LOCAL_MACHINE;
pub const USER: HKEY = HKEY_CURRENT_USER;

pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

/// Follows a name such as `@%SystemRoot%\system32\audiosrv.dll,-200` to the text it stands for.
pub fn load_indirect(source: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    unsafe { SHLoadIndirectString(Wide::new(source).as_pcwstr(), &mut buf, None) }.ok()?;
    Some(from_wide(&buf)).filter(|text| !text.is_empty())
}

pub fn read_string(root: HKEY, path: &str, name: &str) -> Option<String> {
    let (path, name) = (Wide::new(path), Wide::new(name));
    let mut buf = vec![0u16; 1024];
    for _ in 0..3 {
        let mut len = (buf.len() * 2) as u32;
        // RRF_RT_REG_SZ also accepts REG_EXPAND_SZ and expands it.
        let status = unsafe {
            RegGetValueW(
                root,
                path.as_pcwstr(),
                name.as_pcwstr(),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        if status == ERROR_SUCCESS {
            return Some(from_wide(&buf));
        }
        if status != ERROR_MORE_DATA {
            return None;
        }
        buf.resize(len as usize / 2 + 2, 0);
    }
    None
}

/// A list of texts. Empty if there is none.
pub fn read_list(root: HKEY, path: &str, name: &str) -> Vec<String> {
    let (path, name) = (Wide::new(path), Wide::new(name));
    let mut buf = vec![0u16; 4096];
    let mut len = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            path.as_pcwstr(),
            name.as_pcwstr(),
            RRF_RT_REG_MULTI_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }
    buf.truncate(len as usize / 2);
    buf.split(|&c| c == 0).map(String::from_utf16_lossy).filter(|s| !s.is_empty()).collect()
}

pub fn read_u32(root: HKEY, path: &str, name: &str) -> Option<u32> {
    let (path, name) = (Wide::new(path), Wide::new(name));
    let mut value = 0u32;
    let mut len = 4;
    let status = unsafe {
        RegGetValueW(
            root,
            path.as_pcwstr(),
            name.as_pcwstr(),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut len),
        )
    };
    (status == ERROR_SUCCESS).then_some(value)
}

pub fn read_binary(root: HKEY, path: &str, name: &str) -> Option<Vec<u8>> {
    let (path, name) = (Wide::new(path), Wide::new(name));
    let mut buf = vec![0u8; 256];
    let mut len = buf.len() as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            path.as_pcwstr(),
            name.as_pcwstr(),
            RRF_RT_ANY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(len as usize);
    Some(buf)
}

pub fn exists(root: HKEY, path: &str) -> bool {
    Key::open(root, path).is_some()
}

impl Key {
    pub fn open(root: HKEY, path: &str) -> Option<Self> {
        Self::open_with(root, path, KEY_READ | KEY_WOW64_64KEY)
    }

    fn open_with(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> Option<Self> {
        let path = Wide::new(path);
        let mut key = HKEY::default();
        let status = unsafe { RegOpenKeyExW(root, path.as_pcwstr(), None, access, &mut key) };
        (status == ERROR_SUCCESS).then_some(Self(key))
    }

    pub fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            out.push(from_wide(&name));
        }
        out
    }

    /// Named string values with environment variables expanded.
    pub fn string_values(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for index in 0.. {
            let mut name = vec![0u16; 16_384];
            let mut name_len = name.len() as u32;
            let mut data = vec![0u8; 65_536];
            let mut data_len = data.len() as u32;
            let mut kind = 0u32;
            let status = unsafe {
                RegEnumValueW(
                    self.0,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut kind),
                    Some(data.as_mut_ptr()),
                    Some(&mut data_len),
                )
            };
            if status == ERROR_MORE_DATA {
                continue;
            }
            if status != ERROR_SUCCESS {
                break;
            }
            let kind = REG_VALUE_TYPE(kind);
            if kind != REG_SZ && kind != REG_EXPAND_SZ {
                continue;
            }
            let units: Vec<u16> = data[..data_len as usize]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let text = from_wide(&units);
            let text = if kind == REG_EXPAND_SZ { expand_env(&text) } else { text };
            out.push((from_wide(&name), text));
        }
        out
    }
}

pub fn expand_env(text: &str) -> String {
    use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
    let source = Wide::new(text);
    let mut buf = vec![0u16; 2048];
    let n = unsafe { ExpandEnvironmentStringsW(source.as_pcwstr(), Some(&mut buf)) };
    if n == 0 || n as usize > buf.len() {
        return text.to_owned();
    }
    from_wide(&buf)
}

fn create_for_write(root: HKEY, path: &str) -> Result<Key, String> {
    let path = Wide::new(path);
    let mut key = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            root,
            path.as_pcwstr(),
            None,
            PCWSTR::null(),
            Default::default(),
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            None,
            &mut key,
            None,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(Key(key))
    } else {
        Err(windows::core::Error::from(status.to_hresult()).message())
    }
}

pub fn write_binary(root: HKEY, path: &str, name: &str, data: &[u8]) -> Result<(), String> {
    set_value(root, path, name, REG_BINARY, data)
}

pub fn write_u32(root: HKEY, path: &str, name: &str, value: u32) -> Result<(), String> {
    set_value(root, path, name, REG_DWORD, &value.to_le_bytes())
}

fn set_value(
    root: HKEY,
    path: &str,
    name: &str,
    kind: REG_VALUE_TYPE,
    data: &[u8],
) -> Result<(), String> {
    let key = create_for_write(root, path)?;
    let name = Wide::new(name);
    unsafe { RegSetValueExW(key.0, name.as_pcwstr(), None, kind, Some(data)) }
        .ok()
        .map_err(|e| e.message())
}

pub fn delete_value(root: HKEY, path: &str, name: &str) -> Result<(), String> {
    let key = create_for_write(root, path)?;
    let name = Wide::new(name);
    unsafe { RegDeleteValueW(key.0, name.as_pcwstr()) }.ok().map_err(|e| e.message())
}

pub fn delete_tree(root: HKEY, path: &str) -> Result<(), String> {
    let path = Wide::new(path);
    unsafe { RegDeleteTreeW(root, path.as_pcwstr()) }.ok().map_err(|e| e.message())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_values_in_a_scratch_key() {
        let path = format!(r"Software\vocs-doctor-test-{}", std::process::id());
        write_u32(USER, &path, "Number", 77).unwrap();
        write_binary(USER, &path, "Bytes", &[3, 0, 0, 9]).unwrap();
        assert_eq!(read_u32(USER, &path, "Number"), Some(77));
        assert_eq!(read_binary(USER, &path, "Bytes"), Some(vec![3, 0, 0, 9]));
        assert_eq!(read_string(USER, &path, "Number"), None, "a number is not a text");
        assert!(exists(USER, &path));
        delete_value(USER, &path, "Number").unwrap();
        assert_eq!(read_u32(USER, &path, "Number"), None);
        delete_tree(USER, &path).unwrap();
        assert!(!exists(USER, &path));
    }

    #[test]
    fn lists_and_texts_of_this_windows() {
        // In every Windows: programs to run before it starts, as a list.
        let boot =
            read_list(MACHINE, r"SYSTEM\CurrentControlSet\Control\Session Manager", "BootExecute");
        assert!(boot.iter().any(|line| line.contains("autochk")), "{boot:?}");
        assert!(read_list(MACHINE, "SOFTWARE", "nothing").is_empty());
        let key = Key::open(MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion").unwrap();
        assert!(key.string_values().iter().any(|(name, _)| name == "CurrentBuild"));
        assert!(key.subkeys().iter().any(|name| name == "Winlogon"));
    }

    #[test]
    fn expands_environment_strings() {
        let root = std::env::var("SystemRoot").unwrap();
        assert_eq!(
            expand_env("%SystemRoot%\\x").to_lowercase(),
            format!("{root}\\x").to_lowercase()
        );
    }
}
