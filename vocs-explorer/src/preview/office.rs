//! The text of documents: Word, PowerPoint, OpenDocument, e-books, RTF and mail. Not their layout.

use super::rich::{self, Block, Span, base64, entities, plain};
use super::table::{CELLS, LETTERS};
use super::{Loaded, View, picture};
use crate::model::format::{count, many};
use crate::sys::long;
use std::collections::{HashMap, HashSet};
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::Arc;

type Zip = zip::ZipArchive<BufReader<std::fs::File>>;

pub fn load(path: &Path, ending: &str) -> Option<Loaded> {
    let zipped =
        || zip::ZipArchive::new(BufReader::new(std::fs::File::open(long(path)).ok()?)).ok();
    let (blocks, mut facts) = match ending {
        "docx" | "docm" | "dotx" => (word(&mut zipped()?)?, Vec::new()),
        "pptx" | "pptm" | "ppsx" => {
            let (blocks, slides) = slides(&mut zipped()?)?;
            (blocks, vec![("Slides", count(slides as u64))])
        }
        "odt" | "odp" => (open_document(&mut zipped()?)?, Vec::new()),
        "epub" => (book(&mut zipped()?)?, Vec::new()),
        "rtf" => (rtf(&read(path)?)?, Vec::new()),
        "eml" => (mail(&read(path)?)?, Vec::new()),
        _ => return None,
    };
    if blocks.is_empty() {
        return Some(Loaded::new(View::Card(None, "There is no text in it.".into())));
    }
    let words = rich::words(&blocks).split_whitespace().count() as u64;
    facts.push(("Length", many(words, "word", "words")));
    Some(Loaded::with(View::Rich(blocks), facts))
}

fn read(path: &Path) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    std::fs::File::open(long(path)).ok()?.take(32 << 20).read_to_end(&mut out).ok()?;
    Some(out)
}

/// No part is read beyond this, however well it was packed.
const LARGEST: u64 = 64 << 20;

fn part(zip: &mut Zip, name: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    zip.by_name(name).ok()?.take(LARGEST).read_to_end(&mut out).ok()?;
    Some(out)
}

fn part_text(zip: &mut Zip, name: &str) -> Option<String> {
    Some(super::text::decode(&part(zip, name)?).0)
}

