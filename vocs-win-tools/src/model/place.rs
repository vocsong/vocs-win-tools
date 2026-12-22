//! Puts programs into their folder, also while they are running.
//!
//! Windows does not let a running program be overwritten or deleted, but it can be renamed. So the
//! old one steps aside, and is deleted once nobody uses it any more.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What an old program is called until it can be deleted: `vocs-explorer.exe.old-2`.
const ASIDE: &str = ".exe.old-";

pub fn is_aside(path: &str) -> bool {
    path.to_lowercase().contains(ASIDE)
}

/// All of them or none.
pub fn place(folder: &Path, files: &[(&str, Vec<u8>)]) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let fresh = |name: &str| folder.join(format!("{name}.new"));
    let written = files.iter().try_for_each(|(name, data)| fs::write(fresh(name), data));
    let done = written.and_then(|()| swap(folder, files, &fresh));
    if done.is_err() {
        for (name, _) in files {
            let _ = fs::remove_file(fresh(name));
        }
    }
    done
}

fn swap(
    folder: &Path,
    files: &[(&str, Vec<u8>)],
    fresh: &dyn Fn(&str) -> PathBuf,
) -> io::Result<()> {
    let mut moved: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut step = |name: &str| -> io::Result<()> {
        let to = folder.join(name);
        let old = to.exists().then(|| free(folder, name));
        if let Some(old) = &old {
            fs::rename(&to, old)?;
        }
        moved.push((to.clone(), old));
        fs::rename(fresh(name), &to)
    };
    let done = files.iter().try_for_each(|(name, _)| step(name));
    if done.is_err() {
        // Back to how it was, the last one first.
        for (to, old) in moved.into_iter().rev() {
            let _ = fs::remove_file(&to);
            if let Some(old) = old {
                let _ = fs::rename(old, to);
            }
        }
    }
    done
}

fn free(folder: &Path, name: &str) -> PathBuf {
    (1..)
        .map(|i| folder.join(format!("{name}.old-{i}")))
        .find(|p| !p.exists())
        .expect("there are enough numbers")
}

/// Deletes what stepped aside, as far as nobody uses it.
pub fn clean(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if is_aside(&entry.file_name().to_string_lossy()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub fn remove(folder: &Path, names: &[&str]) -> io::Result<()> {
    for name in names {
        let path = folder.join(name);
        if path.exists() && fs::remove_file(&path).is_err() {
            // Still running.
            fs::rename(&path, free(folder, name))?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("vwt-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let all = fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name());
        let mut all: Vec<_> = all.map(|n| n.to_string_lossy().into_owned()).collect();
        all.sort();
        all
    }

    #[test]
    fn a_running_program_is_replaced() {
        let s = Scratch::new("running");
        let ping = fs::read(r"C:\Windows\System32\PING.EXE").unwrap();
        place(&s.0, &[("a.exe", ping)]).unwrap();
        let mut running = std::process::Command::new(s.0.join("a.exe"))
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        place(&s.0, &[("a.exe", b"new".to_vec()), ("b.exe", b"b".to_vec())]).unwrap();
        assert_eq!(fs::read(s.0.join("a.exe")).unwrap(), b"new");
        clean(&s.0);
        assert_eq!(names(&s.0), ["a.exe", "a.exe.old-1", "b.exe"], "it is still in use");
        assert!(running.try_wait().unwrap().is_none(), "and did not notice");
        running.kill().unwrap();
        running.wait().unwrap();
        clean(&s.0);
        assert_eq!(names(&s.0), ["a.exe", "b.exe"]);
    }

    #[test]
    fn if_one_fails_all_stay_as_they_were() {
        let s = Scratch::new("fails");
        place(&s.0, &[("a.exe", b"1".to_vec())]).unwrap();
        // A folder in the way of the second file, which cannot be renamed while it is in use.
        fs::create_dir(s.0.join("b.exe.new")).unwrap();
        assert!(place(&s.0, &[("a.exe", b"2".to_vec()), ("b.exe", b"2".to_vec())]).is_err());
        assert_eq!(fs::read(s.0.join("a.exe")).unwrap(), b"1");
        assert_eq!(names(&s.0), ["a.exe", "b.exe.new"], "nothing is left over");
    }

    #[test]
    fn removing_leaves_nothing() {
        let s = Scratch::new("remove");
        place(&s.0, &[("a.exe", b"1".to_vec()), ("b.exe", b"1".to_vec())]).unwrap();
        remove(&s.0, &["a.exe", "gone.exe"]).unwrap();
        assert_eq!(names(&s.0), ["b.exe"]);
    }
}
