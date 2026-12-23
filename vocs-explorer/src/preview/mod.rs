//! Turns a file into something to look at. Runs in the background and knows nothing about drawing.

pub mod archive;
pub mod code;
pub mod hex;
pub mod model;
pub mod office;
pub mod picture;
pub mod rich;
pub mod table;
pub mod text;
pub mod xls;

use crate::model::entry::{Entry, Kind};
use crate::model::format::{bytes, clock, count, many};
use crate::sys::media::Player;
use crate::sys::pdf::Pdf;
use crate::sys::thumbs::{self, Want};
use crate::sys::wic::Pixels;
use crate::sys::{com::Com, long, open, props, version};
use rich::Block;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use table::Sheet;
use text::Text;

pub enum View {
    Text(Text),
    Rich(Vec<Block>),
    Tables(Vec<Sheet>),
    Picture(Arc<Pixels>),
    /// Frames, and how long each stays.
    Moving(Vec<(Arc<Pixels>, Duration)>),
    Pdf(Pdf),
    Media(Player, Option<Arc<Pixels>>),
    Archive(Vec<archive::Item>),
    Model(model::Mesh),
    Font(Arc<Vec<u8>>, u32),
    Hex(hex::Hex),
    /// A large icon or cover, with the facts below.
    Card(Option<Arc<Pixels>>, String),
    /// Goes to another file, which is shown instead.
    Link(PathBuf),
    Folder,
}

pub struct Loaded {
    pub view: View,
    /// What the file really says, for those that are shown in another form.
    pub source: Option<Text>,
    pub facts: Vec<(&'static str, String)>,
}

impl Loaded {
    fn new(view: View) -> Self {
        Self { view, source: None, facts: Vec::new() }
    }

