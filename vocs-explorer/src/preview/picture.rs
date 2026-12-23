//! Pictures of every kind. Windows decodes what it can, which is fastest. The rest is done here.

use super::{Loaded, View};
use crate::sys::wic::{self, Decoded, Pixels};
use crate::sys::{long, props};
use image::{AnimationDecoder, ImageDecoder};
use std::io::{BufReader, Cursor, Read};
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

pub fn load(path: &Path, ending: &str, most: u32) -> Option<Loaded> {
    if matches!(ending, "gif" | "webp" | "png" | "apng")
        && let Some((frames, full)) = moving(path, ending)
    {
        let facts = vec![size(full), ("Frames", frames.len().to_string())];
        return Some(Loaded::with(View::Moving(frames), facts));
    }
    let d = decode(path, ending, most)?;
    let mut facts = vec![size(d.full)];
    let millions = f64::from(d.full[0]) * f64::from(d.full[1]) / 1e6;
    if millions >= 1.0 {
        facts.push(("Pixels", format!("{millions:.1} million")));
    }
    facts.extend(props::picture(path));
    let mut out = Loaded::with(View::Picture(Arc::new(d.pixels)), facts);
    if ending == "svg" {
        out.source = super::read_text(path).map(|(t, _)| t);
    }
    Some(out)
}

fn size([w, h]: [u32; 2]) -> (&'static str, String) {
    ("Size", format!("{w} × {h}"))
}

/// Also what is in a packed one, which can be a thousand times as large as the file.
const LARGEST_SVG: u64 = 32 << 20;

pub fn decode(path: &Path, ending: &str, most: u32) -> Option<Decoded> {
    match ending {
        "svg" | "svgz" if std::fs::metadata(long(path)).ok()?.len() > LARGEST_SVG => None,
        "svg" | "svgz" => svg(&std::fs::read(long(path)).ok()?, most),
        "psd" | "psb" => psd(&std::fs::read(long(path)).ok()?, most),
        "tga" | "qoi" | "ppm" | "pgm" | "pbm" | "pnm" | "pam" | "exr" | "hdr" | "ff" => {
            by_hand(path, most)
        }
        _ => wic::decode(path, most).ok().or_else(|| by_hand(path, most)),
    }
}

/// For pictures inside documents.
pub fn small(path: &Path, most: u32) -> Option<Pixels> {
    let ending = path.extension()?.to_string_lossy().to_ascii_lowercase();
    // Reading what is only in the cloud would download it.
    let here = crate::sys::list::one(path).is_some_and(|e| !e.is_folder() && !e.is_offline());
    here.then(|| decode(path, &ending, most))?.map(|d| d.pixels)
}

pub fn small_bytes(bytes: &[u8], most: u32) -> Option<Pixels> {
    wic::decode_bytes(bytes, most).ok().or_else(|| svg(bytes, most)).map(|d| d.pixels)
}

fn by_hand(path: &Path, most: u32) -> Option<Decoded> {
    // Has limits of its own against pictures made to fill the memory.
    let reader = image::ImageReader::open(long(path)).ok()?.with_guessed_format().ok()?;
    let reader = match reader.format() {
        Some(_) => reader,
        None => {
            let mut r = reader;
            r.set_format(image::ImageFormat::from_path(path).ok()?);
            r
        }
    };
    Some(shrink(reader.decode().ok()?, most))
}

fn shrink(picture: image::DynamicImage, most: u32) -> Decoded {
    let full = [picture.width(), picture.height()];
    let picture = if full[0].max(full[1]) > most { picture.thumbnail(most, most) } else { picture };
    let rgba = picture.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let mut rgba = rgba.into_raw();
    multiply(&mut rgba);
    Decoded { pixels: Pixels { size, rgba }, full }
}

fn multiply(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a < 255 {
            p[..3].iter_mut().for_each(|c| *c = ((u32::from(*c) * a + 127) / 255) as u8);
        }
    }
}

