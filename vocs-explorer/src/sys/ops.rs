//! Changing files the way Windows does it: with its progress window, its questions about files that
//! are already there, its request for administrator rights, and the recycle bin. Everything except
//! erasing for good can be taken back.

use super::com::Com;
use super::{Wide, long};
use crate::model::rename;
use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    GetFileInformationByHandle,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI,
    FOF_RENAMEONCOLLISION, FOF_SILENT, FOF_WANTNUKEWARNING, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, PCWSTR, Ref, Result as Win};
use windows_core::implement;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Copy {
        items: Vec<PathBuf>,
        to: PathBuf,
    },
    Move {
        items: Vec<PathBuf>,
        to: PathBuf,
    },
    Recycle(Vec<PathBuf>),
    /// Gone for good.
    Erase(Vec<PathBuf>),
    /// Paths and their new names, all in the same folder.
    Rename(Vec<(PathBuf, String)>),
    NewFolder(PathBuf),
    NewFile(PathBuf, Arc<Vec<u8>>),
    Compress {
        items: Vec<PathBuf>,
        archive: PathBuf,
    },
    Extract {
        archive: PathBuf,
        to: PathBuf,
    },
    Undo(Undo),
}

/// How to take an operation back, and which files that is about. Names can go to other files in the
/// meantime, and those must never be touched.
#[derive(Clone, Debug, PartialEq)]
pub struct Undo {
    pub how: How,
    marks: Vec<(PathBuf, Option<Mark>)>,
}

/// Stays with a file or folder whatever it is called: the drive, its number on it, and when it was
/// made. On USB sticks a new file can get the number of an old one, but not its time as well.
pub type Mark = (u32, u64, i64);

pub fn mark(path: &Path) -> Option<Mark> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let file =
        std::fs::OpenOptions::new().access_mode(0).custom_flags(flags.0).open(long(path)).ok()?;
    mark_of(HANDLE(file.as_raw_handle()))
}

pub fn mark_of(file: HANDLE) -> Option<Mark> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(file, &mut info) }.ok()?;
    let number = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Some((info.dwVolumeSerialNumber, number, super::time::ticks(info.ftCreationTime)))
}

impl Undo {
    fn new(how: How) -> Self {
        let paths: Vec<PathBuf> = match &how {
            How::Rename(list) => list.iter().map(|(now, _)| now.clone()).collect(),
            How::MoveBack(list) | How::Restore(list) => {
                list.iter().map(|(now, _)| now.clone()).collect()
            }
            How::Remove(items) => items.clone(),
        };
        let marks = paths.into_iter().map(|p| (p.clone(), mark(&p))).collect();
        Self { how, marks }
    }

    /// Files that were moved to another drive and back are copies with other numbers, but still the
    /// ones this is about.
    pub fn follow(&mut self, became: &[(Mark, Mark)]) {
        for mark in self.marks.iter_mut().filter_map(|(_, m)| m.as_mut()) {
            if let Some((_, new)) = became.iter().find(|(old, _)| old == mark) {
                *mark = *new;
            }
        }
    }

    fn run(self, owner: Owner) -> Result<Done, String> {
        if let Some((path, _)) = self.marks.iter().find(|(p, m)| m.is_none() || mark(p) != *m) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            return Err(match path.symlink_metadata() {
                Ok(_) => format!("{name} is another file by now, so nothing was undone."),
                Err(_) => format!("{name} is not where it was, so nothing was undone."),
            });
        }
        self.how.run(owner)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    Rename(Vec<(PathBuf, String)>),
    /// Where things are now, and where they were.
    MoveBack(Vec<(PathBuf, PathBuf)>),
    /// Copies and new files go to the recycle bin, never away for good.
    Remove(Vec<PathBuf>),
    /// The names in the recycle bin, and where the files were.
    Restore(Vec<(PathBuf, PathBuf)>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Done {
    /// What is there now, to be selected.
    pub made: Vec<PathBuf>,
    pub undo: Option<Undo>,
    /// The user stopped it or left something out.
    pub stopped: bool,
    /// Where each file was, and where it went.
    went: Vec<(PathBuf, PathBuf)>,
    /// Files that have another mark since they went there.
    pub became: Vec<(Mark, Mark)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    New,
    Recycled,
}

/// What happened, and whether the user stopped it.
type Ran = Result<(Vec<(What, PathBuf, PathBuf)>, bool), String>;

type Log = Arc<Mutex<Vec<(What, PathBuf, PathBuf)>>>;

/// Writes down what really happened.
#[implement(IFileOperationProgressSink)]
struct Sink(Log);

fn path_of(item: &Ref<IShellItem>) -> Option<PathBuf> {
    let item = item.as_ref()?;
    unsafe {
        let text = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0.cast()));
        path
    }
}