    fn with(view: View, facts: Vec<(&'static str, String)>) -> Self {
        Self { view, source: None, facts }
    }

    fn source(mut self, text: Text) -> Self {
        self.source = Some(text);
        self
    }
}

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// All elements of an XML file at once. A packed one of a few kilobytes can hold millions of them,
/// and each takes up far more room than its few letters.
fn elements(text: &str) -> Option<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions { nodes_limit: 2_000_000, ..Default::default() };
    roxmltree::Document::parse_with_options(text, options).ok()
}

/// Large pictures are shown this wide or high at most. That is enough to zoom in twice.
pub const SHARP: u32 = 4096;

/// What a preview has to fit.
#[derive(Clone, Copy, Debug)]
pub struct How {
    pub volume: f32,
    /// As many pixels wide and high as the graphics card takes, and no more than `SHARP`.
    pub most: u32,
}

/// Always comes back with something to show, whatever is in the file.
pub fn load(path: &Path, entry: &Entry, how: How, wake: &Wake) -> Loaded {
    if entry.is_folder() {
        if entry.is_offline() {
            return Loaded::new(View::Card(
                None,
                "Cloud folder. Open it to list its contents.".into(),
            ));
        }
        return Loaded::new(View::Folder);
    }
    if entry.is_offline() {
        // Looking must not start a download.
        let _com = Com::shell();
        let known = thumbs::load(path, 512, Want::Known).map(Arc::new);
        return Loaded::new(View::Card(known, "Only in the cloud. Open it to download it.".into()));
    }
    special(path, entry, how, wake).unwrap_or_else(|| general(path, entry))
}

fn special(path: &Path, entry: &Entry, how: How, wake: &Wake) -> Option<Loaded> {
    let ending = entry.extension().to_ascii_lowercase();
    if entry.size == 0 {
        return Some(Loaded::new(View::Card(None, "This file is empty.".into())));
    }
    match entry.kind {
        Kind::Picture => picture::load(path, &ending, how.most),
        Kind::Video | Kind::Audio => {
            let w = wake.clone();
            let player = Player::open(path, how.volume, move || w()).ok()?;
            let begin = std::time::Instant::now();
            while !player.is_ready() && player.error().is_none() {
                if begin.elapsed() > Duration::from_secs(15) {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            let cover = (!player.has_video())
                .then(|| {
                    let _com = Com::shell();
                    thumbs::load(path, 512, Want::Contents).map(Arc::new)
                })
                .flatten();
            let mut facts = Vec::new();
            if player.error().is_none() || player.duration() > 0.0 {
                facts.push(("Length", clock(player.duration())));
                if player.has_video() {
                    let [w, h] = player.size();
                    facts.push(("Size", format!("{w} × {h}")));
                }
            }
            facts.extend(props::media(path));
            Some(Loaded::with(View::Media(player, cover), facts))
        }
        Kind::Pdf => {
            let w = wake.clone();
            match Pdf::open(path, move || w()) {
                Ok(pdf) => {
                    let mut facts = vec![("Pages", count(pdf.pages.len() as u64))];
                    facts.extend(props::paper(path));
                    Some(Loaded::with(View::Pdf(pdf), facts))
                }
                Err(why) => Some(Loaded::new(View::Card(None, why))),
            }
        }
        Kind::Document | Kind::Slides => office::load(path, &ending),
        Kind::Sheet => {
            let sheets = match ending.as_str() {
                "csv" | "tsv" => return csv(path, &ending),
                _ => table::workbook(path, &ending)?,
            };
            let facts = vec![("Sheets", count(sheets.len() as u64))];
            Some(Loaded::with(View::Tables(sheets), facts))
        }
        Kind::Archive => archive::load(path, &ending),
        Kind::Model => {
            let Some(mesh) = model::load(path, &ending) else {
                return (ending == "3mf").then(|| {
                    Loaded::new(View::Card(
                        None,
                        "This 3MF build is incomplete or uses unsupported features.".into(),
                    ))
                });
            };
            let [w, d, h] = mesh.extent();
            let facts = vec![
                ("Triangles", count(mesh.triangles.len() as u64)),
                ("Extent", format!("{} × {} × {}", trim(w), trim(d), trim(h))),
            ];
            Some(Loaded::with(View::Model(mesh), facts))
        }
        Kind::Font => font(path),
        Kind::Program => {
            let _com = Com::shell();
            let icon = thumbs::load(path, 256, Want::Icon).map(Arc::new);
            let mut facts = version::read(path);
            facts.extend(program(path));
            Some(Loaded::with(View::Card(icon, String::new()), facts))
        }
        Kind::Shortcut => {
            if ending == "url" {
                let text = std::fs::read_to_string(path).ok()?;
                let url = text.lines().find_map(|l| l.strip_prefix("URL="))?.to_owned();
                return Some(Loaded::with(View::Card(None, String::new()), vec![("Goes to", url)]));
            }
            let target = open::target(path)?;
            let goes = ("Goes to", target.display().to_string());
            // Show what is behind it, but do not follow one shortcut after another.
            // Nor onto the network, where only asking tells the other side who is looking.
            let near = !target.to_string_lossy().starts_with(r"\\");
            let behind = near
                .then(|| crate::sys::list::one(&target))
                .flatten()
                .filter(|e| !e.is_folder() && e.kind != Kind::Shortcut)
                .map(|e| load(&target, &e, how, wake));
            Some(match behind {
                Some(mut l) => {
                    l.facts.insert(0, goes);
                    l
                }
                None => Loaded::with(View::Link(target), vec![goes]),
            })
        }
        Kind::Data => match ending.as_str() {
            "parquet" => {
                let (sheet, facts) = table::parquet(path)?;
                Some(Loaded::with(View::Tables(vec![sheet]), facts))
            }
            "sqlite" | "sqlite3" | "db" | "db3" => {
                let Some(sheets) = table::database(path) else {
                    return Some(Loaded::new(View::Card(None, "Database busy, empty or unreadable. Close any writer and refresh for a consistent preview.".into())));
                };
                let facts = vec![("Tables", count(sheets.len() as u64))];
                Some(Loaded::with(View::Tables(sheets), facts))
            }
            "npy" => {
                let (sheet, facts) = table::numpy(path)?;
                Some(Loaded::with(View::Tables(vec![sheet]), facts))
            }
            "npz" => archive::load(path, "zip"),
            "safetensors" => {
                let mut file = std::fs::File::open(long(path)).ok()?;
                let mut length = [0; 8];
                file.read_exact(&mut length).ok()?;
                let mut head =
                    vec![0; usize::try_from(u64::from_le_bytes(length)).ok()?.min(text::MOST)];
                file.read_exact(&mut head).ok()?;
                Some(Loaded::new(View::Text(pretty(std::str::from_utf8(&head).ok()?)?)))
            }
            _ => None,
        },
        _ => None,
    }
}

fn trim(v: f32) -> f32 {
    if v.abs() >= 10.0 { (v * 10.0).round() / 10.0 } else { (v * 1000.0).round() / 1000.0 }
}

/// Text if it can be read, else whatever picture Windows has of it, else the bytes.
fn general(path: &Path, entry: &Entry) -> Loaded {
    if let Some((text, cut)) = read_text(path) {
        return written(path, entry, text, cut);
    }
    if entry.kind != Kind::Other {
        let _com = Com::shell();
        if let Some(p) = thumbs::load(path, 1024, Want::Contents) {
            return Loaded::new(View::Card(Some(Arc::new(p)), String::new()));
        }
    }
    match hex::Hex::open(path) {
        Ok(hex) => Loaded::new(View::Hex(hex)),
        Err(e) => Loaded::new(View::Card(None, crate::sys::ops::reason(&e))),
    }
}

fn written(path: &Path, entry: &Entry, text: Text, cut: bool) -> Loaded {
    let words = |t: &Text| many(t.text.split_whitespace().count() as u64, "word", "words");
    let mut facts = vec![("Lines", count(text.lines.len() as u64))];
    if text.encoding != "UTF-8" {
        facts.push(("Encoding", text.encoding.into()));
    }
    if cut {
        facts.push(("Shown", format!("the first {}", bytes(text::MOST as u64))));
        return Loaded::with(View::Text(text), facts);
    }
    let folder = path.parent();
    match entry.extension().to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdx" => {
            facts.push(("Length", words(&text)));
            Loaded::with(View::Rich(rich::markdown(&text.text, folder)), facts).source(text)
        }
        "ipynb" => match rich::notebook(&text.text) {
            Some(blocks) => Loaded::new(View::Rich(blocks)).source(text),
            None => Loaded::with(View::Text(text), facts),
        },
        "html" | "htm" | "xhtml" => {
            let blocks = rich::html(&text.text, folder);
            // Pages that are put together by scripts have no text of their own.
            if rich::words(&blocks).trim().is_empty() {
                Loaded::with(View::Text(text), facts)
            } else {
                Loaded::with(View::Rich(blocks), facts).source(text)
            }
        }
        // Written for programs, in one endless line.
        "json" | "geojson" | "har" if text.lines.len() < 4 && text.text.len() > 80 => {
            match pretty(&text.text) {
                Some(formatted) => Loaded::with(View::Text(formatted), facts).source(text),
                None => Loaded::with(View::Text(text), facts),
            }
        }
        "log" | "txt" | "" => {
            facts.push(("Length", words(&text)));
            Loaded::with(View::Text(text), facts)
        }
        _ => {
            if let Some(l) = text.language {
                facts.push(("Language", l.name.into()));
            }
            Loaded::with(View::Text(text), facts)
        }
    }
}

fn pretty(json: &str) -> Option<Text> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    Some(Text::new(serde_json::to_string_pretty(&value).ok()?, "json"))
}

