//! Rows and columns: CSV, Excel, Parquet, SQLite and NumPy.

use crate::model::format::count;
use crate::sys::{long, sqlite};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    pub columns: Vec<String>,
    /// Each ends with its last cell. If all were as long as the longest, a single long one would
    /// take up as much memory as all of them together.
    pub rows: Vec<Vec<String>>,
    /// If there are more than are shown here.
    pub total: Option<u64>,
    /// Columns of numbers, which stand on the right.
    pub numbers: Vec<bool>,
}

/// More rows than this are not kept.
const MOST: usize = 100_000;
/// For formats where every row has to be asked for.
const SOME: usize = 1000;
/// More columns than this are not kept. Nobody gets that far to the right.
const WIDEST: usize = 100_000;
/// Rows times columns that are shown at most.
pub const CELLS: usize = 2_000_000;
/// All texts of a file together, in bytes. Cells can share one, so a small file can have the same
/// long text in every cell.
pub const LETTERS: usize = 64 << 20;

impl Sheet {
    fn new(name: String, mut columns: Vec<String>, mut rows: Vec<Vec<String>>) -> Self {
        for row in rows.iter_mut().chain([&mut columns]).filter(|r| r.len() > WIDEST) {
            row.truncate(WIDEST);
            row.shrink_to_fit();
        }
        let width = rows.iter().map(Vec::len).max().unwrap_or(0).max(columns.len());
        columns.resize(width, String::new());
        let numbers = (0..width)
            .map(|c| {
                let cells = rows.iter().take(200).filter_map(|r| r.get(c)).map(|t| t.trim());
                let mut filled = cells.filter(|t| !t.is_empty()).peekable();
                filled.peek().is_some() && filled.all(is_number)
            })
            .collect();
        Self { name, columns, rows, total: None, numbers }
    }

    /// How long all texts are together.
    pub fn letters(&self) -> usize {
        self.columns.iter().chain(self.rows.iter().flatten()).map(String::len).sum()
    }

    pub fn cell(&self, row: usize, column: usize) -> &str {
        self.rows.get(row).and_then(|r| r.get(column)).map_or("", String::as_str)
    }
}

fn is_number(text: &str) -> bool {
    let text = text.trim_start_matches(['$', '€', '£']).trim_end_matches('%');
    text.replace(',', "").parse::<f64>().is_ok()
}