impl Sink_Impl {
    fn note(&self, what: What, from: &Ref<IShellItem>, hr: HRESULT, new: &Ref<IShellItem>) {
        if hr.is_ok()
            && let (Some(from), Some(new)) = (path_of(from), path_of(new))
        {
            self.0.lock().unwrap().push((what, from, new));
        }
    }
}

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> Win<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Win<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Win<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        from: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> Win<()> {
        self.note(What::New, &from, hr, &new);
        Ok(())
    }
    fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Win<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        from: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> Win<()> {
        self.note(What::New, &from, hr, &new);
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Win<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        from: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> Win<()> {
        self.note(What::New, &from, hr, &new);
        Ok(())
    }
    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> Win<()> {
        Ok(())
    }
    fn PostDeleteItem(
        &self,
        _: u32,
        from: Ref<IShellItem>,
        hr: HRESULT,
        new: Ref<IShellItem>,
    ) -> Win<()> {
        self.note(What::Recycled, &from, hr, &new);
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Win<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Win<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Win<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Win<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Win<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Win<()> {
        Ok(())
    }
}

/// Who asks. Windows puts its own windows in front of this one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Owner {
    pub window: isize,
    /// No windows at all, for tests.
    pub quiet: bool,
}

fn item(path: &Path) -> Result<IShellItem, String> {
    let name = Wide::new(path);
    unsafe { SHCreateItemFromParsingName(name.as_pcwstr(), None) }
        .map_err(|e| format!("{}: {}", path.display(), e.message()))
}

/// Runs one batch. Blocks until Windows is done with it.
fn batch(
    owner: Owner,
    flags: FILEOPERATION_FLAGS,
    plan: impl FnOnce(&IFileOperation) -> Result<(), String>,
) -> Ran {
    let _com = Com::shell();
    let log = Log::default();
    let text = |e: windows::core::Error| e.message();
    let mut flags = flags | FOF_NOCONFIRMMKDIR;
    if owner.quiet {
        flags |= FOF_SILENT | FOF_NOERRORUI | FOF_NOCONFIRMATION;
    }
    unsafe {
        let op: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(text)?;
        op.SetOperationFlags(flags).map_err(text)?;
        if owner.window != 0 {
            let _ = op.SetOwnerWindow(HWND(owner.window as _));
        }
        let sink: IFileOperationProgressSink = Sink(log.clone()).into();
        let cookie = op.Advise(&sink).map_err(text)?;
        plan(&op)?;
        let result = op.PerformOperations();
        let stopped = op.GetAnyOperationsAborted().is_ok_and(|b| b.as_bool());
        let _ = op.Unadvise(cookie);
        let done = std::mem::take(&mut *log.lock().unwrap());
        match result {
            // Stopping it by hand is not a failure, and neither is one that got somewhere.
            Err(e) if !stopped && done.is_empty() => Err(e.message()),
            result => Ok((done, stopped || result.is_err())),
        }
    }
}

const CANCELLED: &str = "Nothing was changed.";

impl Op {
    pub fn run(self, owner: Owner) -> Result<Done, String> {
        let sources: Vec<PathBuf> = match &self {
            Self::Move { items, .. } | Self::Recycle(items) => items.clone(),
            Self::Rename(list) => list.iter().map(|(path, _)| path.clone()).collect(),
            Self::Undo(undo) => undo.marks.iter().map(|(path, _)| path.clone()).collect(),
            _ => Vec::new(),
        };
        let before: HashMap<PathBuf, Mark> =
            sources.into_iter().filter_map(|p| Some((p.clone(), mark(&p)?))).collect();
        let mut done = self.carry_out(owner)?;
        done.became = std::mem::take(&mut done.went)
            .into_iter()
            .filter_map(|(from, to)| Some((*before.get(&from)?, mark(&to)?)))
            .filter(|(old, new)| old != new)
            .collect();
        Ok(done)
    }

