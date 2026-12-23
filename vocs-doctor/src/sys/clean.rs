//! Carries out what somebody chose to clean up.

use super::spots::Spot;
use super::sweep::{Tally, sweep};
use super::{Wide, load, space};
use crate::model::cleanup::{Freed, Large, Plan};
use crate::model::format::bytes;
use std::cell::Cell;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::E_ABORT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_RECYCLEONDELETE,
    FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
    IShellItem, SHCreateItemFromParsingName, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI,
    SHERB_NOSOUND, SHEmptyRecycleBinW, TSF_DELETE_RECYCLE_IF_POSSIBLE,
};
use windows::core::{HRESULT, PCWSTR, Ref, Result as Win};
use windows_core::implement;

/// Hands over a line of output, and whether the next one replaces it. Says whether to go on.
type Tell<'a> = &'a dyn Fn(&str, bool) -> bool;

/// How often it asks whether a browser was opened.
const AGAIN: Duration = Duration::from_millis(500);

/// Does what a plan says. `before` is what another part of it has freed already. `moved` gets the
/// paths of the files that are in the recycle bin now.
pub fn run(plan: &Plan, before: u64, tell: Tell<'_>, moved: &mut Vec<String>) -> Freed {
    let mut freed = Freed::default();
    for spot in &plan.spots {
        let name = spot.name();
        // Asked anew each time, as what came before may have taken minutes.
        let open = || spot.program().filter(|(exe, _)| load::names().contains(*exe));
        let stays = |program| tell(&format!("{name}: {program} is open, so this stays"), false);
        if let Some((_, program)) = open() {
            stays(program);
            continue;
        }
        let tally = Tally::default();
        let watch = || {
            let so_far = before + freed.bytes + tally.bytes.load(Relaxed);
            let share = so_far as f64 * 100.0 / plan.bytes.max(1) as f64;
            if !tell(&format!("{:.0}% {name}", share.min(100.0)), true) {
                tally.stop.store(true, Relaxed);
            }
        };
        watch();
        if !tally.stop.load(Relaxed) {
            match spot {
                Spot::RecycleBin => empty_bin(&tally),
                _ => {
                    for part in spot.parts() {
                        if let Some((_, program)) = open() {
                            stays(program);
                            break;
                        }
                        // It may also be opened in the middle of a large folder.
                        let mut asked = Instant::now();
                        let mut opened = None;
                        sweep(&[part], &tally, || {
                            watch();
                            if asked.elapsed() >= AGAIN && !tally.stop.load(Relaxed) {
                                asked = Instant::now();
                                opened = open();
                                tally.stop.store(opened.is_some(), Relaxed);
                            }
                        });
                        if let Some((_, program)) = opened {
                            // Nobody said stop, so the rest of the plan goes on.
                            tally.stop.store(false, Relaxed);
                            stays(program);
                            break;
                        }
                    }
                }
            }
        }
        let (gone, left) = (tally.bytes.load(Relaxed), tally.left.load(Relaxed));
        freed.bytes += gone;
        freed.left += left;
        let stays = if left > 0 { format!(", {left} in use") } else { String::new() };
        freed.stopped |= tally.stop.load(Relaxed);
        if !freed.stopped || gone > 0 {
            tell(&format!("{name}: {}{stays}", bytes(gone)), false);
        }
        if freed.stopped {
            return freed;
        }
    }
    for file in &plan.files {
        let name = Path::new(&file.path).file_name().unwrap_or_default().to_string_lossy();
        if !tell(&format!("To the recycle bin: {name}"), true) {
            freed.stopped = true;
            return freed;
        }
        match recycle(file) {
            Ok(()) => {
                freed.recycled += file.bytes;
                moved.push(file.path.clone());
                tell(&format!("To the recycle bin: {}", file.path), false);
            }
            Err(why) => {
                freed.left += 1;
                tell(&format!("{}: {why}", file.path), false);
            }
        }
    }
    freed
}

/// Only Windows knows all that belongs to it.
fn empty_bin(tally: &Tally) {
    super::com();
    let before = space::recycle_bin("");
    let how = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
    // It also complains when there is nothing in it.
    let done = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), how) };
    let after = space::recycle_bin("");
    tally.bytes.store(before.saturating_sub(after), Relaxed);
    if done.is_err() && after > 0 {
        tally.left.store(1, Relaxed);
    }
}

const STAYS: &str = "It is in use, or too large for the recycle bin";

/// Moves a file to the recycle bin, and never deletes it for good.
fn recycle(file: &Large) -> Result<(), String> {
    let changed = || "It has changed since, so it stays".to_owned();
    let now = std::fs::symlink_metadata(&file.path).map_err(|_| "It is not there any more")?;
    if !now.is_file() || now.file_size() != file.size || now.last_write_time() as i64 != file.at {
        return Err(changed());
    }
    let path = Wide::new(&file.path);
    // The shell wants a thread of its own kind.
    std::thread::scope(|scope| {
        let work = scope.spawn(|| unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let result = recycle_here(&path);
            if com.is_ok() {
                CoUninitialize();
            }
            result
        });
        work.join().map_err(|_| "It could not be moved".to_owned())?
    })?;
    Ok(())
}

