//! Folders that were opened, so that a few letters are enough to get back to them.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub path: PathBuf,
    pub times: u32,
    pub last: i64,
}

const MOST: usize = 300;

pub fn add(visits: &mut Vec<Visit>, path: &Path, now: i64) {
    match visits.iter_mut().find(|v| v.path == path) {
        Some(v) => {
            v.times = v.times.saturating_add(1);
            v.last = now;
        }
        None => visits.push(Visit { path: path.to_owned(), times: 1, last: now }),
    }
    if visits.len() > MOST {
        let least = (0..visits.len())
            .min_by(|&a, &b| score(&visits[a], now).total_cmp(&score(&visits[b], now)));
        visits.swap_remove(least.expect("not empty"));
    }
}

/// Often and lately both count.
pub fn score(v: &Visit, now: i64) -> f64 {
    let days = (now - v.last).max(0) as f64 / crate::sys::time::DAY as f64;
    f64::from(v.times) / (1.0 + days / 3.0)
}

/// The best matches first. Without any letters, the folders used most.
pub fn find<'a>(visits: &'a [Visit], typed: &str, now: i64) -> Vec<&'a Path> {
    let words: Vec<String> = typed.to_lowercase().split_whitespace().map(str::to_owned).collect();
    let mut hits: Vec<(f64, &Path)> = visits
        .iter()
        .filter_map(|v| {
            let path = v.path.to_string_lossy().to_lowercase();
            let name = v.path.file_name().map(|n| n.to_string_lossy().to_lowercase());
            let name = name.as_deref().unwrap_or(&path);
            let mut worth = score(v, now) + 0.01;
            for word in &words {
                worth *= match () {
                    () if name == word => 50.0,
                    () if name.starts_with(word.as_str()) => 20.0,
                    () if name.contains(word.as_str()) => 8.0,
                    () if path.contains(word.as_str()) => 2.0,
                    () if letters_in_order(name, word) => 0.5,
                    () => return None,
                };
            }
            Some((worth, v.path.as_path()))
        })
        .collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    hits.into_iter().map(|(_, p)| p).collect()
}

fn letters_in_order(text: &str, letters: &str) -> bool {
    let mut rest = text.chars();
    letters.chars().all(|l| rest.any(|c| c == l))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::time::DAY;

    #[test]
    fn the_name_counts_more_than_the_way_there() {
        let now = 1000 * DAY;
        let mut visits = Vec::new();
        for _ in 0..5 {
            add(&mut visits, Path::new(r"C:\code\deep\other"), now);
        }
        add(&mut visits, Path::new(r"C:\work\code"), now);
        assert_eq!(find(&visits, "code", now)[0], Path::new(r"C:\work\code"));
        assert_eq!(find(&visits, "", now)[0], Path::new(r"C:\code\deep\other"));
        assert_eq!(find(&visits, "othr", now), [Path::new(r"C:\code\deep\other")]);
        assert!(find(&visits, "zzz", now).is_empty());
    }

    #[test]
    fn old_and_rare_ones_are_forgotten_first() {
        let mut visits = Vec::new();
        add(&mut visits, Path::new("old"), 0);
        for i in 0..MOST {
            add(&mut visits, Path::new(&format!("p{i}")), 900 * DAY);
        }
        assert_eq!(visits.len(), MOST);
        assert!(!visits.iter().any(|v| v.path == Path::new("old")));
    }
}
