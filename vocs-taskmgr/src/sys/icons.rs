//! Program icons as plain RGBA pixels.

use super::Wide;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, ReleaseDC,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW,
};

#[derive(Clone, Debug, PartialEq)]
pub struct IconImage {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

/// The first icon in `path` at exactly `size` pixels, so it is not blurred by scaling.
pub fn load(path: &str, size: i32) -> Option<IconImage> {
    let mut name = [0u16; 260];
    let mut wide = Wide::new(path);
    let units = wide.as_mut_vec();
    if units.len() > name.len() {
        return None;
    }
    name[..units.len()].copy_from_slice(units);
    let mut icons = [HICON::default(); 1];
    let found = unsafe { PrivateExtractIconsW(&name, 0, size, size, Some(&mut icons), None, 0) };
    if found == 0 || found == u32::MAX || icons[0].is_invalid() {
        return None;
    }
    let image = unsafe { to_rgba(icons[0]) };
    unsafe {
        let _ = DestroyIcon(icons[0]);
    }
    image
}

unsafe fn to_rgba(icon: HICON) -> Option<IconImage> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let screen = unsafe { GetDC(None) };
    let image = unsafe {
        let color = pixels(screen, info.hbmColor);
        let mask = pixels(screen, info.hbmMask);
        color.map(|(w, h, mut rgba)| {
            // Old icons have no alpha channel and keep transparency in a separate mask.
            if rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0)
                && let Some((_, _, mask)) = mask
            {
                for (p, m) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0) {
                    p[3] = if m[0] == 0 { 255 } else { 0 };
                }
            }
            IconImage { size: [w, h], rgba }
        })
    };
    unsafe {
        ReleaseDC(None, screen);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
    }
    image
}

unsafe fn pixels(dc: HDC, bitmap: HBITMAP) -> Option<(usize, usize, Vec<u8>)> {
    let mut shape = BITMAP::default();
    let got = unsafe {
        GetObjectW(bitmap.into(), size_of::<BITMAP>() as i32, Some((&raw mut shape).cast()))
    };
    let (w, h) = (shape.bmWidth, shape.bmHeight);
    if got == 0 || !(1..=1024).contains(&w) || !(1..=2048).contains(&h) {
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
    let mut out = vec![0u8; (w * h * 4) as usize];
    let lines = unsafe {
        GetDIBits(dc, bitmap, 0, h as u32, Some(out.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS)
    };
    if lines == 0 {
        return None;
    }
    for p in out.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    Some((w as usize, h as usize, out))
}

#[cfg(test)]
mod tests {
    #[test]
    fn loads_explorers_icon() {
        let icon = super::load(r"C:\Windows\explorer.exe", 32).unwrap();
        assert_eq!(icon.size, [32, 32]);
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        assert!(icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 255), "nothing visible");
        assert!(icon.rgba.as_chunks::<4>().0.iter().any(|p| p[3] == 0), "no transparency");
        assert_eq!(super::load(r"C:\Windows\win.ini", 32), None);
    }
}