enum Xml<'a> {
    /// Name without its prefix, the rest of the tag, and whether it closes itself.
    Open(&'a str, &'a str, bool),
    Close(&'a str),
    Text(&'a str),
}

/// Goes through XML without checking it. Enough for files that programs wrote.
fn xml(text: &str, mut each: impl FnMut(Xml<'_>)) {
    let short = |name: &'_ str| name.rfind(':').map_or(0, |c| c + 1);
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        if open > 0 {
            each(Xml::Text(&rest[..open]));
        }
        let Some(close) = rest[open..].find('>').map(|c| open + c) else { return };
        let tag = &rest[open + 1..close];
        rest = &rest[close + 1..];
        if let Some(name) = tag.strip_prefix('/') {
            each(Xml::Close(&name[short(name)..]));
        } else if !tag.starts_with(['?', '!']) {
            let single = tag.ends_with('/');
            let tag = tag.trim_end_matches('/');
            let end = tag.find(|c: char| c.is_whitespace()).unwrap_or(tag.len());
            let name = &tag[..end];
            each(Xml::Open(&name[short(name)..], &tag[end..], single));
        }
    }
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut from = 0;
    loop {
        let at = from + tag[from..].find(name)?;
        from = at + name.len();
        let before = tag[..at].chars().next_back()?;
        if (before.is_whitespace() || before == ':')
            && let Some(value) = tag[from..].strip_prefix("=\"")
        {
            return value.split('"').next();
        }
    }
}

/// Which file each picture of a page is in.
fn relations(zip: &mut Zip, folder: &str, name: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Some(text) = part_text(zip, &format!("{folder}/_rels/{name}.rels")) {
        xml(&text, |x| {
            if let Xml::Open("Relationship", tag, _) = x
                && let (Some(id), Some(to)) = (attribute(tag, "Id"), attribute(tag, "Target"))
            {
                out.insert(id.to_owned(), resolve(folder, to));
            }
        });
    }
    out
}

/// `../media/a.png` seen from `ppt/slides`.
fn resolve(folder: &str, to: &str) -> String {
    if let Some(full) = to.strip_prefix('/') {
        return full.to_owned();
    }
    let mut parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    for p in to.split('/') {
        match p {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            p => parts.push(p),
        }
    }
    parts.join("/")
}

enum Piece {
    Block(Block),
    Picture(String),
}

fn with_pictures(
    zip: &mut Zip,
    pieces: Vec<Piece>,
    files: &HashMap<String, String>,
    left: &mut usize,
) -> Vec<Block> {
    pieces
        .into_iter()
        .filter_map(|p| match p {
            Piece::Block(b) => Some(b),
            Piece::Picture(id) => {
                *left = left.checked_sub(1)?;
                let bytes = part(zip, files.get(&id)?)?;
                Some(Block::Picture(Arc::new(picture::small_bytes(&bytes, 1400)?)))
            }
        })
        .collect()
}

/// Paragraphs in the way Microsoft writes them. Word and PowerPoint differ only in details.
fn paragraphs(text: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut now = Span::default();
    let mut reading = false;
    let (mut heading, mut item): (u8, Option<u8>) = (0, None);
    let mut title = false;
    let mut pictures = Vec::new();
    let mut tables: Vec<Vec<Vec<Vec<Span>>>> = Vec::new();
    xml(text, |x| match x {
        Xml::Open("p", _, false) => {
            heading = if title { 2 } else { 0 };
            item = None;
        }
        Xml::Open("pStyle", tag, _) => {
            let style = attribute(tag, "val").unwrap_or_default().to_lowercase();
            if let Some(n) = style.strip_prefix("heading") {
                heading = n.parse().unwrap_or(2).clamp(1, 6);
            } else if style == "title" {
                heading = 1;
            } else if style.starts_with("list") {
                item = item.or(Some(0));
            }
        }
        Xml::Open("ilvl", tag, _) => {
            item = Some(attribute(tag, "val").and_then(|v| v.parse().ok()).unwrap_or(0));
        }
        Xml::Open("pPr", tag, _) => {
            if let Some(level) = attribute(tag, "lvl") {
                item = level.parse().ok();
            }
        }
        Xml::Open("buChar" | "buAutoNum", ..) => item = item.or(Some(0)),
        // The kind of box on a slide.
        Xml::Open("ph", tag, _) => {
            title = matches!(attribute(tag, "type"), Some("title" | "ctrTitle"));
        }
        Xml::Close("sp") => title = false,
        Xml::Open("r", ..) => now = Span::default(),
        Xml::Open("b", tag, _) => now.bold = !matches!(attribute(tag, "val"), Some("0" | "false")),
        Xml::Open("i", tag, _) => {
            now.italic = !matches!(attribute(tag, "val"), Some("0" | "false"))
        }
        Xml::Open("strike", tag, _) => {
            now.strike = !matches!(attribute(tag, "val"), Some("0" | "false"))
        }
        Xml::Open("rPr", tag, _) => {
            now.bold |= attribute(tag, "b") == Some("1");
            now.italic |= attribute(tag, "i") == Some("1");
        }
        Xml::Open("t", _, single) => reading = !single,
        Xml::Close("t") => reading = false,
        Xml::Text(text) if reading => spans.push(Span { text: entities(text), ..now.clone() }),
        Xml::Open("tab", _, _) if !spans.is_empty() => {
            spans.push(Span { text: "    ".into(), ..Span::default() });
        }
        Xml::Open("br" | "cr", ..) => spans.push(Span { text: "\n".into(), ..Span::default() }),
        Xml::Open("blip", tag, _) => pictures.extend(attribute(tag, "embed").map(str::to_owned)),
        Xml::Open("tbl", ..) => tables.push(Vec::new()),
        Xml::Open("tr", ..) => {
            if let Some(t) = tables.last_mut() {
                t.push(Vec::new());
            }
        }
        Xml::Open("tc", ..) => {
            if let Some(row) = tables.last_mut().and_then(|t| t.last_mut()) {
                row.push(Vec::new());
            }
        }
        Xml::Close("tbl") => {
            if let Some(t) = tables.pop().filter(|t| !t.is_empty()) {
                out.push(Piece::Block(Block::Table(t)));
            }
        }
        Xml::Close("p") => {
            let mut done = std::mem::take(&mut spans);
            let empty = done.iter().all(|s| s.text.trim().is_empty());
            if let Some(cell) =
                tables.last_mut().and_then(|t| t.last_mut()).and_then(|r| r.last_mut())
            {
                if !cell.is_empty() && !empty {
                    cell.push(Span { text: "\n".into(), ..Span::default() });
                }
                cell.append(&mut done);
            } else if !empty {
                out.push(Piece::Block(match (heading, item) {
                    (1.., _) => Block::Heading(heading, done),
                    (_, Some(level)) => Block::Item(level, "•".into(), done),
                    _ => Block::Paragraph(done),
                }));
            }
            out.extend(pictures.drain(..).map(Piece::Picture));
        }
        // Slides have pictures outside of any paragraph.
        Xml::Close("pic") if spans.is_empty() => out.extend(pictures.drain(..).map(Piece::Picture)),
        _ => {}
    });
    out
}

fn word(zip: &mut Zip) -> Option<Vec<Block>> {
    let text = part_text(zip, "word/document.xml")?;
    let files = relations(zip, "word", "document.xml");
    Some(with_pictures(zip, paragraphs(&text), &files, &mut 40))
}

/// Slide part names persist when PowerPoint reorders the deck. Follow the presentation's
/// relationship IDs, preserving the actual part path for each slide's pictures.
fn slide_order(zip: &mut Zip) -> Option<Vec<String>> {
    let presentation = part_text(zip, "ppt/presentation.xml")?;
    let doc = super::elements(&presentation)?;
    let ids = doc.root_element().children().find(|n| n.has_tag_name("sldIdLst"))?;
    let targets = relations(zip, "ppt", "presentation.xml");
    let mut seen = HashSet::new();
    ids.children()
        .filter(|n| n.has_tag_name("sldId"))
        .map(|slide| {
            // The unqualified numeric id is distinct from r:id.
            let id = slide.attributes().find(|a| a.name() == "id" && a.namespace().is_some())?;
            let target = targets.get(id.value())?;
            zip.index_for_name(target)?;
            // No slide is in it twice, or a small file could go on for ever.
            seen.insert(target).then(|| target.clone())
        })
        .collect()
}

fn slides(zip: &mut Zip) -> Option<(Vec<Block>, usize)> {
    let order = slide_order(zip).unwrap_or_else(|| {
        // Legacy exports can omit presentation.xml or its relationships.
        let mut numbers: Vec<usize> = zip
            .file_names()
            .filter_map(|n| n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse().ok())
            .collect();
        numbers.sort_unstable();
        numbers.into_iter().map(|n| format!("ppt/slides/slide{n}.xml")).collect()
    });
    let mut out = Vec::new();
    let (mut left, mut size) = (60, 0);
    for (i, path) in order.iter().enumerate() {
        if size > LARGEST as usize {
            out.push(Block::Note("The slides go on from here.".into()));
            break;
        }
        let text = part_text(zip, path)?;
        size += text.len();
        let (folder, name) = path.rsplit_once('/')?;
        let files = relations(zip, folder, name);
        if i > 0 {
            out.push(Block::Rule);
        }
        out.push(Block::Note(format!("Slide {}", i + 1)));
        out.extend(with_pictures(zip, paragraphs(&text), &files, &mut left));
    }
    (!order.is_empty()).then_some((out, order.len()))
}

fn open_document(zip: &mut Zip) -> Option<Vec<Block>> {
    let text = part_text(zip, "content.xml")?;
    let mut out = Vec::new();
    let mut now = String::new();
    let (mut heading, mut lists, mut inside, mut slide) = (0u8, 0u8, 0, 0);
    let mut table: Option<Vec<Vec<Vec<Span>>>> = None;
    xml(&text, |x| match x {
        Xml::Open("h", tag, false) => {
            heading = attribute(tag, "outline-level").and_then(|l| l.parse().ok()).unwrap_or(1);
            inside += 1;
        }
        Xml::Open("p", _, false) => inside += 1,
        Xml::Open("page", ..) => {
            slide += 1;
            out.push(Block::Note(format!("Slide {slide}")));
        }
        Xml::Open("list", ..) => lists += 1,
        Xml::Close("list") => lists = lists.saturating_sub(1),
        Xml::Open("s", ..) => now.push(' '),
        Xml::Open("tab", ..) => now.push_str("    "),
        Xml::Open("line-break", ..) => now.push('\n'),
        Xml::Open("table", ..) => table = Some(Vec::new()),
        Xml::Open("table-row", ..) => {
            if let Some(t) = &mut table {
                t.push(Vec::new());
            }
        }
        Xml::Open("table-cell", ..) => {
            if let Some(row) = table.as_mut().and_then(|t| t.last_mut()) {
                row.push(Vec::new());
            }
        }
        Xml::Close("table") => out.extend(table.take().map(Block::Table)),
        Xml::Text(text) if inside > 0 => now.push_str(&entities(text)),
        Xml::Close("p" | "h") => {
            inside -= 1;
            let text = plain(std::mem::take(&mut now));
            let cell = table.as_mut().and_then(|t| t.last_mut()).and_then(|r| r.last_mut());
            if let Some(cell) = cell {
                cell.extend(text);
            } else if !text[0].text.trim().is_empty() {
                out.push(match () {
                    () if heading > 0 => Block::Heading(heading.min(6), text),
                    () if lists > 0 => Block::Item(lists - 1, "•".into(), text),
                    () => Block::Paragraph(text),
                });
            }
            heading = 0;
        }
        _ => {}
    });
    Some(out)
}

/// How often a cell or a row is there that says it is there many times. Only as often as anyone
/// would look at it, and as there is room for its text.
fn often(times: u32, long: usize, used: usize) -> u32 {
    times.min(1000).min((LETTERS.saturating_sub(used) / long.max(1)) as u32)
}

/// The sheets of an OpenDocument table.
pub fn tables(path: &Path) -> Option<Vec<super::table::Sheet>> {
    let mut zip =
        zip::ZipArchive::new(BufReader::new(std::fs::File::open(long(path)).ok()?)).ok()?;
    let text = part_text(&mut zip, "content.xml")?;
    let mut out = Vec::new();
    let mut name = String::new();
    let mut cells: Vec<(u32, u32, String)> = Vec::new();
    let mut line: Vec<(u32, String)> = Vec::new();
    // How long all texts are together, in the table and in the row.
    let (mut letters, mut long) = (0, 0);
    let (mut row, mut column, mut rows, mut times) = (0u32, 0u32, 1u32, 1u32);
    let mut now = String::new();
    let mut inside = false;
    let many =
        |tag: &str, name: &str| attribute(tag, name).and_then(|n| n.parse().ok()).unwrap_or(1);
    let put = |now: &mut String,
               line: &mut Vec<(u32, String)>,
               long: &mut usize,
               column: &mut u32,
               times: u32| {
        let text = std::mem::take(now);
        if !text.is_empty() && line.len() < 5000 {
            let often = often(times, text.len(), *long);
            *long += often as usize * text.len();
            line.extend((0..often).map(|i| (*column + i, text.clone())));
        }
        *column = column.saturating_add(times);
    };
    xml(&text, |x| match x {
        Xml::Open("table", tag, _) => {
            name = entities(attribute(tag, "name").unwrap_or_default());
            (row, cells, letters) = (0, Vec::new(), 0);
        }
        Xml::Open("table-row", tag, _) => {
            (rows, column, long) = (many(tag, "number-rows-repeated"), 0, 0);
            line.clear();
        }
        Xml::Open("table-cell" | "covered-table-cell", tag, single) => {
            times = many(tag, "number-columns-repeated");
            now.clear();
            inside = !single;
            if single {
                put(&mut now, &mut line, &mut long, &mut column, times);
            }
        }
        Xml::Close("table-cell" | "covered-table-cell") => {
            put(&mut now, &mut line, &mut long, &mut column, times);
            inside = false;
        }
        Xml::Open("p", ..) if inside && !now.is_empty() => now.push(' '),
        Xml::Text(text) if inside => now.push_str(entities(text).trim_matches(['\r', '\n'])),
        Xml::Close("table-row") => {
            for i in 0..often(rows, long, letters) {
                if cells.len() > CELLS {
                    break;
                }
                letters += long;
                cells.extend(line.iter().map(|(c, t)| (row.saturating_add(i), *c, t.clone())));
            }
            row = row.saturating_add(rows);
        }
        Xml::Close("table") => {
            if !super::table::has_room(&out) {
                return;
            }
            out.push(super::table::from_cells(
                std::mem::take(&mut name),
                std::mem::take(&mut cells),
            ));
        }
        _ => {}
    });
    (!out.is_empty()).then_some(out)
}

fn book(zip: &mut Zip) -> Option<Vec<Block>> {
    let mut package = None;
    xml(&part_text(zip, "META-INF/container.xml")?, |x| {
        if let Xml::Open("rootfile", tag, _) = x {
            package = package.take().or(attribute(tag, "full-path").map(str::to_owned));
        }
    });
    let package = package?;
    let folder = package.rsplit_once('/').map_or("", |(f, _)| f).to_owned();
    let (mut files, mut order) = (HashMap::new(), Vec::new());
    let mut cover = None;
    xml(&part_text(zip, &package)?, |x| match x {
        Xml::Open("item", tag, _) => {
            if let (Some(id), Some(to)) = (attribute(tag, "id"), attribute(tag, "href")) {
                if attribute(tag, "properties") == Some("cover-image") || id == "cover-image" {
                    cover = Some(to.to_owned());
                }
                files.insert(id.to_owned(), to.to_owned());
            }
        }
        Xml::Open("itemref", tag, _) => order.extend(attribute(tag, "idref").map(str::to_owned)),
        _ => {}
    });
    let mut out = Vec::new();
    if let Some(p) = cover
        .and_then(|c| part(zip, &resolve(&folder, &c)))
        .and_then(|b| picture::small_bytes(&b, 1000))
    {
        out.push(Block::Picture(Arc::new(p)));
    }
    let mut size = 0;
    for id in order {
        let Some(text) = files.get(&id).and_then(|f| part_text(zip, &resolve(&folder, f))) else {
            continue;
        };
        size += text.len();
        out.extend(rich::html(&text, None));
        if size > 3 << 20 {
            out.push(Block::Note("The book goes on from here.".into()));
            break;
        }
    }
    Some(out)
}

fn rtf(b: &[u8]) -> Option<Vec<Block>> {
    if !b.starts_with(b"{\\rtf") {
        return None;
    }
    let mut out = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut now = Span::default();
    // For every open brace: how things were, and whether this group is to be left out.
    let mut groups: Vec<(Span, bool)> = Vec::new();
    let mut skip = false;
    let mut i = 0;
    let push = |spans: &mut Vec<Span>, now: &Span, c: char| match spans.last_mut() {
        Some(s) if s.bold == now.bold && s.italic == now.italic => s.text.push(c),
        _ => spans.push(Span { text: c.into(), ..now.clone() }),
    };
    while i < b.len() {
        match b[i] {
            b'{' => {
                groups.push((now.clone(), skip));
                i += 1;
            }
            b'}' => {
                if let Some((was, skipped)) = groups.pop() {
                    now = was;
                    skip = skipped;
                }
                i += 1;
            }
            b'\\' => {
                i += 1;
                let start = i;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = &b[start..i];
                if word.is_empty() {
                    let c = b.get(i).copied().unwrap_or(b' ');
                    i += 1;
                    match c {
                        b'\'' => {
                            let hex = b.get(i..i + 2).and_then(|h| std::str::from_utf8(h).ok());
                            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok())
                                && !skip
                            {
                                let (text, _) = super::text::decode(&[v]);
                                text.chars().for_each(|c| push(&mut spans, &now, c));
                            }
                            i += 2;
                        }
                        b'*' => skip = true,
                        b'~' if !skip => push(&mut spans, &now, ' '),
                        b'\\' | b'{' | b'}' if !skip => push(&mut spans, &now, c as char),
                        _ => {}
                    }
                    continue;
                }
                let from = i;
                if b.get(i) == Some(&b'-') {
                    i += 1;
                }
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                let value: Option<i32> =
                    std::str::from_utf8(&b[from..i]).ok().and_then(|v| v.parse().ok());
                if b.get(i) == Some(&b' ') {
                    i += 1;
                }
                match word {
                    b"fonttbl" | b"colortbl" | b"stylesheet" | b"info" | b"pict" | b"header"
                    | b"footer" | b"object" | b"themedata" => skip = true,
                    _ if skip => {}
                    b"par" | b"sect" | b"page" | b"row" => {
                        let done = std::mem::take(&mut spans);
                        if done.iter().any(|s| !s.text.trim().is_empty()) {
                            out.push(Block::Paragraph(done));
                        }
                    }
                    b"line" => push(&mut spans, &now, '\n'),
                    b"tab" | b"cell" => "    ".chars().for_each(|c| push(&mut spans, &now, c)),
                    b"b" => now.bold = value != Some(0),
                    b"i" => now.italic = value != Some(0),
                    b"plain" | b"pard" => now = Span::default(),
                    b"u" => {
                        let c = value.and_then(|v| char::from_u32(v.rem_euclid(65536) as u32));
                        push(&mut spans, &now, c.unwrap_or('\u{FFFD}'));
                        // What follows is for programs that do not know this letter.
                        if b.get(i) == Some(&b'\\') && b.get(i + 1) == Some(&b'\'') {
                            i += 4;
                        } else {
                            i += 1;
                        }
                    }
                    b"bullet" => push(&mut spans, &now, '•'),
                    b"emdash" => push(&mut spans, &now, '—'),
                    b"endash" => push(&mut spans, &now, '–'),
                    b"rquote" => push(&mut spans, &now, '’'),
                    b"lquote" => push(&mut spans, &now, '‘'),
                    b"ldblquote" => push(&mut spans, &now, '“'),
                    b"rdblquote" => push(&mut spans, &now, '”'),
                    _ => {}
                }
            }
            b'\r' | b'\n' => i += 1,
            c => {
                if !skip {
                    push(&mut spans, &now, c as char);
                }
                i += 1;
            }
        }
    }
    if spans.iter().any(|s| !s.text.trim().is_empty()) {
        out.push(Block::Paragraph(spans));
    }
    Some(out)
}