    fn carry_out(self, owner: Owner) -> Result<Done, String> {
        match self {
            Self::Copy { items, to } => {
                refuse_into_itself(&items, &to)?;
                let before = already_there(&items, &to);
                // Beside the original, a copy needs another name. Elsewhere, Windows asks.
                let beside = items.iter().all(|i| i.parent() == Some(&to));
                let mut flags = FOF_ALLOWUNDO;
                if beside {
                    flags |= FOF_RENAMEONCOLLISION;
                }
                let (log, stopped) = batch(owner, flags, |op| {
                    let to = item(&to)?;
                    for path in &items {
                        unsafe { op.CopyItem(&item(path)?, &to, None, None) }
                            .map_err(|e| e.message())?;
                    }
                    Ok(())
                })?;
                let made: Vec<PathBuf> = log.into_iter().map(|(.., new)| new).collect();
                // Files inside a copied folder are told one by one. The folder is enough.
                let made = outermost(made, &to);
                let new: Vec<PathBuf> =
                    made.iter().filter(|m| !before.contains(&lower(m))).cloned().collect();
                let undo = (!new.is_empty()).then(|| Undo::new(How::Remove(new)));
                Ok(Done { made, undo, stopped, ..Done::default() })
            }
            Self::Move { items, to } => {
                refuse_into_itself(&items, &to)?;
                let items: Vec<PathBuf> =
                    items.into_iter().filter(|i| i.parent() != Some(&to)).collect();
                if items.is_empty() {
                    return Ok(Done::default());
                }
                let before = already_there(&items, &to);
                let (log, stopped) = batch(owner, FOF_ALLOWUNDO, |op| {
                    let to = item(&to)?;
                    for path in &items {
                        unsafe { op.MoveItem(&item(path)?, &to, None, None) }
                            .map_err(|e| e.message())?;
                    }
                    Ok(())
                })?;
                let moved: Vec<(PathBuf, PathBuf)> = log
                    .into_iter()
                    .filter(|(_, from, _)| items.contains(from))
                    .map(|(_, from, new)| (new, from))
                    .collect();
                let made = moved.iter().map(|(new, _)| new.clone()).collect();
                let went = moved.iter().map(|(new, from)| (from.clone(), new.clone())).collect();
                let mut moved = moved;
                moved.retain(|(new, _)| !before.contains(&lower(new)));
                let undo = (!moved.is_empty()).then(|| Undo::new(How::MoveBack(moved)));
                Ok(Done { made, undo, stopped, went, ..Done::default() })
            }
            Self::Recycle(items) => {
                let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING;
                let (log, stopped) = delete(owner, flags, &items)?;
                let gone: Vec<(PathBuf, PathBuf)> = log
                    .into_iter()
                    .filter(|(what, from, _)| *what == What::Recycled && items.contains(from))
                    .map(|(_, from, new)| (new, from))
                    .collect();
                let went = gone.iter().map(|(new, from)| (from.clone(), new.clone())).collect();
                let undo = (!gone.is_empty()).then(|| Undo::new(How::Restore(gone)));
                Ok(Done { undo, stopped, went, ..Done::default() })
            }
            Self::Erase(items) => {
                let (_, stopped) = delete(owner, FOF_NOCONFIRMATION, &items)?;
                Ok(Done { stopped, ..Done::default() })
            }
            Self::Rename(list) => rename_all(owner, list),
            Self::NewFolder(path) => {
                std::fs::create_dir(long(&path)).map_err(|e| reason(&e))?;
                let made = vec![path];
                Ok(Done {
                    undo: Some(Undo::new(How::Remove(made.clone()))),
                    made,
                    ..Done::default()
                })
            }
            Self::NewFile(path, contents) => {
                use std::io::Write;
                let file = std::fs::File::create_new(long(&path));
                file.and_then(|mut f| f.write_all(&contents)).map_err(|e| reason(&e))?;
                let made = vec![path];
                Ok(Done {
                    undo: Some(Undo::new(How::Remove(made.clone()))),
                    made,
                    ..Done::default()
                })
            }
            Self::Compress { items, archive } => {
                let folder = items.first().and_then(|i| i.parent()).ok_or(CANCELLED)?;
                let packed = pack(&items, folder, &archive);
                if let Err(e) = packed {
                    let _ = std::fs::remove_file(long(&archive));
                    return Err(e);
                }
                let made = vec![archive];
                Ok(Done {
                    undo: Some(Undo::new(How::Remove(made.clone()))),
                    made,
                    ..Done::default()
                })
            }
            Self::Extract { archive, to } => {
                std::fs::create_dir(long(&to)).map_err(|e| reason(&e))?;
                if let Err(e) = unpack(&archive, &to) {
                    // Only goes if nothing came out.
                    let _ = std::fs::remove_dir(&to);
                    return Err(e);
                }
                let made = vec![to];
                Ok(Done {
                    undo: Some(Undo::new(How::Remove(made.clone()))),
                    made,
                    ..Done::default()
                })
            }
            Self::Undo(undo) => undo.run(owner),
        }
    }

