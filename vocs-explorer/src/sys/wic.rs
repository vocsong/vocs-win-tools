//! Pictures through the decoders of Windows. They shrink while they decode, know every camera
//! format that a codec is installed for, and turn photos the right way up.

use super::com::Com;
use super::{Wide, long};
use std::path::Path;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat32bppPRGBA,
    IWICBitmapDecoder, IWICBitmapSource, IWICImagingFactory, WICBitmapInterpolationModeFant,
    WICBitmapTransformFlipHorizontal, WICBitmapTransformOptions, WICBitmapTransformRotate90,
    WICBitmapTransformRotate180, WICBitmapTransformRotate270, WICConvertBitmapSource,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToUInt32};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{Interface, Result, w};

/// Red, green, blue and alpha, already multiplied.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pixels {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub pixels: Pixels,
    /// Before it was made smaller, the right way up.
    pub full: [u32; 2],
}

pub fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// At most `most` pixels wide and high.
pub fn decode(path: &Path, most: u32) -> Result<Decoded> {
    let _com = Com::free();
    let factory = factory()?;
    let name = Wide::new(long(path));
    let decoder = unsafe {
        factory.CreateDecoderFromFilename(
            name.as_pcwstr(),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }?;
    finish(&factory, &decoder, most)
}

pub fn decode_bytes(bytes: &[u8], most: u32) -> Result<Decoded> {
    let _com = Com::free();
    let stream =
        unsafe { SHCreateMemStream(Some(bytes)) }.ok_or_else(windows::core::Error::from_thread)?;
    decode_stream(&stream, most)
}

pub fn decode_stream(stream: &IStream, most: u32) -> Result<Decoded> {
    let factory = factory()?;
    let decoder = unsafe {
        factory.CreateDecoderFromStream(stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
    }?;
    finish(&factory, &decoder, most)
}

fn finish(factory: &IWICImagingFactory, decoder: &IWICBitmapDecoder, most: u32) -> Result<Decoded> {
    unsafe {
        // An icon holds the same picture in many sizes. Take the largest.
        let mut best = decoder.GetFrame(0)?;
        let mut largest = 0;
        if decoder.GetContainerFormat()?
            == windows::Win32::Graphics::Imaging::GUID_ContainerFormatIco
        {
            for i in 0..decoder.GetFrameCount()?.min(64) {
                let frame = decoder.GetFrame(i)?;
                let (mut w, mut h) = (0, 0);
                frame.GetSize(&mut w, &mut h)?;
                if w > largest {
                    largest = w;
                    best = frame;
                }
            }
        }
        let (mut w, mut h) = (0, 0);
        best.GetSize(&mut w, &mut h)?;
        let turned = orientation(&best);
        let mut source: IWICBitmapSource = best.cast()?;
        let share = (f64::from(most) / f64::from(w.max(h).max(1))).min(1.0);
        if share < 1.0 {
            // Photos shrink inside their decoder. Others must have full colours first.
            if source.GetPixelFormat()? != GUID_WICPixelFormat24bppBGR {
                source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPRGBA, &source)?;
            }
            let scaler = factory.CreateBitmapScaler()?;
            let small = |n: u32| ((f64::from(n) * share).round() as u32).max(1);
            scaler.Initialize(&source, small(w), small(h), WICBitmapInterpolationModeFant)?;
            source = scaler.cast()?;
        }
        source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPRGBA, &source)?;
        if turned.0 != 0 {
            // Turning reads in columns, which is slow straight from a decoder.
            let kept = factory.CreateBitmapFromSource(
                &source,
                windows::Win32::Graphics::Imaging::WICBitmapCacheOnLoad,
            )?;
            let turner = factory.CreateBitmapFlipRotator()?;
            turner.Initialize(&kept, turned)?;
            source = turner.cast()?;
        }
        let (mut pw, mut ph) = (0, 0);
        source.GetSize(&mut pw, &mut ph)?;
        let mut rgba = vec![0u8; pw as usize * ph as usize * 4];
        source.CopyPixels(std::ptr::null(), pw * 4, &mut rgba)?;
        let on_its_side = turned.0 & 1 != 0;
        let full = if on_its_side { [h, w] } else { [w, h] };
        Ok(Decoded { pixels: Pixels { size: [pw as usize, ph as usize], rgba }, full })
    }
}

/// How the camera was held.
fn orientation(
    frame: &windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode,
) -> WICBitmapTransformOptions {
    let read = || unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        let mut value = PROPVARIANT::default();
        reader.GetMetadataByName(w!("System.Photo.Orientation"), &mut value).ok()?;
        PropVariantToUInt32(&value).ok()
    };
    let (turn, flip) = match read().unwrap_or(1) {
        2 => (WICBitmapTransformOptions(0), true),
        3 => (WICBitmapTransformRotate180, false),
        4 => (WICBitmapTransformRotate180, true),
        5 => (WICBitmapTransformRotate270, true),
        6 => (WICBitmapTransformRotate90, false),
        7 => (WICBitmapTransformRotate90, true),
        8 => (WICBitmapTransformRotate270, false),
        _ => (WICBitmapTransformOptions(0), false),
    };
    WICBitmapTransformOptions(turn.0 | if flip { WICBitmapTransformFlipHorizontal.0 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::super::testing::Scratch;
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};

    /// Left half red, right half blue.
    fn sample(w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, _| if x < w / 2 { Rgb([255, 0, 0]) } else { Rgb([0, 0, 255]) })
    }

    fn at(p: &Pixels, x: usize, y: usize) -> [u8; 3] {
        let i = (y * p.size[0] + x) * 4;
        [p.rgba[i], p.rgba[i + 1], p.rgba[i + 2]]
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 20)
    }

    #[test]
    fn decodes_and_shrinks() {
        let s = Scratch::new("wic");
        for (name, format) in [("a.png", ImageFormat::Png), ("a.jpg", ImageFormat::Jpeg)] {
            let path = s.path().join(name);
            sample(800, 400).save_with_format(&path, format).unwrap();
            let d = decode(&path, 200).unwrap();
            assert_eq!((d.pixels.size, d.full), ([200, 100], [800, 400]), "{name}");
            assert!(near(at(&d.pixels, 20, 50), [255, 0, 0]), "{name}");
            assert!(near(at(&d.pixels, 180, 50), [0, 0, 255]), "{name}");
            let whole = decode_bytes(&std::fs::read(&path).unwrap(), 5000).unwrap();
            assert_eq!(whole.pixels.size, [800, 400]);
        }
        assert!(decode(&s.file("bad.jpg", b"no picture"), 100).is_err());
    }

    #[test]
    fn a_photo_taken_sideways_stands_upright() {
        let mut jpg = std::io::Cursor::new(Vec::new());
        sample(80, 40).write_to(&mut jpg, ImageFormat::Jpeg).unwrap();
        // The smallest note a camera can leave: "turn me by 90 degrees".
        let mut exif =
            b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
        let mut segment = vec![0xFF, 0xE1];
        segment.extend((exif.len() as u16 + 2).to_be_bytes());
        segment.append(&mut exif);
        let mut bytes = jpg.into_inner();
        bytes.splice(2..2, segment);
        let d = decode_bytes(&bytes, 1000).unwrap();
        assert_eq!((d.pixels.size, d.full), ([40, 80], [40, 80]));
        assert!(near(at(&d.pixels, 20, 10), [255, 0, 0]), "left has become top");
        assert!(near(at(&d.pixels, 20, 70), [0, 0, 255]));
    }
}
