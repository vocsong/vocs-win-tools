//! What is on the screen now. Used for the glass, kept in memory only while the window is open.

use super::images::Image;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SRCCOPY, SelectObject,
};

/// Waits until a window that was just made invisible really is.
pub fn settle() {
    unsafe {
        let _ = DwmFlush();
    }
}

pub fn capture([left, top, width, height]: [i32; 4]) -> Option<Image> {
    if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let size = [width as usize, height as usize];
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let mut bits = std::ptr::null_mut();
        let mut rgba = None;
        if let Ok(bitmap) =
            CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            let before = SelectObject(memory, bitmap.into());
            let done = BitBlt(memory, 0, 0, width, height, Some(screen), left, top, SRCCOPY);
            let _ = GdiFlush();
            if done.is_ok() && !bits.is_null() {
                // SAFETY: Windows made room for four bytes for every pixel.
                let pixels = std::slice::from_raw_parts(bits.cast::<[u8; 4]>(), size[0] * size[1]);
                rgba = Some(pixels.iter().flat_map(|&[b, g, r, _]| [r, g, b, 255]).collect());
            }
            SelectObject(memory, before);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        rgba.map(|rgba| Image { size, rgba })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_as_much_as_was_asked_for() {
        let image = capture([0, 0, 33, 20]).unwrap();
        assert_eq!((image.size, image.rgba.len()), ([33, 20], 33 * 20 * 4));
        assert!(image.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_eq!(capture([0, 0, 0, 20]), None);
    }
}
