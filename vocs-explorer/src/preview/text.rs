//! Text of any encoding, cut into lines, with its colours.

use super::code::{self, Language, Token};
use std::ops::Range;

/// More is not read. It would be megabytes of text that nobody scrolls through in a preview.
pub const MOST: usize = 8 << 20;

#[derive(Clone, Debug, Default)]
pub struct Text {
    pub text: String,
    /// Without the line ends.
    pub lines: Vec<Range<u32>>,
    pub language: Option<&'static Language>,
    /// Where each token begins. It ends where the next one begins.
    pub tokens: Vec<(u32, Token)>,
    pub encoding: &'static str,
    /// There is more in the file.
    pub cut: bool,
}

impl Text {
    pub fn new(text: String, extension: &str) -> Self {
        let language = code::language(extension, text.lines().next().unwrap_or_default());
        Self::with(text, language)
    }

    pub fn with(text: String, language: Option<&'static Language>) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        for end in memchr::memchr_iter(b'\n', text.as_bytes()) {
            let trimmed = if text[start..end].ends_with('\r') { end - 1 } else { end };
            lines.push(start as u32..trimmed as u32);
            start = end + 1;
        }
        if start < text.len() || lines.is_empty() {
            lines.push(start as u32..text.len() as u32);
        }
        let tokens = language.map_or_else(Vec::new, |l| l.tokens(&text));
        Self { text, lines, language, tokens, encoding: "UTF-8", cut: false }
    }

    pub fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", |r| &self.text[r.start as usize..r.end as usize])
    }

    /// The pieces of a part of the text, each in one colour.
    pub fn pieces(&self, part: Range<u32>) -> Vec<(Range<usize>, Token)> {
        let mut out = Vec::new();
        let first = self.tokens.partition_point(|(at, _)| *at <= part.start);
        let mut token = first.checked_sub(1).map_or(Token::Plain, |i| self.tokens[i].1);
        let mut at = part.start;
        for (next, following) in &self.tokens[first..] {
            if *next >= part.end {
                break;
            }
            if *next > at {
                out.push((at as usize..*next as usize, token));
            }
            at = *next;
            token = *following;
        }
        if at < part.end {
            out.push((at as usize..part.end as usize, token));
        }
        out
    }
}

/// Text and the name of its encoding.
pub fn decode(bytes: &[u8]) -> (String, &'static str) {
    let wide = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let units = bytes.as_chunks::<2>().0.iter().map(|c| read(*c));
        char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect::<String>()
    };
    match bytes {
        [0xEF, 0xBB, 0xBF, rest @ ..] => (String::from_utf8_lossy(rest).into_owned(), "UTF-8"),
        [0xFF, 0xFE, rest @ ..] => (wide(rest, u16::from_le_bytes), "UTF-16"),
        [0xFE, 0xFF, rest @ ..] => (wide(rest, u16::from_be_bytes), "UTF-16 BE"),
        _ => match std::str::from_utf8(bytes) {
            Ok(text) => (text.to_owned(), "UTF-8"),
            // Only the last letter is cut in half, and there were others like it before.
            Err(e)
                if bytes.len() - e.valid_up_to() < 4
                    && e.error_len().is_none()
                    && !bytes[..e.valid_up_to()].is_ascii() =>
            {
                (String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned(), "UTF-8")
            }
            Err(_) if looks_wide(bytes) => (wide(bytes, u16::from_le_bytes), "UTF-16"),
            Err(_) => (bytes.iter().map(|&b| western(b)).collect(), "Windows-1252"),
        },
    }
}

/// UTF-16 without a mark at the start has a zero in every second place.
fn looks_wide(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let zeros = head.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
    head.len() >= 4 && zeros * 10 > head.len() / 2 * 7
}

/// The usual encoding of Windows before Unicode.
fn western(b: u8) -> char {
    const UPPER: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    if (0x80..0xA0).contains(&b) { UPPER[usize::from(b - 0x80)] } else { char::from(b) }
}

/// Whether this is something to read, judging by the start of the file.
pub fn is_text(head: &[u8]) -> bool {
    if matches!(head, [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..]) || looks_wide(head) {
        return true;
    }
    let odd = head.iter().filter(|&&b| b < 32 && !matches!(b, 7..=13 | 27)).count();
    memchr::memchr(0, head).is_none() && odd * 50 <= head.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_are_recognised() {
        let wide = |text: &str| text.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        assert_eq!(decode("ü".as_bytes()), ("ü".into(), "UTF-8"));
        assert_eq!(decode(b"\xEF\xBB\xBFx"), ("x".into(), "UTF-8"));
        assert_eq!(decode(&wide("\u{FEFF}hü")), ("hü".into(), "UTF-16"));
        assert_eq!(decode(b"caf\xE9 \x80"), ("café €".into(), "Windows-1252"));
        assert_eq!(decode(b"caf\xE9"), ("café".into(), "Windows-1252"));
        assert_eq!(decode(&"漢字".as_bytes()[..5]), ("漢".into(), "UTF-8"));
        assert!(is_text(b"hello\n") && is_text(&wide("hello world")) && is_text(b""));
        assert!(!is_text(b"\x7fELF\x02\x01\x01\0\0\0") && !is_text(&[1, 2, 3, 4]));
    }

    #[test]
    fn lines_and_pieces_fit_together() {
        let t = Text::new("fn a() {\r\n  // hi\n}\n".into(), "rs");
        let lines: Vec<&str> = (0..t.lines.len()).map(|i| t.line(i)).collect();
        assert_eq!(lines, ["fn a() {", "  // hi", "}"]);
        let pieces = t.pieces(t.lines[1].clone());
        let told: Vec<_> = pieces.iter().map(|(r, k)| (&t.text[r.clone()], *k)).collect();
        assert_eq!(told, [("  ", Token::Plain), ("// hi", Token::Comment)]);
        assert_eq!(Text::new(String::new(), "").lines.len(), 1);
    }
}
