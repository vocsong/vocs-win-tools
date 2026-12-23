//! The few registry values this needs.

use super::{Wide, from_wide};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_SZ, REG_VALUE_TYPE, RRF_RT_REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
};
use windows::core::PCWSTR;

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

pub fn read_string(root: HKEY, path: &str, name: &str) -> Option<String> {
    checked_string(root, path, name).ok().flatten()
}

pub fn checked_string(root: HKEY, path: &str, name: &str) -> Result<Option<String>, String> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND};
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
            return Ok(Some(from_wide(&buf)));
        }
        if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
            return Ok(None);
        }
        if status != ERROR_MORE_DATA {
            return Err(windows::core::Error::from(status.to_hresult()).message());
        }
        buf.resize(len as usize / 2 + 2, 0);
    }
    Err("The registry value kept changing".into())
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

pub fn write_string(root: HKEY, path: &str, name: &str, text: &str) -> Result<(), String> {
    let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    set_value(root, path, name, REG_SZ, &bytes)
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