/// The first line becomes the header, unless it has numbers in it.
pub fn csv(text: &str, separator: Option<char>) -> Option<Sheet> {
    let separator = separator.unwrap_or_else(|| {
        let line = text.lines().next().unwrap_or_default();
        let times = |c: char| line.matches(c).count();
        [',', ';', '\t', '|'].into_iter().rev().max_by_key(|c| times(*c)).expect("not empty")
    });
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut records = 0usize;
    let (mut row, mut cell) = (Vec::new(), String::new());
    let mut quoted = false;
    let mut letters = text.chars().peekable();
    while let Some(c) = letters.next() {
        if quoted {
            match c {
                '"' if letters.peek() == Some(&'"') => {
                    letters.next();
                    cell.push('"');
                }
                '"' => quoted = false,
                c => cell.push(c),
            }
            continue;
        }
        match c {
            '"' if cell.is_empty() => quoted = true,
            '\r' if letters.peek() == Some(&'\n') => {}
            '\n' => {
                row.push(std::mem::take(&mut cell));
                if row.len() > 1 || !row[0].is_empty() {
                    records += 1;
                    if rows.len() <= MOST {
                        rows.push(std::mem::take(&mut row));
                    }
                }
                row.clear();
            }
            c if c == separator => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        records += 1;
        row.push(cell);
        if rows.len() <= MOST {
            rows.push(row);
        }
    }
    let first = rows.first()?;
    let named = rows.len() > 1 && first.iter().all(|c| !is_number(c.trim()));
    let columns = if named { rows.remove(0) } else { Vec::new() };
    let total = records - usize::from(named);
    rows.truncate(MOST);
    let mut sheet = Sheet::new(String::new(), columns, rows);
    sheet.total = (total > MOST).then_some(total as u64);
    Some(sheet)
}

/// Puts a sheet together from its cells. The library would make room for everything between the
/// first and the last one, which can be far more than there is memory.
#[derive(Default)]
struct Cells {
    /// Row, column and text.
    filled: Vec<(u32, u32, String)>,
    last: u32,
    letters: usize,
}

impl Cells {
    const COLUMNS: u32 = 400;
    const ROWS: u32 = 25_000;

    /// False if there is no need to go on.
    fn add(&mut self, row: u32, column: u32, text: String) -> bool {
        if !text.is_empty() {
            self.last = self.last.max(row);
            let first = self.filled.first().map_or(row, |c| c.0);
            if column < Self::COLUMNS && row.saturating_sub(first) < Self::ROWS {
                self.letters += text.len();
                self.filled.push((row, column, text));
            }
        }
        self.filled.len() < CELLS && self.letters < LETTERS
    }

    fn sheet(self, name: String) -> Sheet {
        let least =
            |of: fn(&(u32, u32, String)) -> u32| self.filled.iter().map(of).min().unwrap_or(0);
        let (top, left) = (least(|c| c.0), least(|c| c.1));
        let width = self.filled.iter().map(|c| c.1 - left + 1).max().unwrap_or(0) as usize;
        let most = (CELLS / width.max(1)).min(Self::ROWS as usize);
        let all = if self.filled.is_empty() { 0 } else { (self.last - top) as usize + 1 };
        let mut rows = vec![Vec::new(); all.min(most)];
        for (row, column, text) in self.filled {
            if let Some(r) = rows.get_mut((row - top) as usize) {
                let column = (column - left) as usize;
                if r.len() <= column {
                    r.resize(column + 1, String::new());
                }
                r[column] = text;
            }
        }
        let first = rows.first();
        let named = rows.len() > 1
            && first.is_some_and(|r| {
                r.len() == width && r.iter().all(|c| !c.is_empty() && !is_number(c))
            });
        let columns = if named { rows.remove(0) } else { Vec::new() };
        let mut sheet = Sheet::new(name, columns, rows);
        sheet.total = (all > most).then_some(all as u64);
        sheet
    }
}

pub fn workbook(path: &Path, ending: &str) -> Option<Vec<Sheet>> {
    use calamine::{Data, Reader, Xlsb, Xlsx, open_workbook};
    if ending == "ods" {
        return super::office::tables(path);
    }
    // Whatever its name says, the library goes by what is inside.
    let mut head = [0; 4];
    std::fs::File::open(long(path))
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
        .ok()?;
    if head.starts_with(b"PK") {
        const LARGEST: u64 = 1 << 30;
        let file = std::io::BufReader::new(std::fs::File::open(long(path)).ok()?);
        let mut zip = zip::ZipArchive::new(file).ok()?;
        let size = (0..zip.len()).map(|i| zip.by_index_raw(i).map_or(0, |f| f.size())).sum::<u64>();
        if size > LARGEST {
            return None;
        }
    } else {
        const LARGEST: u64 = 256 << 20;
        let small = std::fs::metadata(long(path)).ok()?.len() <= LARGEST;
        return small.then(|| super::xls::sheets(&std::fs::read(long(path)).ok()?))?;
    }
    let text = |d: Data| match d {
        Data::Empty => String::new(),
        Data::Float(f) => number(f),
        Data::DateTime(d) => date(d.as_f64()),
        Data::DateTimeIso(t) | Data::DurationIso(t) => t,
        d => d.to_string(),
    };
    // Reads cell by cell, whatever the file says about its size.
    macro_rules! read {
        ($kind:ident) => {{
            let mut book: $kind<_> = open_workbook(path).ok()?;
            let mut out = Vec::new();
            for name in book.sheet_names().into_iter().take(60) {
                let mut cells = Cells::default();
                let Ok(mut reader) = book.worksheet_cells_reader(&name) else { continue };
                while let Ok(Some(c)) = reader.next_cell() {
                    let (row, column) = c.get_position();
                    if !cells.add(row, column, text(c.get_value().clone().into())) {
                        break;
                    }
                }
                out.push(cells.sheet(name));
                if !has_room(&out) {
                    break;
                }
            }
            (!out.is_empty()).then_some(out)
        }};
    }
    // Some broken files make the reader stop instead of giving an error.
    let read = || if ending == "xlsb" { read!(Xlsb) } else { read!(Xlsx) };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).ok()?
}

