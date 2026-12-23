//! Changing files the way Windows does it: with its progress window, its questions about files that
//! are already there, its request for administrator rights, and the recycle bin. Everything except
//! erasing for good can be taken back.

use super::com::Com;
use super::{Wide, long, origin};
use crate::model::rename;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, GetFileAttributesW,
    GetFileInformationByHandle, MoveFileW, SetFileAttributesW,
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
use zip::read::ZipFile;
use zip::{CompressionMethod, ZipArchive};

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
    /// What is not where it was any more.
    pub gone: Vec<PathBuf>,
    pub undo: Option<Undo>,
    status: Status,
    /// Confirmed top-level outcomes. Shell callbacks also include children.
    completed: usize,
    /// Replaced items and unverified merges cannot be reversed.
    pub limited_undo: bool,
    /// Where each file was, and where it went.
    went: Vec<(PathBuf, PathBuf)>,
    /// Files that have another mark since they went there.
    pub became: Vec<(Mark, Mark)>,
    /// Something else to tell about it.
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    New,
    Recycled,
    Erased,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Status {
    stopped: bool,
    skipped: bool,
    failed: bool,
}

impl Status {
    fn merge(&mut self, other: Self) {
        self.stopped |= other.stopped;
        self.skipped |= other.skipped;
        self.failed |= other.failed;
    }
}

type Changes = Vec<(What, PathBuf, PathBuf)>;
type Ran = Result<(Changes, Status), String>;
type Log = Arc<Mutex<(Changes, Status)>>;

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
        use windows::Win32::UI::Shell::COPYENGINE_S_USER_IGNORED;
        let (from, new) = (path_of(from), path_of(new));
        let mut log = self.0.lock().unwrap();
        if hr.is_err() {
            log.1.failed = true;
        } else if hr == COPYENGINE_S_USER_IGNORED {
            log.1.skipped = true;
        } else if let Some(from) = from {
            if let Some(new) = new {
                log.0.push((what, from, new));
            } else if what == What::Recycled && hr.0 == 0 {
                // A permanent deletion has no recycle-bin destination.
                log.0.push((What::Erased, from, PathBuf::new()));
            } else {
                log.1.skipped = true;
            }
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
        let (done, mut status) = std::mem::take(&mut *log.lock().unwrap());
        status.stopped = stopped;
        if let Err(e) = result
            && !stopped
        {
            if done.is_empty() {
                return Err(e.message());
            }
            status.failed = true;
        }
        Ok((done, status))
    }
}

const CANCELLED: &str = "Nothing was changed.";

// Count the same work in the progress summary that we send to the shell.
fn needs_move(path: &Path, to: &Path) -> bool {
    path.parent() != Some(to)
}

fn needs_rename(path: &Path, name: &str) -> bool {
    path.file_name().is_none_or(|n| n.to_string_lossy() != name)
}

