//! Which files changed, for folders that are part of a Git repository.

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    New,
    Changed,
    Conflict,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub branch: String,
    /// By the lower case name of the direct child of the folder.
    pub changes: HashMap<String, Change>,
}

/// `None` outside of a repository, or without Git.
pub fn status(folder: &Path) -> Option<Status> {
    // Do not start a program for every folder there is.
    folder.ancestors().find(|p| p.join(".git").exists())?;
    const NO_WINDOW: u32 = 0x0800_0000;
    let out = Command::new("git")
        // Looking at a folder must not run programs that its configuration names, or lock it.
        .args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-C"])
        .arg(folder)
        .args(["status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--", "."])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let prefix = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["rev-parse", "--show-prefix"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let prefix = String::from_utf8_lossy(&prefix.stdout).trim_end_matches(['\r', '\n']).to_owned();
    Some(parse(&String::from_utf8_lossy(&out.stdout), &prefix))
}

fn parse(text: &str, prefix: &str) -> Status {
    let mut out = Status::default();
    for line in text.split('\0') {
        let (path, change) = match line.as_bytes() {
            [b'#', ..] => {
                if let Some(name) = line.strip_prefix("# branch.head ") {
                    out.branch = name.to_owned();
                }
                continue;
            }
            [b'1', ..] => {
                let staged_new = line.as_bytes().get(2) == Some(&b'A');
                let change = if staged_new { Change::New } else { Change::Changed };
                (line.splitn(9, ' ').nth(8), change)
            }
            [b'u', ..] => (line.splitn(11, ' ').nth(10), Change::Conflict),
            [b'?', ..] => (line.get(2..), Change::New),
            _ => continue,
        };
        let Some(path) = path.and_then(|p| p.strip_prefix(prefix)) else { continue };
        let (child, inside) = path.split_once('/').map_or((path, ""), |(c, rest)| (c, rest));
        if child.is_empty() {
            continue;
        }
        // Something new inside a folder that was there before only changes the folder.
        let change =
            if inside.is_empty() || change == Change::Conflict { change } else { Change::Changed };
        let known = out.changes.entry(child.to_lowercase()).or_insert(change);
        *known = (*known).max(change);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_belong_to_the_direct_children() {
        let text = "# branch.oid abc\0# branch.head main\0\
            1 .M N... 100644 100644 100644 aaa bbb sub/src/deep/a b.rs\0\
            1 A. N... 000000 100644 100644 000 bbb sub/New.txt\0\
            ? sub/untracked/\0? sub/loose.txt\0\
            u UU N... 1 2 3 4 a b c sub/both.txt\0";
        let s = parse(text, "sub/");
        assert_eq!(s.branch, "main");
        let is = |n: &str| s.changes.get(n).copied();
        assert_eq!(is("src"), Some(Change::Changed));
        assert_eq!(is("new.txt"), Some(Change::New));
        assert_eq!((is("untracked"), is("loose.txt")), (Some(Change::New), Some(Change::New)));
        assert_eq!(is("both.txt"), Some(Change::Conflict));
        assert_eq!(s.changes.len(), 5);
    }
}