/// `None` if it is not text. The flag tells that there is more.
pub fn read_text(path: &Path) -> Option<(Text, bool)> {
    let mut file = std::fs::File::open(long(path)).ok()?;
    let mut bytes = vec![0; 8192];
    let head = fill(&mut file, &mut bytes).ok()?;
    bytes.truncate(head);
    if !text::is_text(&bytes) {
        return None;
    }
    let left = (text::MOST - bytes.len()) as u64;
    file.by_ref().take(left).read_to_end(&mut bytes).ok()?;
    let cut = bytes.len() == text::MOST && file.read(&mut [0]).is_ok_and(|n| n > 0);
    let (text, encoding) = text::decode(&bytes);
    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let ending = match crate::model::entry::extension(&name) {
        // `Dockerfile` and `Makefile` have no ending. The whole name says it.
        "" => &*name,
        ending => ending,
    };
    let mut text = Text::new(text, ending);
    text.encoding = encoding;
    text.cut = cut;
    Some((text, cut))
}

fn fill(from: &mut impl Read, to: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < to.len() {
        match from.read(&mut to[n..])? {
            0 => break,
            more => n += more,
        }
    }
    Ok(n)
}

fn csv(path: &Path, ending: &str) -> Option<Loaded> {
    let (text, cut) = read_text(path)?;
    let mut sheet = table::csv(&text.text, (ending == "tsv").then_some('\t'))?;
    if cut {
        sheet.total = None;
    }
    let mut facts = vec![
        (
            "Rows",
            match (sheet.total, cut) {
                (_, true) => format!("First {}", count(sheet.rows.len() as u64)),
                (Some(total), false) => count(total),
                (None, false) => count(sheet.rows.len() as u64),
            },
        ),
        ("Columns", count(sheet.columns.len() as u64)),
    ];
    if cut {
        facts.push(("Read", format!("the first {}", bytes(text::MOST as u64))));
    }
    Some(Loaded::with(View::Tables(vec![sheet]), facts).source(text))
}

