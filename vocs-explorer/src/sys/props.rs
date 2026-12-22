//! What Windows knows about photos, films and music: cameras, artists, lengths.

use super::Wide;
use super::com::Com;
use std::path::Path;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage as key;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_BESTEFFORT, IPropertyStore, PDFF_DEFAULT, PSFormatForDisplayAlloc,
    SHGetPropertyStoreFromParsingName,
};

static PICTURE: &[(&str, PROPERTYKEY)] = &[
    ("Taken", key::PKEY_Photo_DateTaken),
    ("Camera", key::PKEY_Photo_CameraModel),
    ("Lens", key::PKEY_Photo_LensModel),
    ("Aperture", key::PKEY_Photo_FNumber),
    ("Exposure", key::PKEY_Photo_ExposureTime),
    ("ISO", key::PKEY_Photo_ISOSpeed),
    ("Focal length", key::PKEY_Photo_FocalLength),
];

static MEDIA: &[(&str, PROPERTYKEY)] = &[
    ("Title", key::PKEY_Title),
    ("Artist", key::PKEY_Music_Artist),
    ("Album", key::PKEY_Music_AlbumTitle),
    ("Year", key::PKEY_Media_Year),
    ("Genre", key::PKEY_Music_Genre),
    ("Frame rate", key::PKEY_Video_FrameRate),
    ("Video", key::PKEY_Video_TotalBitrate),
    ("Audio", key::PKEY_Audio_EncodingBitrate),
];

static PAPER: &[(&str, PROPERTYKEY)] = &[("Title", key::PKEY_Title), ("Author", key::PKEY_Author)];

fn read(path: &Path, keys: &[(&'static str, PROPERTYKEY)]) -> Vec<(&'static str, String)> {
    let _com = Com::shell();
    let name = Wide::new(path);
    unsafe {
        let store: windows::core::Result<IPropertyStore> =
            SHGetPropertyStoreFromParsingName(name.as_pcwstr(), None, GPS_BESTEFFORT);
        let Ok(store) = store else { return Vec::new() };
        keys.iter()
            .filter_map(|(label, key)| {
                let value = store.GetValue(key).ok()?;
                if value.is_empty() {
                    return None;
                }
                let text = PSFormatForDisplayAlloc(key, &value, PDFF_DEFAULT).ok()?;
                let out = text.to_string().ok();
                CoTaskMemFree(Some(text.0.cast()));
                // Dates come with marks that tell which way to write.
                let out = out?.replace(['\u{200e}', '\u{200f}'], "").trim().to_owned();
                (!out.is_empty()).then_some((*label, out))
            })
            .collect()
    }
}

pub fn picture(path: &Path) -> Vec<(&'static str, String)> {
    read(path, PICTURE)
}

pub fn media(path: &Path) -> Vec<(&'static str, String)> {
    read(path, MEDIA)
}

pub fn paper(path: &Path) -> Vec<(&'static str, String)> {
    read(path, PAPER)
}
