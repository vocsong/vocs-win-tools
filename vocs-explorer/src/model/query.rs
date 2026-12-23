//! What is typed into the search box: words, and filters such as `ext:pdf size:>10mb date:week`.

use super::entry::{Entry, Kind};
use crate::sys::time::{DAY, LocalTime, now, start_of_day};

#[derive(Clone, Debug, PartialEq)]
enum Test {
    /// Part of the name, in lower case.
    Word(String),
    /// Has `*` or `?` in it, so it must match the whole name.
    Pattern(String),
    Extension(Vec<String>),
    Kind(Kind),
    Size(std::ops::Bound<u64>, std::ops::Bound<u64>),
    Modified(i64, i64),
    Folder,
    File,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    tests: Vec<(bool, Test)>,
    /// Must be inside the file, in lower case.
    pub text: Option<String>,
    /// Must not be inside the file.
    pub without: bool,
}

impl Query {
    pub fn parse(input: &str) -> Self {
        let mut out = Self::default();
        for (part, quoted) in split(input) {
            let (wanted, body) = match part.strip_prefix('-') {
                Some(rest) if !rest.is_empty() && !quoted => (false, rest),
                _ => (true, part.as_str()),
            };
            let lower = body.to_lowercase();
            let test = match lower.split_once(':') {
                Some((_, "")) => continue, // Still being typed.
                Some(("text" | "content" | "in", value)) => {
                    out.text = Some(value.to_owned());
                    out.without = !wanted;
                    continue;
                }
                Some((name, value)) => {
                    filter(name, value).unwrap_or_else(|| Test::Word(lower.clone()))
                }
                None if lower.contains(['*', '?']) => Test::Pattern(lower),
                None => Test::Word(lower),
            };
            out.tests.push((wanted, test));
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.tests.is_empty() && self.text.is_none()
    }

    /// Everything but the contents of the file.
    pub fn matches(&self, e: &Entry) -> bool {
        self.tests.iter().all(|(wanted, test)| {
            let hit = match test {
                Test::Word(word) => contains(&e.name, word),
                Test::Pattern(pattern) => glob(pattern, &e.name.to_lowercase()),
                Test::Extension(list) => {
                    list.iter().any(|x| e.extension().eq_ignore_ascii_case(x)) && !e.is_folder()
                }
                Test::Kind(kind) => e.kind == *kind,
                Test::Size(least, most) => {
                    use std::ops::RangeBounds;
                    !e.is_folder() && (*least, *most).contains(&e.size)
                }
                Test::Modified(from, to) => (*from..*to).contains(&e.modified),
                Test::Folder => e.is_folder(),
                Test::File => !e.is_folder(),
            };
            hit == *wanted
        })
    }

    /// The words to mark in names.
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.tests.iter().filter_map(|(wanted, test)| match test {
            Test::Word(word) if *wanted => Some(word.as_str()),
            _ => None,
        })
    }
}

/// Words are separated by spaces, except inside quotes.
fn split(input: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let (mut part, mut quoted, mut inside) = (String::new(), false, false);
    for c in input.chars() {
        match c {
            '"' => {
                inside = !inside;
                quoted |= part.is_empty();
            }
            c if c.is_whitespace() && !inside => {
                if !part.is_empty() {
                    out.push((std::mem::take(&mut part), quoted));
                }
                quoted = false;
            }
            c => part.push(c),
        }
    }
    if !part.is_empty() {
        out.push((part, quoted));
    }
    out
}

fn filter(name: &str, value: &str) -> Option<Test> {
    match name {
        "ext" | "type" => Some(Test::Extension(
            value.split(',').map(|x| x.trim_matches('.').to_owned()).collect(),
        )),
        "kind" | "is" => match value {
            "folder" | "dir" => Some(Test::Folder),
            "file" => Some(Test::File),
            "image" | "photo" => Some(Test::Kind(Kind::Picture)),
            "music" | "sound" => Some(Test::Kind(Kind::Audio)),
            "3d" | "model" => Some(Test::Kind(Kind::Model)),
            "exe" | "app" => Some(Test::Kind(Kind::Program)),
            _ => Kind::ALL
                .into_iter()
                .find(|k| k.name().to_lowercase() == value.trim_end_matches('s'))
                .or_else(|| Kind::ALL.into_iter().find(|k| k.name().to_lowercase() == value))
                .map(Test::Kind),
        },
        "size" => {
            use std::ops::Bound::{Excluded, Included, Unbounded};
            let (sign, number) = sign(value);
            let n = size(number)?;
            let limit =
                if value.as_bytes().get(1) == Some(&b'=') { Included(n) } else { Excluded(n) };
            Some(match sign {
                '>' => Test::Size(limit, Unbounded),
                '<' => Test::Size(Unbounded, limit),
                // About this much. Nobody knows sizes to the byte.
                _ => Test::Size(Included(n - n / 10), Included(n.saturating_add(n / 10))),
            })
        }
        "date" | "modified" => dates(value),
        _ => None,
    }
}

fn sign(value: &str) -> (char, &str) {
    match value.as_bytes().first() {
        Some(b'>') => ('>', value[1..].trim_start_matches('=')),
        Some(b'<') => ('<', value[1..].trim_start_matches('=')),
        _ => ('=', value),
    }
}

fn size(text: &str) -> Option<u64> {
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let number: f64 = text[..end].parse().ok()?;
    let unit: u64 = match text[end..].trim() {
        "" | "b" => 1,
        "k" | "kb" => 1 << 10,
        "m" | "mb" => 1 << 20,
        "g" | "gb" => 1 << 30,
        "t" | "tb" => 1 << 40,
        _ => return None,
    };
    if !text[..end].contains('.') {
        return text[..end].parse::<u64>().ok()?.checked_mul(unit);
    }
    Some((number * unit as f64) as u64)
}