fn recycle_here(path: &Wide) -> Result<(), String> {
    let text = |e: windows::core::Error| e.message();
    unsafe {
        let op: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(text)?;
        let quietly = FOF_SILENT | FOF_NOERRORUI | FOF_NOCONFIRMATION;
        op.SetOperationFlags(FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | quietly).map_err(text)?;
        let item: IShellItem = SHCreateItemFromParsingName(path.as_pcwstr(), None).map_err(text)?;
        let moved = Rc::new(Cell::new(false));
        let sink: IFileOperationProgressSink = OnlyToTheBin { moved: moved.clone() }.into();
        op.DeleteItem(&item, &sink).map_err(text)?;
        // This can end well although nothing was moved. So it counts what the file itself met with.
        let _ = op.PerformOperations();
        if moved.get() { Ok(()) } else { Err(STAYS.into()) }
    }
}

/// Windows deletes for good what does not fit into the recycle bin, and says so only here.
#[implement(IFileOperationProgressSink)]
struct OnlyToTheBin {
    moved: Rc<Cell<bool>>,
}

#[rustfmt::skip]
impl IFileOperationProgressSink_Impl for OnlyToTheBin_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Win<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return Err(E_ABORT.into());
        }
        Ok(())
    }
    fn StartOperations(&self) -> Win<()> { Ok(()) }
    fn FinishOperations(&self, _: HRESULT) -> Win<()> { Ok(()) }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Win<()> { Ok(()) }
    fn PostRenameItem(
        &self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>,
    ) -> Win<()> { Ok(()) }
    fn PreMoveItem(
        &self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR,
    ) -> Win<()> { Ok(()) }
    fn PostMoveItem(
        &self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Win<()> { Ok(()) }
    fn PreCopyItem(
        &self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR,
    ) -> Win<()> { Ok(()) }
    fn PostCopyItem(
        &self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Win<()> { Ok(()) }
    fn PostDeleteItem(
        &self, _: u32, _: Ref<IShellItem>, result: HRESULT, there: Ref<IShellItem>,
    ) -> Win<()> {
        // Where it is in the recycle bin. Nothing, if it did not get there.
        self.moved.set(result.is_ok() && there.is_some());
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Win<()> { Ok(()) }
    fn PostNewItem(
        &self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Win<()> { Ok(()) }
    fn UpdateProgress(&self, _: u32, _: u32) -> Win<()> { Ok(()) }
    fn ResetTimer(&self) -> Win<()> { Ok(()) }
    fn PauseTimer(&self) -> Win<()> { Ok(()) }
    fn ResumeTimer(&self) -> Win<()> { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::super::sweep::testing::Scratch;
    use super::*;

    fn large(path: &Path) -> Large {
        let m = std::fs::metadata(path).unwrap();
        let (size, at) = (m.file_size(), m.last_write_time() as i64);
        Large { path: path.to_string_lossy().into_owned(), bytes: size, size, at }
    }

    #[test]
    fn only_the_very_file_that_was_shown_is_moved() {
        let s = Scratch::new("recycle");
        let path = s.file("film.bin", 4);
        let shown = large(&path);
        std::fs::write(&path, b"something else by now").unwrap();
        assert!(recycle(&shown).unwrap_err().contains("changed"));
        assert!(path.exists());
        let folder = Large { path: s.0.to_string_lossy().into_owned(), ..shown.clone() };
        assert!(recycle(&folder).is_err() && s.0.exists());
        std::fs::remove_file(&path).unwrap();
        assert!(recycle(&shown).unwrap_err().contains("not there"));
    }

    #[test]
    fn a_file_that_is_open_stays() {
        use std::os::windows::fs::OpenOptionsExt;
        let s = Scratch::new("recycle-busy");
        let path = s.file("film.bin", 4);
        let shown = large(&path);
        let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        let plan = Plan { files: vec![shown], ..Plan::default() };
        let mut moved = Vec::new();
        let freed = run(&plan, 0, &|_, _| true, &mut moved);
        drop(held);
        assert_eq!((freed.left, freed.recycled, moved.len()), (1, 0, 0));
        assert!(path.exists());
    }

    #[test]
    fn nothing_begins_after_the_word_to_stop() {
        let s = Scratch::new("clean-stop");
        let path = s.file("film.bin", 4);
        // Refuses at the very first line, before anything is touched.
        let plan =
            Plan { spots: vec![Spot::Crashes], files: vec![large(&path)], ..Plan::default() };
        let freed = run(&plan, 0, &|_, _| false, &mut Vec::new());
        assert_eq!(freed, Freed { stopped: true, ..Freed::default() });
        assert!(path.exists());
    }

    /// Leaves a small file in the recycle bin of whoever runs it, so only on request.
    #[test]
    #[ignore = "puts a file into the real recycle bin"]
    fn a_file_goes_to_the_recycle_bin() {
        let s = Scratch::new("recycle-real");
        let path = s.file("vocs-doctor test.bin", 64);
        let before = space::recycle_bin("");
        recycle(&large(&path)).unwrap();
        assert!(!path.exists());
        assert!(space::recycle_bin("") >= before + (64 << 10), "it is in there");
    }
}
