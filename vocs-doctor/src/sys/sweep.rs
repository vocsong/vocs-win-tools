//! Adds up what is in a folder, and deletes it for good.
//!
//! Some of these folders can be written to by everybody, and an administrator may be the one who
//! cleans them up. So nothing in here goes by paths once a folder is open: every file is opened from
//! the folder it is in, and never through a link. Whatever anyone renames or replaces meanwhile, it
//! cannot lead out of the folder.

use super::{Handle, Wide, from_wide, local, now};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
    FILE_SYNCHRONOUS_IO_NONALERT, NTCREATEFILE_CREATE_OPTIONS, NtCreateFile,
};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_NO_MORE_FILES, ERROR_SHARING_VIOLATION, HANDLE,
    NTSTATUS, STATUS_DELETE_PENDING, STATUS_OBJECT_NAME_NOT_FOUND, STATUS_SHARING_VIOLATION,
    UNICODE_STRING,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
    FILE_DISPOSITION_INFO_EX_FLAGS, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FULL_DIR_INFO, FILE_ID_INFO, FILE_LIST_DIRECTORY,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_STANDARD_INFO, FILE_WRITE_DATA, FileAttributeTagInfo, FileBasicInfo, FileDispositionInfo,
    FileDispositionInfoEx, FileFullDirectoryInfo, FileIdInfo, FileStandardInfo,
    GetFileInformationByHandleEx, GetFinalPathNameByHandleW, OPEN_EXISTING, SYNCHRONIZE,
    SetFileInformationByHandle, VOLUME_NAME_DOS,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::core::{HRESULT, PWSTR};

/// Something that can be cleaned up: what is in a folder, or one file in it. The folder itself
/// always stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub folder: PathBuf,
    /// Only this file.
    pub only: Option<&'static str>,
    /// Only what nobody has touched since then, as a FILETIME, and nobody uses. Everything directly
    /// in the folder counts as one: a program that unpacked itself there needs all of its files.
    pub untouched_since: Option<i64>,
}

impl Part {
    pub fn all(folder: PathBuf) -> Self {
        Self { folder, only: None, untouched_since: None }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measured {
    /// What it takes up on the drive.
    pub bytes: u64,
    /// Something in it is new or in use, and is not counted.
    pub kept: bool,
    /// Windows does not let this user look into it.
    pub hidden: bool,
    /// There is more, but somebody stopped it.
    pub partly: bool,
}

/// Counts up while files are deleted, and takes the word to stop.
#[derive(Debug, Default)]
pub struct Tally {
    pub bytes: AtomicU64,
    pub files: AtomicU64,
    /// Could not be deleted.
    pub left: AtomicU64,
    pub stop: AtomicBool,
    names: Names,
}

impl Tally {
    fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }

    fn failed(&self) {
        self.left.fetch_add(1, Relaxed);
    }
}

/// Files can have several names, and several threads may come across the same file.
#[derive(Debug)]
struct Names {
    /// Files that lost a name here, and between when and when. For Windows that is a change of the
    /// file, so its other names would look new. Any other change of it has another time.
    lost: Mutex<HashMap<u128, (i64, i64)>>,
    /// Whoever wants to open a file so that others cannot, waits for its turn. Else a thread would
    /// take another one for a program that uses the file.
    turns: [Mutex<()>; 64],
}

impl Default for Names {
    fn default() -> Self {
        Self { lost: Mutex::default(), turns: std::array::from_fn(|_| Mutex::default()) }
    }
}

impl Names {
    fn turn(&self, up: HANDLE, name: &[u16]) -> Option<MutexGuard<'_, ()>> {
        // To ask only for this is in nobody's way.
        let file = open_in(up, name, FILE_READ_ATTRIBUTES, SHARE, PLAIN).ok()?;
        let turn = id_of(&file)? % self.turns.len() as u128;
        Some(locked(&self.turns[turn as usize]))
    }
}

struct Found {
    name: Vec<u16>,
    /// One to go into, and not a link to one.
    folder: bool,
    bytes: u64,
    /// When it was made, moved here or written to, whichever was last.
    touched: i64,
}

const SHARE: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);
/// Nobody can move or rename what is open like this. So a folder that is being emptied, and
/// everything on the way to it, stays where it is until that is over.
const PINNED: FILE_SHARE_MODE = FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);
const LOOK: FILE_ACCESS_RIGHTS = FILE_ACCESS_RIGHTS(FILE_LIST_DIRECTORY.0 | FILE_READ_ATTRIBUTES.0);
const PLAIN: NTCREATEFILE_CREATE_OPTIONS = NTCREATEFILE_CREATE_OPTIONS(0);

/// Why a folder was not opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Closed {
    /// It is not there, or not what it seems to be.
    Nothing,
    Refused,
}