    /// For a message: "Moved 3 items".
    pub fn told(&self) -> String {
        let count = |n: usize| crate::model::format::many(n as u64, "item", "items");
        match self {
            Self::Copy { items, .. } => format!("Copied {}", count(items.len())),
            Self::Move { items, .. } => format!("Moved {}", count(items.len())),
            Self::Recycle(items) => format!("Moved {} to the recycle bin", count(items.len())),
            Self::Erase(items) => format!("Deleted {} for good", count(items.len())),
            Self::Rename(list) => format!("Renamed {}", count(list.len())),
            Self::NewFolder(_) => "Made a folder".into(),
            Self::NewFile(..) => "Made a file".into(),
            Self::Compress { .. } => "Compressed".into(),
            Self::Extract { .. } => "Extracted".into(),
            Self::Undo(_) => "Undone".into(),
        }
    }
}

impl How {
    fn run(self, owner: Owner) -> Result<Done, String> {
        match self {
            Self::Rename(list) => {
                let done = rename_all(owner, list)?;
                Ok(Done { undo: None, ..done })
            }
            Self::MoveBack(list) => {
                let (log, stopped) = batch(owner, FOF_ALLOWUNDO, |op| {
                    for (now, was) in &list {
                        let folder = was.parent().ok_or(CANCELLED)?;
                        let name = Wide::new(was.file_name().ok_or(CANCELLED)?);
                        unsafe { op.MoveItem(&item(now)?, &item(folder)?, name.as_pcwstr(), None) }
                            .map_err(|e| e.message())?;
                    }
                    Ok(())
                })?;
                let made = log.iter().map(|(.., new)| new.clone()).collect();
                let went = log.into_iter().map(|(_, from, new)| (from, new)).collect();
                Ok(Done { made, stopped, went, ..Done::default() })
            }
            Self::Remove(items) => {
                let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING;
                let (_, stopped) = delete(owner, flags, &items)?;
                Ok(Done { stopped, ..Done::default() })
            }
            Self::Restore(list) => {
                // All or nothing, as far as that can be known.
                if let Some((_, was)) = list.iter().find(|(bin, was)| was.exists() || !bin.exists())
                {
                    return Err(if was.exists() {
                        format!("{} is already there again.", was.display())
                    } else {
                        format!("{} is not in the recycle bin any more.", was.display())
                    });
                }
                let (mut made, mut went) = (Vec::new(), Vec::new());
                for (bin, was) in list {
                    if let Some(folder) = was.parent() {
                        std::fs::create_dir_all(long(folder)).map_err(|e| reason(&e))?;
                    }
                    std::fs::rename(long(&bin), long(&was)).map_err(|e| reason(&e))?;
                    // Beside `$R123.txt` is `$I123.txt`, which remembers where it came from.
                    if let Some(name) = bin.file_name().and_then(|n| n.to_str())
                        && let Some(rest) = name.strip_prefix("$R")
                    {
                        let _ = std::fs::remove_file(bin.with_file_name(format!("$I{rest}")));
                    }
                    went.push((bin, was.clone()));
                    made.push(was);
                }
                Ok(Done { made, went, ..Done::default() })
            }
        }
    }
}

fn delete(owner: Owner, flags: FILEOPERATION_FLAGS, items: &[PathBuf]) -> Ran {
    batch(owner, flags, |op| {
        for path in items {
            unsafe { op.DeleteItem(&item(path)?, None) }.map_err(|e| e.message())?;
        }
        Ok(())
    })
}

