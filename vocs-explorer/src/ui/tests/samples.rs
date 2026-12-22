//! Made-up files of every kind.

use super::*;
use crate::sys::places::{Drive, Known};
use image::{Rgb, RgbImage, Rgba, RgbaImage};
use std::io::Write;

pub fn side() -> Side {
    let known = [
        (Known::Home, "sam"),
        (Known::Desktop, "Desktop"),
        (Known::Downloads, "Downloads"),
        (Known::Documents, "Documents"),
        (Known::Pictures, "Pictures"),
        (Known::Videos, "Videos"),
        (Known::Music, "Music"),
    ];
    let known = known.map(|(k, n)| (k, PathBuf::from(format!(r"C:\Users\sam\{n}")))).into();
    let drive = |root: &str, label: &str, total: u64, free: u64| Drive {
        root: root.into(),
        label: label.into(),
        total: total << 30,
        free: free << 30,
    };
    Side::given(
        known,
        vec![
            drive(r"C:\", "Windows", 930, 311),
            drive(r"D:\", "Work", 1862, 122),
            drive(r"E:\", "Backup", 3725, 96),
        ],
    )
}

/// A landscape that looks a little different for every number.
pub fn landscape(n: u32, w: u32, h: u32) -> RgbImage {
    let hue = n as f32 * 0.9;
    let tint = |base: f32, by: f32| (base + by * (hue + base).sin()).clamp(0.0, 255.0);
    RgbImage::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let hill = |f: f32, a: f32, at: f32| {
            at + a * (u * f + hue).sin() + a * 0.4 * (u * f * 2.7 + hue * 2.0).cos()
        };
        let sun = ((u - 0.7).powi(2) * 2.2 + (v - 0.28).powi(2)).sqrt();
        let base = if v > hill(5.0, 0.05, 0.78) {
            [tint(28.0, 10.0), tint(52.0, 14.0), tint(58.0, 12.0)]
        } else if v > hill(7.0, 0.07, 0.6) {
            [tint(58.0, 20.0), tint(88.0, 24.0), tint(110.0, 24.0)]
        } else if sun < 0.07 {
            [255.0, 236.0, 200.0]
        } else {
            let glow = (1.0 - sun).max(0.0) * 70.0;
            [
                tint(150.0, 60.0) * (0.55 + v) + glow,
                tint(120.0, 40.0) * (0.6 + v * 0.8) + glow * 0.6,
                tint(160.0, 40.0),
            ]
        };
        Rgb(base.map(|c| c.clamp(0.0, 255.0) as u8))
    })
}

fn write(path: PathBuf, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// A twisted vase, so that light and shadow can be seen.
fn vase() -> Vec<u8> {
    const AROUND: usize = 72;
    const UP: usize = 60;
    let at = |i: usize, j: usize| {
        let (t, a) = (j as f32 / UP as f32, i as f32 / AROUND as f32 * std::f32::consts::TAU);
        let r = 18.0 + 9.0 * (t * 4.2).sin() + 1.6 * (a * 9.0 + t * 5.0).sin();
        [r * a.cos(), r * a.sin(), t * 70.0]
    };
    let mut triangles: Vec<[[f32; 3]; 3]> = Vec::new();
    for j in 0..UP {
        for i in 0..AROUND {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            triangles.extend([[a, b, c], [a, c, d]]);
        }
    }
    let mut out = vec![0; 80];
    out.extend((triangles.len() as u32).to_le_bytes());
    for t in triangles {
        out.extend([0; 12]);
        t.iter().flatten().for_each(|c| out.extend(c.to_le_bytes()));
        out.extend([0, 0]);
    }
    out
}

const README: &str = "# Harbour\n\nA small tool that watches **tides** and tells you when to leave.\n\n\
## How it works\n\n1. Reads the table for your port\n2. Works out the next *high water*\n3. Sends a note an hour before\n\n\
```rust\nfn next_tide(table: &[Tide], now: Time) -> Option<&Tide> {\n    // The first one that is still to come.\n    table.iter().find(|t| t.at > now)\n}\n```\n\n\
| Port | High water | Metres |\n|---|---|---|\n| Dover | 11:42 | 6.4 |\n| Calais | 12:05 | 7.1 |\n\n\
> Never trust a table without looking at the sea.\n\n- [x] Read tables\n- [ ] Warn about storms\n\nSee `docs/ports.csv` or [the project page](https://example.com).\n";

const CODE: &str = "//! Tides, from a table to a note.\n\nuse std::time::{Duration, SystemTime};\n\n\
/// One high or low water.\n#[derive(Clone, Debug)]\npub struct Tide {\n    pub at: SystemTime,\n    pub metres: f32,\n}\n\n\
const EARLY: Duration = Duration::from_secs(3600);\n\nimpl Tide {\n    pub fn is_high(&self) -> bool {\n        self.metres > 4.5\n    }\n\n\
    /// When to tell people, or `None` if it is too late.\n    pub fn warn_at(&self, now: SystemTime) -> Option<SystemTime> {\n        let at = self.at - EARLY;\n        (at > now).then_some(at)\n    }\n}\n\n\
pub fn describe(tides: &[Tide]) -> String {\n    let high = tides.iter().filter(|t| t.is_high()).count();\n    format!(\"{high} high waters, {} low\", tides.len() - high)\n}\n";

pub fn fill(root: &Path) {
    let at = |name: &str| root.join(name);
    write(at("notes.md"), README.as_bytes());
    write(at(r"src\tide.rs"), CODE.as_bytes());
    write(at("tide.rs"), CODE.as_bytes());
    write(at(r"src\main.rs"), b"fn main() {\n    println!(\"tide\");\n}\n");
    write(at(r"src\ports\dover.rs"), b"pub const NAME: &str = \"Dover\";\n");
    let mut csv = "port,date,high water,metres,coefficient\n".to_owned();
    for i in 0..400 {
        let port = ["Dover", "Calais", "Ostend", "Brest"][i % 4];
        csv += &format!(
            "{port},2026-03-{:02},{:02}:{:02},{:.1},{}\n",
            i % 28 + 1,
            i % 24,
            i * 7 % 60,
            4.0 + (i % 37) as f32 / 10.0,
            40 + i % 70
        );
    }
    write(at("ports.csv"), csv.as_bytes());
    write(at("settings.json"), br#"{"port":"Dover","warn":{"minutes":60,"by":["mail","phone"]},"storms":false,"last":null,"tables":["2025","2026"]}"#);
    write(at("chart.pdf"), &crate::sys::pdf::tests::sample());
    write(at("horn.wav"), &crate::sys::media::tests::tone());
    write(at("vase.stl"), &vase());
    write(
        at("firmware.bin"),
        &(0..5000u32)
            .flat_map(|i| (i.wrapping_mul(2_654_435_761)).to_le_bytes())
            .collect::<Vec<u8>>(),
    );
    write(at(".hidden"), b"secret");
    let hidden = std::process::Command::new("attrib").arg("+h").arg(at(".hidden")).status();
    assert!(hidden.unwrap().success());
    landscape(3, 1600, 1000).save(at("harbour.jpg")).unwrap();
    for n in 0..14 {
        std::fs::create_dir_all(at("photos")).unwrap();
        let (w, h) = if n % 5 == 2 { (600, 800) } else { (900, 600) };
        landscape(n, w, h).save(root.join(format!(r"photos\coast {}.jpg", n + 1))).unwrap();
    }
    write(at("logo.svg"), br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><circle cx="100" cy="100" r="90" fill="#1c3654"/><path d="M20 120 Q60 80 100 120 T180 120" stroke="#4da3ff" stroke-width="14" fill="none"/></svg>"##);
    let frame = |c: u8| {
        image::Frame::from_parts(
            RgbaImage::from_pixel(60, 60, Rgba([c, 90, 200, 255])),
            0,
            0,
            image::Delay::from_numer_denom_ms(100, 1),
        )
    };
    image::codecs::gif::GifEncoder::new(std::fs::File::create(at("wave.gif")).unwrap())
        .encode_frames((0..5).map(|i| frame(i * 50)))
        .unwrap();
    let mut zip = zip::ZipWriter::new(std::fs::File::create(at("tables.zip")).unwrap());
    for (name, size) in [
        ("2025/dover.csv", 48_000),
        ("2025/calais.csv", 51_000),
        ("2026/dover.csv", 47_000),
        ("read me.txt", 700),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&vec![b'x'; size]).unwrap();
    }
    zip.finish().unwrap();
    let mut doc = zip::ZipWriter::new(std::fs::File::create(at("letter.docx")).unwrap());
    doc.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
    doc.write_all(b"<w:document><w:p><w:pPr><w:pStyle w:val=\"Title\"/></w:pPr><w:r><w:t>To the harbour master</w:t></w:r></w:p><w:p><w:r><w:t>We would like to moor for two nights.</w:t></w:r></w:p></w:document>").unwrap();
    doc.finish().unwrap();
    if let Ok(font) = std::fs::read(r"C:\Windows\Fonts\georgia.ttf") {
        write(at("georgia.ttf"), &font);
    }
}
