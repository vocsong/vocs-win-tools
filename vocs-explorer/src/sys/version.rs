//! What a program says about itself.

use super::{Wide, from_wide, long};
use std::path::Path;
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

/// Name and value of every text that is filled in.
pub fn read(path: &Path) -> Vec<(&'static str, String)> {
    let name = Wide::new(long(path));
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_pcwstr(), None);
        if size == 0 {
            return Vec::new();
        }
        let mut block = vec![0u8; size as usize];
        if GetFileVersionInfoW(name.as_pcwstr(), None, size, block.as_mut_ptr().cast()).is_err() {
            return Vec::new();
        }
        let find = |what: &str| -> Option<&[u8]> {
            let (mut at, mut length) = (std::ptr::null_mut(), 0u32);
            let what = Wide::new(what);
            let base = block.as_ptr();
            let ok = VerQueryValueW(base.cast(), what.as_pcwstr(), &mut at, &mut length);
            // Texts are counted in letters, other values in bytes. Stay inside the block.
            let offset = (at as usize).checked_sub(base as usize)?;
            (ok.as_bool() && length > 0).then(|| block.get(offset..)).flatten()
        };
        let language = find("\\VarFileInfo\\Translation")
            .and_then(|b| b.first_chunk::<4>())
            .map_or(0x0409_04B0, |b| {
                let [a, b, c, d] = *b;
                (u32::from(u16::from_le_bytes([a, b])) << 16)
                    | u32::from(u16::from_le_bytes([c, d]))
            });
        let text = |key: &str| {
            let bytes = find(&format!("\\StringFileInfo\\{language:08x}\\{key}"))?;
            let units: Vec<u16> =
                bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let text = from_wide(&units).trim().to_owned();
            (!text.is_empty()).then_some(text)
        };
        [
            ("Description", "FileDescription"),
            ("Product", "ProductName"),
            ("Company", "CompanyName"),
            ("Version", "FileVersion"),
            ("Original name", "OriginalFilename"),
            ("Copyright", "LegalCopyright"),
        ]
        .into_iter()
        .filter_map(|(label, key)| Some((label, text(key)?)))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_introduces_itself() {
        let facts = read(Path::new(r"C:\Windows\explorer.exe"));
        let company = facts.iter().find(|(k, _)| *k == "Company").unwrap();
        assert_eq!(company.1, "Microsoft Corporation");
        assert!(read(Path::new(r"C:\Windows\win.ini")).is_empty());
    }
}