fn font(path: &Path) -> Option<Loaded> {
    use skrifa::string::StringId;
    use skrifa::{FontRef, MetadataProvider};
    const LARGEST: u64 = 100 << 20;
    if std::fs::metadata(long(path)).ok()?.len() > LARGEST {
        return None;
    }
    let data = std::fs::read(long(path)).ok()?;
    let mut facts = Vec::new();
    {
        // Fails for the packed forms used on the web.
        let font = FontRef::from_index(&data, 0).ok()?;
        let mut text = |label, id| {
            if let Some(t) = font.localized_strings(id).english_or_first() {
                let t = t.to_string();
                if !t.trim().is_empty() {
                    facts.push((label, t));
                }
            }
        };
        text("Family", StringId::FAMILY_NAME);
        text("Style", StringId::SUBFAMILY_NAME);
        text("Version", StringId::VERSION_STRING);
        text("Designer", StringId::DESIGNER);
        facts.push(("Letters", count(font.charmap().mappings().count() as u64)));
        // egui stops the whole app if it cannot measure a font.
        let metrics = font
            .metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
        if metrics.units_per_em == 0 || font.charmap().mappings().next().is_none() {
            return None;
        }
    }
    Some(Loaded::with(View::Font(Arc::new(data), 0), facts))
}