/// Many sheets that are each nearly empty but wide would add up, and so would their texts.
pub fn has_room(sheets: &[Sheet]) -> bool {
    let all: usize = sheets.iter().map(|s| s.rows.len() * s.columns.len()).sum();
    all < 2 * CELLS && sheets.iter().map(Sheet::letters).sum::<usize>() < LETTERS
}

/// For formats that are read elsewhere.
pub fn from_cells(name: String, cells: impl IntoIterator<Item = (u32, u32, String)>) -> Sheet {
    let mut all = Cells::default();
    for (row, column, text) in cells {
        if !all.add(row, column, text) {
            break;
        }
    }
    all.sheet(name)
}

/// 0.1 + 0.2 without the noise at the end.
pub fn number(f: f64) -> String {
    let rounded = format!("{f:.10}");
    let short = rounded.trim_end_matches('0').trim_end_matches('.');
    if f != 0.0 && (f.abs() < 1e-6 || f.abs() >= 1e15) {
        format!("{f:e}")
    } else {
        short.to_owned()
    }
}

/// Excel counts days since the end of 1899.
pub fn date(serial: f64) -> String {
    let seconds = (serial * 86400.0).round() as i64;
    let (day, clock) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    let time = format!("{:02}:{:02}", clock / 3600, clock / 60 % 60);
    if day == 0 {
        return time;
    }
    let (y, m, d) = civil(day - 25_569);
    if clock == 0 {
        format!("{y:04}-{m:02}-{d:02}")
    } else {
        format!("{y:04}-{m:02}-{d:02} {time}")
    }
}

/// Days since 1970 as a date.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

type Facts = Vec<(&'static str, String)>;

pub fn parquet(path: &Path) -> Option<(Sheet, Facts)> {
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use parquet::record::Field;
    let read = || {
        let reader = SerializedFileReader::new(std::fs::File::open(long(path)).ok()?).ok()?;
        let meta = reader.metadata().file_metadata();
        let total = meta.num_rows().max(0) as u64;
        let columns: Vec<String> = meta
            .schema_descr()
            .root_schema()
            .get_fields()
            .iter()
            .map(|f| f.name().to_owned())
            .collect();
        let text = |f: Field| match f {
            Field::Null => String::new(),
            Field::Str(s) => s,
            Field::Float(v) => v.to_string(),
            Field::Double(v) => v.to_string(),
            Field::Bytes(b) => format!("({} bytes)", b.len()),
            Field::Date(d) => {
                let (y, m, d) = civil(i64::from(d));
                format!("{y:04}-{m:02}-{d:02}")
            }
            Field::TimestampMillis(t) => moment(t),
            Field::TimestampMicros(t) => moment(t.div_euclid(1000)),
            f => f.to_string(),
        };
        let mut rows = Vec::new();
        for row in reader.get_row_iter(None).ok()?.take(SOME) {
            let Ok(row) = row else { break };
            rows.push(row.into_columns().into_iter().map(|(_, f)| text(f)).collect());
        }
        let facts = vec![("Rows", count(total)), ("Columns", count(columns.len() as u64))];
        let mut sheet = Sheet::new(String::new(), columns, rows);
        sheet.total = (total > sheet.rows.len() as u64).then_some(total);
        Some((sheet, facts))
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)).ok()?
}

fn moment(ms: i64) -> String {
    let (days, ms) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let (y, m, d) = civil(days);
    let s = ms / 1000;
    let clock = format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
    match ms % 1000 {
        0 => format!("{y:04}-{m:02}-{d:02} {clock}"),
        ms => format!("{y:04}-{m:02}-{d:02} {clock}.{ms:03}"),
    }
}