/// Opens a folder by its path, if nothing on the way there is a link that leads somewhere else.
fn open_root(path: &Path, share: FILE_SHARE_MODE) -> Result<Handle, Closed> {
    // Asks nobody on the network.
    if !local::path(path) {
        return Err(Closed::Nothing);
    }
    let name = Wide::new(path);
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let access = (LOOK | SYNCHRONIZE).0;
    let opened =
        unsafe { CreateFileW(name.as_pcwstr(), access, share, None, OPEN_EXISTING, flags, None) };
    let folder = Handle(opened.map_err(|e| match e.code() {
        code if code == ERROR_ACCESS_DENIED.to_hresult() => Closed::Refused,
        code if code == ERROR_SHARING_VIOLATION.to_hresult() => Closed::Refused,
        _ => Closed::Nothing,
    })?);
    let mut real = [0u16; 1024];
    let n = unsafe { GetFinalPathNameByHandleW(folder.0, &mut real, VOLUME_NAME_DOS) } as usize;
    let real = if (1..real.len()).contains(&n) { from_wide(&real) } else { String::new() };
    let same = real.strip_prefix(r"\\?\").is_some_and(|real| {
        real.to_lowercase() == path.to_string_lossy().trim_end_matches('\\').to_lowercase()
    });
    if same && !is_link(&folder) { Ok(folder) } else { Err(Closed::Nothing) }
}

/// Opens something by its name in a folder that is open. If it is a link, then the link itself.
fn open_in(
    folder: HANDLE,
    name: &[u16],
    access: FILE_ACCESS_RIGHTS,
    share: FILE_SHARE_MODE,
    options: NTCREATEFILE_CREATE_OPTIONS,
) -> Result<Handle, NTSTATUS> {
    let bytes = u16::try_from(name.len() * 2).map_err(|_| STATUS_OBJECT_NAME_NOT_FOUND)?;
    let text = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: PWSTR(name.as_ptr().cast_mut()),
    };
    let what = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: folder,
        ObjectName: &text,
        ..Default::default()
    };
    let (mut handle, mut state) = (HANDLE::default(), IO_STATUS_BLOCK::default());
    let options = options
        | FILE_OPEN_REPARSE_POINT
        | FILE_OPEN_FOR_BACKUP_INTENT
        | FILE_SYNCHRONOUS_IO_NONALERT;
    // SAFETY: all pointers are to values that live until the call is over. The name is only read.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &what,
            &mut state,
            None,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            share,
            FILE_OPEN,
            options,
            None,
            0,
        )
    };
    if status.is_ok() { Ok(Handle(handle)) } else { Err(status) }
}

/// Only junctions and symbolic links lead elsewhere. Folders of cloud drives are marked too, but
/// what is in them is really there.
fn leads_elsewhere(tag: u32) -> bool {
    matches!(tag, 0xA000_0003 | 0xA000_000C)
}

fn is_link(file: &Handle) -> bool {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    let size = size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32;
    let read = unsafe {
        GetFileInformationByHandleEx(file.0, FileAttributeTagInfo, (&raw mut info).cast(), size)
    };
    read.is_err() || leads_elsewhere(info.ReparseTag)
}