/// For which processors a program was made, from its header.
fn program(path: &Path) -> Option<(&'static str, String)> {
    let mut head = vec![0; 4096];
    let n = fill(&mut std::fs::File::open(long(path)).ok()?, &mut head).ok()?;
    head.truncate(n);
    let at = u32::from_le_bytes(*head.get(0x3C..)?.first_chunk()?) as usize;
    let pe = head.get(at..)?;
    if !pe.starts_with(b"PE\0\0") {
        return None;
    }
    let machine = u16::from_le_bytes(*pe.get(4..)?.first_chunk()?);
    let made_for = match machine {
        0x8664 => "64 bit",
        0x014C => "32 bit",
        0xAA64 => "ARM, 64 bit",
        _ => return None,
    };
    Some(("Made for", made_for.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::list;
    use crate::sys::testing::Scratch;

    fn look(path: &Path) -> Loaded {
        let wake: Wake = Arc::new(|| {});
        load(path, &list::one(path).unwrap(), How { volume: 0.0, most: SHARP }, &wake)
    }

    fn fact(l: &Loaded, name: &str) -> String {
        l.facts.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone()).unwrap_or_default()
    }

    #[test]
    fn every_file_shows_something() {
        let s = Scratch::new("any");
        let is = |name: &str, bytes: &[u8]| look(&s.file(name, bytes));
        assert!(matches!(is("a.txt", b"hello world").view, View::Text(_)));
        assert!(matches!(is("a.md", b"# hi").view, View::Rich(_)));
        assert!(is("a.md", b"# hi").source.is_some());
        assert!(matches!(is("a", &[0, 1, 2, 255]).view, View::Hex(_)));
        assert!(matches!(is("empty.pdf", b"").view, View::Card(None, _)));
        // Whatever it calls itself, it is shown as what it is.
        for ending in [
            "jpg",
            "psd",
            "svg",
            "docx",
            "pptx",
            "xlsx",
            "epub",
            "odt",
            "zip",
            "7z",
            "stl",
            "obj",
            "3mf",
            "glb",
            "ply",
            "ttf",
            "exe",
            "lnk",
            "url",
            "parquet",
            "db",
            "npy",
            "gif",
            "gz",
            "safetensors",
            "rtf",
            "eml",
        ] {
            let name = format!("lies.{ending}");
            let view = is(&name, b"\0\x01\x02 not what it says \0\xff\xfe").view;
            assert!(matches!(view, View::Hex(_) | View::Card(..)), "{name}");
        }
    }

    #[test]
    fn cloud_directory_does_not_start_measurement() {
        let entry = Entry::new("cloud", crate::model::entry::FOLDER | 0x0040_0000);
        let wake: Wake = Arc::new(|| {});
        let loaded = load(Path::new("absent"), &entry, How { volume: 0., most: 128 }, &wake);
        assert!(matches!(loaded.view, View::Card(None, _)));
    }

    #[test]
    fn json_in_one_line_is_unfolded_in_its_own_order() {
        let s = Scratch::new("json");
        let long = format!("{{\"z\":1,\"a\":[\"{}\"]}}", "x".repeat(90));
        let l = look(&s.file("a.json", long.as_bytes()));
        let View::Text(t) = &l.view else { panic!() };
        assert_eq!((t.line(1), t.line(2)), ("  \"z\": 1,", "  \"a\": ["));
        assert_eq!(l.source.unwrap().lines.len(), 1);
    }

    #[test]
    fn programs_and_fonts_introduce_themselves() {
        let l = look(Path::new(r"C:\Windows\explorer.exe"));
        assert!(matches!(l.view, View::Card(Some(_), _)));
        assert_eq!(
            (fact(&l, "Company").as_str(), fact(&l, "Made for").as_str()),
            ("Microsoft Corporation", "64 bit")
        );
        let l = look(Path::new(r"C:\Windows\Fonts\arial.ttf"));
        assert!(matches!(l.view, View::Font(..)));
        assert_eq!(fact(&l, "Family"), "Arial");
    }

    #[test]
    fn shortcuts_show_what_is_behind_them() {
        use crate::sys::Wide;
        use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        use windows::core::Interface;
        let s = Scratch::new("link");
        let make = |name: &str, target: &Path| {
            let link = s.path().join(name);
            let _com = Com::shell();
            unsafe {
                let shell: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                shell.SetPath(Wide::new(target).as_pcwstr()).unwrap();
                let file: IPersistFile = shell.cast().unwrap();
                file.Save(Wide::new(&link).as_pcwstr(), true).unwrap();
            }
            link
        };
        let text = s.file("behind.txt", b"hello");
        let l = look(&make("a.lnk", &text));
        assert!(matches!(l.view, View::Text(_)));
        assert!(fact(&l, "Goes to").ends_with("behind.txt"));
        let l = look(&make("b.lnk", s.path()));
        assert!(matches!(l.view, View::Link(_)), "a folder is only named");
        let l = look(&s.file("c.url", b"[InternetShortcut]\r\nURL=https://example.com/x\r\n"));
        assert_eq!(fact(&l, "Goes to"), "https://example.com/x");
    }

    #[test]
    fn long_files_are_cut() {
        let s = Scratch::new("long");
        let l = look(&s.file("a.log", &b"0123456789abcde\n".repeat((text::MOST >> 4) + 10)));
        let View::Text(t) = &l.view else { panic!() };
        assert!(t.cut && t.text.len() == text::MOST && fact(&l, "Shown").contains("8.00 MB"));
    }

    #[test]
    fn sound_and_paper_say_how_long_they_are() {
        let s = Scratch::new("length");
        let l = look(&s.file("a.wav", &crate::sys::media::tests::tone()));
        assert!(matches!(l.view, View::Media(..)));
        assert_eq!(fact(&l, "Length"), "0:00");
        let l = look(&s.file("a.pdf", &crate::sys::pdf::tests::sample()));
        assert_eq!(fact(&l, "Pages"), "2");
    }
}