fn rename_all(owner: Owner, list: Vec<(PathBuf, String)>) -> Result<Done, String> {
    let list: Vec<(PathBuf, String)> = list
        .into_iter()
        .filter(|(path, name)| path.file_name().is_none_or(|n| n.to_string_lossy() != **name))
        .collect();
    if list.is_empty() {
        return Ok(Done::default());
    }
    for (_, name) in &list {
        if let Some(why) = rename::problem(name) {
            return Err(why.into());
        }
    }
    let old: HashSet<String> = list.iter().map(|(path, _)| lower(path)).collect();
    let target = |(path, name): &(PathBuf, String)| path.with_file_name(name);
    // Windows would offer another name, but whoever typed this one wants to know.
    if let Some(x) = list.iter().find(|x| !old.contains(&lower(&target(x))) && target(x).exists()) {
        return Err(format!("There already is something called {}.", x.1));
    }
    // Only what Windows says it has renamed counts. That a file with the new name is there may
    // have other reasons.
    let step = |step: &[(PathBuf, String)]| {
        batch(owner, FOF_ALLOWUNDO, |op| {
            for (path, name) in step {
                let name = Wide::new(name);
                unsafe { op.RenameItem(&item(path)?, name.as_pcwstr(), None) }
                    .map_err(|e| e.message())?;
            }
            Ok(())
        })
    };
    let find = |log: &[(What, PathBuf, PathBuf)], path: &Path| {
        log.iter().find(|(_, from, _)| lower(from) == lower(path)).map(|(.., new)| new.clone())
    };
    // `a` to `b` while `b` becomes `c`: go through names that nobody has.
    let crossed = list.len() > 1 && list.iter().any(|x| old.contains(&lower(&target(x))));
    let mut renamed: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut stopped;
    if crossed {
        let between = |i: usize| format!("~vocs {} {i}", std::process::id());
        let first: Vec<_> =
            list.iter().enumerate().map(|(i, (p, _))| (p.clone(), between(i))).collect();
        let (log, s) = step(&first)?;
        stopped = s;
        let parked: Vec<(&(PathBuf, String), PathBuf)> =
            list.iter().filter_map(|x| Some((x, find(&log, &x.0)?))).collect();
        // With one of them left where it was, the others would run into it. Then none is renamed.
        let mut there: Vec<(PathBuf, PathBuf)> = Vec::new();
        if parked.len() == list.len() {
            let second: Vec<_> = parked.iter().map(|(x, p)| (p.clone(), x.1.clone())).collect();
            if let Ok((log, s)) = step(&second) {
                stopped |= s;
                there
                    .extend(parked.iter().filter_map(|(x, p)| Some((x.0.clone(), find(&log, p)?))));
            }
        }
        // Nobody should ever find a file under a name that was only meant for a moment.
        for (x, p) in &parked {
            if there.iter().any(|(from, _)| *from == x.0) {
                continue;
            }
            stopped = true;
            let folder = x.0.parent().unwrap_or(Path::new(""));
            let name = x.0.file_name().unwrap_or_default().to_string_lossy();
            let free = rename::free(&name, p.is_dir(), |n| folder.join(n).exists());
            std::fs::rename(long(p), long(&folder.join(free))).map_err(|e| reason(&e))?;
        }
        renamed.extend(there);
        if renamed.is_empty() {
            return Err("One of them is in use, so none was renamed.".into());
        }
    } else {
        let (log, s) = step(&list)?;
        stopped = s;
        renamed.extend(list.iter().filter_map(|x| Some((x.0.clone(), find(&log, &x.0)?))));
    }
    let made: Vec<PathBuf> = renamed.iter().map(|(_, new)| new.clone()).collect();
    let back = renamed
        .iter()
        .filter_map(|(was, new)| {
            Some((new.clone(), was.file_name()?.to_string_lossy().into_owned()))
        })
        .collect();
    let undo = (!made.is_empty()).then(|| Undo::new(How::Rename(back)));
    Ok(Done { made, undo, stopped, went: renamed, ..Done::default() })
}

fn lower(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// What these would be put together with, or replace. Taking that back would also take what was
/// there before, so it is left out when undoing.
fn already_there(items: &[PathBuf], to: &Path) -> HashSet<String> {
    let targets = items.iter().filter_map(|i| Some(to.join(i.file_name()?)));
    targets.filter(|t| t.symlink_metadata().is_ok()).map(|t| lower(&t)).collect()
}

fn refuse_into_itself(items: &[PathBuf], to: &Path) -> Result<(), String> {
    match items.iter().find(|i| to.starts_with(i)) {
        Some(i) => Err(format!("{} cannot go into itself.", i.display())),
        None => Ok(()),
    }
}

fn outermost(paths: Vec<PathBuf>, folder: &Path) -> Vec<PathBuf> {
    paths.into_iter().filter(|p| p.parent() == Some(folder)).collect()
}

/// What went wrong, without the number at the end.
pub fn reason(e: &std::io::Error) -> String {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::PermissionDenied => "Windows does not allow it here.".into(),
        ErrorKind::NotFound => "It is not there any more.".into(),
        ErrorKind::AlreadyExists => "Something with this name is already there.".into(),
        ErrorKind::StorageFull => "The drive is full.".into(),
        _ => {
            let text = e.to_string();
            text.split(" (os error").next().unwrap_or(&text).to_owned()
        }
    }
}