/// `None` if it does not move.
#[allow(clippy::type_complexity)]
fn moving(path: &Path, ending: &str) -> Option<(Vec<(Arc<Pixels>, Duration)>, [u32; 2])> {
    /// All frames together, in pixels. Four bytes each.
    const MOST: usize = 60_000_000;
    /// Larger ones are made smaller, or a few of them would fill the memory.
    const SIDE: u32 = 1280;
    /// Every frame is put together in full size first, whatever is in it. Larger ones stand still.
    const LARGEST: u64 = 16_000_000;
    let fits = |(w, h): (u32, u32)| u64::from(w) * u64::from(h) <= LARGEST;
    let file = BufReader::new(std::fs::File::open(long(path)).ok()?);
    let frames = match ending {
        "gif" => {
            let d = image::codecs::gif::GifDecoder::new(file).ok()?;
            fits(d.dimensions()).then(|| d.into_frames())?
        }
        "webp" => {
            let d = image::codecs::webp::WebPDecoder::new(file).ok()?;
            (d.has_animation() && fits(d.dimensions())).then(|| d.into_frames())?
        }
        _ => {
            let d = image::codecs::png::PngDecoder::new(file).ok()?;
            if !d.is_apng().ok()? || !fits(d.dimensions()) {
                return None;
            }
            d.apng().ok()?.into_frames()
        }
    };
    let mut out = Vec::new();
    let mut full = [0, 0];
    let mut pixels = 0;
    for frame in frames {
        // A file that breaks off still shows what came before.
        let Ok(frame) = frame else { break };
        let (ms, per) = frame.delay().numer_denom_ms();
        // Browsers take very short times as a mistake too.
        let delay = match ms / per.max(1) {
            0..=10 => 100,
            ms => ms,
        };
        let mut picture = frame.into_buffer();
        full = [picture.width(), picture.height()];
        if full[0].max(full[1]) > SIDE {
            let share = SIDE as f32 / full[0].max(full[1]) as f32;
            let small = full.map(|n| ((n as f32 * share) as u32).max(1));
            picture = image::imageops::thumbnail(&picture, small[0], small[1]);
        }
        let size = [picture.width() as usize, picture.height() as usize];
        pixels += size[0] * size[1];
        if pixels > MOST {
            break;
        }
        let mut rgba = picture.into_raw();
        multiply(&mut rgba);
        let p = Pixels { size, rgba };
        out.push((Arc::new(p), Duration::from_millis(u64::from(delay))));
    }
    (out.len() > 1).then_some((out, full))
}

fn svg(bytes: &[u8], most: u32) -> Option<Decoded> {
    use resvg::{tiny_skia, usvg};
    static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        Arc::new(fonts)
    });
    let mut unpacked = Vec::new();
    let bytes = if bytes.starts_with(&[0x1F, 0x8B]) {
        let mut packed = flate2::read::GzDecoder::new(bytes).take(LARGEST_SVG + 1);
        packed.read_to_end(&mut unpacked).ok()?;
        &unpacked[..]
    } else {
        bytes
    };
    if bytes.len() as u64 > LARGEST_SVG {
        return None;
    }
    let mut options = usvg::Options::default();
    // It can have a prefix, as in `<svg:text>`.
    if [&b"<text"[..], b":text"].iter().any(|t| memchr::memmem::find(bytes, t).is_some()) {
        options.fontdb = FONTS.clone();
    }
    // Files that it names are not opened. A picture has no business reading others.
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let tree = usvg::Tree::from_data(bytes, &options).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    // It has no pixels of its own, so give it enough to look sharp.
    let scale = most.min(1600) as f32 / w.max(h);
    let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
    let mut out = tiny_skia::Pixmap::new(pw.max(1), ph.max(1))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut out.as_mut());
    let size = [out.width() as usize, out.height() as usize];
    let pixels = Pixels { size, rgba: out.take() };
    Some(Decoded { pixels, full: [w.round() as u32, h.round() as u32] })
}

