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
    use crate::sys::testing::Scratch;
    use std::time::{Duration, SystemTime};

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

    fn git(at: &Path, args: &[&str]) {
        let who = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
        let out = Command::new("git").arg("-C").arg(at).args(who).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A repository with a file that Git has to compare, as it is after unpacking an archive.
    fn repository(at: &Path) {
        std::fs::create_dir_all(at).unwrap();
        git(at, &["init", "-q"]);
        std::fs::write(at.join("readme.txt"), "hello").unwrap();
        git(at, &["add", "readme.txt"]);
        git(at, &["commit", "-q", "-m", "one"]);
        // As long as before, or Git would not have to look inside.
        std::fs::write(at.join("readme.txt"), "jello").unwrap();
        let file = std::fs::File::options().write(true).open(at.join("readme.txt")).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
    }

    /// Whoever makes a folder can put a repository into it, and into that the names of programs.
    #[test]
    fn looking_at_a_folder_runs_nothing_that_it_names() {
        let filter = |at: &Path, name: &str| {
            std::fs::write(at.join(".gitattributes"), format!("* filter={name}\n")).unwrap();
        };
        type Prepare<'a> = &'a dyn Fn(&Path, &str);
        let ways: [(&str, Prepare<'_>); 6] = [
            ("clean", &|at, run| {
                filter(at, "x");
                git(at, &["config", "filter.x.clean", run]);
            }),
            ("process", &|at, run| {
                filter(at, "x");
                git(at, &["config", "filter.x.process", run]);
            }),
            ("another file", &|at, run| {
                filter(at, "x");
                let more = format!("[filter \"x\"]\n\tclean = \"{run}\"\n");
                std::fs::write(at.join("more.txt"), more).unwrap();
                git(at, &["config", "include.path", "../more.txt"]);
            }),
            ("a name with a sign in it", &|at, run| {
                filter(at, "a=b");
                git(at, &["config", "filter.a=b.clean", run]);
            }),
            ("for this folder only", &|at, run| {
                filter(at, "x");
                git(at, &["config", "extensions.worktreeConfig", "true"]);
                git(at, &["config", "--worktree", "filter.x.clean", run]);
            }),
            ("one inside of the other", &|at, run| {
                let inner = at.join("inner");
                repository(&inner);
                git(at, &["add", "inner"]);
                filter(&inner, "y");
                git(&inner, &["config", "filter.y.clean", run]);
            }),
        ];
        for (way, prepare) in ways {
            let s = Scratch::new("git");
            let (at, mark) = (s.path().join("downloaded"), s.path().join("it ran.txt"));
            repository(&at);
            let text = mark.display().to_string().replace('\\', "/");
            prepare(&at, &format!("echo ran > '{text}'; cat"));
            let found = status(&at);
            assert!(!mark.exists(), "{way}: a program of the folder ran");
            if let Some(found) = found {
                assert_eq!(found.changes.get("readme.txt"), Some(&Change::Changed), "{way}");
            } else {
                assert_eq!(way, "a name with a sign in it");
            }
        }
    }
}
