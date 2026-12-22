//! Icons and small pictures of files, as plain RGBA pixels.

use super::Wide;
use std::time::Duration;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, ReleaseDC,
};
use windows::Win32::UI::Shell::{
    IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK,
    SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
};
use windows::core::{HRESULT, Interface};

const E_PENDING: HRESULT = HRESULT(0x8000_000A_u32 as i32);

#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub size: [usize; 2],
    /// The colours are already multiplied with their opacity.
    pub rgba: Vec<u8>,
}

/// The icon Explorer shows for this path or app. Needs `Com` on this thread.
pub fn icon(source: &str, size: i32) -> Option<Image> {
    load(source, size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
}

/// What is in the file, if Windows can draw it: pictures, videos, documents.
pub fn thumbnail(path: &str, size: i32) -> Option<Image> {
    load(path, size, SIIGBF_THUMBNAILONLY)
}

fn load(source: &str, size: i32, how: SIIGBF) -> Option<Image> {
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(Wide::new(source).as_pcwstr(), None).ok()?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let mut tries = 0;
        let bitmap = loop {
            match factory.GetImage(SIZE { cx: size, cy: size }, how) {
                Ok(bitmap) => break bitmap,
                // The shell reads some pictures beside, and only says that it is not done yet.
                Err(e) if e.code() == E_PENDING && tries < 40 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(_) => return None,
            }
        };
        let screen = GetDC(None);
        let image = pixels(screen, bitmap);
        ReleaseDC(None, screen);
        let _ = DeleteObject(bitmap.into());
        image
    }
}

unsafe fn pixels(dc: HDC, bitmap: HBITMAP) -> Option<Image> {
    let mut shape = BITMAP::default();
    let got = unsafe {
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut shape).cast()))
    };
    let (w, h) = (shape.bmWidth, shape.bmHeight);
    if got == 0 || !(1..=2048).contains(&w) || !(1..=2048).contains(&h) {
        return None;
    }
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let lines = unsafe {
        let to = Some(rgba.as_mut_ptr().cast());
        GetDIBits(dc, bitmap, 0, h as u32, to, &mut info, DIB_RGB_COLORS)
    };
    if lines == 0 {
        return None;
    }
    // Pictures without transparency leave it at zero.
    let solid = rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        if solid {
            p[3] = 255;
        }
    }
    Some(Image { size: [w as usize, h as usize], rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_folders_and_apps_have_icons() {
        let _com = crate::sys::Com::new();
        for source in [
            r"C:\Windows\explorer.exe",
            r"C:\Windows",
            r"shell:AppsFolder\Microsoft.Windows.Explorer",
        ] {
            let image = icon(source, 48).unwrap_or_else(|| panic!("{source}"));
            assert!(image.size[0] >= 32, "{source}");
            let alphas: Vec<u8> = image.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
            assert!(alphas.contains(&255) && alphas.contains(&0), "{source}");
        }
        assert_eq!(icon(r"C:\no such file.txt", 48), None);
    }
}