fn mail(b: &[u8]) -> Option<Vec<Block>> {
    let text = super::text::decode(b).0.replace("\r\n", "\n");
    let (headers, body) = split_mail(&text)?;
    let get = |name: &str| headers.get(name).map(|v| encoded_words(v));
    let from = get("from")?;
    let mut out =
        vec![Block::Heading(2, plain(get("subject").unwrap_or_else(|| "(no subject)".into())))];
    let rows = [("From", Some(from)), ("To", get("to")), ("Date", get("date"))];
    let rows: Vec<Vec<Vec<Span>>> =
        rows.into_iter().filter_map(|(k, v)| Some(vec![plain(k), plain(v?)])).collect();
    out.push(Block::Table(rows));
    let mut parts = Vec::new();
    mail_parts(&headers, body, 0, &mut parts);
    let find = |kind: &str| parts.iter().find(|(k, ..)| k.starts_with(kind));
    if let Some((_, text, _)) = find("text/html") {
        out.extend(rich::html(text, None));
    } else if let Some((_, text, _)) = find("text/plain") {
        out.extend(
            text.split("\n\n")
                .filter(|p| !p.trim().is_empty())
                .map(|p| Block::Paragraph(plain(p.trim()))),
        );
    }
    let attached: Vec<&str> = parts.iter().filter_map(|(.., name)| name.as_deref()).collect();
    if !attached.is_empty() {
        out.push(Block::Note(format!("Attached: {}", attached.join(", "))));
    }
    Some(out)
}

