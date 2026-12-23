//! Replace a tool and its companions as one recoverable set.
//!
//! The installer has one writer. Before the first rename, record every original name and the
//! exact backup it will use. Removing the journal commits the set. A crash before then means
//! rollback, even if the last executable already has the new version.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const ASIDE: &str = ".exe.old-";
const JOURNAL: &str = ".vocs-pending.json";

pub fn is_aside(path: &str) -> bool {
    path.to_lowercase().contains(ASIDE)
}

#[derive(Debug, Serialize, Deserialize)]
struct Change {
    name: String,
    backup: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    removing: bool,
    changes: Vec<Change>,
}

impl Journal {
    fn backup(&self, folder: &Path, change: &Change) -> Option<PathBuf> {
        let kind = if self.removing { "removed" } else { "old" };
        change.backup.map(|i| folder.join(format!("{}.{kind}-{i}", change.name)))
    }

    // A replay may itself be interrupted. Once a backup has gone back to its name it is left
    // alone. Discarded running binaries must never be mistaken for restorable originals.
    fn rollback(&self, folder: &Path) -> io::Result<()> {
        for change in &self.changes {
            let path = folder.join(&change.name);
            let backup = self.backup(folder, change);
            if let Some(old) = &backup
                && !old.try_exists()?
            {
                continue;
            }
            if path.try_exists()? && !self.removing {
                discard(&path)?;
            }
            if let Some(old) = backup {
                fs::rename(old, path)?;
            }
        }
        fs::remove_file(folder.join(JOURNAL))
    }
}

fn discard(path: &Path) -> io::Result<()> {
    if fs::remove_file(path).is_err() {
        let name = path.file_name().unwrap().to_string_lossy();
        let i = free_number(path, "removed")?;
        fs::rename(path, path.with_file_name(format!("{name}.removed-{i}")))?;
    }
    Ok(())
}

fn free_number(path: &Path, kind: &str) -> io::Result<u32> {
    let name = path.file_name().unwrap().to_string_lossy();
    for i in 1..=u32::MAX {
        if !path.with_file_name(format!("{name}.{kind}-{i}")).try_exists()? {
            return Ok(i);
        }
    }
    Err(io::Error::other("No free backup name"))
}

fn valid(name: &str) -> bool {
    name.ends_with(".exe")
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
}

#[derive(Debug)]
#[must_use = "Commit the set or undo it"]
pub struct Placed {
    folder: PathBuf,
    journal: Journal,
}

impl Placed {
    fn begin(folder: &Path, names: &[&str], removing: bool) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let mut changes = Vec::new();
        for &name in names {
            let path = folder.join(name);
            if !valid(name) || (path.try_exists()? && !path.is_file()) {
                return Err(io::Error::other(format!("Invalid program file: {name}")));
            }
            let backup = if path.try_exists()? {
                Some(free_number(&path, if removing { "removed" } else { "old" })?)
            } else {
                None
            };
            changes.push(Change { name: name.into(), backup });
        }
        let journal = Journal { removing, changes };
        let marker = folder.join(JOURNAL);
        if marker.try_exists()? {
            return Err(io::Error::other("Finish recovering the previous change first"));
        }
        let pending = marker.with_extension("tmp");
        write(&pending, &serde_json::to_vec(&journal)?)?;
        fs::rename(pending, marker)?;
        Ok(Self { folder: folder.into(), journal })
    }

    fn swap(&self, mut after_rename: impl FnMut()) -> io::Result<()> {
        for change in self.journal.changes.iter().rev() {
            let path = self.folder.join(&change.name);
            if let Some(old) = self.journal.backup(&self.folder, change) {
                fs::rename(&path, old)?;
                after_rename();
            }
            if !self.journal.removing {
                fs::rename(path.with_extension("exe.new"), path)?;
                after_rename();
            }
        }
        Ok(())
    }

    pub fn undo(self) -> io::Result<()> {
        self.journal.rollback(&self.folder)
    }

    pub fn commit(self) -> io::Result<()> {
        if let Err(e) = fs::remove_file(self.folder.join(JOURNAL)) {
            self.undo()?;
            return Err(e);
        }
        reap(&self.folder);
        Ok(())
    }
}

fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(data)?;
    file.sync_all()
}

