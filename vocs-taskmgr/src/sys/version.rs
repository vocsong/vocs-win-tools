//! Description, company and version from an executable's resources.

use super::{Wide, from_wide};
use std::ffi::c_void;
use std::sync::Arc;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VersionInfo {
    pub description: Arc<str>,
    pub company: Arc<str>,
    pub product: Arc<str>,
    pub version: Arc<str>,
}

pub fn read(path: &str) -> Option<VersionInfo> {
    let wide = Wide::new(path);
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_pcwstr(), None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(wide.as_pcwstr(), None, size, data.as_mut_ptr().cast()) }.ok()?;

    // Try the file's own language first, then the usual fallbacks.
    let mut languages = Vec::new();
    if let Some(raw) = value(&data, r"\VarFileInfo\Translation") {
        languages.extend(raw.as_chunks::<2>().0.iter().map(|c| (c[0], c[1])));
    }
    languages.extend([(0x0409, 1200), (0x0409, 1252), (0, 1200)]);
    let get = |name: &str| -> Arc<str> {
        languages
            .iter()
            .find_map(|(lang, page)| {
                let units = value(&data, &format!(r"\StringFileInfo\{lang:04x}{page:04x}\{name}"))?;
                let text = from_wide(units);
                (!text.trim().is_empty()).then(|| text.trim().into())
            })
            .unwrap_or_default()
    };
    Some(VersionInfo {
        description: get("FileDescription"),
        company: get("CompanyName"),
        product: get("ProductName"),
        version: get("FileVersion"),
    })
}

fn value<'a>(data: &'a [u8], query: &str) -> Option<&'a [u16]> {
    let query = Wide::new(query);
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let found =
        unsafe { VerQueryValueW(data.as_ptr().cast(), query.as_pcwstr(), &mut ptr, &mut len) };
    if !found.as_bool() || ptr.is_null() || len == 0 {
        return None;
    }
    // Translation lengths are in bytes, string lengths in characters. Clamp to the buffer either
    // way, because a damaged file can claim anything.
    let start = (ptr as usize).checked_sub(data.as_ptr() as usize)?;
    let units = (len as usize).min(data.len().checked_sub(start)? / 2);
    let units = if query_is_translation(&query) { units / 2 } else { units };
    Some(unsafe { std::slice::from_raw_parts(ptr.cast::<u16>(), units) })
}

fn query_is_translation(query: &Wide) -> bool {
    from_wide(&query.0).ends_with("Translation")
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_a_system_binary() {
        let v = super::read(r"C:\Windows\System32\ntdll.dll").unwrap();
        assert!(v.company.contains("Microsoft"), "{v:?}");
        assert!(!v.description.is_empty() && !v.version.is_empty());
        assert_eq!(super::read(r"C:\no\such\file.exe"), None);
    }
}