type Headers = HashMap<String, String>;

fn split_mail(text: &str) -> Option<(Headers, &str)> {
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let mut out: Headers = HashMap::new();
    let mut last = String::new();
    for line in head.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(v) = out.get_mut(&last) {
                v.push(' ');
                v.push_str(line.trim());
            }
        } else if let Some((name, value)) = line.split_once(':') {
            last = name.to_ascii_lowercase();
            out.entry(last.clone()).or_insert_with(|| value.trim().to_owned());
        }
    }
    (!out.is_empty()).then_some((out, body))
}

/// The kind, the text and the file name of every part.
fn mail_parts(
    headers: &Headers,
    body: &str,
    depth: u8,
    out: &mut Vec<(String, String, Option<String>)>,
) {
    let kind = headers.get("content-type").map_or("text/plain", String::as_str);
    let option = |of: &str, name: &str| {
        let at = crate::model::query::find(of, &format!("{name}="))?;
        let v = &of[at + name.len() + 1..];
        let v = v.strip_prefix('"').map_or_else(|| v.split(';').next(), |v| v.split('"').next())?;
        Some(v.trim().to_owned())
    };
    if kind.to_ascii_lowercase().starts_with("multipart/") && depth < 6 {
        let Some(border) = option(kind, "boundary") else { return };
        for part in body.split(&format!("--{border}")).skip(1) {
            if part.starts_with("--") {
                break;
            }
            if let Some((h, b)) = split_mail(part.trim_start_matches('\n')) {
                mail_parts(&h, b, depth + 1, out);
            }
        }
        return;
    }
    let name = headers
        .get("content-disposition")
        .and_then(|d| option(d, "filename"))
        .or_else(|| option(kind, "name"))
        .map(|n| encoded_words(&n));
    let how = headers.get("content-transfer-encoding").map(|e| e.to_ascii_lowercase());
    let text = if !kind.to_ascii_lowercase().starts_with("text/") {
        String::new()
    } else {
        match how.as_deref() {
            Some("base64") => super::text::decode(&base64(body)).0,
            Some("quoted-printable") => super::text::decode(&quoted_printable(body)).0,
            _ => body.to_owned(),
        }
    };
    out.push((kind.to_ascii_lowercase(), text, name));
}

