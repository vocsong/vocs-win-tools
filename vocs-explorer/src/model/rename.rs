//! New names for many files at once.

use std::collections::HashSet;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    /// Replaced by `with` wherever it is in the name. Empty leaves the name alone.
    pub find: String,
    pub with: String,
    /// The whole name before the ending. `{name}` is the old one, `{n}` counts, `{n:3}` with zeros.
    pub pattern: String,
    pub start: usize,
}

impl Rule {
    pub fn new() -> Self {
        Self { pattern: "{name}".into(), start: 1, ..Self::default() }
    }

    /// The new names, in the same order.
    pub fn apply(&self, names: &[(String, bool)]) -> Vec<String> {
        let each = |(i, (name, folder)): (usize, &(String, bool))| {
            // A dot at the front is not an ending, and folders have none.
            let dot = name.rfind('.').filter(|&d| d > 0 && !folder).unwrap_or(name.len());
            let (stem, ending) = name.split_at(dot);
            let stem = if self.find.is_empty() {
                stem.to_owned()
            } else {
                stem.replace(&self.find, &self.with)
            };
            format!("{}{ending}", fill(&self.pattern, &stem, self.start + i))
        };
        names.iter().enumerate().map(each).collect()
    }
}

fn fill(pattern: &str, name: &str, n: usize) -> String {
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|c| open + c) else { break };
        out.push_str(&rest[..open]);
        match rest[open + 1..close].split_once(':').unwrap_or((&rest[open + 1..close], "")) {
            ("name", _) => out.push_str(name),
            ("n", width) => {
                let width = width.parse().unwrap_or(1).min(20);
                out.push_str(&format!("{n:0width$}"));
            }
            _ => out.push_str(&rest[open..=close]),
        }
        rest = &rest[close + 1..];
    }
    out + rest
}

const SIGNS: [char; 9] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Names of devices, also with an ending.
fn is_reserved(name: &str) -> bool {
    const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];
    let stem = name.split('.').next().unwrap_or_default().to_lowercase();
    let number = |n: &str| matches!(n, "¹" | "²" | "³") || matches!(n.as_bytes(), [b'1'..=b'9']);
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(number);
    RESERVED.contains(&stem.as_str()) || numbered("com") || numbered("lpt")
}

/// The nearest name that Windows takes. Other systems allow nearly everything, and after a colon
/// Windows would write beside the contents of another file.
pub fn allowed(name: &str) -> String {
    let fine = |c: char| !c.is_control() && !SIGNS.contains(&c);
    let mut out: String = name.chars().map(|c| if fine(c) { c } else { '_' }).collect();
    if out.ends_with(['.', ' ']) {
        out.pop();
        out.push('_');
    }
    if is_reserved(&out) {
        out.insert(out.find('.').unwrap_or(out.len()), '_');
    }
    out
}

/// Why Windows would refuse this name.
pub fn problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("A name is needed")
    } else if name.contains(SIGNS) {
        Some("A name cannot have \\ / : * ? \" < > |")
    } else if name.chars().any(|c| c.is_control()) {
        Some("A name cannot have control characters")
    } else if name.ends_with(['.', ' ']) {
        Some("A name cannot end with a dot or a space")
    } else if is_reserved(name) {
        Some("Windows keeps this name for itself")
    } else if name.encode_utf16().count() > 255 {
        Some("The name is too long")
    } else {
        None
    }
}

/// What is wrong with this set of new names, if anything. `taken` are the other names in the folder.
pub fn conflict(new: &[String], taken: &HashSet<String>) -> Option<String> {
    let mut seen = HashSet::new();
    for name in new {
        if let Some(why) = problem(name) {
            return Some(why.to_owned());
        }
        let lower = name.to_lowercase();
        if taken.contains(&lower) || !seen.insert(lower) {
            return Some(format!("There would be two files called {name}"));
        }
    }
    None
}

/// `name (2).txt`, or the first number after it that is free.
pub fn free(name: &str, folder: bool, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let dot = name.rfind('.').filter(|&d| d > 0 && !folder).unwrap_or(name.len());
    let (stem, ending) = name.split_at(dot);
    (2..).map(|n| format!("{stem} ({n}){ending}")).find(|n| !taken(n)).expect("endless")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(names: &[&str]) -> Vec<(String, bool)> {
        names.iter().map(|n| ((*n).to_owned(), false)).collect()
    }

    #[test]
    fn counts_and_keeps_the_ending() {
        let rule = Rule { pattern: "Trip {n:3}".into(), start: 9, ..Rule::new() };
        assert_eq!(rule.apply(&files(&["a.JPG", "b.png"])), ["Trip 009.JPG", "Trip 010.png"]);
        let rule = Rule { find: "IMG_".into(), with: "Photo ".into(), ..Rule::new() };
        assert_eq!(rule.apply(&files(&["IMG_1.jpg", ".env"])), ["Photo 1.jpg", ".env"]);
        assert_eq!(rule.apply(&[("IMG_v1.2".into(), true)]), ["Photo v1.2"]);
        let odd = Rule { pattern: "{what} {name} {".into(), ..Rule::new() };
        assert_eq!(odd.apply(&files(&["a.b"])), ["{what} a {.b"]);
    }

    #[test]
    fn a_name_from_elsewhere_becomes_one_that_windows_takes() {
        for (name, near) in [
            ("a b.txt", "a b.txt"),
            ("what?.txt", "what_.txt"),
            ("a.txt:Zone.Identifier", "a.txt_Zone.Identifier"),
            ("NUL.tar.gz", "NUL_.tar.gz"),
            ("com1", "com1_"),
            ("LPT².txt", "LPT²_.txt"),
            ("end. ", "end._"),
            ("...", ".._"),
            ("a\tb", "a_b"),
        ] {
            assert_eq!(allowed(name), near);
            assert_eq!(problem(near), None, "{near}");
        }
    }

    #[test]
    fn bad_names_are_caught_before_windows_sees_them() {
        for bad in ["", "a/b", "nul", "NUL.txt", "com1", "end.", "end ", "a\tb"] {
            assert!(problem(bad).is_some(), "{bad:?}");
        }
        for good in ["a", ".env", "console", "com10", "ü 1.txt"] {
            assert_eq!(problem(good), None, "{good:?}");
        }
        let taken = HashSet::from(["b.txt".to_owned()]);
        assert!(conflict(&["B.txt".into()], &taken).is_some());
        assert!(conflict(&["a".into(), "A".into()], &taken).is_some());
        assert_eq!(conflict(&["a".into(), "c".into()], &taken), None);
    }

    #[test]
    fn finds_a_free_name() {
        let taken = |n: &str| ["a.txt", "a (2).txt", "v1.2"].contains(&n);
        assert_eq!(free("a.txt", false, taken), "a (3).txt");
        assert_eq!(free("v1.2", true, taken), "v1.2 (2)");
        assert_eq!(free("new", false, taken), "new");
    }
}