pub fn database(path: &Path) -> Option<Vec<Sheet>> {
    let db = sqlite::Database::open(path)?;
    let sheets: Vec<Sheet> = db
        .tables()
        .into_iter()
        .take(200)
        .filter_map(|name| {
            let table = sqlite::quoted(&name);
            let got = db.ask(&format!("SELECT * FROM {table} LIMIT {SOME}"), SOME)?;
            let full = got.rows.len() == SOME;
            let mut sheet = Sheet::new(name, got.columns, got.rows);
            if full {
                let n = db.ask(&format!("SELECT count(*) FROM {table}"), 1);
                sheet.total = n.and_then(|n| n.rows.first()?.first()?.parse().ok());
            }
            Some(sheet)
        })
        .collect();
    (!sheets.is_empty()).then_some(sheets)
}

/// The array format of NumPy. Only the first values are read.
pub fn numpy(path: &Path) -> Option<(Sheet, Facts)> {
    use std::io::Read;
    let mut file = std::fs::File::open(long(path)).ok()?;
    let mut b = Vec::new();
    file.by_ref().take(4 << 20).read_to_end(&mut b).ok()?;
    if !b.starts_with(b"\x93NUMPY") {
        return None;
    }
    let (length, start): (usize, usize) = match b.get(6)? {
        1 => (usize::from(u16::from_le_bytes(*b.get(8..)?.first_chunk()?)), 10),
        _ => (u32::from_le_bytes(*b.get(8..)?.first_chunk()?) as usize, 12),
    };
    let head = std::str::from_utf8(b.get(start..start.checked_add(length)?)?).ok()?;
    let after =
        |key: &str| head.split_once(key).map(|(_, rest)| rest.trim_start_matches([':', ' ']));
    let kind = after("'descr'")?.trim_start_matches('\'').split('\'').next()?.to_owned();
    let shape: Vec<usize> = after("'shape'")?
        .trim_start_matches('(')
        .split(')')
        .next()?
        .split(',')
        .filter_map(|n| n.trim().parse().ok())
        .collect();
    let by_column = after("'fortran_order'")?.starts_with("True");
    let data = &b[start + length..];
    let size: usize = kind.get(2..)?.parse().ok()?;
    let one = |c: &[u8]| -> Option<String> {
        Some(match (kind.get(..2)?, size) {
            ("<f", 8) => f64::from_le_bytes(*c.first_chunk()?).to_string(),
            ("<f", 4) => f32::from_le_bytes(*c.first_chunk()?).to_string(),
            ("<i", 8) => i64::from_le_bytes(*c.first_chunk()?).to_string(),
            ("<i", 4) => i32::from_le_bytes(*c.first_chunk()?).to_string(),
            ("<i", 2) => i16::from_le_bytes(*c.first_chunk()?).to_string(),
            ("<u", 8) => u64::from_le_bytes(*c.first_chunk()?).to_string(),
            ("<u", 4) => u32::from_le_bytes(*c.first_chunk()?).to_string(),
            ("<u", 2) => u16::from_le_bytes(*c.first_chunk()?).to_string(),
            ("|i", 1) => (*c.first()? as i8).to_string(),
            ("|u", 1) => c.first()?.to_string(),
            ("|b", 1) => (*c.first()? != 0).to_string(),
            _ => return None,
        })
    };
    // More dimensions than two are laid out in one long table.
    let width =
        if shape.len() > 1 && !by_column { shape[shape.len() - 1].clamp(1, 200) } else { 1 };
    let full = if shape.len() > 1 && !by_column { shape[shape.len() - 1].max(1) } else { 1 };
    let rows: Option<Vec<Vec<String>>> = if size == 0 {
        None
    } else {
        data.chunks(size * full)
            .take(SOME)
            .map(|r| r.chunks_exact(size).take(width).map(one).collect())
            .collect()
    };
    let shape_text = shape.iter().map(|n| count(*n as u64)).collect::<Vec<_>>().join(" × ");
    let facts = vec![("Shape", shape_text), ("Values", kind.clone())];
    let columns = (0..width).map(|i| i.to_string()).collect();
    Some((Sheet::new(String::new(), columns, rows?), facts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;

    /// As it is shown, where every row has all the columns.
    fn shown(s: &Sheet) -> Vec<Vec<&str>> {
        let row = |r| (0..s.columns.len()).map(|c| s.cell(r, c)).collect();
        (0..s.rows.len()).map(row).collect()
    }

    #[test]
    fn csv_counts_records_past_the_retention_limit() {
        for header in ["", "a,b\n"] {
            for n in [MOST - 1, MOST, MOST + 1] {
                let text = format!("{header}{}1,\"two\nlines\"", "1,2\n".repeat(n - 1));
                let sheet = csv(&text, None).unwrap();
                assert_eq!(sheet.rows.len(), n.min(MOST));
                assert_eq!(sheet.total, (n > MOST).then_some(n as u64));
            }
        }
    }

    #[test]
    fn csv_handles_quotes_and_guesses_the_separator() {
        let s = csv("name;n\r\n\"a \"\"b\"\"; c\";1,5\r\n\r\n\"two\nlines\";-2\n", None).unwrap();
        assert_eq!(s.columns, ["name", "n"]);
        assert_eq!(s.rows, [["a \"b\"; c", "1,5"], ["two\nlines", "-2"]]);
        assert_eq!(s.numbers, [false, true]);
        let s = csv("1,2\n3\n", None).unwrap();
        assert_eq!(
            (&s.columns[..], shown(&s)),
            (&["", ""].map(String::from)[..], vec![vec!["1", "2"], vec!["3", ""],])
        );
        assert_eq!(csv("", None), None);
    }

    #[test]
    fn dates_and_numbers_read_well() {
        assert_eq!(date(45_000.5), "2023-03-15 12:00");
        assert_eq!((date(1.0 * 45_000.0), date(0.25)), ("2023-03-15".into(), "06:00".into()));
        assert_eq!(moment(1_700_000_000_123), "2023-11-14 22:13:20.123");
        assert_eq!(
            (number(0.1 + 0.2), number(5.0), number(0.0)),
            ("0.3".into(), "5".into(), "0".into())
        );
    }

    fn excel(s: &Scratch, name: &str, cells: &str) -> std::path::PathBuf {
        use std::io::Write;
        let path = s.path().join(name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let sheet = format!("<worksheet><sheetData>{cells}</sheetData></worksheet>");
        for (name, text) in [
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><sheets><sheet name="Ports" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            ("xl/worksheets/sheet1.xml", &sheet),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn excel_sheets_are_read_and_empty_space_costs_nothing() {
        let s = Scratch::new("excel");
        let cells = r#"<row r="2"><c r="B2" t="str"><v>port</v></c><c r="C2" t="str"><v>metres</v></c></row>
            <row r="3"><c r="B3" t="str"><v>Dover</v></c><c r="C3"><v>6.4</v></c></row>
            <row r="5"><c r="C5"><v>7</v></c></row>"#;
        let sheets = workbook(&excel(&s, "a.xlsx", cells), "xlsx").unwrap();
        assert_eq!(
            (sheets[0].name.as_str(), &sheets[0].columns[..]),
            ("Ports", &["port".to_owned(), "metres".into()][..])
        );
        assert_eq!(shown(&sheets[0]), [["Dover", "6.4"], ["", ""], ["", "7"]]);
        // The first and the last cell there can be. Room for all in between would be 550 GB.
        let far = r#"<row r="1"><c r="A1"><v>1</v></c></row><row r="1048576"><c r="XFD1048576"><v>2</v></c></row>"#;
        let sheets = workbook(&excel(&s, "far.xlsx", far), "xlsx").unwrap();
        assert_eq!((sheets[0].rows[0][0].as_str(), sheets[0].total), ("1", Some(1_048_576)));
        assert!(sheets[0].rows.len() * sheets[0].columns.len() <= CELLS);
    }

    #[test]
    fn arrays_become_tables() {
        let s = Scratch::new("npy");
        let head = "{'descr': '<i4', 'fortran_order': False, 'shape': (2, 3), }\n";
        let mut b = b"\x93NUMPY\x01\0".to_vec();
        b.extend((head.len() as u16).to_le_bytes());
        b.extend(head.as_bytes());
        (1..=6i32).for_each(|n| b.extend(n.to_le_bytes()));
        let (sheet, facts) = numpy(&s.file("a.npy", &b)).unwrap();
        assert_eq!(sheet.rows, [["1", "2", "3"], ["4", "5", "6"]]);
        assert_eq!(facts[0].1, "2 × 3");
    }

    #[test]
    fn a_database_shows_its_tables() {
        let s = Scratch::new("db");
        let Some(path) = crate::sys::sqlite::tests::sample(&s) else { return };
        let sheets = database(&path).unwrap();
        assert_eq!((sheets.len(), sheets[0].rows.len(), sheets[0].total), (1, 2, None));
        assert_eq!(sheets[0].numbers, [true, false, false]);
    }

    #[test]
    fn parquet_shows_rows_and_tells_how_many_there_are() {
        use parquet::data_type::{DoubleType, Int64Type};
        use parquet::file::writer::SerializedFileWriter;
        let s = Scratch::new("parquet");
        let path = s.path().join("a.parquet");
        let schema = "message m { required int64 t (TIMESTAMP(MILLIS,true)); optional double p; }";
        let schema =
            std::sync::Arc::new(parquet::schema::parser::parse_message_type(schema).unwrap());
        let file = std::fs::File::create(&path).unwrap();
        let mut w = SerializedFileWriter::new(file, schema, Default::default()).unwrap();
        let mut group = w.next_row_group().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        let times: Vec<i64> = (0..1500).map(|i| i * 1000).collect();
        c.typed::<Int64Type>().write_batch(&times, None, None).unwrap();
        c.close().unwrap();
        let mut c = group.next_column().unwrap().unwrap();
        let there: Vec<i16> = (0..1500).map(|i| i16::from(i != 1)).collect();
        c.typed::<DoubleType>().write_batch(&vec![2.5; 1499], Some(&there), None).unwrap();
        c.close().unwrap();
        group.close().unwrap();
        w.close().unwrap();
        let (sheet, facts) = parquet(&path).unwrap();
        assert_eq!(sheet.columns, ["t", "p"]);
        assert_eq!(sheet.rows[..2], [["1970-01-01 00:00:00", "2.5"], ["1970-01-01 00:00:01", ""]]);
        assert_eq!(
            (sheet.rows.len(), sheet.total, facts[0].1.as_str()),
            (1000, Some(1500), "1,500")
        );
    }

    /// One long row must not make all the others as long.
    #[test]
    fn a_table_costs_only_what_is_in_it() {
        let text = "a\n".repeat(4_000) + &",".repeat(1_000);
        let s = csv(&text, Some(',')).unwrap();
        assert_eq!((s.rows.len(), s.columns.len()), (4_000, 1_001));
        let cells: usize = s.rows.iter().map(Vec::len).sum();
        assert!(cells <= 5_001, "{cells} cells");
        // Nor does what is cut off stay in the memory.
        let long = ",".repeat(1_000_000);
        for (text, named) in [(format!("a\n{long}"), false), (format!("{long}\na\n"), true)] {
            let s = csv(&text, Some(',')).unwrap();
            let row = if named { &s.columns } else { &s.rows[0] };
            assert!(row.len() == WIDEST && row.capacity() < 2 * WIDEST, "{}", row.capacity());
        }
    }

    /// Cells can share a text, so a small file can say the same long one again and again.
    #[test]
    fn shared_texts_do_not_add_up_without_end() {
        let long = "x".repeat(10_000);
        let sheet = from_cells("S".into(), (0..20_000).map(|row| (row, 0, long.clone())));
        assert!(sheet.letters() <= 70 << 20, "{} letters", sheet.letters());
        assert!(!has_room(&[sheet]), "nor may the next sheet begin anew");
    }
}
