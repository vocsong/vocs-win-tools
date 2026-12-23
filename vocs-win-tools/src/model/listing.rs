//! `tools.json`, which comes with every release and says what is in it.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;

/// Three numbers. More than that, as Windows adds, are ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub [u32; 3]);

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split('.').map(|p| p.parse().ok());
        Some(Self([parts.next()??, parts.next()??, parts.next()??]))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.0;
        write!(f, "{a}.{b}.{c}")
    }
}

/// How to get an old version out of the way after an update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stop {
    /// It keeps nothing that is not saved, so it is ended and started again.
    End,
    /// Somebody may be in the middle of something, so that is up to them.
    #[default]
    Ask,
    /// This program.
    #[serde(rename = "self")]
    Own,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub title: String,
    #[serde(default)]
    pub about: String,
    pub version: String,
    /// What is new, latest first.
    #[serde(default)]
    pub changes: Vec<String>,
    /// The first is the program, the others are for terminals.
    pub files: Vec<File>,
    /// Starts it without a window. Only tools that have one can start with Windows.
    #[serde(default)]
    pub quiet: Option<String>,
    #[serde(default)]
    pub stop: Stop,
}

impl Tool {
    pub fn version(&self) -> Version {
        Version::parse(&self.version).unwrap_or_default()
    }

    pub fn program(&self) -> &str {
        &self.files[0].name
    }

    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub schema: u32,
    pub release: String,
    #[serde(default)]
    pub published: String,
    pub tools: Vec<Tool>,
}

/// More would be a mistake, or somebody filling the disk.
pub const LARGEST: u64 = 300 << 20;
const SCHEMA: u32 = 1;
const OWN_FILE: &str = "vocs-win-tools.exe";

impl Listing {
    /// Names from here become names of files and parts of addresses, so nothing odd is let in.
    pub fn read(data: &[u8]) -> Result<Self, String> {
        let odd = |what: &str| format!("The list of tools is damaged: {what}");
        let list: Self = serde_json::from_slice(data).map_err(|e| odd(&e.to_string()))?;
        if list.schema != SCHEMA {
            return Err("These tools need a newer vocs-win-tools. Download it once again.".into());
        }
        let plain = |s: &str| {
            !s.is_empty()
                && s.len() < 60
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                && !s.contains("..")
                && !s.starts_with('.')
        };
        if !plain(&list.release) {
            return Err(odd("the release"));
        }
        // They all go into one folder, where `A.exe` and `a.exe` are the same.
        let mut seen = HashSet::new();
        for tool in &list.tools {
            let own = tool.files.iter().any(|f| f.name.eq_ignore_ascii_case(OWN_FILE));
            let new = |name: &str, seen: &mut HashSet<String>| seen.insert(name.to_lowercase());
            if !new(&tool.name, &mut seen)
                || !tool.files.iter().all(|f| new(&f.name, &mut seen))
                || own != (tool.stop == Stop::Own)
            {
                return Err(odd(&format!("{} is there twice", tool.name)));
            }
            let file = |f: &File| {
                plain(&f.name)
                    && f.name.ends_with(".exe")
                    && f.size > 0
                    && f.size <= LARGEST
                    && f.sha256.len() == 64
                    && f.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            };
            let quiet = |q: &String| q.starts_with("--") && plain(&q[2..]);
            if !plain(&tool.name)
                || Version::parse(&tool.version).is_none()
                || tool.files.is_empty()
                || !tool.files.iter().all(file)
                || !tool.quiet.as_ref().is_none_or(quiet)
            {
                return Err(odd(&tool.name));
            }
        }
        Ok(list)
    }

    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.name == name)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn tool(name: &str, version: &str) -> Tool {
        let file = File { name: format!("{name}.exe"), size: 10, sha256: "a".repeat(64) };
        Tool {
            name: name.into(),
            title: name.into(),
            about: "About it".into(),
            version: version.into(),
            changes: vec!["Something new".into()],
            files: vec![file],
            quiet: None,
            stop: Stop::Ask,
        }
    }

    fn read(change: impl FnOnce(&mut Listing)) -> Result<Listing, String> {
        let mut list = Listing {
            schema: 1,
            release: "r12".into(),
            published: String::new(),
            tools: vec![tool("vocs-a", "0.1.2")],
        };
        change(&mut list);
        Listing::read(&serde_json::to_vec(&list).unwrap())
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        let v = |t: &str| Version::parse(t).unwrap();
        assert!(v("0.1.10") > v("0.1.9") && v("0.2.0") > v("0.1.99") && v("1.0.0.0") == v("1.0.0"));
        assert_eq!(v("0.1.10").to_string(), "0.1.10");
        for text in ["", "1.2", "a.b.c", "1.-2.3", "1..3"] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn nothing_odd_gets_in() {
        assert!(read(|_| {}).is_ok());
        type Change = fn(&mut Listing);
        let odd: [Change; 14] = [
            |l| l.schema = 2,
            |l| l.release = "../x".into(),
            |l| l.release = "a/b".into(),
            |l| l.tools[0].name = "..".into(),
            |l| l.tools[0].files[0].name = r"..\evil.exe".into(),
            |l| l.tools[0].files[0].name = "readme.txt".into(),
            |l| l.tools[0].files[0].size = LARGEST + 1,
            |l| l.tools[0].files[0].sha256 = "short".into(),
            |l| l.tools[0].files.clear(),
            |l| l.tools[0].version = "new".into(),
            |l| l.tools.push(tool("VOCS-A", "0.1.2")),
            |l| {
                l.tools.push(tool("vocs-b", "0.1.2"));
                l.tools[1].files[0].name = "Vocs-A.exe".into();
            },
            |l| l.tools[0].files[0].name = "vocs-win-tools.exe".into(),
            |l| l.tools[0].quiet = Some("--x & calc".into()),
        ];
        for (i, change) in odd.into_iter().enumerate() {
            assert!(read(change).is_err(), "number {i}");
        }
        assert!(Listing::read(b"{}").is_err() && Listing::read(b"<html>").is_err());
    }

    #[test]
    fn the_catalog_can_be_read() {
        // What the release is made from, with what the release adds.
        let text = include_str!("../../../publish/catalog.json");
        let mut tools: Vec<serde_json::Value> = serde_json::from_str(text).unwrap();
        for tool in &mut tools {
            let files = tool["files"].as_array().unwrap().iter();
            let files =
                files.map(|f| serde_json::json!({"name": f, "size": 1, "sha256": "0".repeat(64)}));
            tool["files"] = files.collect();
            tool["version"] = "0.1.1".into();
        }
        let list = serde_json::json!({"schema": 1, "release": "r1", "tools": tools});
        let list = Listing::read(list.to_string().as_bytes()).unwrap();
        assert_eq!(list.tool("vocs-win-tools").unwrap().stop, Stop::Own);
        assert_eq!(list.tool("vocs-taskmgr").unwrap().quiet.as_deref(), Some("--tray"));
    }
}
