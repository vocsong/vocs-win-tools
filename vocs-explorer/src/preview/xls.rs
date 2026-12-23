//! Excel files from before 2007. There are libraries for them, but they make room for as many cells as
//! a file says it has, and a few bytes can say that it is larger than all memory. This one only ever
//! holds what is really there.

use super::table::{self, Sheet};
use std::collections::HashMap;

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

fn double(b: &[u8], at: usize) -> Option<f64> {
    Some(f64::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

pub fn sheets(file: &[u8]) -> Option<Vec<Sheet>> {
    let book = book(file)?;
    let mut all = Globals::default();
    let mut parts = records(&book).peekable();
    while let Some((kind, data)) = parts.next() {
        match kind {
            0x0809 => all.modern = le16(data, 0)? >= 0x0600,
            // Protected by a password. What follows is only noise.
            0x002F => return None,
            0x0022 => all.since_1904 = le16(data, 0) == Some(1),
            0x041E => {
                let text = if all.modern { text(data, 2, 2) } else { short(data, 2, 1) };
                if let (Some(id), Some(text)) = (le16(data, 0), text) {
                    all.formats.insert(id, is_date(&text));
                }
            }
            0x00E0 => all.styles.push(le16(data, 2).unwrap_or(0)),
            0x0085 => {
                // Not the sheets that hold a chart or a program.
                let name = if all.modern { text(data, 6, 1) } else { short(data, 6, 1) };
                if let (Some(start), Some(0), Some(name)) = (le32(data, 0), data.get(5), name) {
                    all.sheets.push((start as usize, name));
                }
            }
            0x00FC => {
                let mut pieces = vec![data];
                while let Some((_, more)) = parts.next_if(|(kind, _)| *kind == 0x003C) {
                    pieces.push(more);
                }
                all.strings = Strings { pieces, piece: 0, at: 8 }.all();
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (start, name) in all.sheets.iter().take(60) {
        let part = book.get(*start..).unwrap_or_default();
        out.push(table::from_cells(name.clone(), all.cells(part)));
        if !table::has_room(&out) {
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

#[derive(Default)]
struct Globals {
    /// Excel 97 and later. The ones before wrote texts in another way.
    modern: bool,
    since_1904: bool,
    /// Which formats are for dates, and the format of every style.
    formats: HashMap<u16, bool>,
    styles: Vec<u16>,
    /// Texts that cells share.
    strings: Vec<String>,
    sheets: Vec<(usize, String)>,
}

impl Globals {
    fn number(&self, v: f64, style: u16) -> String {
        let format = self.styles.get(usize::from(style)).copied().unwrap_or(0);
        let built_in = matches!(format, 14..=22 | 27..=36 | 45..=47 | 50..=58);
        if self.formats.get(&format).copied().unwrap_or(built_in) {
            table::date(v + if self.since_1904 { 1462.0 } else { 0.0 })
        } else {
            table::number(v)
        }
    }

    /// Row, column and text of every cell of one sheet.
    fn cells(&self, part: &[u8]) -> Vec<(u32, u32, String)> {
        let mut out = Vec::new();
        // A formula whose text comes in the next record.
        let mut waiting = None;
        let mut letters = 0;
        for (kind, data) in records(part) {
            let before = out.len();
            if letters > table::LETTERS || before > table::CELLS {
                break;
            }
            let (Some(row), Some(column)) = (le16(data, 0), le16(data, 2)) else { continue };
            let at = (u32::from(row), u32::from(column));
            let style = le16(data, 4).unwrap_or(0);
            let value = match kind {
                0x0203 => double(data, 6).map(|v| self.number(v, style)),
                0x027E => le32(data, 6).map(|v| self.number(small(v), style)),
                0x00BD => {
                    // Many of them side by side: a style and a number each, then the last column.
                    let each = data.get(4..data.len().saturating_sub(2)).unwrap_or_default();
                    for (i, c) in each.as_chunks::<6>().0.iter().enumerate() {
                        if let (Some(style), Some(v)) = (le16(c, 0), le32(c, 2)) {
                            out.push((at.0, at.1 + i as u32, self.number(small(v), style)));
                        }
                    }
                    None
                }
                0x00FD => le32(data, 6).and_then(|i| self.strings.get(i as usize).cloned()),
                0x0204 if self.modern => text(data, 6, 2),
                0x0204 => short(data, 6, 2),
                0x0205 => data.get(6..8).map(|v| truth(v[0], v[1] != 0)),
                0x0006 => match data.get(6..14) {
                    Some([0, .., 0xFF, 0xFF]) => {
                        waiting = Some(at);
                        None
                    }
                    Some([1, _, v, .., 0xFF, 0xFF]) => Some(truth(*v, false)),
                    Some([2, _, v, .., 0xFF, 0xFF]) => Some(truth(*v, true)),
                    Some([.., 0xFF, 0xFF]) => None,
                    _ => double(data, 6).map(|v| self.number(v, style)),
                },
                0x0207 => {
                    let text = if self.modern { text(data, 0, 2) } else { short(data, 0, 2) };
                    if let (Some((row, column)), Some(text)) = (waiting.take(), text) {
                        out.push((row, column, text));
                    }
                    None
                }
                _ => None,
            };
            out.extend(value.map(|v| (at.0, at.1, v)));
            letters += out[before..].iter().map(|(.., text)| text.len()).sum::<usize>();
        }
        out
    }
}

/// Numbers that need few digits are packed into half the space.
fn small(v: u32) -> f64 {
    let n = if v & 2 != 0 {
        f64::from(v.cast_signed() >> 2)
    } else {
        f64::from_bits(u64::from(v & !3) << 32)
    };
    if v & 1 != 0 { n / 100.0 } else { n }
}

fn truth(v: u8, is_error: bool) -> String {
    match (is_error, v) {
        (false, 0) => "FALSE",
        (false, _) => "TRUE",
        (_, 0x00) => "#NULL!",
        (_, 0x07) => "#DIV/0!",
        (_, 0x0F) => "#VALUE!",
        (_, 0x17) => "#REF!",
        (_, 0x1D) => "#NAME?",
        (_, 0x24) => "#NUM!",
        _ => "#N/A",
    }
    .into()
}

/// `dd.mm.yyyy` is for dates, `0.00 "days"` is not.
fn is_date(format: &str) -> bool {
    let (mut quoted, mut bracket) = (false, false);
    let mut letters = format.chars();
    while let Some(c) = letters.next() {
        match c {
            '\\' | '_' | '*' if !quoted => {
                letters.next();
            }
            '"' => quoted = !quoted,
            '[' if !quoted => bracket = true,
            ']' if !quoted => bracket = false,
            'd' | 'D' | 'm' | 'M' | 'y' | 'Y' | 'h' | 'H' | 's' | 'S' if !quoted && !bracket => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// The length in `wide` bytes, how it is written, then the letters.
fn text(b: &[u8], at: usize, wide: usize) -> Option<String> {
    let length = if wide == 1 { usize::from(*b.get(at)?) } else { usize::from(le16(b, at)?) };
    let how = *b.get(at + wide)?;
    let rest = b.get(at + wide + 1..)?;
    Some(if how & 1 != 0 {
        let units = rest.as_chunks::<2>().0.iter().take(length).map(|c| u16::from_le_bytes(*c));
        char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect()
    } else {
        rest.iter().take(length).map(|&b| char::from(b)).collect()
    })
}

/// From before there was Unicode.
fn short(b: &[u8], at: usize, wide: usize) -> Option<String> {
    let length = if wide == 1 { usize::from(*b.get(at)?) } else { usize::from(le16(b, at)?) };
    let rest = b.get(at + wide..)?;
    Some(super::text::decode(&rest[..length.min(rest.len())]).0)
}

/// The shared texts, which go on over the ends of the records they are in.
struct Strings<'a> {
    pieces: Vec<&'a [u8]>,
    piece: usize,
    at: usize,
}

impl Strings<'_> {
    fn byte(&mut self) -> Option<u8> {
        while self.at >= self.pieces.get(self.piece)?.len() {
            self.piece += 1;
            self.at = 0;
        }
        self.at += 1;
        Some(self.pieces[self.piece][self.at - 1])
    }

    fn number(&mut self, bytes: u32) -> Option<u32> {
        (0..bytes).try_fold(0, |n, i| Some(n | (u32::from(self.byte()?) << (8 * i))))
    }

    fn all(mut self) -> Vec<String> {
        let mut out = Vec::new();
        while let Some(text) = self.next() {
            out.push(text);
        }
        out
    }

    fn next(&mut self) -> Option<String> {
        let length = self.number(2)?;
        let how = self.byte()?;
        let runs = if how & 8 != 0 { self.number(2)? } else { 0 };
        let extra = if how & 4 != 0 { self.number(4)? } else { 0 };
        let mut wide = how & 1 != 0;
        let mut units = Vec::new();
        for _ in 0..length {
            // Where a record ends inside of a text, the next one says again how it is written.
            if self.at >= self.pieces.get(self.piece)?.len() {
                self.piece += 1;
                self.at = 0;
                wide = self.byte()? & 1 != 0;
            }
            units.push(self.number(if wide { 2 } else { 1 })? as u16);
        }
        for _ in 0..u64::from(runs) * 4 + u64::from(extra) {
            self.byte()?;
        }
        Some(String::from_utf16_lossy(&units))
    }
}

/// Kind and contents, up to the end of this part of the file.
fn records(b: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    let mut at = 0;
    let mut over = false;
    std::iter::from_fn(move || {
        if over {
            return None;
        }
        let (kind, length) = (le16(b, at)?, usize::from(le16(b, at + 2)?));
        let data = b.get(at + 4..at + 4 + length)?;
        at += 4 + length;
        over = kind == 0x000A;
        Some((kind, data))
    })
}

/// The old Office files are little file systems. This finds the workbook in one.
fn book(b: &[u8]) -> Option<Vec<u8>> {
    const NONE: u32 = 0xFFFF_FFFA;
    if !b.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return None;
    }
    let size = 1usize << le16(b, 30).filter(|s| (9..=12).contains(s))?;
    let sector =
        |i: u32| b.get((i as usize + 1).checked_mul(size)?..).map(|s| &s[..s.len().min(size)]);
    let most = b.len() / size + 1;
    // Which sector follows which. The list of its own sectors begins in the header.
    let mut own: Vec<u32> = (0..109).filter_map(|i| le32(b, 76 + i * 4)).collect();
    let mut next = le32(b, 68)?;
    let mut steps = 0;
    while next < NONE && steps < most {
        let s = sector(next)?;
        own.extend((0..size / 4 - 1).filter_map(|i| le32(s, i * 4)));
        next = le32(s, size - 4)?;
        steps += 1;
    }
    let mut table = Vec::new();
    for i in own.into_iter().filter(|i| *i < NONE).take(most) {
        let s = sector(i)?;
        table.extend((0..size / 4).map(|i| le32(s, i * 4).unwrap_or(u32::MAX)));
    }
    let chain = |start: u32| -> Option<Vec<u8>> {
        let (mut out, mut at, mut steps) = (Vec::new(), start, 0);
        while at < NONE {
            out.extend(sector(at)?);
            at = *table.get(at as usize)?;
            steps += 1;
            if steps > most {
                return None;
            }
        }
        Some(out)
    };
    let folder = chain(le32(b, 48)?)?;
    let entries: Vec<&[u8]> = folder.as_chunks::<128>().0.iter().map(|e| &e[..]).collect();
    let start = |e: &[u8]| le32(e, 116);
    // Small ones share sectors, in a file system inside of the file system.
    let cutoff = le32(b, 56)?;
    let small = entries.first().and_then(|root| chain(start(root)?)).unwrap_or_default();
    let small_table = chain(le32(b, 60)?).unwrap_or_default();
    for e in &entries {
        let length = usize::from(le16(e, 64)?).min(64).saturating_sub(2);
        let name: Vec<u16> =
            e[..length].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let name = String::from_utf16_lossy(&name);
        if name != "Workbook" && name != "Book" {
            continue;
        }
        let size = le32(e, 120)?;
        let mut data = if size >= cutoff {
            chain(start(e)?)?
        } else {
            let (mut data, mut at, mut steps) = (Vec::new(), start(e)?, 0);
            while at < NONE && steps <= small.len() / 64 {
                let from = at as usize * 64;
                data.extend(small.get(from..(from + 64).min(small.len()))?);
                at = le32(&small_table, at as usize * 4)?;
                steps += 1;
            }
            data
        };
        data.truncate(size as usize);
        return Some(data);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: u16, data: &[u8]) -> Vec<u8> {
        let mut out = kind.to_le_bytes().to_vec();
        out.extend((data.len() as u16).to_le_bytes());
        out.extend(data);
        out
    }

    /// One sheet with a number in each of these cells.
    fn book(at: &[(u16, u16)]) -> Vec<u8> {
        let head = record(0x0809, &[0, 6, 5, 0, 0, 0, 0, 0]);
        let end = record(0x000A, &[]);
        let mut sheet = vec![0; 4];
        sheet.extend([0, 0, 1, 0, b'S']);
        let start = head.len() + sheet.len() + 4 + end.len();
        sheet[..4].copy_from_slice(&(start as u32).to_le_bytes());
        let mut out = [head, record(0x0085, &sheet), end.clone()].concat();
        out.extend(record(0x0809, &[0, 6, 0x10, 0, 0, 0, 0, 0]));
        for (row, column) in at {
            let mut data = [row.to_le_bytes(), column.to_le_bytes(), [0, 0]].concat();
            data.extend(6.5f64.to_le_bytes());
            out.extend(record(0x0203, &data));
        }
        out.extend(end);
        out
    }

    /// The smallest file system that holds it: a header, a table, a folder, and the book.
    pub fn file(at: &[(u16, u16)]) -> Vec<u8> {
        let mut book = book(at);
        book.resize(book.len().max(4096).next_multiple_of(512), 0);
        let sectors = book.len() / 512;
        let mut head = vec![0u8; 512];
        head[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        let mut put = |at: usize, bytes: &[u8]| head[at..at + bytes.len()].copy_from_slice(bytes);
        put(24, &[0x3E, 0, 3, 0, 0xFE, 0xFF, 9, 0, 6, 0]);
        put(44, &1u32.to_le_bytes());
        put(48, &1u32.to_le_bytes());
        put(56, &4096u32.to_le_bytes());
        put(60, &0xFFFF_FFFEu32.to_le_bytes());
        put(68, &0xFFFF_FFFEu32.to_le_bytes());
        put(76, &[0xFF; 436]);
        put(76, &0u32.to_le_bytes());
        let mut table = vec![0xFFFF_FFFDu32, 0xFFFF_FFFE];
        table.extend(
            (0..sectors).map(|i| if i + 1 == sectors { 0xFFFF_FFFE } else { i as u32 + 3 }),
        );
        table.resize(128, u32::MAX);
        let mut folder = vec![0u8; 512];
        for (i, (name, kind, start, size)) in
            [("Root Entry", 5, 0xFFFF_FFFEu32, 0), ("Workbook", 2, 2, book.len() as u32)]
                .into_iter()
                .enumerate()
        {
            let e = &mut folder[i * 128..(i + 1) * 128];
            let units: Vec<u8> =
                name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            e[..units.len()].copy_from_slice(&units);
            e[64] = units.len() as u8;
            e[66] = kind;
            e[68..80].fill(0xFF);
            e[116..120].copy_from_slice(&start.to_le_bytes());
            e[120..124].copy_from_slice(&size.to_le_bytes());
        }
        [head, table.into_iter().flat_map(u32::to_le_bytes).collect(), folder, book].concat()
    }

    #[test]
    fn every_kind_of_cell_is_read() {
        let part = |kind: u16, row: u8, column: u8, rest: &[u8]| {
            record(kind, &[&[row, 0, column, 0, 0, 0][..], rest].concat())
        };
        let rk = |v: u32| v.to_le_bytes();
        let sheet = [
            part(0x027E, 0, 0, &rk((42 << 2) | 2)),
            part(0x027E, 0, 1, &rk((1234 << 2) | 3)),
            part(0x00FD, 0, 2, &rk(1)),
            part(0x0205, 0, 3, &[1, 0]),
            part(0x0205, 0, 4, &[7, 1]),
            part(0x0006, 1, 0, &[0, 0, 0, 0, 0, 0, 0xFF, 0xFF]),
            record(0x0207, &[2, 0, 1, 0xFC, 0, b'x', 0]),
            // Without a formula before it, this belongs nowhere.
            record(0x0207, &[1, 0, 0, b'?']),
            record(
                0x00BD,
                &[
                    &[1, 0, 1, 0, 1, 0][..],
                    &rk((45_000 << 2) | 2),
                    &[0, 0],
                    &rk((7 << 2) | 2),
                    &[2, 0],
                ]
                .concat(),
            ),
        ]
        .concat();
        let all = Globals {
            modern: true,
            strings: vec!["no".into(), "Dover".into()],
            styles: vec![0, 14],
            ..Globals::default()
        };
        let cells = all.cells(&sheet);
        let told: Vec<(u32, u32, &str)> =
            cells.iter().map(|(r, c, t)| (*r, *c, t.as_str())).collect();
        let expected = [
            (0, 0, "42"),
            (0, 1, "12.34"),
            (0, 2, "Dover"),
            (0, 3, "TRUE"),
            (0, 4, "#DIV/0!"),
            (1, 0, "üx"),
            (1, 1, "2023-03-15"),
            (1, 2, "7"),
        ];
        assert_eq!(told, expected);
        assert!(
            is_date("dd/mm/yyyy")
                && is_date("[h]:mm")
                && !is_date("0.00 \"days\"")
                && !is_date("[Red]0")
        );
    }

    #[test]
    fn shared_texts_go_on_in_the_next_record() {
        // "abcd" in narrow letters, cut in the middle and going on in wide ones, then "Z" with a note
        // about its looks behind it.
        let first = [&[0; 8][..], &[4, 0, 0, b'a', b'b']].concat();
        let second = [1, b'c', 0, b'd', 0, 1, 0, 8, 1, 0, b'Z', 9, 9, 9, 9, 1, 0, 0, b'!'];
        let strings = Strings { pieces: vec![&first, &second], piece: 0, at: 8 };
        assert_eq!(strings.all(), ["abcd", "Z", "!"]);
    }

    #[test]
    fn a_file_costs_only_what_is_in_it() {
        let whole = file(&[(1, 1), (2, 1)]);
        let s = sheets(&whole).unwrap();
        assert_eq!(s[0].name, "S");
        assert_eq!(s[0].rows, [["6.5"], ["6.5"]]);
        // Everything in between would be over 100 GB.
        let far = sheets(&file(&[(0, 0), (65_535, 65_535)])).unwrap();
        assert_eq!((far[0].rows[0][0].as_str(), far[0].total), ("6.5", Some(65_536)));
        assert!(far[0].rows.len() * far[0].columns.len() <= 2_000_000);
        // Broken in every way that is cheap to try.
        assert!(sheets(b"no file system").is_none());
        for i in 0..whole.len() {
            if i % 37 == 0 {
                sheets(&whole[..i]);
            }
            if whole[i] != 0 || i < 512 {
                for value in [0, 0xFF] {
                    let mut broken = whole.clone();
                    broken[i] = value;
                    sheets(&broken);
                }
            }
        }
    }

    /// Written by xlwt, a Python package, if that is there.
    #[test]
    fn agrees_with_another_program() {
        use crate::sys::testing::Scratch;
        let s = Scratch::new("xlwt");
        let path = s.path().join("a.xls");
        let script = "import xlwt,sys,datetime\nb=xlwt.Workbook()\ns=b.add_sheet('Ports')\n\
            d=xlwt.easyxf(num_format_str='YYYY-MM-DD')\n\
            [s.write(0,i,t) for i,t in enumerate(['port','metres','day'])]\n\
            [(s.write(r,0,'Br\\u00e9st '+str(r)*90),s.write(r,1,r/4),s.write(r,2,datetime.date(2026,3,1),d)) for r in range(1,900)]\n\
            b.save(sys.argv[1])";
        let ran = std::process::Command::new("python").arg("-c").arg(script).arg(&path).output();
        if !ran.is_ok_and(|r| r.status.success()) {
            eprintln!("not tested: Python has no xlwt");
            return;
        }
        let sheets = sheets(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!((sheets[0].name.as_str(), sheets[0].rows.len()), ("Ports", 899));
        assert_eq!(sheets[0].columns, ["port", "metres", "day"]);
        let last = &sheets[0].rows[898];
        assert_eq!(
            (last[0].clone(), last[1].as_str(), last[2].as_str()),
            (format!("Brést {}", "899".repeat(90)), "224.75", "2026-03-01")
        );
    }

    #[test]
    fn a_shared_text_is_not_repeated_without_end() {
        let all = Globals { modern: true, strings: vec!["x".repeat(10_000)], ..Globals::default() };
        let cells = all.cells(&record(0x00FD, &[0; 10]).repeat(20_000));
        let text: usize = cells.iter().map(|(.., t)| t.len()).sum();
        assert!(text <= 70 << 20, "{text} letters");
    }

    /// Many sheets can lead to the same place in the file, so this counts again and again.
    #[test]
    fn numbers_side_by_side_are_counted_too() {
        let all = Globals { modern: true, ..Globals::default() };
        let many = [&[0; 4][..], &[0; 6].repeat(255), &[0; 2]].concat();
        let cells = all.cells(&record(0x00BD, &many).repeat(10_000));
        assert!(cells.len() <= table::CELLS + 300, "{} cells", cells.len());
    }
}