pub fn place(folder: &Path, files: &[(&str, Vec<u8>)]) -> io::Result<Placed> {
    clean(folder)?;
    let names: Vec<_> = files.iter().map(|(name, _)| *name).collect();
    let placed = Placed::begin(folder, &names, false)?;
    let result = (|| {
        for (name, data) in files {
            write(&folder.join(format!("{name}.new")), data)?;
        }
        placed.swap(|| {})?;
        // Compare the installed bytes with the already verified download before committing.
        for (name, data) in files {
            if fs::read(folder.join(name))? != *data {
                return Err(io::Error::other(format!("Verification failed for {name}")));
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        placed.undo()?;
        reap(folder);
        return Err(e);
    }
    Ok(placed)
}

/// Startup and the single installer worker are the only callers. Never run this on a UI refresh.
pub fn clean(folder: &Path) -> io::Result<()> {
    let marker = folder.join(JOURNAL);
    if marker.try_exists()? {
        let pending: Journal = serde_json::from_slice(&fs::read(&marker)?)?;
        if pending.changes.iter().any(|change| !valid(&change.name)) {
            return Err(io::Error::other("Invalid recovery record"));
        }
        pending.rollback(folder)?;
    } else {
        // The pre-journal releases had exactly two GUI/CLI pairs. A staged GUI plus an
        // already-swapped companion identifies the old interruption between the two swaps.
        for (gui, cli) in [("vocs-taskmgr.exe", "vtm.exe"), ("vocs-spotlight.exe", "vsp.exe")] {
            recover_pair(folder, gui, cli)?;
        }
    }
    reap(folder);
    Ok(())
}

fn recover_pair(folder: &Path, gui: &str, cli: &str) -> io::Result<()> {
    if !folder.join(format!("{gui}.new")).try_exists()?
        || folder.join(format!("{cli}.new")).try_exists()?
    {
        return Ok(());
    }
    let prefix = format!("{cli}.old-");
    let mut candidates = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if let Some(n) = entry.file_name().to_string_lossy().strip_prefix(&prefix)
            && let Ok(number) = n.parse::<u32>()
        {
            candidates.push((number, entry.path()));
        }
    }
    // A single backup is unambiguous. With several still-running old copies we cannot tell
    // which was active. The dashboard checks versions independently and offers an update.
    if let [(_, old)] = candidates.as_slice() {
        let path = folder.join(cli);
        if path.try_exists()? {
            discard(&path)?;
        }
        fs::rename(old, path)?;
    }
    Ok(())
}

fn reap(folder: &Path) {
    let mut aside = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((program, number)) = name.rsplit_once(".old-")
            && valid(program)
            && let Ok(number) = number.parse::<u32>()
        {
            aside.push((folder.join(program), number, entry.path()));
        } else if name.ends_with(".exe.new")
            || name == ".vocs-pending.tmp"
            || name
                .rsplit_once(".removed-")
                .is_some_and(|(p, n)| valid(p) && n.parse::<u32>().is_ok())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    // Older releases had no journal. Keep their recovery behavior for leftover backups.
    aside.sort_by_key(|(_, number, _)| std::cmp::Reverse(*number));
    for (program, _, old) in aside {
        if program.exists() {
            let _ = fs::remove_file(old);
        } else {
            let _ = fs::rename(old, program);
        }
    }
}

pub fn remove(folder: &Path, names: &[&str]) -> io::Result<Placed> {
    clean(folder)?;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if names.iter().any(|n| name.starts_with(&format!("{}.old-", n.to_ascii_lowercase()))) {
            // An old running copy must not be restored after uninstall.
            fs::remove_file(entry.path())?;
        }
    }
    let placed = Placed::begin(folder, names, true)?;
    if let Err(e) = placed.swap(|| {}) {
        placed.undo()?;
        return Err(e);
    }
    Ok(placed)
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
        place(&s.0, &[("a.exe", ping)]).unwrap().commit().unwrap();
        let mut running = std::process::Command::new(s.0.join("a.exe"))
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        place(&s.0, &[("a.exe", b"new".to_vec()), ("b.exe", b"b".to_vec())])
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(fs::read(s.0.join("a.exe")).unwrap(), b"new");
        clean(&s.0).unwrap();
        assert_eq!(names(&s.0), ["a.exe", "a.exe.old-1", "b.exe"], "it is still in use");
        assert!(running.try_wait().unwrap().is_none(), "and did not notice");
        running.kill().unwrap();
        running.wait().unwrap();
        clean(&s.0).unwrap();
        assert_eq!(names(&s.0), ["a.exe", "b.exe"]);
    }

    #[test]
    fn if_one_fails_all_stay_as_they_were() {
        let s = Scratch::new("fails");
        place(&s.0, &[("a.exe", b"1".to_vec())]).unwrap().commit().unwrap();
        // A folder in the way of the second file, which cannot be renamed while it is in use.
        fs::create_dir(s.0.join("b.exe.new")).unwrap();
        assert!(place(&s.0, &[("a.exe", b"2".to_vec()), ("b.exe", b"2".to_vec())]).is_err());
        assert_eq!(fs::read(s.0.join("a.exe")).unwrap(), b"1");
        assert_eq!(names(&s.0), ["a.exe", "b.exe.new"], "nothing is left over");
    }

    #[test]
    fn an_interrupted_update_is_put_right() {
        let s = Scratch::new("interrupted");
        // The old one stepped aside, and then the power went out.
        fs::write(s.0.join("a.exe.old-1"), "older").unwrap();
        fs::write(s.0.join("a.exe.old-2"), "old").unwrap();
        fs::write(s.0.join("a.exe.new"), "half").unwrap();
        fs::write(s.0.join("b.exe"), "b").unwrap();
        fs::write(s.0.join("b.exe.old-1"), "old b").unwrap();
        clean(&s.0).unwrap();
        assert_eq!(names(&s.0), ["a.exe", "b.exe"]);
        assert_eq!(fs::read(s.0.join("a.exe")).unwrap(), b"old");
        assert_eq!(fs::read(s.0.join("b.exe")).unwrap(), b"b");
    }

    #[test]
    fn it_can_be_undone() {
        let s = Scratch::new("undo");
        place(&s.0, &[("a.exe", b"1".to_vec())]).unwrap().commit().unwrap();
        let placed = place(&s.0, &[("a.exe", b"2".to_vec()), ("b.exe", b"2".to_vec())]).unwrap();
        placed.undo().unwrap();
        assert_eq!(names(&s.0), ["a.exe"]);
        assert_eq!(fs::read(s.0.join("a.exe")).unwrap(), b"1");
    }

    #[test]
    fn removing_leaves_nothing() {
        let s = Scratch::new("remove");
        place(&s.0, &[("a.exe", b"1".to_vec()), ("b.exe", b"1".to_vec())])
            .unwrap()
            .commit()
            .unwrap();
        remove(&s.0, &["a.exe", "gone.exe"]).unwrap().commit().unwrap();
        assert_eq!(names(&s.0), ["b.exe"]);
    }
    #[test]
    fn interrupted_set_restores_every_member_after_each_rename() {
        for removing in [false, true] {
            for stop in 1..=if removing { 2 } else { 4 } {
                let s = Scratch::new("journal");
                let names = ["gui.exe", "cli.exe"];
                for name in names {
                    fs::write(s.0.join(name), "old").unwrap();
                    if !removing {
                        fs::write(s.0.join(format!("{name}.new")), "new").unwrap();
                    }
                }
                let placed = Placed::begin(&s.0, &names, removing).unwrap();
                let mut step = 0;
                let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    placed
                        .swap(|| {
                            step += 1;
                            assert_ne!(stop, step);
                        })
                        .unwrap();
                }));
                assert!(stopped.is_err());
                assert_eq!(step, stop);
                clean(&s.0).unwrap();
                clean(&s.0).unwrap();
                for name in names {
                    assert_eq!(fs::read(s.0.join(name)).unwrap(), b"old");
                }
            }
        }
    }

    #[test]
    fn recover_an_interrupted_pair_from_a_pre_journal_release() {
        let s = Scratch::new("legacy-pair");
        for (name, data) in [
            ("vocs-taskmgr.exe", "old"),
            ("vocs-taskmgr.exe.new", "new"),
            ("vtm.exe.old-1", "old"),
            ("vtm.exe", "new"),
        ] {
            fs::write(s.0.join(name), data).unwrap();
        }
        clean(&s.0).unwrap();
        clean(&s.0).unwrap();
        assert_eq!(fs::read(s.0.join("vocs-taskmgr.exe")).unwrap(), b"old");
        assert_eq!(fs::read(s.0.join("vtm.exe")).unwrap(), b"old");
    }

    #[test]
    fn an_unremovable_companion_preserves_the_main_program() {
        let s = Scratch::new("companion");
        fs::write(s.0.join("gui.exe"), "ready").unwrap();
        fs::create_dir(s.0.join("cli.exe")).unwrap();
        assert!(remove(&s.0, &["gui.exe", "cli.exe"]).is_err());
        assert_eq!(fs::read(s.0.join("gui.exe")).unwrap(), b"ready");
    }
}
