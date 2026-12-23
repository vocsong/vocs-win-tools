//! Which files changed, for folders that are part of a Git repository.

use super::origin;
use std::collections::{BTreeSet, HashMap};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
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

/// `None` outside of a repository, without Git, and where only looking could do harm.
pub fn status(folder: &Path) -> Option<Status> {
    let repository = Repository::of(folder)?;
    let mut status = repository.git();
    for name in repository.filters()? {
        for off in ["clean=", "smudge=", "process=", "required=false"] {
            status.arg("-c").arg(format!("filter.{name}.{off}"));
        }
    }
    // Git would also look into the repositories inside of this one, by their settings.
    let inner = "--ignore-submodules=dirty";
    let out = status
        .args(["status", "--porcelain=v2", "--branch", "-z", "--no-renames", inner, "--", "."])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let prefix = repository.git().args(["rev-parse", "--show-prefix"]).output().ok()?;
    let prefix = String::from_utf8_lossy(&prefix.stdout).trim_end_matches(['\r', '\n']).to_owned();
    Some(parse(&String::from_utf8_lossy(&out.stdout), &prefix))
}

/// One that was looked at before Git does.
struct Repository<'a> {
    folder: &'a Path,
    /// The working tree.
    top: &'a Path,
    place: PathBuf,
    /// Where the first working tree has the rest, if this is a second one.
    shared: PathBuf,
}

impl<'a> Repository<'a> {
    /// Everybody can put a repository into a folder. If its files lead to a server, Windows would
    /// sign in there by itself as soon as Git looks. `None` for those, and for what was downloaded.
    fn of(folder: &'a Path) -> Option<Self> {
        let near =
            |path: &str| (!is_away(path)).then(|| path.trim_end_matches(['\r', '\n']).to_owned());
        // Do not start a program for every folder there is.
        let top = folder.ancestors().find(|p| p.join(".git").symlink_metadata().is_ok())?;
        let mut place = top.join(".git");
        if !place.symlink_metadata().ok()?.is_dir() {
            // A second working tree has a file here, which says where its repository is.
            place = top.join(near(note(&place)?.strip_prefix("gitdir: ")?)?);
            // If there is only another file, Git would go on to where that one says.
            if is_linked_away(&place, 8) || !place.symlink_metadata().ok()?.is_dir() {
                return None;
            }
        }
        let shared = place.join(near(&note(&place.join("commondir"))?)?);
        // Objects of another repository can be anywhere, and that one can name the next.
        if !note(&shared.join("objects/info/alternates"))?.trim().is_empty() {
            return None;
        }
        for settings in [shared.join("config"), place.join("config.worktree")] {
            if leads_away(&note(&settings)?) {
                return None;
            }
        }
        Some(Self { folder, top, place, shared })
    }

    /// Looking at a folder must not lock it, and not run programs that its settings name.
    fn git(&self) -> Command {
        const NO_WINDOW: u32 = 0x0800_0000;
        let mut git = Command::new("git");
        git.args(["--no-optional-locks", "-c", "core.fsmonitor=false", "-C"]).arg(self.folder);
        // Left to itself, Git could find another one, which nobody has looked at.
        git.arg("--git-dir").arg(&self.place).arg("--work-tree").arg(self.top);
        match self.shared == self.place {
            true => git.env_remove("GIT_COMMON_DIR"),
            false => git.env("GIT_COMMON_DIR", &self.shared),
        };
        // It would fetch what is missing in it, by a program and from a place that it names.
        git.env("GIT_NO_LAZY_FETCH", "1").env("GIT_ALLOW_PROTOCOL", "none");
        git.creation_flags(NO_WINDOW).stdin(Stdio::null()).stderr(Stdio::null());
        git
    }