/// What is in an open folder. `None` if that cannot be read to its end.
fn inside(folder: HANDLE) -> Option<Vec<Found>> {
    let mut out = Vec::new();
    // Of u64, as the records in it begin at multiples of eight bytes.
    let mut buffer = vec![0u64; 8 << 10];
    let size = buffer.len() * 8;
    loop {
        let to = buffer.as_mut_ptr().cast();
        let read =
            unsafe { GetFileInformationByHandleEx(folder, FileFullDirectoryInfo, to, size as u32) };
        if let Err(e) = read {
            return (e.code() == ERROR_NO_MORE_FILES.to_hresult()).then_some(out);
        }
        let mut at = 0;
        loop {
            const HEAD: usize = std::mem::offset_of!(FILE_FULL_DIR_INFO, FileName);
            if at + size_of::<FILE_FULL_DIR_INFO>() > size {
                return None;
            }
            // SAFETY: Windows filled the buffer with records like this one, each saying where the
            // next begins. That both the record and its name are inside is made sure of.
            let (info, name) = unsafe {
                let base = buffer.as_ptr().cast::<u8>().add(at);
                let info = &*base.cast::<FILE_FULL_DIR_INFO>();
                let letters = info.FileNameLength as usize / 2;
                if at + HEAD + letters * 2 > size {
                    return None;
                }
                (info, std::slice::from_raw_parts(base.add(HEAD).cast::<u16>(), letters))
            };
            if !matches!(name, [0x2E] | [0x2E, 0x2E]) {
                let is = |a: FILE_FLAGS_AND_ATTRIBUTES| info.FileAttributes & a.0 != 0;
                // For those that lead somewhere, this field says how.
                let link = is(FILE_ATTRIBUTE_REPARSE_POINT) && leads_elsewhere(info.EaSize);
                out.push(Found {
                    name: name.to_vec(),
                    folder: is(FILE_ATTRIBUTE_DIRECTORY) && !link,
                    bytes: info.AllocationSize.max(0) as u64,
                    touched: info.CreationTime.max(info.LastWriteTime).max(info.ChangeTime),
                });
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            at += info.NextEntryOffset as usize;
        }
    }
}

/// Whether a program runs from this file. Windows lets nobody write to it then. Files that are only
/// open need no such question: they cannot be deleted, or their program does not mind.
fn runs(folder: HANDLE, name: &[u16], names: Option<&Names>) -> bool {
    let text = String::from_utf16_lossy(name).to_lowercase();
    let ends = [".exe", ".dll", ".pyd", ".node", ".scr", ".com", ".ocx", ".cpl"];
    if !ends.iter().any(|end| text.ends_with(end)) {
        return false;
    }
    let _turn = names.and_then(|names| names.turn(folder, name));
    let opened = open_in(folder, name, FILE_WRITE_DATA, SHARE, PLAIN);
    opened.err() == Some(STATUS_SHARING_VIOLATION)
}

fn only_lost_a_name(up: HANDLE, f: &Found, since: i64, names: &Names) -> bool {
    if locked(&names.lost).is_empty() {
        return false;
    }
    let file = open_in(up, &f.name, FILE_READ_ATTRIBUTES, SHARE, PLAIN).ok();
    let state = file.as_ref().and_then(State::of);
    file.zip(state).is_some_and(|(file, state)| state.is_old(since, &file, names))
}

fn locked<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Adds up one thing in a folder. `None` if it has to stay, as it is new or in use.
fn look(
    folder: HANDLE,
    it: &Found,
    since: Option<i64>,
    names: Option<&Names>,
    go: &(dyn Fn() -> bool + Sync),
) -> Option<u64> {
    let new = |up: HANDLE, f: &Found, since: i64| {
        f.touched > since && {
            let ours = names.filter(|_| !f.folder);
            !ours.is_some_and(|names| only_lost_a_name(up, f, since, names))
        }
    };
    let stays = |up: HANDLE, f: &Found| {
        since.is_some_and(|since| new(up, f, since) || (!f.folder && runs(up, &f.name, names)))
    };
    if stays(folder, it) {
        return None;
    }
    if !it.folder {
        return Some(it.bytes);
    }
    let mut total = 0;
    // Nobody knows how new it is in a folder that cannot be read. Without a question about its age,
    // there is just nothing to count.
    let unknown = since.is_some();
    // Folders that are open, each with those in it that are still to be looked at.
    let enter = |up: HANDLE, name: &[u16]| open_in(up, name, LOOK, SHARE, FILE_DIRECTORY_FILE).ok();
    let first = enter(folder, &it.name);
    if first.is_none() && unknown {
        return None;
    }
    let mut open: Vec<(Handle, Vec<Found>)> = Vec::new();
    let mut next = first;
    loop {
        if let Some(handle) = next.take()
            && !is_link(&handle)
        {
            let mut folders = Vec::new();
            let found = inside(handle.0);
            if found.is_none() && unknown {
                return None;
            }
            for f in found.unwrap_or_default() {
                if stays(handle.0, &f) {
                    return None;
                }
                if f.folder { folders.push(f) } else { total += f.bytes }
            }
            open.push((handle, folders));
        }
        let (handle, folders) = open.last_mut()?;
        match folders.pop() {
            Some(f) if go() => {
                next = enter(handle.0, &f.name);
                if next.is_none() && unknown {
                    return None;
                }
            }
            _ => {
                open.pop();
            }
        }
        if open.is_empty() {
            return Some(total);
        }
    }
}

/// What there is to clean up in a part, with the folder it is in.
fn things(part: &Part, share: FILE_SHARE_MODE) -> Result<(Handle, Vec<Found>), Closed> {
    let folder = open_root(&part.folder, share)?;
    let mut found = inside(folder.0).ok_or(Closed::Refused)?;
    if let Some(only) = part.only {
        found.retain(|f| !f.folder && String::from_utf16_lossy(&f.name).eq_ignore_ascii_case(only));
    }
    Ok((folder, found))
}

/// How many threads share this many things. A temporary folder can hold a million files, and
/// opening each takes its time.
fn hands(things: usize) -> usize {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2));
    threads.min(8).min(things)
}

