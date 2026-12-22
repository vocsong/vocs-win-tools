//! What a file looks like, without opening it.

use super::images::{self, Image};
use super::walk::long;
use std::io::Read;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peek {
    pub size: Option<u64>,
    /// Seconds since 1970.
    pub changed: Option<i64>,
    /// How many things are in a folder.
    pub inside: Option<usize>,
    pub picture: Option<Image>,
    /// The first lines.
    pub text: Option<String>,
}

const MOST_TEXT: usize = 16 * 1024;
const MOST_LINES: usize = 60;

/// Needs `Com` on this thread.
pub fn peek(path: &str, size: i32) -> Peek {
    let Ok(about) = std::fs::metadata(long(path)) else { return Peek::default() };
    let changed = about
        .modified()
        .ok()
        .and_then(|t| Some(t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64));
    if about.is_dir() {
        let inside = std::fs::read_dir(long(path)).ok().map(Iterator::count);
        return Peek { changed, inside, ..Peek::default() };
    }
    let text = text(path);
    // Windows draws text files as a tiny page nobody can read.
    let picture = if text.is_none() { images::thumbnail(path, size) } else { None };
    Peek { size: Some(about.len()), changed, inside: None, picture, text }
}

/// Only files that are here. Reading one that is in the cloud would download it.
fn text(path: &str) -> Option<String> {
    use std::os::windows::fs::MetadataExt;
    const ELSEWHERE: u32 = 0x0040_0000 | 0x0004_0000 | 0x0000_1000;
    let path = long(path);
    if std::fs::metadata(&path).ok()?.file_attributes() & ELSEWHERE != 0 {
        return None;
    }
    let mut data = Vec::new();
    std::fs::File::open(path).ok()?.take(MOST_TEXT as u64).read_to_end(&mut data).ok()?;
    readable(&data)
}

fn readable(data: &[u8]) -> Option<String> {
    let text = match data {
        [0xFF, 0xFE, rest @ ..] => {
            let units = rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
            char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect()
        }
        _ if data.contains(&0) => return None,
        _ => {
            let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
            match std::str::from_utf8(data) {
                Ok(text) => text.to_owned(),
                // Cut in the middle of a letter.
                Err(e) if data.len() - e.valid_up_to() < 4 => {
                    String::from_utf8_lossy(&data[..e.valid_up_to()]).into_owned()
                }
                Err(_) => {
                    let odd = data.iter().filter(|&&b| b < 9 || (14..32).contains(&b)).count();
                    if odd > 0 || data.starts_with(b"%PDF") {
                        return None;
                    }
                    String::from_utf8_lossy(data).into_owned()
                }
            }
        }
    };
    if text.starts_with("%PDF") || text.trim().is_empty() {
        return None;
    }
    let lines: Vec<String> = text
        .lines()
        .take(MOST_LINES)
        .map(|l| l.chars().take(240).collect::<String>().replace('\t', "    "))
        .collect();
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_told_from_everything_else() {
        assert_eq!(readable(b"one\r\n\ttwo").as_deref(), Some("one\n    two"));
        assert_eq!(readable(b"\xEF\xBB\xBFhi").as_deref(), Some("hi"));
        assert_eq!(readable(b"\xFF\xFEh\0i\0").as_deref(), Some("hi"));
        assert_eq!(readable("cut é".as_bytes().split_last().unwrap().1).as_deref(), Some("cut "));
        assert_eq!(readable(b"MZ\x90\0\x03"), None);
        assert_eq!(readable(b"%PDF-1.7 ..."), None);
        assert_eq!(readable(b""), None);
        let long = "x\n".repeat(500);
        assert_eq!(readable(long.as_bytes()).unwrap().lines().count(), MOST_LINES);
    }

    #[test]
    fn folders_say_how_much_is_in_them() {
        let peek = peek(r"C:\Windows", 64);
        assert!(peek.inside.unwrap() > 10 && peek.changed.is_some() && peek.size.is_none());
        assert_eq!(super::peek(r"C:\no such thing", 64), Peek::default());
    }
}