/// Always a zip, as everyone can open those.
fn pack(items: &[PathBuf], folder: &Path, archive: &Path) -> Result<(), String> {
    use zip::write::{SimpleFileOptions, ZipWriter};
    let io = |e: std::io::Error| reason(&e);
    let bad = |e: zip::result::ZipError| e.to_string();
    let file = std::fs::File::create_new(long(archive)).map_err(io)?;
    let mut zip = ZipWriter::new(std::io::BufWriter::new(file));
    let mut waiting: Vec<PathBuf> = items.iter().rev().cloned().collect();
    while let Some(path) = waiting.pop() {
        let name = path.strip_prefix(folder).map_err(|_| "They are in different folders.")?;
        let name = name.to_string_lossy().replace('\\', "/");
        let Some(e) = super::list::one(&path) else { continue };
        let options = SimpleFileOptions::default()
            .large_file(e.size > 0xF000_0000)
            .last_modified_time(zip_time(e.modified));
        if e.is_folder() {
            zip.add_directory(name, options).map_err(bad)?;
            // A link can lead back up, which would never end.
            let inside = super::list::read(&path).map_err(io)?;
            waiting.extend(inside.iter().rev().filter(|i| !i.link).map(|i| i.path(&path)));
        } else {
            zip.start_file(name, options).map_err(bad)?;
            let mut from = std::fs::File::open(long(&path)).map_err(io)?;
            std::io::copy(&mut from, &mut zip).map_err(io)?;
        }
    }
    zip.finish().map_err(bad)?;
    Ok(())
}

fn zip_time(modified: i64) -> zip::DateTime {
    super::time::LocalTime::from_filetime(modified)
        .and_then(|t| {
            let (month, day) = (t.month as u8, t.day as u8);
            let (hour, minute, second) = (t.hour as u8, t.minute as u8, t.second as u8);
            zip::DateTime::from_date_and_time(t.year, month, day, hour, minute, second).ok()
        })
        .unwrap_or_default()
}

fn unpack(archive: &Path, to: &Path) -> Result<(), String> {
    // The archiver of Windows crashes on names with letters outside the code page of this PC, so
    // it only gets what nothing else here can read.
    let file = std::fs::File::open(long(archive)).map_err(|e| reason(&e))?;
    if let Ok(mut zip) = zip::ZipArchive::new(std::io::BufReader::new(file)) {
        // Names that lead out of the folder are refused.
        return zip.extract(long(to)).map_err(|e| e.to_string());
    }
    let mut tar = tar();
    tar.arg("-xf").arg(archive).arg("-C").arg(to);
    finish(tar)
}

/// The archiver that comes with Windows. It reads and writes far more than its name says.
pub fn tar() -> Command {
    const NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut c = Command::new(format!(r"{root}\System32\tar.exe"));
    c.creation_flags(NO_WINDOW).stdin(std::process::Stdio::null());
    c
}

fn finish(mut command: Command) -> Result<(), String> {
    let out = command.output().map_err(|e| reason(&e))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("It did not work.");
    Err(line.trim_start_matches("tar.exe: ").to_owned())
}

#[cfg(test)]
mod tests {
    use super::super::testing::Scratch;
    use super::*;

    const QUIET: Owner = Owner { window: 0, quiet: true };

    fn run(op: Op) -> Done {
        std::thread::spawn(move || op.run(QUIET)).join().unwrap().unwrap()
    }

    fn back(done: &Done) -> Done {
        run(Op::Undo(done.undo.clone().expect("can be undone")))
    }

    fn text(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap_or_else(|_| "gone".into())
    }

    #[test]
    fn copies_and_takes_it_back() {
        let s = Scratch::new("copy");
        let a = s.file("a.txt", b"one");
        s.file(r"dir\deep\b.txt", b"two");
        let to = s.path().join("to");
        std::fs::create_dir(&to).unwrap();
        let items = vec![a.clone(), s.path().join("dir")];
        let done = run(Op::Copy { items, to: to.clone() });
        assert_eq!(text(&to.join(r"dir\deep\b.txt")), "two");
        let mut made = done.made.clone();
        made.sort();
        assert_eq!(made, [to.join("a.txt"), to.join("dir")]);
        back(&done);
        assert!(!to.join("a.txt").exists() && !to.join("dir").exists() && a.exists());
    }

    #[test]
    fn taking_back_leaves_what_was_there_before() {
        let s = Scratch::new("merge");
        s.file(r"dir\new.txt", b"new");
        let fresh = s.file("fresh.txt", b"fresh");
        for copy in [true, false] {
            let old = s.file(r"to\dir\old.txt", b"old");
            let to = s.path().join("to");
            let items = vec![s.path().join("dir"), fresh.clone()];
            let op = if copy {
                Op::Copy { items, to: to.clone() }
            } else {
                Op::Move { items, to: to.clone() }
            };
            let done = run(op);
            assert_eq!(text(&to.join(r"dir\new.txt")), "new");
            back(&done);
            assert_eq!(text(&old), "old", "copy: {copy}");
            assert!(!to.join("fresh.txt").exists() && fresh.exists());
        }
    }