/// Only looks. `go` says whether to go on, and `so_far` goes up meanwhile.
pub fn measure(parts: &[Part], go: &(dyn Fn() -> bool + Sync), so_far: &AtomicU64) -> Measured {
    let mut out = Measured::default();
    let (bytes, kept) = (AtomicU64::new(0), AtomicBool::new(false));
    for part in parts {
        let (folder, found) = match things(part, SHARE) {
            Ok(it) => it,
            Err(Closed::Refused) => {
                out.hidden = true;
                continue;
            }
            Err(Closed::Nothing) => continue,
        };
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..hands(found.len()) {
                scope.spawn(|| {
                    // All of it, as only the wrapper may go to another thread.
                    let folder = &folder;
                    while go()
                        && let Some(f) = found.get(next.fetch_add(1, Relaxed))
                    {
                        match look(folder.0, f, part.untouched_since, None, go) {
                            Some(n) => {
                                bytes.fetch_add(n, Relaxed);
                                so_far.fetch_add(n, Relaxed);
                            }
                            None => kept.store(true, Relaxed),
                        }
                    }
                });
            }
        });
    }
    (out.bytes, out.kept) = (bytes.into_inner(), kept.into_inner());
    out.partly = !go();
    out
}

/// What `measure` leaves out of a part, as it is new or in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Staying {
    pub bytes: u64,
    /// The largest thing in it, and how large that is.
    pub largest: (String, u64),
}

/// Adds up what stays. This takes longer than `measure`, which can leave a folder at the first new
/// file. Nothing if somebody stopped it, or nobody can look into it.
pub fn staying(part: &Part, go: &(dyn Fn() -> bool + Sync)) -> Option<Staying> {
    let (folder, found) = things(part, SHARE).ok()?;
    let (next, out) = (AtomicUsize::new(0), Mutex::new(Staying::default()));
    std::thread::scope(|scope| {
        for _ in 0..hands(found.len()) {
            scope.spawn(|| {
                let folder = &folder;
                while go()
                    && let Some(f) = found.get(next.fetch_add(1, Relaxed))
                {
                    if look(folder.0, f, part.untouched_since, None, go).is_some() {
                        continue;
                    }
                    let bytes = look(folder.0, f, None, None, go).unwrap_or(0);
                    let mut out = locked(&out);
                    out.bytes += bytes;
                    if bytes > out.largest.1 {
                        out.largest = (String::from_utf16_lossy(&f.name), bytes);
                    }
                }
            });
        }
    });
    go().then(|| out.into_inner().unwrap_or_else(PoisonError::into_inner))
}

/// Deletes for good. Blocks until it is done. `watch` is called several times a second meanwhile.
pub fn sweep(parts: &[Part], tally: &Tally, mut watch: impl FnMut()) {
    for part in parts {
        let (folder, found) = match things(part, PINNED) {
            Ok(it) => it,
            Err(Closed::Refused) => {
                tally.failed();
                continue;
            }
            Err(Closed::Nothing) => continue,
        };
        // All of it, as only the wrapper may go to another thread.
        let folder = &folder;
        let going = || !tally.stopped();
        together(found.len(), &mut watch, &|n| {
            // What was old when somebody looked may be in use by now.
            let (f, since) = (&found[n], part.untouched_since);
            let old = || look(folder.0, f, since, Some(&tally.names), &going).is_some();
            if going() && (since.is_none() || old()) && going() {
                remove(folder.0, f, since, tally);
            }
        });
    }
}

/// Does something for every number below `count`, on several threads.
fn together(count: usize, watch: &mut impl FnMut(), work: &(dyn Fn(usize) + Sync)) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let one = || {
            loop {
                let n = next.fetch_add(1, Relaxed);
                if n >= count {
                    return;
                }
                work(n);
            }
        };
        let workers: Vec<_> = (0..hands(count)).map(|_| scope.spawn(one)).collect();
        while !workers.iter().all(|w| w.is_finished()) {
            std::thread::sleep(Duration::from_millis(20));
            watch();
        }
    });
}

/// A folder that is being emptied, to be deleted once nothing is left in it.
struct Level {
    folder: Handle,
    rest: std::vec::IntoIter<Found>,
    /// Something in it stays, and so must the folder.
    stays: bool,
}

/// Deletes one thing and everything in it. Calls itself for no level, or very deep folders would use
/// up the stack. What has changed after `since` stays, as it may have come only now.
fn remove(up: HANDLE, it: &Found, since: Option<i64>, tally: &Tally) {
    let mut levels: Vec<Level> = Vec::new();
    if !it.folder {
        remove_file(up, it, since, tally);
        return;
    }
    match open_level(up, it, since) {
        Ok(Some(level)) => levels.push(level),
        Ok(None) => {}
        Err(()) => tally.failed(),
    }
    while let Some(level) = levels.last_mut() {
        if tally.stopped() {
            return;
        }
        match level.rest.next() {
            Some(f) if f.folder => match open_level(level.folder.0, &f, since) {
                Ok(Some(next)) => levels.push(next),
                Ok(None) => {}
                Err(()) => {
                    tally.failed();
                    level.stays = true;
                }
            },
            Some(f) => level.stays |= !remove_file(level.folder.0, &f, since, tally),
            None => {
                let Some(done) = levels.pop() else { return };
                let gone = !done.stays && dispose_folder(&done.folder);
                if !gone && !done.stays {
                    tally.failed();
                }
                if let Some(above) = levels.last_mut() {
                    above.stays |= !gone;
                }
            }
        }
    }
}

