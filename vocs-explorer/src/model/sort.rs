//! Putting files in order the way people count: 2 before 10, and capitals do not matter.

use super::entry::Entry;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum By {
    #[default]
    Name,
    Modified,
    Kind,
    Size,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sort {
    pub by: By,
    pub descending: bool,
}

/// Bytes that compare like the name reads. Numbers are written as their length and then their
/// digits, so that comparing bytes compares values.
pub fn key(name: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len() + 8);
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            let mut end = i;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let digits = &bytes[i..end];
            let zeros = digits.iter().take_while(|&&d| d == b'0').count().min(digits.len() - 1);
            let digits = &digits[zeros..];
            out.extend([b'0', digits.len().min(255) as u8]);
            out.extend(digits);
            i = end;
        } else if b.is_ascii() {
            out.push(b.to_ascii_lowercase());
            i += 1;
        } else {
            let c = name[i..].chars().next().expect("not at the end");
            let mut buffer = [0; 4];
            for lower in c.to_lowercase() {
                out.extend(lower.encode_utf8(&mut buffer).as_bytes());
            }
            i += c.len_utf8();
        }
    }
    out
}

/// Positions of the entries, sorted. Folders always come first.
pub fn order(entries: &[Entry], which: Vec<u32>, sort: Sort) -> Vec<u32> {
    let mut keyed: Vec<(Vec<u8>, u32)> = which
        .into_par_iter()
        .with_min_len(2048)
        .map(|i| (key(&entries[i as usize].name), i))
        .collect();
    let compare = |a: &(Vec<u8>, u32), b: &(Vec<u8>, u32)| {
        let (x, y) = (&entries[a.1 as usize], &entries[b.1 as usize]);
        let folders = y.is_folder().cmp(&x.is_folder());
        let main = match sort.by {
            By::Name => Ordering::Equal,
            By::Modified => x.modified.cmp(&y.modified),
            By::Size => x.size.cmp(&y.size),
            By::Kind => x.kind.cmp(&y.kind).then_with(|| {
                x.extension().to_ascii_lowercase().cmp(&y.extension().to_ascii_lowercase())
            }),
        };
        let name =
            a.0.cmp(&b.0).then_with(|| x.name.cmp(&y.name)).then_with(|| x.below.cmp(&y.below));
        let turn = |o: Ordering| if sort.descending { o.reverse() } else { o };
        let rest = if sort.by == By::Name { turn(name) } else { turn(main).then(name) };
        folders.then(rest)
    };
    keyed.par_sort_unstable_by(compare);
    keyed.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::super::entry::FOLDER;
    use super::*;

    fn names(entries: &[Entry], sort: Sort) -> Vec<&str> {
        let all = (0..entries.len() as u32).collect();
        order(entries, all, sort).into_iter().map(|i| &*entries[i as usize].name).collect()
    }

    #[test]
    fn numbers_count_and_capitals_do_not() {
        let entries: Vec<Entry> =
            ["b10.txt", "B2.txt", "a", "Ä", "b002.txt", "b1.txt"].map(|n| Entry::new(n, 0)).into();
        let sort = Sort::default();
        assert_eq!(names(&entries, sort), ["a", "b1.txt", "B2.txt", "b002.txt", "b10.txt", "Ä"]);
    }

    #[test]
    fn huge_numbers_do_not_overflow() {
        let long = "9".repeat(400);
        assert!(key(&long) > key("8"));
    }

    #[test]
    fn folders_stay_on_top_in_both_directions() {
        let mut entries = vec![
            Entry::new("small", 0),
            Entry::new("dir1", FOLDER),
            Entry::new("large", 0),
            Entry::new("dir2", FOLDER),
        ];
        entries[0].size = 1;
        entries[2].size = 9;
        let by_size = |descending| Sort { by: By::Size, descending };
        assert_eq!(names(&entries, by_size(true)), ["dir1", "dir2", "large", "small"]);
        assert_eq!(names(&entries, by_size(false)), ["dir1", "dir2", "small", "large"]);
    }
}