    #[test]
    fn taking_back_never_hits_another_file_of_the_same_name() {
        let s = Scratch::new("same-name");
        let report = s.file("report.txt", b"report");
        let draft = s.file(r"to\draft.txt", b"draft");
        let to = s.path().join("to");
        for copy in [true, false] {
            let items = vec![report.clone()];
            let to = to.clone();
            let done = run(if copy { Op::Copy { items, to } } else { Op::Move { items, to } });
            let there = &done.made[0];
            // The copy gets another name, and an old file gets the name of the copy.
            let aside = there.with_file_name("aside.txt");
            std::fs::rename(there, &aside).unwrap();
            std::fs::rename(&draft, there).unwrap();
            let refused = Op::Undo(done.undo.clone().unwrap()).run(QUIET).unwrap_err();
            assert!(refused.contains("another file by now"), "{refused}");
            assert_eq!((text(there).as_str(), text(&aside).as_str()), ("draft", "report"));
            // With the names as they were, it works.
            std::fs::rename(there, &draft).unwrap();
            assert!(
                Op::Undo(done.undo.clone().unwrap()).run(QUIET).unwrap_err().contains("not where")
            );
            std::fs::rename(&aside, there).unwrap();
            back(&done);
            assert_eq!((text(&report).as_str(), there.exists()), ("report", false));
        }
    }

    #[test]
    fn a_new_file_with_the_number_of_an_old_one_is_still_another() {
        let s = Scratch::new("marks");
        let a = s.file("a.txt", b"one");
        let mut undo = Undo::new(How::Remove(vec![a.clone()]));
        let real = undo.marks[0].1.unwrap();
        // As on a USB stick: the same place, but made at another time.
        let old = (real.0, real.1, real.2 - 1);
        undo.marks[0].1 = Some(old);
        assert!(Op::Undo(undo.clone()).run(QUIET).is_err() && a.exists());
        // After a way across drives and back it has another number, which is known.
        undo.follow(&[((1, 2, 3), (4, 5, 6)), (old, real)]);
        run(Op::Undo(undo));
        assert!(!a.exists());
    }