fn open_level(up: HANDLE, f: &Found, since: Option<i64>) -> Result<Option<Level>, ()> {
    match open_in(up, &f.name, LOOK | DELETE, PINNED, FILE_DIRECTORY_FILE) {
        // Has become a link since it was listed. Then it is not gone into.
        Ok(folder) if is_link(&folder) => Err(()),
        // Something came into it or left it just now. Then all that is in it stays.
        Ok(folder) if since.is_some_and(|since| !is_quiet(&folder, since)) => Err(()),
        Ok(folder) => {
            let rest = inside(folder.0).ok_or(())?.into_iter();
            Ok(Some(Level { folder, rest, stays: false }))
        }
        Err(status) if is_gone(status) => Ok(None),
        Err(_) => Err(()),
    }
}

fn is_gone(status: NTSTATUS) -> bool {
    status == STATUS_OBJECT_NAME_NOT_FOUND || status == STATUS_DELETE_PENDING
}

#[derive(Clone, Copy)]
struct State {
    names: u32,
    /// Or made, if that was later.
    written: i64,
    /// Also moved, renamed and the like.
    changed: i64,
}

impl State {
    fn of(file: &Handle) -> Option<Self> {
        let (mut times, mut more) = (FILE_BASIC_INFO::default(), FILE_STANDARD_INFO::default());
        // SAFETY: both are of the kind that is asked for, and as large as is said.
        unsafe {
            let size = size_of::<FILE_BASIC_INFO>() as u32;
            GetFileInformationByHandleEx(file.0, FileBasicInfo, (&raw mut times).cast(), size)
                .ok()?;
            let size = size_of::<FILE_STANDARD_INFO>() as u32;
            GetFileInformationByHandleEx(file.0, FileStandardInfo, (&raw mut more).cast(), size)
                .ok()?;
        }
        let written = times.CreationTime.max(times.LastWriteTime);
        Some(Self { names: more.NumberOfLinks, written, changed: times.ChangeTime })
    }

    fn is_old(self, since: i64, file: &Handle, names: &Names) -> bool {
        let by_us = || {
            let when = id_of(file).and_then(|id| locked(&names.lost).get(&id).copied());
            when.is_some_and(|(from, to)| (from..=to).contains(&self.changed))
        };
        self.written <= since && (self.changed <= since || by_us())
    }
}

fn is_quiet(folder: &Handle, since: i64) -> bool {
    State::of(folder).is_some_and(|s| s.written.max(s.changed) <= since)
}

/// The same for every name of a file.
fn id_of(file: &Handle) -> Option<u128> {
    let mut info = FILE_ID_INFO::default();
    let size = size_of::<FILE_ID_INFO>() as u32;
    unsafe { GetFileInformationByHandleEx(file.0, FileIdInfo, (&raw mut info).cast(), size) }
        .ok()?;
    Some(u128::from_le_bytes(info.FileId.Identifier))
}

/// Says whether it is gone.
fn remove_file(up: HANDLE, f: &Found, since: Option<i64>, tally: &Tally) -> bool {
    let _turn = tally.names.turn(up, &f.name);
    // If its age matters, nobody can write to it between the question and its end.
    let share = if since.is_some() { FILE_SHARE_READ } else { SHARE };
    let gone = match open_in(up, &f.name, DELETE | FILE_READ_ATTRIBUTES, share, PLAIN) {
        Ok(file) => remove_open(f, file, since, tally).is_some(),
        // Somebody else was faster.
        Err(status) => is_gone(status),
    };
    if !gone {
        tally.failed();
    }
    gone
}

fn remove_open(f: &Found, file: Handle, since: Option<i64>, tally: &Tally) -> Option<()> {
    let state = State::of(&file)?;
    if since.is_some_and(|since| !state.is_old(since, &file, &tally.names)) {
        return None;
    }
    let id = if state.names > 1 { id_of(&file) } else { None };
    // The clock of the drive may be a tick behind.
    const TICK: i64 = 160_000;
    let from = now() - TICK;
    dispose(&file).ok()?;
    // Only now is it gone.
    drop(file);
    tally.files.fetch_add(1, Relaxed);
    // With another name left, it still takes up its room.
    if state.names <= 1 {
        tally.bytes.fetch_add(f.bytes, Relaxed);
    }
    if let Some(id) = id {
        locked(&tally.names.lost).insert(id, (from, now()));
    }
    Some(())
}