fn quoted_printable(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            if b.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// `=?utf-8?B?w7w=?=` in the lines at the top.
fn encoded_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("=?") {
        let mut parts = rest[at + 2..].splitn(4, '?');
        let word = (parts.next(), parts.next(), parts.next(), parts.next());
        let (Some(_), Some(how), Some(body), Some(after)) = word else { break };
        let Some(after) = after.strip_prefix('=') else { break };
        if !rest[..at].trim().is_empty() || out.is_empty() {
            out.push_str(&rest[..at]);
        }
        let bytes = if how.eq_ignore_ascii_case("b") {
            base64(body)
        } else {
            quoted_printable(&body.replace('_', " "))
        };
        out.push_str(&super::text::decode(&bytes).0);
        rest = after;
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;
    use std::io::Write;

    fn pack(s: &Scratch, name: &str, parts: &[(&str, &[u8])]) -> std::path::PathBuf {
        let path = s.path().join(name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, bytes) in parts {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    fn blocks(l: Loaded) -> Vec<Block> {
        let View::Rich(b) = l.view else { panic!("not text") };
        b
    }

    #[test]
    fn word_documents_keep_headings_lists_tables_and_pictures() {
        let s = Scratch::new("docx");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(3, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let body = br#"<w:document><w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Big &amp; bold</w:t></w:r></w:p>
            <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>one </w:t></w:r><w:r><w:t xml:space="preserve">two</w:t></w:r></w:p>
            <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/></w:numPr></w:pPr><w:r><w:t>point</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>
            <w:p><w:r><w:drawing><a:blip r:embed="rId7"/></w:drawing></w:r></w:p>
            </w:body></w:document>"#;
        let rels =
            br#"<Relationships><Relationship Id="rId7" Target="media/a.png"/></Relationships>"#;
        let path = pack(
            &s,
            "a.docx",
            &[
                ("word/document.xml", body),
                ("word/_rels/document.xml.rels", rels),
                ("word/media/a.png", png.get_ref()),
            ],
        );
        let b = blocks(load(&path, "docx").unwrap());
        assert_eq!(b[0], Block::Heading(1, plain("Big & bold")));
        let Block::Paragraph(p) = &b[1] else { panic!("{b:?}") };
        assert!(p[0].bold && !p[1].bold && p[1].text == "two");
        assert_eq!(b[2], Block::Item(1, "•".into(), plain("point")));
        assert!(matches!(&b[3], Block::Table(t) if t[0].len() == 2));
        assert!(matches!(&b[4], Block::Picture(p) if p.size == [3, 2]));
    }

    #[test]
    fn slides_are_in_order() {
        let s = Scratch::new("pptx");
        let slide = |t: &str| {
            format!(
                "<p:sld><p:sp><p:nvPr><p:ph type=\"title\"/></p:nvPr><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:sp>\
             <p:sp><a:p><a:pPr lvl=\"1\"/><a:r><a:t>text</a:t></a:r></a:p></p:sp></p:sld>"
            )
        };
        let (ten, two) = (slide("ten"), slide("two"));
        let path = pack(
            &s,
            "a.pptx",
            &[
                ("ppt/slides/slide10.xml", ten.as_bytes()),
                ("ppt/slides/slide2.xml", two.as_bytes()),
            ],
        );
        let l = load(&path, "pptx").unwrap();
        assert_eq!(l.facts[0], ("Slides", "2".into()));
        let b = blocks(l);
        assert_eq!(b[1], Block::Heading(2, plain("two")));
        assert_eq!(b[2], Block::Item(1, "•".into(), plain("text")));
        assert_eq!(b[5], Block::Heading(2, plain("ten")));

        let reordered = pack(&s,"reordered.pptx",&[
            ("ppt/slides/slide10.xml", ten.as_bytes()),
            ("ppt/slides/slide2.xml", two.as_bytes()),
            ("ppt/presentation.xml", br#"<p:presentation xmlns:p="urn:powerpoint" xmlns:r="urn:relations"><p:sldIdLst><p:sldId id="257" r:id="first"/><p:sldId id="256" r:id="next"/></p:sldIdLst></p:presentation>"#),
            ("ppt/_rels/presentation.xml.rels",br#"<Relationships><Relationship Id="first" Target="slides/slide10.xml"/><Relationship Id="next" Target="/ppt/slides/slide2.xml"/></Relationships>"#),
        ]);
        let b = blocks(load(&reordered, "pptx").unwrap());
        assert_eq!(b[0], Block::Note("Slide 1".into()));
        assert_eq!(b[1], Block::Heading(2, plain("ten")));
        assert_eq!(b[5], Block::Heading(2, plain("two")));
    }

    /// A presentation with three slides that all say the same. `list` is what it says about them.
    fn presentation(s: &Scratch, before: &str, list: [u8; 3], slide: &str) -> Zip {
        let ids = r#"<p:sldId r:id="a"/><p:sldId r:id="b"/><p:sldId r:id="c"/>"#;
        let text = format!(
            r#"<p:presentation xmlns:p="urn:p" xmlns:r="urn:r">{before}<p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"#
        );
        let to = |(id, n)| format!(r#"<Relationship Id="{id}" Target="slides/slide{n}.xml"/>"#);
        let links: String = ["a", "b", "c"].into_iter().zip(list).map(to).collect();
        let parts = [
            ("ppt/slides/slide1.xml", slide.as_bytes()),
            ("ppt/slides/slide2.xml", slide.as_bytes()),
            ("ppt/slides/slide3.xml", slide.as_bytes()),
            ("ppt/presentation.xml", text.as_bytes()),
            ("ppt/_rels/presentation.xml.rels", links.as_bytes()),
        ];
        let file = std::fs::File::open(pack(s, "a.pptx", &parts)).unwrap();
        zip::ZipArchive::new(BufReader::new(file)).unwrap()
    }

    /// A few kilobytes can name the same slide a million times, or hold millions of elements.
    #[test]
    fn slides_are_not_listed_without_end() {
        let s = Scratch::new("slide-list");
        let many = "<a/>".repeat(3_000_000);
        let found = [("", [3, 1, 2]), (&many[..], [3, 1, 2]), ("", [1, 1, 1])]
            .map(|(before, list)| slide_order(&mut presentation(&s, before, list, "")))
            .map(|order| order.map(|o| o.len()));
        assert_eq!(found, [Some(3), None, None], "in order, with too much else, all the same");
    }

    #[test]
    fn slides_stop_before_they_fill_the_memory() {
        let s = Scratch::new("slide-size");
        let long = format!("<a:p><a:r><a:t>{}</a:t></a:r></a:p>", "x".repeat(40 << 20));
        let (blocks, all) = slides(&mut presentation(&s, "", [1, 2, 3], &long)).unwrap();
        let letters = rich::words(&blocks).len();
        assert!(all == 3 && letters < 90 << 20, "{letters} letters from {all} slides");
        assert_eq!(blocks.last(), Some(&Block::Note("The slides go on from here.".into())));
    }

    #[test]
    fn books_and_open_documents() {
        let s = Scratch::new("books");
        let path = pack(&s, "a.epub", &[
            ("META-INF/container.xml", br#"<rootfile full-path="OEBPS/c.opf"/>"#),
            ("OEBPS/c.opf", br#"<item id="b" href="t/2.html"/><item id="a" href="t/1.html"/><itemref idref="a"/><itemref idref="b"/>"#),
            ("OEBPS/t/1.html", b"<h1>First</h1>"),
            ("OEBPS/t/2.html", b"<p>Second</p>"),
        ]);
        assert_eq!(rich::words(&blocks(load(&path, "epub").unwrap())), "First\nSecond\n");
        let odt = br#"<text:h text:outline-level="2">Head</text:h><text:list><text:list-item><text:p>a<text:s/>b</text:p></text:list-item></text:list>"#;
        let path = pack(&s, "a.odt", &[("content.xml", odt)]);
        let b = blocks(load(&path, "odt").unwrap());
        assert_eq!(b, [Block::Heading(2, plain("Head")), Block::Item(0, "•".into(), plain("a b"))]);
    }

    #[test]
    fn open_tables_repeat_cells_but_not_without_end() {
        let s = Scratch::new("ods");
        let text = r#"<table:table table:name="A &amp; B"><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell>
            <table:table-cell table:number-columns-repeated="2"><text:p>7</text:p></table:table-cell></table:table-row>
            <table:table-row table:number-rows-repeated="4000000000"><table:table-cell table:number-columns-repeated="4000000000"><text:p>z</text:p></table:table-cell></table:table-row></table:table>"#;
        let sheets = tables(&pack(&s, "a.ods", &[("content.xml", text.as_bytes())])).unwrap();
        assert_eq!((sheets[0].name.as_str(), sheets.len()), ("A & B", 1));
        assert_eq!([0, 1, 2, 3].map(|c| sheets[0].cell(0, c)), ["x", "7", "7", ""]);
        assert_eq!(sheets[0].rows[1][3], "z");
        // A long one is not as often in it as it says, also on the way there.
        assert_eq!([often(3, 9, 0), often(5000, 9, 0), often(5000, 0, 0)], [3, 1000, 1000]);
        assert_eq!([often(5000, LETTERS / 2, 9), often(3, 1, LETTERS + 1)], [1, 0]);
        for (rows, columns) in [(1, 1000), (1000, 1), (30, 30)] {
            let text = format!(
                r#"<table:table table:name="A"><table:table-row table:number-rows-repeated="{rows}"><table:table-cell table:number-columns-repeated="{columns}"><text:p>{}</text:p></table:table-cell></table:table-row></table:table>"#,
                "x".repeat(200_000)
            );
            let sheets = tables(&pack(&s, "b.ods", &[("content.xml", text.as_bytes())])).unwrap();
            let all = sheets[0].letters();
            assert!(all > 60 << 20 && all < 130 << 20, "{all} letters in {rows} rows");
        }
    }

    #[test]
    fn old_text_formats() {
        let text = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\generator x;}\b Bold\b0  caf\'e9 \u8364?\par Next\{\par}";
        let b = rtf(text).unwrap();
        assert_eq!(rich::words(&b), "Bold café €\nNext{\n");
        let Block::Paragraph(p) = &b[0] else { panic!() };
        assert!(p[0].bold && !p[1].bold);
    }

    #[test]
    fn mail_shows_who_and_what() {
        let text = b"From: =?utf-8?B?SsO8cmc=?= <j@x.y>\r\nSubject: Hi\r\n there\r\n\
            Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n--b1\r\n\
            Content-Type: text/plain\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\ngr=C3=BC=\r\nn\r\n\
            --b1\r\nContent-Type: image/png; name=\"a.png\"\r\n\r\nxx\r\n--b1--\r\n";
        let b = mail(text).unwrap();
        assert_eq!(b[0], Block::Heading(2, plain("Hi there")));
        let words = rich::words(&b);
        assert!(
            words.contains("Jürg <j@x.y>")
                && words.contains("grün")
                && words.contains("Attached: a.png"),
            "{words}"
        );
        assert!(mail(b"no mail at all").is_none());
    }
}