/// Photoshop keeps the finished picture at the end of the file, behind all the layers.
fn psd(b: &[u8], most: u32) -> Option<Decoded> {
    let be16 = |at: usize| Some(usize::from(u16::from_be_bytes(*b.get(at..)?.first_chunk()?)));
    let be32 = |at: usize| Some(u32::from_be_bytes(*b.get(at..)?.first_chunk()?) as usize);
    if !b.starts_with(b"8BPS") {
        return None;
    }
    let big = be16(4)? == 2;
    let (channels, h, w) = (be16(12)?, be32(14)?, be32(18)?);
    let (depth, mode) = (be16(22)?, be16(24)?);
    const LARGEST: usize = 30_000;
    if depth != 8 || !(1..=56).contains(&channels) || w == 0 || h == 0 || w > LARGEST || h > LARGEST
    {
        return None;
    }
    let mut at = 26;
    at += 4 + be32(at)?; // Colours
    at += 4 + be32(at)?; // Resources
    at += if big {
        8 + usize::try_from(u64::from_be_bytes(*b.get(at..)?.first_chunk()?)).ok()?
    } else {
        4 + be32(at)?
    };
    let packed = be16(at)?;
    at += 2;
    let used = channels.min(4);
    let plane = w * h;
    // A few bytes can claim to be gigabytes. Packed, one byte stands for 64 at most, and what is
    // really this large is left to the small picture that Windows may have.
    const MOST: usize = 120_000_000;
    if plane > MOST || plane * used > (b.len() - at.min(b.len())).saturating_mul(64) {
        return None;
    }
    let mut planes = vec![0u8; plane * used];
    match packed {
        0 => planes.copy_from_slice(b.get(at..at + plane * used)?),
        1 => {
            let wide = if big { 4 } else { 2 };
            let mut data = at + channels * h * wide;
            for (row, out) in planes.chunks_exact_mut(w).enumerate() {
                let length = if big { be32(at + row * 4)? } else { be16(at + row * 2)? };
                unpack_bits(b.get(data..data + length)?, out);
                data += length;
            }
        }
        _ => return None,
    }
    let get = |c: usize, i: usize| planes[c * plane + i];
    let mut rgba = Vec::with_capacity(plane * 4);
    for i in 0..plane {
        rgba.extend(match (mode, used) {
            (1, n) => [get(0, i), get(0, i), get(0, i), if n > 1 { get(1, i) } else { 255 }],
            (3, 4) => [get(0, i), get(1, i), get(2, i), get(3, i)],
            (3, 3) => [get(0, i), get(1, i), get(2, i), 255],
            // Ink, stored upside down.
            (4, 4) => {
                let k = u32::from(get(3, i));
                let ink = |c| (u32::from(get(c, i)) * k / 255) as u8;
                [ink(0), ink(1), ink(2), 255]
            }
            _ => return None,
        });
    }
    let picture = image::RgbaImage::from_raw(w as u32, h as u32, rgba)?;
    Some(shrink(picture.into(), most))
}

fn unpack_bits(mut from: &[u8], to: &mut [u8]) {
    let mut at = 0;
    while let Some((&n, rest)) = from.split_first() {
        from = rest;
        let left = to.len() - at;
        match n as i8 {
            -128 => {}
            n if n >= 0 => {
                let count = (n as usize + 1).min(from.len()).min(left);
                to[at..at + count].copy_from_slice(&from[..count]);
                from = &from[count..];
                at += count;
            }
            n => {
                let Some((&value, rest)) = from.split_first() else { return };
                from = rest;
                let count = (1 - isize::from(n)) as usize;
                let count = count.min(left);
                to[at..at + count].fill(value);
                at += count;
            }
        }
    }
}