fn dispose_folder(folder: &Handle) -> bool {
    // A virus scanner may still have a file open that is already deleted.
    for wait in [0, 5, 20, 80, 200] {
        std::thread::sleep(Duration::from_millis(wait));
        match dispose(folder) {
            Ok(()) => return true,
            Err(e) if e == ERROR_DIR_NOT_EMPTY.to_hresult() => {}
            Err(_) => return false,
        }
    }
    false
}

fn dispose(file: &Handle) -> Result<(), HRESULT> {
    let new = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
            FILE_DISPOSITION_FLAG_DELETE.0
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
        ),
    };
    let size = size_of::<FILE_DISPOSITION_INFO_EX>() as u32;
    let set = unsafe {
        SetFileInformationByHandle(file.0, FileDispositionInfoEx, (&raw const new).cast(), size)
    };
    match set {
        Ok(()) => return Ok(()),
        Err(e) if e.code() == ERROR_DIR_NOT_EMPTY.to_hresult() => return Err(e.code()),
        // Drives that are not NTFS only know the old way.
        Err(_) => {}
    }
    let old = FILE_DISPOSITION_INFO { DeleteFile: true };
    let size = size_of::<FILE_DISPOSITION_INFO>() as u32;
    unsafe {
        SetFileInformationByHandle(file.0, FileDispositionInfo, (&raw const old).cast(), size)
    }
    .map_err(|e| e.code())
}

#[cfg(test)]
pub mod testing {
    use super::*;