    /// The names of all filters. They are programs, which Git runs to compare files. Those that are
    /// there for everything are no better: Git LFS runs what the repository names. `None` if they
    /// cannot all be switched off.
    fn filters(&self) -> Option<BTreeSet<String>> {
        let named = ["config", "-z", "--name-only", "--get-regexp", r"^filter\."];
        let out = self.git().args(named).output().ok()?;
        match out.status.code() {
            Some(0) => {}
            // There are none.
            Some(1) => return Some(BTreeSet::new()),
            _ => return None,
        }
        let text = String::from_utf8(out.stdout).ok()?;
        let mut names = BTreeSet::new();
        for setting in text.split_terminator('\0') {
            let name = setting.strip_prefix("filter.")?.rsplit_once('.')?.0;
            // Git would take what comes after the sign for the value.
            if name.contains('=') {
                return None;
            }
            names.insert(name.to_owned());
        }
        Some(names)
    }
}

/// A short text in a repository, or nothing if it is not there. `None` if it is anything else, or
/// was downloaded.
fn note(path: &Path) -> Option<String> {
    const LONGEST: u64 = 1 << 20;
    if is_linked_away(path, 8) {
        return None;
    }
    let Ok(is) = path.symlink_metadata() else { return Some(String::new()) };
    if !is.is_file() || is.len() > LONGEST || origin::is_foreign(path) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    // Git reads a path only up to there.
    (!bytes.contains(&0)).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

/// Whether a link on the way there leads to a server. To look at the link itself asks nobody.
fn is_linked_away(path: &Path, links: u8) -> bool {
    let mut way: Vec<&Path> = path.ancestors().collect();
    way.reverse();
    way.into_iter().any(|p| {
        let Ok(to) = std::fs::read_link(p) else { return false };
        let to = p.parent().unwrap_or(p).join(to);
        links == 0 || is_away(&to.to_string_lossy()) || is_linked_away(&to, links - 1)
    })
}

/// `\\server\share`, however it is written.
fn is_away(path: &str) -> bool {
    let mut letters = path.trim_start().chars();
    let mut slash = || matches!(letters.next(), Some('/' | '\\'));
    slash() && slash()
}

/// Whether the settings of a repository name something on a server, or a file with more settings,
/// which could do that.
fn leads_away(settings: &str) -> bool {
    // Quotes can be anywhere in a value, and it can go on in the next line.
    let text = settings.replace("\\\r\n", "").replace("\\\n", "").replace('"', "").to_lowercase();
    // Where to fetch from does not matter, as nothing is.
    let away = |line: &str| {
        let mut signs = line.match_indices('=');
        signs.any(|(i, _)| is_away(&line[i + 1..]) && !line[..i].trim_end().ends_with("url"))
    };
    text.lines().any(|line| line.contains("[include") || away(line))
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

    #[test]
    fn settings_that_lead_away_are_seen_however_they_are_written() {
        for away in [
            "[core]\n\tworktree = //server/share",
            "[core]\nworktree=\\\\\\\\server\\\\share",
            "[core] excludesFile = \"/\"/server/x",
            "[core]\nattributesFile = /\\\n/server/x",
            "[a \"b=c\"] path = //server/x",
            "[a][Include]\npath = more",
            "[includeIf \"gitdir:**\"]\n\tpath = more",
        ] {
            assert!(leads_away(away), "{away}");
        }
        for fine in [
            "[remote \"origin\"]\n\turl = //server/share/x.git\n\tpushurl = \\\\\\\\server\\\\x",
            "[remote \"origin\"]\n\turl = https://example.com/x.git",
            "[core]\n\tworktree = ../x\n\thooksPath = C:/hooks",
            "[alias]\n\tl = log --format=%h//%s",
        ] {
            assert!(!leads_away(fine), "{fine}");
        }
    }

    /// Whoever makes a folder can put a repository into it, and into that the names of programs.
    #[test]
    fn looking_at_a_folder_runs_nothing_that_it_names() {
        let filter = |at: &Path, name: &str| {
            std::fs::write(at.join(".gitattributes"), format!("* filter={name}\n")).unwrap();
        };
        let set = |at: &Path, name: &str, to: &str| git(at, &["config", name, to]);
        type Prepare<'a> = &'a dyn Fn(&Path, &str);
        // Whether the marks are still there. Without them, nobody is told anything wrong.
        let ways: [(&str, bool, Prepare<'_>); 9] = [
            ("clean", true, &|at, run| {
                filter(at, "x");
                set(at, "filter.x.clean", run);
            }),
            ("process", true, &|at, run| {
                filter(at, "x");
                set(at, "filter.x.process", run);
            }),
            ("another file", false, &|at, run| {
                filter(at, "x");
                let run = run.replace('"', "\\\"");
                let more = format!("[filter \"x\"]\n\tclean = \"{run}\"\n");
                std::fs::write(at.join("more.txt"), more).unwrap();
                set(at, "include.path", "../more.txt");
            }),
            ("a name with a sign in it", false, &|at, run| {
                filter(at, "a=b");
                set(at, "filter.a=b.clean", run);
            }),
            ("for this folder only", true, &|at, run| {
                filter(at, "x");
                set(at, "extensions.worktreeConfig", "true");
                git(at, &["config", "--worktree", "filter.x.clean", run]);
            }),
            ("one inside of the other", true, &|at, run| {
                let inner = at.join("inner");
                repository(&inner);
                git(at, &["add", "inner"]);
                filter(&inner, "y");
                set(&inner, "filter.y.clean", run);
            }),
            // Comes with Git, is there for everything, and runs what the repository names.
            ("Git LFS", true, &|at, run| {
                filter(at, "lfs");
                set(at, "lfs.extension.x.clean", run);
                set(at, "lfs.extension.x.smudge", "cat");
                set(at, "lfs.extension.x.priority", "0");
            }),
            ("something missing", false, &|at, run| {
                lose_the_commit(at);
                set(at, "remote.origin.url", "ssh://example.invalid/x");
                set(at, "core.sshCommand", run);
            }),
            ("something missing nearby", false, &|at, run| {
                lose_the_commit(at);
                set(at, "remote.origin.url", ".");
                set(at, "remote.origin.uploadpack", run);
            }),
        ];
        let (mut ran, mut wrong) = (Vec::new(), Vec::new());
        for (way, marks, prepare) in ways {
            let s = Scratch::new("git");
            let (at, mark) = (s.path().join("downloaded"), s.path().join("ran.txt"));
            repository(&at);
            let text = mark.display().to_string().replace('\\', "/");
            prepare(&at, &format!("sh -c 'echo ran > \"{text}\"'"));
            let found = status(&at);
            ran.extend(mark.exists().then_some(way));
            let readme = found.as_ref().and_then(|f| f.changes.get("readme.txt"));
            wrong.extend((readme != marks.then_some(&Change::Changed)).then_some(way));
        }
        assert!(ran.is_empty(), "these ran a program: {ran:?}");
        assert!(wrong.is_empty(), "these have other marks: {wrong:?}");
    }

    /// Git gets what is missing from where the repository says that it came from.
    fn lose_the_commit(at: &Path) {
        for (name, to) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.promisor", "true"),
        ] {
            git(at, &["config", name, to]);
        }
        let head = Command::new("git").arg("-C").arg(at).args(["rev-parse", "HEAD"]).output();
        let head = String::from_utf8(head.unwrap().stdout).unwrap();
        let (folder, name) = head.trim().split_at(2);
        let object = at.join(".git/objects").join(folder).join(name);
        std::fs::rename(object, at.join("lost")).unwrap();
    }

    /// 192.0.2.1 is set aside for documentation, so nobody ever answers there. Windows would sign
    /// in by itself where somebody does.
    #[test]
    fn looking_at_a_folder_goes_to_no_server_that_it_names() {
        const SERVER: &str = "//192.0.2.1/share/x";
        type Prepare<'a> = &'a (dyn Fn(&Path) + Sync);
        let write = |at: &Path, name: &str, text: &str| {
            std::fs::write(at.join(name), text).unwrap();
        };
        let ways: [(&str, Prepare<'_>); 9] = [
            ("the files", &|at| git(at, &["config", "core.worktree", SERVER])),
            ("what to leave out", &|at| git(at, &["config", "core.excludesFile", SERVER])),
            ("more settings", &|at| git(at, &["config", "include.path", SERVER])),
            ("more objects", &|at| write(at, ".git/objects/info/alternates", SERVER)),
            ("the repository", &|at| {
                std::fs::rename(at.join(".git"), at.join("elsewhere")).unwrap();
                write(at, ".git", &format!("gitdir: {SERVER}"));
            }),
            // Few may make a link, so where that does not work, this is only one more like above.
            ("a link", &|at| {
                let info = at.join(".git/objects/info");
                std::fs::remove_dir_all(&info).unwrap();
                if std::os::windows::fs::symlink_dir(SERVER.replace('/', "\\"), &info).is_err() {
                    std::fs::create_dir(&info).unwrap();
                    write(at, ".git/objects/info/alternates", SERVER);
                }
            }),
            // Git passes by what is no repository, and takes the settings of the next one.
            ("the one above", &|at| {
                git(at, &["config", "core.excludesFile", SERVER]);
                std::fs::create_dir_all(at.join("in/.git")).unwrap();
            }),
            ("one file after the other", &|at| {
                git(at, &["config", "core.excludesFile", SERVER]);
                std::fs::rename(at.join(".git"), at.join("elsewhere")).unwrap();
                write(at, "next", "gitdir: elsewhere\n");
                write(at, ".git", "gitdir: next\n");
            }),
            ("a name with a space", &|at| {
                git(at, &["config", "core.excludesFile", SERVER]);
                std::fs::create_dir(at.join("in")).unwrap();
                std::fs::rename(at.join(".git"), at.join(" elsewhere")).unwrap();
                write(at, ".git", "gitdir:  elsewhere\n");
            }),
        ];
        let look = |(way, prepare): (&'static str, Prepare<'_>)| {
            let s = Scratch::new("git-server");
            let at = s.path().join("downloaded");
            repository(&at);
            prepare(&at);
            let inside = Some(at.join("in")).filter(|p| p.exists());
            let begin = std::time::Instant::now();
            let marks = status(&inside.unwrap_or(at)).is_some();
            (way, begin.elapsed() > Duration::from_secs(10), marks)
        };
        // Side by side, as each would wait for a long time.
        let found: Vec<_> = std::thread::scope(|scope| {
            let all = ways.map(|way| scope.spawn(move || look(way)));
            all.into_iter()
                .map(|t| t.join().unwrap())
                .filter(|(_, slow, marks)| *slow || *marks)
                .collect()
        });
        assert!(found.is_empty(), "way, asked a server, has marks: {found:?}");
    }

    #[test]
    fn ordinary_repositories_keep_their_marks() {
        let s = Scratch::new("git-usual");
        let at = s.path().join("one");
        repository(&at);
        // Only where to fetch from, which nobody does here.
        git(&at, &["config", "remote.origin.url", "//192.0.2.1/share/x.git"]);
        git(&at, &["config", "core.hooksPath", "hooks"]);
        // What it says about a second working tree is in the first one.
        git(&at, &["worktree", "add", "-q", "../two"]);
        let two = s.path().join("two");
        std::fs::write(two.join("new.txt"), "new").unwrap();
        assert_eq!(status(&at).unwrap().changes.get("readme.txt"), Some(&Change::Changed));
        assert_eq!(status(&two).unwrap().changes.get("new.txt"), Some(&Change::New));
        assert_eq!(status(&two).unwrap().branch, "two");
        // In a folder inside of it, only what is in there counts.
        let deep = two.join("a b/c");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("d.txt"), "one").unwrap();
        git(&two, &["add", "."]);
        git(&two, &["commit", "-q", "-m", "two"]);
        std::fs::write(deep.join("d.txt"), "another").unwrap();
        assert_eq!(status(&deep).unwrap().changes.get("d.txt"), Some(&Change::Changed));
        assert_eq!(status(&two).unwrap().changes.get("a b"), Some(&Change::Changed));
    }
}
