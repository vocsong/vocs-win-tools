//! Installed programs, as listed in Windows Settings.

use super::filetime_of;
use super::registry::{self, Key, MACHINE, USER};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// FILETIME of the day it was installed or last updated. 0 if it does not say.
    pub installed: i64,
}

pub fn list() -> Vec<Program> {
    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const UNINSTALL32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut out: Vec<Program> = Vec::new();
    for (root, path) in [(MACHINE, UNINSTALL), (MACHINE, UNINSTALL32), (USER, UNINSTALL)] {
        let Some(key) = Key::open(root, path) else { continue };
        for id in key.subkeys() {
            let path = format!(r"{path}\{id}");
            let text = |name| registry::read_string(root, &path, name).unwrap_or_default();
            let name = text("DisplayName");
            // Parts of others, which Settings does not list either.
            let hidden = registry::read_u32(root, &path, "SystemComponent") == Some(1)
                || !text("ParentKeyName").is_empty();
            if name.is_empty() || hidden || out.iter().any(|p| p.name == name) {
                continue;
            }
            out.push(Program {
                version: text("DisplayVersion"),
                publisher: text("Publisher"),
                installed: day(&text("InstallDate")).unwrap_or(0),
                name,
            });
        }
    }
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// `20261216`
fn day(text: &str) -> Option<i64> {
    if text.len() != 8 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let part = |from: usize, to: usize| text[from..to].parse::<i64>().ok();
    let (year, month, day) = (part(0, 4)?, part(4, 6)?, part(6, 8)?);
    let real = year > 1990 && (1..=12).contains(&month) && (1..=31).contains(&day);
    // At noon, so that it stays the same day in every time zone people live in.
    real.then(|| filetime_of(year, month, day, 12 * 3600))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_as_installers_write_them() {
        assert_eq!(day("20261216"), Some(filetime_of(2026, 12, 16, 43_200)));
        for odd in ["", "16.12.26", "20261316", "2026121", "00000000"] {
            assert_eq!(day(odd), None, "{odd}");
        }
    }

    #[test]
    fn lists_this_pc() {
        let all = list();
        assert!(all.iter().all(|p| !p.name.is_empty()));
        assert!(all.windows(2).all(|w| w[0].name.to_lowercase() <= w[1].name.to_lowercase()));
    }
}