    /// A folder for one test, gone again afterwards. No test ever cleans up a real one.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
            let base = PathBuf::from(base.to_string_lossy().trim_start_matches(r"\\?\"));
            let folder = base.join(format!("vdr-sweep-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        /// Large enough to take up room of its own on the drive.
        pub fn file(&self, name: &str, kb: usize) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, vec![7u8; kb << 10]).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Scratch;
    use super::*;
    use crate::sys::{DAY, windows_folder};
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::{Command, Stdio};

    const GO: &(dyn Fn() -> bool + Sync) = &|| true;

    fn all(s: &Scratch) -> [Part; 1] {
        [Part::all(s.0.join("in"))]
    }

    fn quiet(s: &Scratch, since: i64) -> [Part; 1] {
        [Part { untouched_since: Some(since), ..Part::all(s.0.join("in")) }]
    }

    /// What was counted meanwhile has to be the same in the end.
    fn measured(parts: &[Part], go: &(dyn Fn() -> bool + Sync)) -> Measured {
        let so_far = AtomicU64::new(0);
        let m = measure(parts, go, &so_far);
        assert_eq!(so_far.into_inner(), m.bytes);
        m
    }

    fn swept(parts: &[Part]) -> (u64, u64, u64) {
        let tally = Tally::default();
        sweep(parts, &tally, || {});
        let read = |n: &AtomicU64| n.load(Relaxed);
        (read(&tally.files), read(&tally.bytes), read(&tally.left))
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn junction(link: &Path, to: &Path) {
        let made = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(to).output();
        assert!(made.unwrap().status.success());
    }

    #[test]
    fn what_was_measured_is_what_goes_and_the_folder_stays() {
        let s = Scratch::new("all");
        s.file(r"in\a.bin", 64);
        s.file(r"in\deep\er\ü 漢字.bin", 128);
        let locked = s.file(r"in\deep\locked.bin", 64);
        let mut rights = std::fs::metadata(&locked).unwrap().permissions();
        rights.set_readonly(true);
        std::fs::set_permissions(&locked, rights).unwrap();
        s.file("beside.bin", 64);
        let m = measured(&all(&s), GO);
        assert_eq!(m, Measured { bytes: 256 << 10, ..Measured::default() });
        assert_eq!(swept(&all(&s)), (3, 256 << 10, 0));
        assert!(names(&s.0.join("in")).is_empty());
        assert_eq!(names(&s.0), ["beside.bin", "in"]);
    }

    #[test]
    fn what_comes_while_it_is_removed_stays() {
        let s = Scratch::new("late");
        s.file(r"in\old\a.bin", 64);
        s.file(r"in\old\deep\b.bin", 64);
        std::thread::sleep(Duration::from_millis(50));
        let since = now();
        std::thread::sleep(Duration::from_millis(50));
        let part = &quiet(&s, since)[0];
        let (folder, found) = things(part, PINNED).unwrap();
        assert!(look(folder.0, &found[0], Some(since), None, GO).is_some(), "all of it is old");
        // Somebody saves something there, just before it goes.
        s.file(r"in\old\new.bin", 64);
        s.file(r"in\old\new\c.bin", 64);
        let tally = Tally::default();
        remove(folder.0, &found[0], Some(since), &tally);
        assert_eq!(names(&s.0.join(r"in\old")), ["a.bin", "deep", "new", "new.bin"]);
        assert_eq!((tally.files.into_inner(), tally.left.into_inner()), (0, 1));
    }

    #[test]
    fn a_file_that_is_written_to_until_the_end_stays() {
        let s = Scratch::new("written");
        let path = s.file(r"in\a.log", 64);
        std::thread::sleep(Duration::from_millis(50));
        let since = now();
        std::thread::sleep(Duration::from_millis(50));
        let (folder, found) = things(&quiet(&s, since)[0], PINNED).unwrap();
        let tally = Tally::default();
        // Its program would not mind that it goes, but still writes.
        let open = std::fs::OpenOptions::new().append(true).share_mode(7).open(&path).unwrap();
        assert!(!remove_file(folder.0, &found[0], Some(since), &tally));
        drop(open);
        // Now it is closed, but what is in it is new.
        std::fs::write(&path, b"news").unwrap();
        assert!(!remove_file(folder.0, &found[0], Some(since), &tally));
        assert_eq!((std::fs::read(&path).unwrap(), tally.left.into_inner()), (b"news".into(), 2));
    }

    #[test]
    fn a_folder_cannot_be_moved_away_while_it_is_emptied() {
        let s = Scratch::new("pinned");
        s.file(r"in\work\deep\a.bin", 4);
        let (root, found) = things(&all(&s)[0], PINNED).unwrap();
        let level = open_level(root.0, &found[0], None).unwrap().unwrap();
        let (from, to) = (s.0.join(r"in\work"), s.0.join("mine"));
        assert!(std::fs::rename(&from, &to).is_err());
        assert!(std::fs::rename(s.0.join("in"), s.0.join("else")).is_err());
        drop((level, root));
        std::fs::rename(&from, &to).unwrap();
    }

    #[test]
    fn files_with_several_names_all_go_and_count_once() {
        let s = Scratch::new("names");
        // Of a kind that is also asked whether it runs.
        let first = s.file(r"in\one\a.dll", 64);
        // Many, so that several threads want them at once.
        for unit in 0..40 {
            let unit = s.0.join("in").join(unit.to_string());
            std::fs::create_dir(&unit).unwrap();
            std::fs::hard_link(&first, unit.join("a.dll")).unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
        let since = now();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(swept(&quiet(&s, since)), (41, 64 << 10, 0));
        assert!(names(&s.0.join("in")).is_empty());
        // One that is also needed elsewhere gives no room.
        let kept = s.file("kept.bin", 64);
        std::fs::hard_link(&kept, s.0.join(r"in\b.bin")).unwrap();
        assert_eq!(swept(&all(&s)), (1, 0, 0));
        assert!(kept.exists());
    }

    #[test]
    fn one_file_alone() {
        let s = Scratch::new("one");
        s.file(r"in\MEMORY.DMP", 64);
        s.file(r"in\other.dll", 64);
        let part = [Part { only: Some("memory.dmp"), ..Part::all(s.0.join("in")) }];
        assert_eq!(measured(&part, GO).bytes, 64 << 10);
        assert_eq!(swept(&part).0, 1);
        assert_eq!(names(&s.0.join("in")), ["other.dll"]);
    }

    #[test]
    fn links_are_cut_but_never_followed() {
        let s = Scratch::new("link");
        let precious = s.file(r"home\precious.bin", 64);
        s.file(r"in\sub\a.bin", 64);
        junction(&s.0.join(r"in\link"), &s.0.join("home"));
        junction(&s.0.join(r"in\sub\link"), &s.0.join("home"));
        assert_eq!(measured(&all(&s), GO).bytes, 64 << 10, "what a link leads to does not count");
        assert_eq!(swept(&all(&s)).2, 0);
        assert!(names(&s.0.join("in")).is_empty() && precious.exists());
    }

    #[test]
    fn a_folder_that_is_reached_through_a_link_is_left_alone() {
        let s = Scratch::new("fake");
        let precious = s.file(r"home\in\precious.bin", 64);
        junction(&s.0.join("in"), &s.0.join(r"home\in"));
        junction(&s.0.join("above"), &s.0.join("home"));
        for folder in [s.0.join("in"), s.0.join(r"above\in")] {
            let part = [Part::all(folder)];
            assert_eq!(measured(&part, GO), Measured::default());
            assert_eq!(swept(&part), (0, 0, 0));
        }
        assert!(precious.exists());
        assert_eq!(swept(&[Part::all(s.0.join("none"))]), (0, 0, 0));
        assert_eq!(swept(&[Part::all(PathBuf::from("relative"))]), (0, 0, 0));
    }

    /// As someone would do who wants an administrator to delete the files of others: a folder is
    /// replaced by a link after it was listed.
    #[test]
    fn a_folder_that_becomes_a_link_leads_nowhere() {
        let s = Scratch::new("swap");
        let precious = s.file(r"home\same.bin", 64);
        s.file(r"in\sub\same.bin", 64);
        let (folder, found) = things(&all(&s)[0], PINNED).unwrap();
        std::fs::rename(s.0.join(r"in\sub"), s.0.join("aside")).unwrap();
        junction(&s.0.join(r"in\sub"), &s.0.join("home"));
        let tally = Tally::default();
        assert!(found[0].folder, "it was a folder when it was listed");
        remove(folder.0, &found[0], None, &tally);
        assert_eq!((tally.files.load(Relaxed), tally.left.load(Relaxed)), (0, 1));
        assert!(precious.exists());
    }

    #[test]
    fn what_is_open_stays_with_its_folder() {
        let s = Scratch::new("busy");
        let busy = s.file(r"in\sub\busy.bin", 64);
        s.file(r"in\sub\free.bin", 64);
        s.file(r"in\other\free.bin", 64);
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&busy).unwrap();
        assert_eq!(swept(&all(&s)), (2, 128 << 10, 1));
        drop(held);
        assert_eq!(names(&s.0.join("in")), ["sub"]);
        assert_eq!(names(&s.0.join(r"in\sub")), ["busy.bin"]);
    }

    #[test]
    fn something_new_keeps_all_that_belongs_to_it() {
        let s = Scratch::new("new");
        s.file(r"in\old\a.bin", 64);
        s.file(r"in\mixed\a.bin", 64);
        std::thread::sleep(Duration::from_millis(50));
        let since = now();
        std::thread::sleep(Duration::from_millis(50));
        let late = s.file(r"in\mixed\deep\late.bin", 64);
        // Its own dates can say anything, as after unpacking an archive.
        let old = std::time::SystemTime::now() - Duration::from_secs(900 * 86_400);
        let times = std::fs::FileTimes::new().set_modified(old);
        std::fs::File::options().write(true).open(&late).unwrap().set_times(times).unwrap();
        let m = measured(&quiet(&s, since), GO);
        assert_eq!((m.bytes, m.kept), (64 << 10, true));
        let rest = Staying { bytes: 128 << 10, largest: ("mixed".into(), 128 << 10) };
        assert_eq!(staying(&quiet(&s, since)[0], GO), Some(rest), "says what it leaves");
        assert_eq!(staying(&quiet(&s, since)[0], &|| false), None);
        assert_eq!(swept(&quiet(&s, since)), (1, 64 << 10, 0));
        assert_eq!(names(&s.0.join("in")), ["mixed"]);
        assert_eq!(names(&s.0.join(r"in\mixed")), ["a.bin", "deep"]);
        assert_eq!(measured(&quiet(&s, now() - 7 * DAY), GO).bytes, 0, "all of it is from today");
    }

    #[test]
    fn a_program_that_runs_keeps_all_of_its_files() {
        let s = Scratch::new("runs");
        s.file(r"in\app\data\needed.bin", 64);
        s.file(r"in\gone\a.bin", 64);
        let exe = s.0.join(r"in\app\tool.exe");
        std::fs::copy(format!(r"{}\System32\cmd.exe", windows_folder()), &exe).unwrap();
        let mut child = Command::new(&exe)
            .args(["/d", "/k"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let since = now();
        let (m, gone) = (measured(&quiet(&s, since), GO), swept(&quiet(&s, since)));
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!((m.bytes, m.kept), (64 << 10, true));
        assert_eq!(gone, (1, 64 << 10, 0));
        assert_eq!(names(&s.0.join(r"in\app")), ["data", "tool.exe"]);
    }

    #[test]
    fn stops_when_told_to() {
        let s = Scratch::new("stop");
        for i in 0..40 {
            s.file(&format!(r"in\{i}\a.bin"), 4);
        }
        let tally = Tally::default();
        tally.stop.store(true, Relaxed);
        sweep(&all(&s), &tally, || {});
        assert_eq!((names(&s.0.join("in")).len(), tally.left.load(Relaxed)), (40, 0));
        assert!(measured(&all(&s), &|| false).partly);
    }

    #[test]
    fn very_deep_folders_do_not_use_up_the_stack() {
        let s = Scratch::new("deep");
        let start = PathBuf::from(format!(r"\\?\{}", s.0.join("in").display()));
        let bottom = (0..400).fold(start, |p, _| p.join("d"));
        std::fs::create_dir_all(&bottom).unwrap();
        std::fs::write(bottom.join("f"), vec![1u8; 64 << 10]).unwrap();
        let parts = all(&s);
        std::thread::scope(|scope| {
            let small = std::thread::Builder::new().stack_size(128 << 10);
            let run = small.spawn_scoped(scope, || (measured(&parts, GO).bytes, swept(&parts).0));
            assert_eq!(run.unwrap().join().unwrap(), (64 << 10, 1));
        });
        assert!(names(&s.0.join("in")).is_empty());
    }
}