impl Op {
    pub fn run(self, owner: Owner) -> Result<Done, String> {
        let sources: Vec<PathBuf> = match &self {
            Self::Move { items, .. } | Self::Recycle(items) | Self::Erase(items) => items.clone(),
            Self::Rename(list) => list.iter().map(|(path, _)| path.clone()).collect(),
            Self::Undo(undo) => undo.marks.iter().map(|(path, _)| path.clone()).collect(),
            _ => Vec::new(),
        };
        let before: HashMap<PathBuf, Mark> =
            sources.iter().filter_map(|p| Some((p.clone(), mark(p)?))).collect();
        let mut done = self.carry_out(owner)?;
        done.gone = sources.into_iter().filter(|p| p.symlink_metadata().is_err()).collect();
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
                let (log, status) = batch(owner, flags, |op| {
                    let to = item(&to)?;
                    for path in &items {
                        unsafe { op.CopyItem(&item(path)?, &to, None, None) }
                            .map_err(|e| e.message())?;
                    }
                    Ok(())
                })?;
                Ok(transferred(log, status, &to, &before, false))
            }
            Self::Move { items, to } => {
                refuse_into_itself(&items, &to)?;
                let items: Vec<PathBuf> =
                    items.into_iter().filter(|i| needs_move(i, &to)).collect();
                if items.is_empty() {
                    return Ok(Done::default());
                }
                let before = already_there(&items, &to);
                let (log, status) = batch(owner, FOF_ALLOWUNDO, |op| {
                    let to = item(&to)?;
                    for path in &items {
                        unsafe { op.MoveItem(&item(path)?, &to, None, None) }
                            .map_err(|e| e.message())?;
                    }
                    Ok(())
                })?;
                Ok(transferred(log, status, &to, &before, true))
            }
            Self::Recycle(items) => {
                let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING;
                let (log, status) = delete(owner, flags, &items)?;
                let completed = log.iter().filter(|(_, from, _)| items.contains(from)).count();
                let gone: Vec<(PathBuf, PathBuf)> = log
                    .into_iter()
                    .filter(|(what, from, _)| *what == What::Recycled && items.contains(from))
                    .map(|(_, from, new)| (new, from))
                    .collect();
                let went = gone.iter().map(|(new, from)| (from.clone(), new.clone())).collect();
                let limited_undo = gone.len() < completed;
                let undo = (!gone.is_empty()).then(|| Undo::new(How::Restore(gone)));
                Ok(Done { undo, status, went, completed, limited_undo, ..Done::default() })
            }
            Self::Erase(items) => {
                let (log, status) = delete(owner, FOF_NOCONFIRMATION, &items)?;
                let completed = log.iter().filter(|(_, from, _)| items.contains(from)).count();
                Ok(Done { status, completed, ..Done::default() })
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
                pack(&items, folder, &archive)?;
                let made = vec![archive];
                Ok(Done {
                    undo: Some(Undo::new(How::Remove(made.clone()))),
                    made,
                    ..Done::default()
                })
            }
            Self::Extract { archive, to } => {
                std::fs::create_dir(long(&to)).map_err(|e| reason(&e))?;
                let note = unpack(&archive, &to).inspect_err(|_| {
                    // Only goes if nothing came out.
                    let _ = std::fs::remove_dir(&to);
                })?;
                let made = vec![to];
                Ok(Done {
                    undo: Some(Undo::new(How::Remove(made.clone()))),
                    made,
                    note,
                    ..Done::default()
                })
            }
            Self::Undo(undo) => undo.run(owner),
        }
    }

    /// For a message: "Moved 3 items".
    pub fn told(&self, done: &Done) -> (bool, String) {
        let requested = match self {
            Self::Copy { items, .. } | Self::Recycle(items) | Self::Erase(items) => {
                Some(items.len())
            }
            Self::Move { items, to } => Some(items.iter().filter(|i| needs_move(i, to)).count()),
            Self::Rename(list) => {
                Some(list.iter().filter(|(path, name)| needs_rename(path, name)).count())
            }
            _ => None,
        };
        let count = |n: usize| crate::model::format::many(n as u64, "item", "items");
        let mut text = match self {
            Self::Copy { .. } => format!("Copied {}", count(done.completed)),
            Self::Move { .. } => format!("Moved {}", count(done.completed)),
            Self::Recycle(_) if !done.limited_undo => {
                format!("Moved {} to the recycle bin", count(done.completed))
            }
            Self::Recycle(_) => format!("Removed {}", count(done.completed)),
            Self::Erase(_) => format!("Deleted {} for good", count(done.completed)),
            Self::Rename(_) => format!("Renamed {}", count(done.completed)),
            Self::NewFolder(_) => "Made a folder".into(),
            Self::NewFile(..) => "Made a file".into(),
            Self::Compress { .. } => "Compressed".into(),
            Self::Extract { .. } => "Extracted".into(),
            Self::Undo(_) => "Undone".into(),
        };
        let pending = requested.unwrap_or_default().saturating_sub(done.completed);
        let partial = done.status != Status::default() || pending > 0;
        if partial {
            if matches!(self, Self::Undo(_)) {
                text = "Undo incomplete".into();
            }
            if pending > 0 {
                text.push_str(&format!(". {} outstanding", count(pending)));
            }
            if done.status.stopped {
                text.push_str(". Stopped");
            }
            if done.status.failed {
                text.push_str(". An operation failed");
            }
            if done.status.skipped {
                text.push_str(". Some items were skipped");
            }
        }
        if done.limited_undo {
            text.push_str(match (self, &done.undo) {
                (_, None) => ". This cannot be undone",
                (Self::Recycle(_), Some(_)) => ". Only items in the recycle bin can be restored",
                _ => ". Only new items can be undone",
            });
        }
        if let Some(note) = &done.note {
            text.push_str(&format!(". {note}"));
        }
        (!partial && !done.limited_undo, text)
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
                let (log, status) = batch(owner, FOF_ALLOWUNDO, |op| {
                    for (now, was) in &list {
                        let folder = was.parent().ok_or(CANCELLED)?;
                        // A successful folder merge may have removed the original parent.
                        std::fs::create_dir_all(long(folder)).map_err(|e| reason(&e))?;
                        let name = Wide::new(was.file_name().ok_or(CANCELLED)?);
                        unsafe { op.MoveItem(&item(now)?, &item(folder)?, name.as_pcwstr(), None) }
                            .map_err(|e| e.message())?;
                    }
                    Ok(())
                })?;
                let made = log.iter().map(|(.., new)| new.clone()).collect();
                let went = log.into_iter().map(|(_, from, new)| (from, new)).collect();
                Ok(Done { made, status, went, ..Done::default() })
            }
            Self::Remove(items) => {
                let flags = FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING;
                let (_, status) = delete(owner, flags, &items)?;
                Ok(Done { status, ..Done::default() })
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
    let list: Vec<(PathBuf, String)> =
        list.into_iter().filter(|(path, name)| needs_rename(path, name)).collect();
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
    let mut status;
    if crossed {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let targets: HashSet<_> = list.iter().map(|x| lower(&target(x))).collect();
        let first: Vec<_> = list
            .iter()
            .map(|(p, _)| {
                loop {
                    let name = format!(
                        "~vocs {} {}",
                        std::process::id(),
                        NEXT.fetch_add(1, Ordering::Relaxed)
                    );
                    let staged = p.with_file_name(&name);
                    if !targets.contains(&lower(&staged)) && !staged.exists() {
                        break (p.clone(), name);
                    }
                }
            })
            .collect();
        let (log, s) = step(&first)?;
        status = s;
        let parked: Vec<(&(PathBuf, String), PathBuf)> =
            list.iter().filter_map(|x| Some((x, find(&log, &x.0)?))).collect();
        // With one of them left where it was, the others would run into it. Then none is renamed.
        let mut there: Vec<(PathBuf, PathBuf)> = Vec::new();
        if parked.len() == list.len() {
            let second: Vec<_> = parked.iter().map(|(x, p)| (p.clone(), x.1.clone())).collect();
            if let Ok((log, s)) = step(&second) {
                status.merge(s);
                there
                    .extend(parked.iter().filter_map(|(x, p)| Some((x.0.clone(), find(&log, p)?))));
            }
        }
        if there.len() != list.len() {
            // First return any committed names to their staging slots. Otherwise a partially
            // completed swap could occupy another item's original name during rollback.
            let journal: Vec<_> = parked
                .into_iter()
                .map(|(x, stage)| {
                    let committed =
                        there.iter().find(|(from, _)| *from == x.0).map(|(_, to)| to.clone());
                    (x.0.clone(), stage, committed)
                })
                .collect();
            rollback_rename(journal)?;
            return Err("The rename stopped. The original names were restored.".into());
        }
        renamed.extend(there);
    } else {
        let (log, s) = step(&list)?;
        status = s;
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
    Ok(Done { completed: made.len(), made, undo, status, went: renamed, ..Done::default() })
}

/// Both paths are in the same folder. Never overwrite a name another writer just took.
fn move_new(from: &Path, to: &Path) -> Result<(), String> {
    let from = Wide::new(long(from));
    let to = Wide::new(long(to));
    unsafe { MoveFileW(from.as_pcwstr(), to.as_pcwstr()) }.map_err(|e| e.message())
}

fn rollback_rename(mut journal: Vec<(PathBuf, PathBuf, Option<PathBuf>)>) -> Result<(), String> {
    let mut failed = Vec::new();
    for (_, stage, committed) in &mut journal {
        if let Some(path) = committed {
            if move_new(path, stage).is_ok() {
                *committed = None;
            } else {
                failed.push(path.clone());
            }
        }
    }
    for (original, stage, committed) in journal {
        if committed.is_none() && move_new(&stage, &original).is_err() {
            failed.push(stage);
        }
    }
    if let Some(path) = failed.first() {
        return Err(format!(
            "Could not restore {} name(s). Check {}.",
            failed.len(),
            path.display()
        ));
    }
    Ok(())
}

fn lower(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Only descend through overlapping directories. A missing child of a merged directory is
/// independently undoable, while an existing folder and anything we could not inspect are not.
fn already_there(items: &[PathBuf], to: &Path) -> HashMap<String, bool> {
    let mut existed = HashMap::new();
    let mut pending: Vec<_> =
        items.iter().filter_map(|p| Some((p.clone(), to.join(p.file_name()?)))).collect();
    while let Some((from, dest)) = pending.pop() {
        let key = lower(&dest);
        match std::fs::symlink_metadata(long(&dest)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                existed.insert(key, false);
            }
            Ok(meta) if meta.is_dir() && !meta.is_symlink() && from != dest => {
                existed.insert(key, true);
                if let Ok(entries) = super::list::read(&from) {
                    pending.extend(
                        entries
                            .into_iter()
                            .filter(|e| !e.link)
                            .map(|e| (e.path(&from), e.path(&dest))),
                    );
                }
            }
            _ => {
                existed.insert(key, true);
            }
        }
    }
    existed
}

fn transferred(
    mut log: Changes,
    status: Status,
    to: &Path,
    before: &HashMap<String, bool>,
    moving: bool,
) -> Done {
    let mut made = Vec::new();
    let mut reversible = Vec::new();
    let mut covered = HashSet::new();
    let mut limited_undo = false;
    let mut went = Vec::new();
    // Shell callbacks can arrive in either order. Record a newly created subtree only once.
    log.sort_by_key(|(_, _, dest)| dest.components().count());
    for (_, from, dest) in log {
        let top = dest.parent() == Some(to);
        if top {
            made.push(dest.clone());
        }
        if moving {
            went.push((from.clone(), dest.clone()));
        }
        if dest.ancestors().any(|p| covered.contains(&lower(p))) {
            continue;
        }
        let key = lower(&dest);
        let new = before.get(&key).map_or(top, |existed| !existed);
        if new {
            covered.insert(key);
            reversible.push((dest, from));
        } else if !dest.is_dir() {
            limited_undo = true;
        }
    }
    limited_undo |= reversible.is_empty() && !made.is_empty();
    let undo = (!reversible.is_empty()).then(|| {
        Undo::new(if moving {
            How::MoveBack(reversible)
        } else {
            How::Remove(reversible.into_iter().map(|(p, _)| p).collect())
        })
    });
    Done { completed: made.len(), made, undo, went, status, limited_undo, ..Done::default() }
}

fn refuse_into_itself(items: &[PathBuf], to: &Path) -> Result<(), String> {
    match items.iter().find(|i| to.starts_with(i)) {
        Some(i) => Err(format!("{} cannot go into itself.", i.display())),
        None => Ok(()),
    }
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
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (staged, file) = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let staged = archive.with_file_name(format!("~vocs-{}-{id}.tmp", std::process::id()));
        match std::fs::File::create_new(long(&staged)) {
            Ok(file) => break (staged, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(reason(&e)),
        }
    };
    // MoveFileW never replaces the destination. Only the staging file belongs to us.
    let result = write_zip(items, folder, file).and_then(|()| move_new(&staged, archive));
    if result.is_err() {
        let _ = std::fs::remove_file(long(&staged));
    }
    result
}

fn write_zip(items: &[PathBuf], folder: &Path, file: std::fs::File) -> Result<(), String> {
    use std::io::Write;
    use zip::write::{SimpleFileOptions, ZipWriter};
    let io = |e: std::io::Error| reason(&e);
    let bad = |e: zip::result::ZipError| e.to_string();
    let mut zip = ZipWriter::new(std::io::BufWriter::new(file));
    let mut waiting: Vec<PathBuf> = items.iter().rev().cloned().collect();
    while let Some(path) = waiting.pop() {
        let name = path.strip_prefix(folder).map_err(|_| "They are in different folders.")?;
        let name = name.to_string_lossy().replace('\\', "/");
        let source_error = |e: std::io::Error| format!("{}: {}", path.display(), reason(&e));
        let e = super::list::one(&long(&path))
            .ok_or_else(|| format!("Cannot read {}", path.display()))?;
        let options = SimpleFileOptions::default()
            .large_file(e.size > 0xF000_0000)
            .last_modified_time(zip_time(e.modified));
        if e.is_folder() {
            zip.add_directory(name, options).map_err(bad)?;
            // A link can lead back up, which would never end.
            let inside = super::list::read(&path).map_err(source_error)?;
            waiting.extend(inside.iter().rev().filter(|i| !i.link).map(|i| i.path(&path)));
        } else {
            zip.start_file(name, options).map_err(bad)?;
            let mut from = std::fs::File::open(long(&path)).map_err(source_error)?;
            std::io::copy(&mut from, &mut zip).map_err(source_error)?;
        }
    }
    let mut writer = zip.finish().map_err(bad)?;
    writer.flush().map_err(io)?;
    writer.get_ref().sync_all().map_err(io)?;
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

/// What did not come out of an archive.
#[derive(Default)]
struct Left {
    links: usize,
    files: usize,
    /// Why the first of the files did not.
    why: Option<String>,
    /// Something that could do harm came out, and does not go away.
    stuck: bool,
}

impl Left {
    fn file(&mut self, name: &str, why: &str) {
        self.files += 1;
        self.why.get_or_insert_with(|| format!("{name}: {why}"));
    }

    /// Nobody misses the links, but the files.
    fn told(self) -> Result<Option<String>, String> {
        let links = match self.links {
            0 => None,
            1 => Some("One link was left out".to_owned()),
            n => Some(format!("{n} links were left out")),
        };
        let Some(why) = self.why else { return Ok(links) };
        let files = match self.files {
            1 => "One file is missing".to_owned(),
            n => format!("{n} files are missing"),
        };
        let links = links.map(|l| l + ". ").unwrap_or_default();
        let hidden = if self.stuck { ". The folder stays hidden" } else { "" };
        Err(format!("{links}{files}. {why}{hidden}"))
    }
}

/// Links are left out. One can lead anywhere, also to a server, where Windows would sign in by
/// itself.
fn unpack(archive: &Path, to: &Path) -> Result<Option<String>, String> {
    let origin = origin::read(archive).filter(|_| origin::is_kept_in(to));
    let origin = origin.as_deref();
    let file = std::fs::File::open(long(archive)).map_err(|e| reason(&e))?;
    if let Ok(mut zip) = zip::ZipArchive::new(std::io::BufReader::new(file)) {
        let all = 0..zip.len();
        if all.clone().any(|i| zip.by_index_raw(i).is_ok_and(|f| f.encrypted())) {
            return Err("It is protected by a password.".into());
        }
        // The archiver of Windows crashes on names with letters outside the code page of this PC,
        // so it only gets what nothing else here can read.
        let known = [CompressionMethod::Stored, CompressionMethod::Deflated];
        let mut other = |i| zip.by_index_raw(i).is_ok_and(|f| !known.contains(&f.compression()));
        if !all.clone().any(&mut other) {
            return unzip(&mut zip, to, origin).told();
        }
    }
    // It knows nothing of marks, and makes every link. So the folder stays out of sight until that
    // is settled, also for what came out before it gave up.
    hide(to, true);
    let mut tar = tar();
    tar.arg("-xf").arg(archive).arg("-C").arg(to);
    let done = finish(tar);
    let left = settle(to, origin);
    // What does not come into sight has to be told in any case.
    if left.stuck {
        return left.told();
    }
    hide(to, false);
    done.and_then(|()| left.told())
}

/// File by file, so that one that does not work leaves the others alone.
fn unzip<R: Read + Seek>(zip: &mut ZipArchive<R>, to: &Path, origin: Option<&[u8]>) -> Left {
    let mut left = Left::default();
    for i in 0..zip.len() {
        match zip.by_index(i) {
            Ok(f) if f.is_symlink() => left.links += 1,
            Ok(mut f) => {
                if let Err(why) = take_out(&mut f, to, origin) {
                    left.file(f.name(), &why);
                }
            }
            Err(e) => left.file(&format!("Number {}", i + 1), &e.to_string()),
        }
    }
    left
}

fn take_out(
    f: &mut ZipFile<'_, impl Read>,
    to: &Path,
    origin: Option<&[u8]>,
) -> Result<(), String> {
    let io = |e: std::io::Error| reason(&e);
    let name = f.enclosed_name().ok_or("It would lead out of the folder.")?;
    let mut path = to.to_owned();
    for part in name.components() {
        match part {
            Component::Normal(part) => path.push(rename::allowed(&part.to_string_lossy())),
            // Never further up than where it began. That was looked at before.
            Component::ParentDir => {
                path.pop();
            }
            _ => {}
        }
    }
    if f.is_dir() {
        return std::fs::create_dir_all(long(&path)).map_err(io);
    }
    let folder = path.parent().unwrap_or(to).to_owned();
    std::fs::create_dir_all(long(&folder)).map_err(io)?;
    let mut file = match std::fs::File::create_new(long(&path)) {
        // Other systems tell `a` and `A` apart.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            path = folder.join(rename::free(&name, false, |n| long(&folder.join(n)).exists()));
            std::fs::File::create_new(long(&path))
        }
        file => file,
    }
    .map_err(io)?;
    // The mark comes before there is anything in it that could be started.
    let marked = origin.map_or(Ok(()), |origin| origin::write(&path, origin));
    marked.and_then(|()| std::io::copy(f, &mut file)).map(drop).map_err(|e| {
        let _ = std::fs::remove_file(long(&path));
        reason(&e)
    })
}

/// What `unzip` does along the way, for something that Windows unpacked.
fn settle(to: &Path, origin: Option<&[u8]>) -> Left {
    let mut left = Left::default();
    let mut waiting = vec![to.to_owned()];
    while let Some(folder) = waiting.pop() {
        let entries = super::list::read(&folder).unwrap_or_else(|e| {
            left.file(&folder.file_name().unwrap_or_default().to_string_lossy(), &reason(&e));
            left.stuck = true;
            Vec::new()
        });
        for e in entries {
            let path = e.path(&folder);
            let long = long(&path);
            if e.link {
                left.links += 1;
                let gone = std::fs::remove_file(&long).or_else(|_| std::fs::remove_dir(&long));
                if gone.is_err() {
                    left.file(&e.name, "This is a link, and it could not be removed");
                    left.stuck = true;
                }
            } else if e.is_folder() {
                waiting.push(path);
            } else if let Some(origin) = origin
                && let Err(why) = origin::add(&path, origin)
            {
                // Better no file than one that Windows starts without a warning.
                left.stuck |= std::fs::remove_file(&long).is_err();
                left.file(&e.name, &reason(&why));
            }
        }
    }
    left
}

fn hide(folder: &Path, on: bool) {
    let name = Wide::new(long(folder));
    unsafe {
        let now = FILE_FLAGS_AND_ATTRIBUTES(GetFileAttributesW(name.as_pcwstr()));
        let then = if on { now | FILE_ATTRIBUTE_HIDDEN } else { now & !FILE_ATTRIBUTE_HIDDEN };
        let _ = SetFileAttributesW(name.as_pcwstr(), then);
    }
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
            assert!(!to.join(r"dir\new.txt").exists());
            assert_eq!(text(&s.path().join(r"dir\new.txt")), "new");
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
    fn interrupted_swap_restores_original_names() {
        let s = Scratch::new("swap-rollback");
        // A has reached B. B is still parked.
        let a = s.path().join("a");
        let b = s.file("b", b"first");
        let x = s.path().join("park-a");
        let y = s.file("park-b", b"second");
        rollback_rename(vec![
            (a.clone(), x.clone(), Some(b.clone())),
            (b.clone(), y.clone(), None),
        ])
        .unwrap();
        assert_eq!((text(&a), text(&b)), ("first".into(), "second".into()));
        assert!(!x.exists() && !y.exists());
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
    fn partial_work_is_reported_as_such() {
        let op = Op::Copy { items: vec!["source".into(); 10], to: "to".into() };
        let done = Done {
            completed: 1,
            status: Status { stopped: true, ..Status::default() },
            ..Done::default()
        };
        let (good, text) = op.told(&done);
        assert!(
            !good && text.contains("Copied 1 item") && text.contains("9 items outstanding"),
            "{text}"
        );
    }

    #[test]
    fn unchanged_names_and_items_already_at_the_destination_are_not_outstanding() {
        let rename = Op::Rename(vec![
            ("apple.txt".into(), "Apple.txt".into()),
            ("berry.txt".into(), "berry.txt".into()),
        ]);
        let moving = Op::Move {
            items: vec!["from/apple.txt".into(), "to/berry.txt".into()],
            to: "to".into(),
        };
        let done = Done { completed: 1, ..Done::default() };
        assert_eq!(rename.told(&done), (true, "Renamed 1 item".into()));
        assert_eq!(moving.told(&done), (true, "Moved 1 item".into()));
        for op in [rename, moving] {
            let (good, text) = op.told(&Done::default());
            assert!(!good && text.contains("1 item outstanding"), "{text}");
        }
    }

    #[test]
    fn mixed_recycle_and_permanent_deletion_explains_what_can_be_restored() {
        let op = Op::Recycle(vec!["one".into(), "two".into()]);
        let done = Done {
            completed: 2,
            limited_undo: true,
            undo: Some(Undo::new(How::Restore(vec![("bin/item".into(), "one".into())]))),
            ..Done::default()
        };
        let (good, text) = op.told(&done);
        assert!(!good && text.contains("Only items in the recycle bin can be restored"), "{text}");
    }

    #[test]
    fn zip_collision_and_missing_input_leave_no_partial_output() {
        let s = Scratch::new("zip-collision");
        let input = s.file("input", b"one");
        let archive = s.file("out.zip", b"sentinel");
        let op = |source| Op::Compress { items: vec![source], archive: archive.clone() };
        assert!(op(input.clone()).run(QUIET).is_err());
        assert_eq!(text(&archive), "sentinel");
        std::fs::remove_file(&archive).unwrap();
        assert!(op(s.path().join("gone")).run(QUIET).unwrap_err().contains("gone"));
        assert_eq!(std::fs::read_dir(s.path()).unwrap().count(), 1);
        let a = op(input.clone());
        let b = op(input);
        let first = std::thread::spawn(move || a.run(QUIET));
        let second = b.run(QUIET);
        assert_ne!(first.join().unwrap().is_ok(), second.is_ok());
        assert_eq!(zip::ZipArchive::new(std::fs::File::open(&archive).unwrap()).unwrap().len(), 1);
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

    /// Unpacks a file, and says how that went and what is there now, with folders first.
    fn unpacked(s: &Scratch, archive: &Path) -> (Result<Done, String>, Vec<String>) {
        let to = s.path().join("out");
        let done = Op::Extract { archive: archive.to_owned(), to: to.clone() }.run(QUIET);
        let mut names = Vec::new();
        let mut waiting = vec![to.clone()];
        while let Some(folder) = waiting.pop() {
            for e in super::super::list::read(&folder).unwrap_or_default() {
                let path = folder.join(&*e.name);
                names.push(path.strip_prefix(&to).unwrap().to_string_lossy().into_owned());
                if e.is_folder() && !e.link {
                    waiting.push(path);
                }
            }
        }
        names.sort();
        (done, names)
    }

    fn zipped(s: &Scratch, fill: impl FnOnce(&mut zip::ZipWriter<std::fs::File>)) -> PathBuf {
        let path = s.path().join("in.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        fill(&mut zip);
        zip.finish().unwrap();
        path
    }

    fn add(zip: &mut zip::ZipWriter<std::fs::File>, name: &str, contents: &[u8]) {
        use std::io::Write;
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(contents).unwrap();
    }

    /// Or Windows would start a program from the internet without a warning.
    #[test]
    fn what_comes_out_of_a_download_is_marked_as_one() {
        let origin = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/a.zip\r\n";
        let mark = |p: &Path| PathBuf::from(format!("{}:Zone.Identifier", p.display()));
        for ending in ["zip", "tar.gz"] {
            let s = Scratch::new("origin");
            let archive = match ending {
                "zip" => zipped(&s, |z| add(z, "dir/tool.exe", b"MZ")),
                _ => {
                    s.file(r"dir\tool.exe", b"MZ");
                    let archive = s.path().join("in.tar.gz");
                    let mut tar = tar();
                    tar.args(["-caf", "in.tar.gz", "dir"]).current_dir(s.path());
                    finish(tar).unwrap();
                    archive
                }
            };
            let tool = s.path().join(r"out\dir\tool.exe");
            unpacked(&s, &archive).0.unwrap();
            assert!(tool.exists() && !mark(&tool).exists(), "made on this PC");
            std::fs::remove_dir_all(s.path().join("out")).unwrap();
            std::fs::write(mark(&archive), origin).unwrap();
            unpacked(&s, &archive).0.unwrap();
            assert_eq!(text(&mark(&tool)), origin, "{ending}");
        }
    }

    /// 192.0.2.1 is set aside for documentation, so nobody ever answers there.
    #[test]
    fn links_are_left_out_and_never_followed() {
        let s = Scratch::new("links");
        let archive = zipped(&s, |z| {
            add(z, "first.txt", b"1");
            let options = zip::write::SimpleFileOptions::default();
            z.add_symlink("link.txt", r"\\192.0.2.1\share\x.txt", options).unwrap();
            add(z, "last.txt", b"2");
        });
        let begin = std::time::Instant::now();
        let (done, names) = unpacked(&s, &archive);
        assert!(begin.elapsed().as_secs() < 5, "asked a server: {:?}", begin.elapsed());
        assert_eq!(names, ["first.txt", "last.txt"]);
        assert_eq!(done.unwrap().note.as_deref(), Some("One link was left out"));
        // Windows' own archiver makes them where it may, which is not everywhere.
        std::fs::remove_dir_all(s.path().join("out")).unwrap();
        let (done, names) = unpacked(&s, &s.file("in.tar", &tar_with_a_link()));
        assert_eq!(names, ["first.txt"]);
        if let Ok(done) = done {
            assert_eq!(done.note.as_deref(), Some("One link was left out"));
        }
        assert!(!is_hidden(&s.path().join("out")), "only while it is not settled");
    }

    fn is_hidden(path: &Path) -> bool {
        use std::os::windows::fs::MetadataExt;
        std::fs::metadata(path).unwrap().file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0
    }

    /// `first.txt`, and `link.txt` that leads to it. Written by hand, as few may make a link.
    fn tar_with_a_link() -> Vec<u8> {
        let part = |name: &str, kind: &str, to: &str, size: usize| {
            let mut head = [0u8; 512];
            let size = format!("{size:011o}");
            for (at, text) in [
                (0, name),
                (100, "0000644"),
                (108, "0000000"),
                (116, "0000000"),
                (124, &size),
                (136, "00000000000"),
                (148, "        "),
                (156, kind),
                (157, to),
                (257, "ustar"),
                (263, "00"),
            ] {
                head[at..at + text.len()].copy_from_slice(text.as_bytes());
            }
            let sum: u32 = head.iter().map(|b| u32::from(*b)).sum();
            head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
            head
        };
        let mut contents = [0u8; 512];
        contents[0] = b'1';
        let link = part("link.txt", "2", "first.txt", 0);
        [&part("first.txt", "0", "", 1)[..], &contents, &link, &[0; 1024]].concat()
    }

    #[test]
    fn names_that_windows_does_not_allow_are_changed() {
        let s = Scratch::new("names");
        let archive = zipped(&s, |z| {
            for name in [
                "a.txt",
                "A.txt",
                "b?.txt",
                "b.txt:Zone.Identifier",
                "nul.txt",
                "end. ",
                "dir?/e.txt",
                "./here.txt",
                "x/../up.txt",
            ] {
                add(z, name, name.as_bytes());
            }
        });
        let (done, names) = unpacked(&s, &archive);
        assert!(done.is_ok(), "{done:?}");
        let expected = [
            "A (2).txt",
            "a.txt",
            "b.txt_Zone.Identifier",
            "b_.txt",
            "dir_",
            r"dir_\e.txt",
            "end._",
            "here.txt",
            "nul_.txt",
            "up.txt",
        ];
        assert_eq!(names, expected);
        assert_eq!(text(&s.path().join(r"out\A (2).txt")), "A.txt");
    }

    #[test]
    fn a_name_that_leads_out_of_the_folder_stops_nothing_else() {
        let s = Scratch::new("outside");
        let archive = zipped(&s, |z| {
            add(z, "first.txt", b"1");
            add(z, "../outside.txt", b"2");
            let options = zip::write::SimpleFileOptions::default();
            z.add_symlink("link.txt", "first.txt", options).unwrap();
            add(z, "last.txt", b"3");
        });
        let (done, names) = unpacked(&s, &archive);
        assert_eq!(names, ["first.txt", "last.txt"]);
        let told = "One link was left out. One file is missing. ../outside.txt: It would lead out of the folder.";
        assert_eq!(done, Err(told.into()));
        assert!(!s.path().join("outside.txt").exists());
    }

    #[test]
    fn a_damaged_file_is_named_and_does_not_come_out() {
        let s = Scratch::new("damaged");
        let archive = zipped(&s, |z| {
            use std::io::Write;
            let options = zip::write::SimpleFileOptions::default();
            let options = options.compression_method(CompressionMethod::Stored);
            z.start_file("bad.txt", options).unwrap();
            z.write_all(b"as it was").unwrap();
            add(z, "good.txt", b"1");
        });
        let mut bytes = std::fs::read(&archive).unwrap();
        let at = memchr::memmem::find(&bytes, b"as it was").unwrap();
        bytes[at] = b'X';
        std::fs::write(&archive, bytes).unwrap();
        let (done, names) = unpacked(&s, &archive);
        assert_eq!(names, ["good.txt"]);
        let told = done.unwrap_err();
        assert!(told.starts_with("One file is missing. bad.txt: "), "{told}");
    }

    /// Packed with bzip2.
    const OTHER: &str = "\
        504b03042e0000000c000000215ca82b48ef3800000015000000090000006f746865722e747874425a683931\
        4159265359004fcbb7000008118040002e69d4a020002299304da029800084012da04db0a7acfe3ae8bb9229\
        c28480027e5db8504b01022e002e0000000c000000215ca82b48ef3800000015000000090000000000000000\
        0000008001000000006f746865722e747874504b05060000000001000100370000005f0000000000";

    #[test]
    fn other_ways_of_packing_work_too() {
        let s = Scratch::new("other");
        let bytes: Vec<u8> = (0..OTHER.len() / 2)
            .map(|i| u8::from_str_radix(&OTHER[i * 2..i * 2 + 2], 16).unwrap())
            .collect();
        let archive = s.file("in.zip", &bytes);
        let (done, names) = unpacked(&s, &archive);
        assert!(done.is_ok(), "{done:?}");
        assert_eq!(names, ["other.txt"]);
        assert_eq!(text(&s.path().join(r"out\other.txt")), "packed in another way");
    }

    #[test]
    fn erases_only_when_asked_to() {
        let s = Scratch::new("erase");
        let a = s.file("a.txt", b"one");
        let done = run(Op::Erase(vec![a.clone()]));
        assert_eq!((a.exists(), done.undo), (false, None));
    }
}