fn dates(value: &str) -> Option<Test> {
    let today = start_of_day(now());
    let since =
        |days: i64| Some(Test::Modified(start_of_day(today - days * DAY + DAY / 2), i64::MAX));
    match value {
        "today" => return since(0),
        "yesterday" => {
            return Some(Test::Modified(start_of_day(today - DAY / 2), today));
        }
        "week" => return since(7),
        "month" => return since(31),
        "year" => return since(366),
        _ => {}
    }
    let (sign, day) = sign(value);
    let mut parts = day.split(['-', '/', '.']).map(str::parse::<u16>);
    let year = parts.next()?.ok().filter(|y| (1601..9999).contains(y))?;
    let month = parts.next().transpose().ok()?;
    let date = parts.next().transpose().ok()?;
    let from = LocalTime::day(year, month.unwrap_or(1), date.unwrap_or(1))?;
    let to = match (month, date) {
        (None, _) => LocalTime::day(year + 1, 1, 1)?,
        (Some(12), None) => LocalTime::day(year + 1, 1, 1)?,
        (Some(m), None) => LocalTime::day(year, m + 1, 1)?,
        (Some(_), Some(_)) => start_of_day(from + DAY + DAY / 2),
    };
    Some(match sign {
        '>' => Test::Modified(from, i64::MAX),
        '<' => Test::Modified(i64::MIN, from),
        _ => Test::Modified(from, to),
    })
}

/// Whether `text` has `lower` in it, whatever the capitals. Allocates only for other alphabets.
pub fn contains(text: &str, lower: &str) -> bool {
    find(text, lower).is_some()
}

/// Where `lower` is in `text`, in bytes.
pub fn find(text: &str, lower: &str) -> Option<usize> {
    let (t, l) = (text.as_bytes(), lower.as_bytes());
    if text.is_ascii() {
        if l.is_empty() {
            return Some(0);
        }
        return t.windows(l.len()).position(|w| w.eq_ignore_ascii_case(l));
    }
    // Lower case can have another length, so go letter by letter to keep the position right.
    text.char_indices().map(|(i, _)| i).find(|&i| {
        let mut rest = text[i..].chars().flat_map(char::to_lowercase);
        lower.chars().all(|c| rest.next() == Some(c))
    })
}

/// `*` is anything, `?` is one letter.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if let Some((at, from)) = star {
            // Let the last star take one letter more.
            star = Some((at, from + 1));
            i = at + 1;
            j = from + 1;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|&c| c == '*')
}

#[cfg(test)]
mod tests {
    use super::super::entry::FOLDER;
    use super::*;

    fn hits(query: &str, name: &str) -> bool {
        Query::parse(query).matches(&Entry::new(name, 0))
    }

    #[test]
    fn words_match_in_any_order_and_case() {
        assert!(hits("report 2026", "2026 Annual Report.pdf"));
        assert!(!hits("report 2025", "2026 Annual Report.pdf"));
        assert!(!hits("-draft", "Draft.txt") && hits("-draft", "Final.txt"));
        assert!(
            hits("\"annual report\"", "The Annual Report")
                && !hits("\"annual report\"", "annual  report")
        );
        assert!(hits("ÜBER", "über.txt") && hits("überall", "ÜBERALL"));
        assert!(Query::parse("  ").is_empty());
    }

    #[test]
    fn stars_match_the_whole_name() {
        assert!(hits("*.rs", "main.rs") && !hits("*.rs", "main.rst"));
        assert!(hits("img_????.jpg", "IMG_0042.JPG") && hits("*a*b", "xxaxxabxb"));
        assert!(!hits("a*", "ba"));
    }

    #[test]
    fn filters_look_at_the_rest() {
        let mut e = Entry::new("film.mkv", 0);
        e.size = 5 << 30;
        e.modified = now();
        let is = |q: &str| Query::parse(q).matches(&e);
        assert!(is("ext:mkv") && is("ext:.mp4,mkv") && !is("ext:mp4") && is("-ext:mp4"));
        assert!(is("kind:video") && is("kind:videos") && !is("kind:picture") && is("is:file"));
        assert!(is("size:>4gb") && !is("size:<1.5gb") && is("size:5gb"));
        assert!(is("date:today") && !is("date:yesterday") && is("date:week") && is("date:>2020"));
        assert!(!is("date:2020-05") && !is("date:<2020-01-01"));
        assert!(is("ext:"), "a half-typed filter hides nothing");
        assert!(!is("foo:bar") && hits("a:b", "xa:b"));
        assert!(Query::parse("is:folder").matches(&Entry::new("x", FOLDER)));
        assert_eq!(Query::parse("text:Hello ext:rs").text.as_deref(), Some("hello"));
        let not = Query::parse("-text:todo");
        assert_eq!((not.text.as_deref(), not.without), (Some("todo"), true));
        assert_eq!(Query::parse("text:\"two words\"").text.as_deref(), Some("two words"));
    }

    #[test]
    fn strict_and_inclusive_sizes() {
        for size in [0, 10, u64::MAX] {
            let mut e = Entry::new("a", 0);
            e.size = size;
            for op in [">", "<", ">=", "<="] {
                assert_eq!(
                    Query::parse(&format!("size:{op}{size}")).matches(&e),
                    op.ends_with('=')
                );
            }
        }
    }

    #[test]
    fn finds_the_place_to_mark() {
        assert_eq!(find("Annual", "nual"), Some(2));
        assert_eq!(find("Ünal", "nal"), Some(2));
        assert_eq!(find("abc", "x"), None);
    }
}