    /// Only where there is a second drive that can be written to.
    #[test]
    fn undo_follows_files_across_drives_and_back() {
        let s = Scratch::new("drives");
        let here = s.path().components().next();
        let far = std::env::current_dir().unwrap();
        if far.components().next() == here {
            eprintln!("not tested: there is no second drive");
            return;
        }
        let far = far.join(format!("target/vocs-explorer-far-{}", std::process::id()));
        std::fs::create_dir_all(&far).unwrap();
        let far = far.canonicalize().unwrap();
        let far = PathBuf::from(far.to_string_lossy().trim_start_matches(r"\\?\"));
        let original = s.file("r.txt", b"mine");
        let to = s.path().join("out");
        std::fs::create_dir(&to).unwrap();
        let copied = run(Op::Copy { items: vec![original], to: to.clone() });
        let mut first = copied.undo.clone().unwrap();
        let moved = run(Op::Move { items: copied.made.clone(), to: far.clone() });
        first.follow(&moved.became);
        assert!(far.join("r.txt").exists() && !moved.became.is_empty());
        let returned = back(&moved);
        first.follow(&returned.became);
        run(Op::Undo(first));
        assert!(!to.join("r.txt").exists(), "both were taken back");
        std::fs::remove_dir(&far).unwrap();
    }

    #[test]
    fn a_copy_beside_the_original_gets_a_new_name() {
        let s = Scratch::new("beside");
        let a = s.file("a.txt", b"one");
        let done = run(Op::Copy { items: vec![a.clone()], to: s.path().into() });
        assert_eq!(done.made.len(), 1);
        assert!(done.made[0] != a && text(&done.made[0]) == "one" && text(&a) == "one");
    }

    #[test]
    fn moves_and_moves_back() {
        let s = Scratch::new("move");
        let a = s.file("a.txt", b"one");
        let to = s.path().join("to");
        std::fs::create_dir(&to).unwrap();
        let done = run(Op::Move { items: vec![a.clone()], to: to.clone() });
        assert_eq!((done.made.as_slice(), a.exists()), (&[to.join("a.txt")][..], false));
        back(&done);
        assert_eq!((text(&a).as_str(), to.join("a.txt").exists()), ("one", false));
        let into = Op::Move { items: vec![to.clone()], to: to.join("x") }.run(QUIET);
        assert!(into.unwrap_err().contains("into itself"));
    }

    #[test]
    fn comes_back_from_the_recycle_bin() {
        let s = Scratch::new("recycle");
        let a = s.file("a.txt", b"one");
        s.file(r"dir\b.txt", b"two");
        let dir = s.path().join("dir");
        let done = run(Op::Recycle(vec![a.clone(), dir.clone()]));
        assert!(!a.exists() && !dir.exists());
        let Some(Undo { how: How::Restore(list), .. }) = &done.undo else { panic!("{done:?}") };
        assert_eq!(list.len(), 2);
        let bins: Vec<PathBuf> = list.iter().map(|(bin, _)| bin.clone()).collect();
        back(&done);
        assert_eq!((text(&a).as_str(), text(&dir.join("b.txt")).as_str()), ("one", "two"));
        assert!(bins.iter().all(|b| !b.exists()));
    }

    #[test]
    fn renames_even_when_names_trade_places() {
        let s = Scratch::new("rename");
        let (a, b) = (s.file("a.txt", b"one"), s.file("b.txt", b"two"));
        let swap = vec![(a.clone(), "b.txt".into()), (b.clone(), "a.txt".into())];
        let done = run(Op::Rename(swap));
        assert_eq!((text(&a).as_str(), text(&b).as_str()), ("two", "one"));
        back(&done);
        assert_eq!((text(&a).as_str(), text(&b).as_str()), ("one", "two"));
        let done = run(Op::Rename(vec![(a.clone(), "A.txt".into())]));
        assert_eq!(done.made, [s.path().join("A.txt")], "only the capitals changed");
        assert!(Op::Rename(vec![(b, "x/y".into())]).run(QUIET).is_err());
    }

    #[test]
    fn a_name_that_is_taken_is_refused() {
        let s = Scratch::new("taken");
        let (a, b) = (s.file("a.txt", b"one"), s.file("b.txt", b"two"));
        let refused = Op::Rename(vec![(a.clone(), "B.txt".into())]).run(QUIET);
        assert!(refused.unwrap_err().contains("already is something called B.txt"));
        assert_eq!((text(&a).as_str(), text(&b).as_str()), ("one", "two"));
    }

    #[test]
    fn a_file_in_use_leaves_no_throwaway_names() {
        use std::os::windows::fs::OpenOptionsExt;
        let s = Scratch::new("in-use");
        let (a, b) = (s.file("a.txt", b"one"), s.file("b.txt", b"two"));
        // As a program does that lets nobody else touch its file.
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&b).unwrap();
        let swap = vec![(a.clone(), "b.txt".into()), (b.clone(), "a.txt".into())];
        let done = std::thread::spawn(move || Op::Rename(swap).run(QUIET)).join().unwrap();
        drop(held);
        assert!(done.is_err(), "{done:?}");
        assert_eq!((text(&a).as_str(), text(&b).as_str()), ("one", "two"));
        assert_eq!(std::fs::read_dir(s.path()).unwrap().count(), 2);
    }

    #[test]
    fn new_things_never_replace_old_ones() {
        let s = Scratch::new("new");
        let a = s.file("a.txt", b"one");
        assert!(Op::NewFile(a.clone(), Arc::default()).run(QUIET).is_err());
        assert_eq!(text(&a), "one");
        let done = run(Op::NewFolder(s.path().join("n")));
        assert!(s.path().join("n").is_dir());
        back(&done);
        assert!(!s.path().join("n").exists());
    }

    #[test]
    fn packs_and_unpacks() {
        let s = Scratch::new("zip");
        s.file(r"dir\ü 漢字.txt", b"one");
        let dash = s.file("-x.txt", b"two");
        let archive = s.path().join("out.zip");
        run(Op::Compress { items: vec![s.path().join("dir"), dash], archive: archive.clone() });
        let to = s.path().join("out");
        run(Op::Extract { archive: archive.clone(), to: to.clone() });
        assert_eq!(text(&to.join(r"dir\ü 漢字.txt")), "one");
        assert_eq!(text(&to.join("-x.txt")), "two");
        let bad = s.file("bad.zip", b"this is not an archive");
        let to = s.path().join("bad");
        assert!(Op::Extract { archive: bad, to: to.clone() }.run(QUIET).is_err());
        assert!(!to.exists());
    }

    #[test]
    fn erases_only_when_asked_to() {
        let s = Scratch::new("erase");
        let a = s.file("a.txt", b"one");
        let done = run(Op::Erase(vec![a.clone()]));
        assert_eq!((a.exists(), done.undo), (false, None));
    }
}
