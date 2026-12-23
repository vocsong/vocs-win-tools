//! How a tool on this PC compares to what there is.

use super::listing::{Stop, Tool, Version};
use super::place::is_aside;
use crate::sys::programs::Running;
use std::path::Path;

/// Whether a tool starts with Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Auto {
    #[default]
    Off,
    On,
    /// Another copy does, from this path.
    Elsewhere(String),
}

/// What is known about a tool on this PC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Here {
    pub installed: Option<Version>,
    /// Some of its files are not there, such as one that is new in this version.
    pub incomplete: bool,
    pub running: Vec<Running>,
    pub auto: Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    New,
    Update {
        from: Version,
        to: Version,
    },
    /// The new version is there, but the old one is still open.
    Restart,
    Fine,
}

impl Here {
    pub fn status(&self, tool: &Tool, folder: &Path) -> Status {
        let to = tool.version();
        match self.installed {
            None => Status::New,
            Some(from) if from < to || (from == to && self.incomplete) => {
                Status::Update { from, to }
            }
            Some(_) if self.running.iter().any(|r| is_old(r, folder)) => Status::Restart,
            Some(_) => Status::Fine,
        }
    }

    pub fn runs(&self, folder: &Path) -> bool {
        self.running.iter().any(|r| is_ours(r, folder))
    }

    /// Where a copy runs that did not come from here, such as one that was just built.
    pub fn elsewhere(&self, folder: &Path) -> Option<&str> {
        self.running.iter().find(|r| !is_ours(r, folder)).map(|r| r.path.as_str())
    }

    /// Those to end so that the new version can take over. Copies from elsewhere are left alone,
    /// unless it is the one that starts with Windows, as that is the one that is replaced.
    pub fn to_replace<'a>(&'a self, tool: &Tool, folder: &'a Path) -> Vec<&'a Running> {
        if tool.stop != Stop::End {
            return Vec::new();
        }
        let replaced = |r: &&Running| match &self.auto {
            Auto::Elsewhere(path) if path.eq_ignore_ascii_case(&r.path) => true,
            _ => is_ours(r, folder),
        };
        self.running.iter().filter(replaced).collect()
    }
}

pub fn is_ours(r: &Running, folder: &Path) -> bool {
    Path::new(&r.path)
        .parent()
        .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(folder.as_os_str()))
}

fn is_old(r: &Running, folder: &Path) -> bool {
    is_ours(r, folder) && is_aside(&r.path)
}

#[cfg(test)]
mod tests {
    use super::super::listing::tests::tool;
    use super::*;

    const HOME: &str = r"C:\Programs\vocs";

    fn run(pid: u32, path: &str) -> Running {
        Running { pid, path: path.into() }
    }

    #[test]
    fn the_status_says_what_to_do_next() {
        let (home, t) = (Path::new(HOME), tool("vocs-a", "0.1.5"));
        let at = |v: &str| Here { installed: Version::parse(v), ..Here::default() };
        assert_eq!(Here::default().status(&t, home), Status::New);
        let (from, to) = (Version([0, 1, 4]), Version([0, 1, 5]));
        assert_eq!(at("0.1.4").status(&t, home), Status::Update { from, to });
        assert_eq!(at("0.1.5").status(&t, home), Status::Fine);
        assert_eq!(at("0.1.6").status(&t, home), Status::Fine, "never back");
        let half = Here { incomplete: true, ..at("0.1.5") };
        assert_eq!(half.status(&t, home), Status::Update { from: to, to });
        let newer = Here { incomplete: true, ..at("0.1.6") };
        assert_eq!(newer.status(&t, home), Status::Fine, "never back, not even for that");
        let mut here = at("0.1.5");
        here.running = vec![run(1, r"c:\programs\VOCS\vocs-a.exe.old-1")];
        assert_eq!(here.status(&t, home), Status::Restart);
        assert!(here.runs(home) && here.elsewhere(home).is_none());
    }

    #[test]
    fn copies_that_somebody_is_working_on_are_left_alone() {
        let home = Path::new(HOME);
        let mut t = tool("vocs-a", "0.1.5");
        let built = r"G:\dev\target\release\vocs-a.exe";
        let mut here = Here {
            running: vec![
                run(1, r"C:\Programs\vocs\vocs-a.exe"),
                run(2, built),
                run(3, r"D:\t\vocs-a.exe"),
            ],
            ..Here::default()
        };
        let pids = |here: &Here, t: &Tool| -> Vec<u32> {
            here.to_replace(t, home).iter().map(|r| r.pid).collect()
        };
        assert_eq!(pids(&here, &t), [0; 0], "asks first");
        t.stop = Stop::End;
        assert_eq!(pids(&here, &t), [1]);
        here.auto = Auto::Elsewhere(built.to_uppercase());
        assert_eq!(pids(&here, &t), [1, 2], "the one from every day is replaced");
        assert_eq!(here.elsewhere(home), Some(built));
    }
}
