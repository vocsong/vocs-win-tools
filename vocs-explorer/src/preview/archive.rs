//! What is inside an archive, without unpacking it.

use super::text::Text;
use super::{Loaded, View};
use crate::model::entry::Kind;
use crate::model::format::{bytes, count};
use crate::sys::{long, ops};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::Stdio;

/// One line. They are in order, with everything in a folder right below it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub depth: u16,
    pub name: String,
    pub kind: Kind,
    /// For folders, all they hold.
    pub size: u64,
}

const MOST: usize = 20_000;

pub fn load(path: &Path, ending: &str) -> Option<Loaded> {
    let list = zip(path).or_else(|| if ending == "gz" { None } else { other(path) });
    let Some(list) = list.or_else(|| (ending == "gz").then(|| other(path)).flatten()) else {
        return single(path, ending);
    };
    let files = list.iter().filter(|(name, _)| !name.ends_with('/')).count();
    let size: u64 = list.iter().map(|(_, size)| size).sum();
    let more = if list.len() >= MOST { " or more" } else { "" };
    let facts = vec![
        ("Files", format!("{}{more}", count(files as u64))),
        ("Unpacked", format!("{}{more}", bytes(size))),
    ];
    Some(Loaded::with(View::Archive(tree(&list)), facts))
}

fn zip(path: &Path) -> Option<Vec<(String, u64)>> {
    let file = BufReader::new(std::fs::File::open(long(path)).ok()?);
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let mut out = Vec::new();
    for i in 0..zip.len().min(MOST) {
        let f = zip.by_index_raw(i).ok()?;
        out.push((f.name().replace('\\', "/"), f.size()));
    }
    Some(out)
}

/// 7z, rar, tar and many more, listed by the archiver that comes with Windows.
fn other(path: &Path) -> Option<Vec<(String, u64)>> {
    let mut tar = ops::tar();
    let mut child =
        tar.arg("-tvf").arg(path).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = Vec::new();
    for line in BufReader::new(child.stdout.take()?).split(b'\n') {
        let Ok(line) = line else { break };
        out.extend(listed(&String::from_utf8_lossy(&line)));
        if out.len() >= MOST {
            break;
        }
    }
    // Reading on would unpack the whole archive for nothing.
    let _ = child.kill();
    let _ = child.wait();
    (!out.is_empty()).then_some(out)
}

/// `-rw-r--r--  0 me  us  123 Dec  1 10:00 some/name`
fn listed(line: &str) -> Option<(String, u64)> {
    let mut rest = line.trim_end_matches('\r');
    let mut fields = [""; 8];
    for f in &mut fields {
        rest = rest.trim_start();
        let end = rest.find(' ')?;
        *f = &rest[..end];
        rest = &rest[end..];
    }
    let name = rest.trim_start();
    let name = name.split(" -> ").next()?.trim_start_matches("./");
    let folder = fields[0].starts_with('d') && !name.ends_with('/');
    let name = if folder { format!("{name}/") } else { name.to_owned() };
    (!name.is_empty() && name != "/").then(|| (name, fields[4].parse().unwrap_or(0)))
}

/// A single packed file, such as `log.txt.gz`. Shows what is in it.
fn single(path: &Path, ending: &str) -> Option<Loaded> {
    if ending != "gz" {
        return None;
    }
    let mut out = Vec::new();
    let file = std::fs::File::open(long(path)).ok()?;
    let mut reader = flate2::read::GzDecoder::new(file).take(super::text::MOST as u64);
    let read = reader.read_to_end(&mut out);
    if (read.is_err() && out.is_empty()) || !super::text::is_text(&out[..out.len().min(8192)]) {
        return None;
    }
    let inner = path.file_stem()?.to_string_lossy().into_owned();
    let (text, _) = super::text::decode(&out);
    let text = Text::new(text, crate::model::entry::extension(&inner));
    let facts = vec![("Inside", inner), ("Lines", count(text.lines.len() as u64))];
    Some(Loaded::with(View::Text(text), facts))
}

#[derive(Default)]
struct Folder {
    folders: BTreeMap<String, Folder>,
    files: BTreeMap<String, u64>,
    size: u64,
}

fn tree(list: &[(String, u64)]) -> Vec<Item> {
    let mut root = Folder::default();
    for (path, size) in list {
        let mut at = &mut root;
        let (folders, file) = path.rsplit_once('/').unwrap_or(("", path));
        // Names made to be deep would use up the stack below.
        for part in folders.split('/').filter(|p| !p.is_empty()).take(100) {
            at = at.folders.entry(part.to_owned()).or_default();
            at.size += size;
        }
        if !file.is_empty() {
            at.files.insert(file.to_owned(), *size);
        }
    }
    let mut out = Vec::new();
    write(&root, 0, &mut out);
    out
}

fn write(f: &Folder, depth: u16, out: &mut Vec<Item>) {
    for (name, inner) in &f.folders {
        out.push(Item { depth, name: name.clone(), kind: Kind::Folder, size: inner.size });
        write(inner, depth + 1, out);
    }
    for (name, size) in &f.files {
        let kind = Kind::of(crate::model::entry::extension(name));
        out.push(Item { depth, name: name.clone(), kind, size: *size });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::testing::Scratch;
    use std::io::Write;

    fn names(l: &Loaded) -> Vec<String> {
        let View::Archive(items) = &l.view else { panic!("not an archive") };
        items
            .iter()
            .map(|i| format!("{}{} {}", " ".repeat(i.depth.into()), i.name, i.size))
            .collect()
    }

    #[test]
    fn folders_come_first_and_know_their_size() {
        let s = Scratch::new("inside");
        let path = s.path().join("a.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for (name, size) in [("b.txt", 3), ("x/y/deep.rs", 5), ("x/a.txt", 7)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(&vec![b'a'; size]).unwrap();
        }
        zip.finish().unwrap();
        let l = load(&path, "zip").unwrap();
        assert_eq!(names(&l), ["x 12", " y 5", "  deep.rs 5", " a.txt 7", "b.txt 3"]);
        assert_eq!(l.facts[1].1, "15 B");
    }

    #[test]
    fn other_archives_are_listed_by_windows() {
        let s = Scratch::new("tar");
        s.file(r"dir\one two.txt", b"hello");
        for (name, ending) in [("a.tar.gz", "gz"), ("a.7z", "7z")] {
            let path = s.path().join(name);
            let made = ops::tar()
                .args(["-a", "-cf"])
                .arg(&path)
                .arg("-C")
                .arg(s.path())
                .arg("dir")
                .status();
            assert!(made.unwrap().success());
            let l = load(&path, ending).unwrap();
            assert_eq!(names(&l), ["dir 5", " one two.txt 5"], "{name}");
        }
    }

    #[test]
    fn a_packed_text_is_shown_as_text() {
        let s = Scratch::new("gz");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(b"{\"a\": 1}\n").unwrap();
        let l = load(&s.file("a.json.gz", &gz.finish().unwrap()), "gz").unwrap();
        let View::Text(t) = &l.view else { panic!() };
        assert_eq!((t.line(0), t.language.unwrap().name), ("{\"a\": 1}", "JSON"));
    }
}