/// Written with the picture's own colours, for the clipboard.
pub fn png(p: &Pixels) -> Option<Vec<u8>> {
    let mut rgba = p.rgba.clone();
    for q in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(q[3]);
        if a > 0 && a < 255 {
            q[..3].iter_mut().for_each(|c| *c = (u32::from(*c) * 255 / a).min(255) as u8);
        }
    }
    let picture = image::RgbaImage::from_raw(p.size[0] as u32, p.size[1] as u32, rgba)?;
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;
    use image::{Frame, Rgba, RgbaImage};

    fn first(p: &Pixels) -> [u8; 4] {
        *p.rgba.first_chunk().unwrap()
    }

    #[test]
    fn formats_windows_does_not_know() {
        let s = Scratch::new("hand");
        let picture = RgbaImage::from_pixel(8, 4, Rgba([200, 100, 0, 255]));
        for ending in ["tga", "qoi"] {
            let path = s.path().join(format!("a.{ending}"));
            picture.save(&path).unwrap();
            let d = decode(&path, ending, 100).unwrap();
            assert_eq!((d.pixels.size, first(&d.pixels)), ([8, 4], [200, 100, 0, 255]), "{ending}");
        }
        let svg = s.file("a.svg", b"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'><rect width='20' height='10' fill='#0f0'/></svg>");
        let d = decode(&svg, "svg", 400).unwrap();
        assert_eq!(
            (d.pixels.size, d.full, first(&d.pixels)),
            ([400, 200], [20, 10], [0, 255, 0, 255])
        );
    }

    #[test]
    fn photoshop_files_show_their_result() {
        let mut b = b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x02\0\0\0\x04\0\x08\0\x03".to_vec();
        b.extend([0; 12]); // Three empty sections.
        b.extend([0, 1]);
        // Red: one repeated run. Green: written out. Blue: nothing.
        let rows: [&[u8]; 6] =
            [&[253, 255], &[253, 255], &[3, 9, 9, 9, 9], &[3, 9, 9, 9, 9], &[253, 0], &[253, 0]];
        rows.iter().for_each(|r| b.extend((r.len() as u16).to_be_bytes()));
        rows.iter().for_each(|r| b.extend(*r));
        let d = psd(&b, 100).unwrap();
        assert_eq!((d.pixels.size, first(&d.pixels)), ([4, 2], [255, 9, 0, 255]));
        for end in 0..b.len() {
            let _ = psd(&b[..end], 100);
        }
        // Says that it is 10,000 pixels wide and high, and holds next to nothing.
        let mut lie = b.clone();
        lie[14..22].copy_from_slice(&[0, 0, 0x27, 0x10, 0, 0, 0x27, 0x10]);
        lie.resize(lie.len() + 60_000, 0);
        assert_eq!(psd(&lie, 100), None);
    }

    #[test]
    fn only_moving_pictures_move() {
        let s = Scratch::new("gif");
        let path = s.path().join("a.gif");
        let frame = |c| Frame::new(RgbaImage::from_pixel(4, 4, Rgba([c, 0, 0, 255])));
        let write = |frames: Vec<Frame>| {
            let file = std::fs::File::create(&path).unwrap();
            image::codecs::gif::GifEncoder::new(file).encode_frames(frames).unwrap();
        };
        write(vec![frame(255), frame(0)]);
        let (frames, full) = moving(&path, "gif").unwrap();
        assert_eq!((frames.len(), full, frames[0].1), (2, [4, 4], Duration::from_millis(100)));
        let wide = |c| Frame::new(RgbaImage::from_pixel(2600, 40, Rgba([c, 0, 0, 255])));
        write(vec![wide(255), wide(0)]);
        let (frames, full) = moving(&path, "gif").unwrap();
        assert_eq!((frames[0].0.size, full), ([1280, 19], [2600, 40]));
        write(vec![frame(255)]);
        assert!(moving(&path, "gif").is_none());
        assert!(matches!(load(&path, "gif", 4096).unwrap().view, View::Picture(_)));
    }

    #[test]
    fn a_picture_survives_being_written() {
        let p = Pixels { size: [1, 1], rgba: vec![100, 0, 0, 128] };
        let back = image::load_from_memory(&png(&p).unwrap()).unwrap().into_rgba8();
        assert_eq!(back.get_pixel(0, 0).0, [199, 0, 0, 128]);
    }

    /// Some programs write a prefix in front of everything.
    #[test]
    fn lettering_is_there_with_and_without_a_prefix() {
        for (p, x) in [("", "xmlns"), ("svg:", "xmlns:svg")] {
            let text = format!(
                "<{p}svg {x}='http://www.w3.org/2000/svg' width='60' height='30'><{p}text y='20' font-family='Arial'>WWW</{p}text></{p}svg>"
            );
            let picture = svg(text.as_bytes(), 60).unwrap();
            assert!(picture.pixels.rgba.as_chunks::<4>().0.iter().any(|c| c[3] > 0), "{p:?}");
        }
    }

    /// As large as a wall, in a few bytes.
    #[test]
    fn a_picture_costs_only_what_can_be_shown() {
        use std::io::Write;
        let s = Scratch::new("large");
        let gif = |side: u16| {
            let [low, high] = side.to_le_bytes();
            let mut b = b"GIF89a".to_vec();
            b.extend([low, high, low, high, 0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
            let frame = [0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0];
            b.extend([frame, frame].concat());
            b.push(0x3B);
            s.file("a.gif", &b)
        };
        assert_eq!(moving(&gif(100), "gif").unwrap().0.len(), 2);
        assert!(moving(&gif(6000), "gif").is_none(), "36 million pixels for each");

        let packed = |room: usize| {
            let head = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>";
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gz.write_all(head.as_bytes()).unwrap();
            gz.write_all(&vec![b' '; room]).unwrap();
            gz.write_all(b"<rect width='9' height='9'/></svg>").unwrap();
            gz.finish().unwrap()
        };
        assert!(svg(&packed(10), 9).is_some());
        assert!(svg(&packed(40 << 20), 9).is_none(), "40 MB of nothing");
    }
}
