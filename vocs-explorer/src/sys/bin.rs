//! The recycle bin. Windows empties it one file after the other. Here many threads share the work.
//!
//! As this deletes for good, nothing in here goes by paths once it is inside of a bin. Every file is
//! opened from the folder it is in, which is open already, and never through a link. So whatever
//! anyone renames or replaces meanwhile, it cannot lead out of the bin.

use super::ops::{Mark, mark, mark_of};
use super::{Handle, Wide, long};
use crate::model::walk::{Cancel, POOL};
use rayon::{Scope, ThreadPool};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use windows::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
    FILE_SYNCHRONOUS_IO_NONALERT, NTCREATEFILE_CREATE_OPTIONS, NtCreateFile,
};
use windows::Win32::Foundation::{
    ERROR_DIR_NOT_EMPTY, HANDLE, HLOCAL, LocalFree, STATUS_DELETE_PENDING,
    STATUS_OBJECT_NAME_NOT_FOUND, UNICODE_STRING,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, DELETE, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO,
    FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX,
    FILE_DISPOSITION_INFO_EX_FLAGS, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FULL_DIR_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES,
    FileBasicInfo, FileDispositionInfo, FileDispositionInfoEx, FileFullDirectoryInfo,
    GetDriveTypeW, GetFileInformationByHandleEx, GetLogicalDrives, OPEN_EXISTING, SYNCHRONIZE,
    SetFileInformationByHandle,
};
use windows::Win32::System::IO::IO_STATUS_BLOCK;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{SHCNE_UPDATEDIR, SHCNF_PATHW, SHChangeNotify};
use windows::core::PWSTR;

/// What this user threw away on one drive. Only `all` makes one of these outside of tests, so
/// nothing else can ever be emptied by mistake.
#[derive(Clone, Debug, PartialEq)]
pub struct Bin {
    folder: PathBuf,
}

/// The bins of this user that Windows shows as the recycle bin. Not those of others, and not what
/// may be left on sticks and cards, where Windows deletes for good and shows no bin.
pub fn all() -> Vec<Bin> {
    const FIXED: u32 = 3;
    let Some(user) = user() else { return Vec::new() };
    let mask = unsafe { GetLogicalDrives() };
    let folders = (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{}:\\", char::from(b'A' + i)))
        .filter(|root| unsafe { GetDriveTypeW(Wide::new(root).as_pcwstr()) } == FIXED)
        .map(|root| Path::new(&root).join("$Recycle.Bin").join(&user));
    different(folders.collect())
}

/// One drive can have two letters.
fn different(folders: Vec<PathBuf>) -> Vec<Bin> {
    let mut seen: Vec<Mark> = Vec::new();
    let mut out = Vec::new();
    for folder in folders.into_iter().filter(|f| is_plain(f)) {
        match mark(&folder) {
            Some(m) if !seen.contains(&m) => {
                seen.push(m);
                out.push(Bin { folder });
            }
            _ => {}
        }
    }
    out
}

/// A folder, and not a link that leads somewhere else.
fn is_plain(folder: &Path) -> bool {
    let plain = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_dir() && !m.is_symlink());
    plain(folder) && folder.parent().is_some_and(plain)
}

/// The name Windows has for whoever runs this, such as `S-1-5-21-…`.
fn user() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let token = Handle(token);
        let mut buffer = [0u64; 32];
        let size = size_of_val(&buffer) as u32;
        let to = Some(buffer.as_mut_ptr().cast());
        GetTokenInformation(token.0, TokenUser, to, size, &mut 0).ok()?;
        let who = &*buffer.as_ptr().cast::<TOKEN_USER>();
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(who.User.Sid, &mut text).ok()?;
        let name = text.to_string().ok();
        LocalFree(Some(HLOCAL(text.0.cast())));
        name.filter(|n| n.starts_with("S-1-"))
    }
}

/// Counts up while someone watches.
#[derive(Debug, Default)]
pub struct Tally {
    pub files: AtomicU64,
    pub size: AtomicU64,
    /// Could not be deleted.
    pub left: AtomicU64,
    pub done: AtomicBool,
    pub cancel: Cancel,
}

impl Tally {
    fn add(&self, size: u64) {
        self.files.fetch_add(1, Relaxed);
        self.size.fetch_add(size, Relaxed);
    }

    pub fn now(&self) -> (u64, u64) {
        (self.files.load(Relaxed), self.size.load(Relaxed))
    }

    pub fn is_done(&self) -> bool {
        self.done.load(Acquire)
    }
}

/// Exactly what was in the bins when they were counted. Only this is ever deleted, whatever else is
/// thrown away until someone has answered.
#[derive(Debug, Default)]
pub struct Contents {
    bins: Vec<(Bin, Vec<Thrown>)>,
}

/// `$R…` is what was thrown away, `$I…` remembers where it was.
#[derive(Clone, Debug)]
struct Thrown {
    it: Vec<u16>,
    note: Vec<u16>,
    mark: Mark,
}

struct Found {
    name: Vec<u16>,
    folder: bool,
    size: u64,
}

const SHARE: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);
/// While this is open, nobody can move or rename the thing, so nobody can put it back half deleted.
const HOLD: FILE_SHARE_MODE = FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0);

fn open_bin(bin: &Bin) -> Option<Handle> {
    if !is_plain(&bin.folder) {
        return None;
    }
    let name = Wide::new(long(&bin.folder));
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let access = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
    let opened =
        unsafe { CreateFileW(name.as_pcwstr(), access.0, SHARE, None, OPEN_EXISTING, flags, None) };
    let folder = Handle(opened.ok()?);
    let info = basics(&folder)?;
    let link = info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0;
    (!link).then_some(folder)
}

/// Opens something by its name in a folder that is open. If it is a link, then the link itself.
/// `Ok(None)` if it is not there any more.
fn open_in(
    folder: HANDLE,
    name: &[u16],
    access: FILE_ACCESS_RIGHTS,
    share: FILE_SHARE_MODE,
    options: NTCREATEFILE_CREATE_OPTIONS,
) -> Result<Option<Handle>, ()> {
    let bytes = u16::try_from(name.len() * 2).map_err(|_| ())?;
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
    match status {
        s if s.is_ok() => Ok(Some(Handle(handle))),
        STATUS_OBJECT_NAME_NOT_FOUND | STATUS_DELETE_PENDING => Ok(None),
        _ => Err(()),
    }
}

fn basics(file: &Handle) -> Option<FILE_BASIC_INFO> {
    let mut info = FILE_BASIC_INFO::default();
    let size = size_of::<FILE_BASIC_INFO>() as u32;
    unsafe {
        GetFileInformationByHandleEx(file.0, FileBasicInfo, (&raw mut info).cast(), size).ok()?;
    }
    Some(info)
}

/// What is in an open folder. `None` if that cannot be read to its end.
fn inside(folder: HANDLE) -> Option<Vec<Found>> {
    use windows::Win32::Foundation::ERROR_NO_MORE_FILES;
    const JUNCTION: u32 = 0xA000_0003;
    const SYMLINK: u32 = 0xA000_000C;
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
                let link =
                    is(FILE_ATTRIBUTE_REPARSE_POINT) && matches!(info.EaSize, JUNCTION | SYMLINK);
                out.push(Found {
                    name: name.to_vec(),
                    folder: is(FILE_ATTRIBUTE_DIRECTORY) && !link,
                    size: info.EndOfFile.max(0) as u64,
                });
            }
            if info.NextEntryOffset == 0 {
                break;
            }
            at += info.NextEntryOffset as usize;
        }
    }
}

/// Counts what is in there, and remembers it. Folders do not count, only the files in them.
pub fn count(bins: Vec<Bin>, tally: &Tally) -> Contents {
    let work = Work { pool: &POOL, tally, delete: false, old_way: false };
    let mut contents = Contents::default();
    for bin in bins {
        let Some(folder) = open_bin(&bin) else { continue };
        let Some(thrown) = thrown(folder.0) else {
            work.failed();
            continue;
        };
        work.all(folder, &thrown);
        contents.bins.push((bin, thrown));
    }
    tally.done.store(true, Release);
    contents
}

/// Everything that has a note. What has none is just being thrown away, or is not from Windows.
fn thrown(folder: HANDLE) -> Option<Vec<Thrown>> {
    let kind = |name: &[u16]| {
        let text = String::from_utf16_lossy(name).to_lowercase();
        let rest = text.get(2..)?.to_owned();
        Some((text.starts_with("$r"), text.starts_with("$i"), rest))
    };
    let all = inside(folder)?;
    let mut notes: HashMap<String, Vec<u16>> = all
        .iter()
        .filter_map(|f| kind(&f.name).filter(|k| k.1).map(|k| (k.2, f.name.clone())))
        .collect();
    let found = all
        .into_iter()
        .filter_map(|f| {
            let note = notes.remove(&kind(&f.name).filter(|k| k.0)?.2)?;
            let none = NTCREATEFILE_CREATE_OPTIONS(0);
            let opened = open_in(folder, &f.name, FILE_READ_ATTRIBUTES, SHARE, none).ok()??;
            Some(Thrown { mark: mark_of(opened.0)?, it: f.name, note })
        })
        .collect();
    Some(found)
}

/// Apart from those that search, or searching would have to wait until the bin is empty.
static EMPTIERS: LazyLock<ThreadPool> = LazyLock::new(|| {
    let threads = std::thread::available_parallelism().map_or(8, |n| n.get()).clamp(4, 16);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
    pool.thread_name(|i| format!("empty {i}")).build().expect("threads can be started")
});

/// Deletes for good what was counted, and nothing else.
pub fn empty(contents: &Contents, tally: &Tally) {
    let work = Work { pool: &EMPTIERS, tally, delete: true, old_way: false };
    for (bin, thrown) in &contents.bins {
        match open_bin(bin) {
            Some(folder) => work.all(folder, thrown),
            None => {
                tally.left.fetch_add(thrown.len() as u64, Relaxed);
            }
        }
        // For the icon on the desktop, and for windows of Explorer.
        let name = Wide::new(&bin.folder);
        let name = Some(name.as_pcwstr().0.cast());
        unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, name, None) };
    }
    tally.done.store(true, Release);
}

struct Work<'a> {
    pool: &'a ThreadPool,
    tally: &'a Tally,
    delete: bool,
    /// As on drives that are not NTFS. Chosen by itself, and by a test.
    old_way: bool,
}

/// A folder that is being gone through. It is done once everything in it is, so it can be deleted
/// then. No function calls itself for this, or very deep folders would use up the stack.
struct Folder {
    raw: HANDLE,
    handle: Mutex<Option<Handle>>,
    /// The folder it is in. None for what was thrown away itself.
    up: Option<Arc<Folder>>,
    /// Parts that are not done yet.
    waiting: AtomicUsize,
    /// Something in it stays, and so must the folder.
    stays: AtomicBool,
    note: Option<(Arc<Handle>, Vec<u16>)>,
}

// SAFETY: a handle may be used from any thread. `raw` is only used while `handle` holds it open.
unsafe impl Send for Folder {}
unsafe impl Sync for Folder {}

impl Folder {
    fn new(
        handle: Handle,
        up: Option<Arc<Self>>,
        note: Option<(Arc<Handle>, Vec<u16>)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            raw: handle.0,
            handle: Mutex::new(Some(handle)),
            up,
            waiting: AtomicUsize::new(1),
            stays: AtomicBool::new(false),
            note,
        })
    }
}

impl Work<'_> {
    fn all(&self, bin: Handle, thrown: &[Thrown]) {
        let bin = Arc::new(bin);
        self.pool.scope(|scope| {
            for t in thrown {
                let bin = bin.clone();
                scope.spawn(move |scope| self.thrown(scope, &bin, t));
            }
        });
    }

    fn access(&self) -> FILE_ACCESS_RIGHTS {
        let look = FILE_READ_ATTRIBUTES;
        if self.delete { look | DELETE } else { look }
    }

    fn thrown<'s>(&'s self, scope: &Scope<'s>, bin: &Arc<Handle>, t: &Thrown) {
        if self.tally.cancel.is_cancelled() {
            return;
        }
        let share = if self.delete { HOLD } else { SHARE };
        let none = NTCREATEFILE_CREATE_OPTIONS(0);
        // Looks first, as a folder has to be opened in another way than a file.
        let Ok(looked) = open_in(bin.0, &t.it, FILE_READ_ATTRIBUTES, SHARE, none) else {
            return self.failed();
        };
        let Some(looked) = looked else { return };
        let Some(info) = basics(&looked) else { return self.failed() };
        let link = info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && is_link(&looked);
        drop(looked);
        let is = |a: FILE_FLAGS_AND_ATTRIBUTES| info.FileAttributes & a.0 != 0;
        let note = Some((bin.clone(), t.note.clone()));
        if is(FILE_ATTRIBUTE_DIRECTORY) && !link {
            let access = self.access() | FILE_LIST_DIRECTORY;
            match open_in(bin.0, &t.it, access, share, FILE_DIRECTORY_FILE) {
                Ok(Some(folder)) if mark_of(folder.0) == Some(t.mark) => {
                    self.folder(scope, Folder::new(folder, None, note));
                }
                // Something else has its name by now, which nobody was asked about.
                Ok(_) => {}
                Err(()) => self.failed(),
            }
            return;
        }
        match open_in(bin.0, &t.it, self.access(), share, none) {
            Ok(Some(file)) if mark_of(file.0) == Some(t.mark) => {
                let size = size_of_file(&file);
                if self.delete && !self.dispose(bin.0, &t.it, &file) {
                    return self.failed();
                }
                self.tally.add(size);
                self.forget(note);
            }
            Ok(_) => {}
            Err(()) => self.failed(),
        }
    }

    fn failed(&self) {
        self.tally.left.fetch_add(1, Relaxed);
    }

    fn folder<'s>(&'s self, scope: &Scope<'s>, folder: Arc<Folder>) {
        let stopped = self.tally.cancel.is_cancelled();
        let Some(found) = (if stopped { Some(Vec::new()) } else { inside(folder.raw) }) else {
            self.failed();
            folder.stays.store(true, Relaxed);
            return self.finish(folder);
        };
        if stopped {
            folder.stays.store(true, Relaxed);
        }
        let (folders, files): (Vec<Found>, Vec<Found>) = found.into_iter().partition(|f| f.folder);
        let mut files = files.into_iter().peekable();
        while files.peek().is_some() {
            // So few that threads can share a large folder, and so many that sharing costs little.
            let some: Vec<Found> = files.by_ref().take(48).collect();
            let folder = folder.clone();
            folder.waiting.fetch_add(1, Relaxed);
            scope.spawn(move |_| {
                for f in &some {
                    self.file(&folder, f);
                }
                self.finish(folder);
            });
        }
        for f in folders {
            let up = folder.clone();
            up.waiting.fetch_add(1, Relaxed);
            scope.spawn(move |scope| {
                let access = self.access() | FILE_LIST_DIRECTORY;
                match open_in(up.raw, &f.name, access, SHARE, FILE_DIRECTORY_FILE) {
                    // Has become a link since it was listed. Then it is not gone into.
                    Ok(Some(h)) if is_link(&h) => {
                        self.failed();
                        up.stays.store(true, Relaxed);
                        self.finish(up);
                    }
                    Ok(Some(h)) => self.folder(scope, Folder::new(h, Some(up), None)),
                    Ok(None) => self.finish(up),
                    Err(()) => {
                        self.failed();
                        up.stays.store(true, Relaxed);
                        self.finish(up);
                    }
                }
            });
        }
        self.finish(folder);
    }

    fn file(&self, folder: &Folder, f: &Found) {
        if self.tally.cancel.is_cancelled() {
            folder.stays.store(true, Relaxed);
            return;
        }
        if !self.delete {
            return self.tally.add(f.size);
        }
        let none = NTCREATEFILE_CREATE_OPTIONS(0);
        match open_in(folder.raw, &f.name, self.access(), SHARE, none) {
            Ok(Some(file)) if self.dispose(folder.raw, &f.name, &file) => self.tally.add(f.size),
            // Somebody else was faster.
            Ok(None) => {}
            _ => {
                self.failed();
                folder.stays.store(true, Relaxed);
            }
        }
    }

    /// One part of a folder is done. With the last one the folder is too, and then a part of the
    /// folder above it.
    fn finish(&self, mut folder: Arc<Folder>) {
        while folder.waiting.fetch_sub(1, AcqRel) == 1 {
            let handle = folder.handle.lock().unwrap().take();
            let stays = folder.stays.load(Relaxed) || self.tally.cancel.is_cancelled();
            let gone = match handle {
                _ if !self.delete => false,
                Some(handle) if !stays => {
                    let done = self.dispose_folder(handle);
                    if !done {
                        self.failed();
                    }
                    done
                }
                _ => false,
            };
            if gone {
                self.forget(folder.note.clone());
            }
            let Some(up) = folder.up.clone() else { return };
            if !gone {
                up.stays.store(true, Relaxed);
            }
            folder = up;
        }
    }

    /// The note goes last, so that whatever stays can still be put back.
    fn forget(&self, note: Option<(Arc<Handle>, Vec<u16>)>) {
        if let Some((bin, name)) = note.filter(|_| self.delete) {
            let none = NTCREATEFILE_CREATE_OPTIONS(0);
            if let Ok(Some(file)) = open_in(bin.0, &name, self.access(), SHARE, none) {
                self.dispose(bin.0, &name, &file);
            }
        }
    }

    fn dispose_folder(&self, folder: Handle) -> bool {
        // A virus scanner may still have a file open that is already deleted.
        for wait in [0, 5, 20, 80, 200] {
            std::thread::sleep(Duration::from_millis(wait));
            match self.mark_deleted(&folder) {
                Ok(()) => return true,
                Err(e) if e == ERROR_DIR_NOT_EMPTY.to_hresult() => {}
                Err(_) => return false,
            }
        }
        false
    }

    fn dispose(&self, folder: HANDLE, name: &[u16], file: &Handle) -> bool {
        if self.mark_deleted(file).is_ok() {
            return true;
        }
        // Drives that are not NTFS refuse as long as a file is read-only.
        let Some(info) = basics(file).filter(|i| i.FileAttributes & FILE_ATTRIBUTE_READONLY.0 != 0)
        else {
            return false;
        };
        let access = FILE_WRITE_ATTRIBUTES | FILE_READ_ATTRIBUTES;
        let none = NTCREATEFILE_CREATE_OPTIONS(0);
        let Ok(Some(rights)) = open_in(folder, name, access, SHARE, none) else { return false };
        let set = |attributes: u32| {
            // Zeros leave the times as they are.
            let new = FILE_BASIC_INFO { FileAttributes: attributes, ..Default::default() };
            let size = size_of::<FILE_BASIC_INFO>() as u32;
            unsafe {
                let _ = SetFileInformationByHandle(
                    rights.0,
                    FileBasicInfo,
                    (&raw const new).cast(),
                    size,
                );
            }
        };
        let open = info.FileAttributes & !FILE_ATTRIBUTE_READONLY.0;
        set(if open == 0 { FILE_ATTRIBUTE_NORMAL.0 } else { open });
        let gone = self.mark_deleted(file).is_ok();
        if !gone {
            set(info.FileAttributes);
        }
        gone
    }

    fn mark_deleted(&self, file: &Handle) -> Result<(), windows::core::HRESULT> {
        let new = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
                FILE_DISPOSITION_FLAG_DELETE.0
                    | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0
                    | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
            ),
        };
        let size = size_of::<FILE_DISPOSITION_INFO_EX>() as u32;
        let set = || unsafe {
            SetFileInformationByHandle(file.0, FileDispositionInfoEx, (&raw const new).cast(), size)
        };
        if !self.old_way {
            match set() {
                Ok(()) => return Ok(()),
                Err(e) if e.code() == ERROR_DIR_NOT_EMPTY.to_hresult() => return Err(e.code()),
                Err(_) => {}
            }
        }
        let old = FILE_DISPOSITION_INFO { DeleteFile: true };
        let size = size_of::<FILE_DISPOSITION_INFO>() as u32;
        unsafe {
            SetFileInformationByHandle(file.0, FileDispositionInfo, (&raw const old).cast(), size)
        }
        .map_err(|e| e.code())
    }
}

/// Only junctions and symbolic links lead elsewhere. Folders of cloud drives are marked too, but
/// what is in them is really there.
fn is_link(folder: &Handle) -> bool {
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_TAG_INFO, FileAttributeTagInfo};
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    let size = size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32;
    let read = unsafe {
        GetFileInformationByHandleEx(folder.0, FileAttributeTagInfo, (&raw mut info).cast(), size)
    };
    read.is_err() || matches!(info.ReparseTag, 0xA000_0003 | 0xA000_000C)
}

fn size_of_file(file: &Handle) -> u64 {
    use windows::Win32::Storage::FileSystem::GetFileSizeEx;
    let mut size = 0;
    let read = unsafe { GetFileSizeEx(file.0, &mut size) };
    if read.is_ok() { size.max(0) as u64 } else { 0 }
}

#[cfg(test)]
pub mod tests {
    use super::super::list;
    use super::super::testing::Scratch;
    use super::*;
    use rayon::prelude::*;

    /// A folder that looks like a bin. No test may ever go near the real ones.
    pub fn pretend(s: &Scratch) -> Bin {
        let folder = s.path().join("$Recycle.Bin").join("S-1-5-21-test");
        std::fs::create_dir_all(&folder).unwrap();
        Bin { folder }
    }

    pub fn throw_away(bin: &Bin, id: &str, files: &[(&str, usize)]) {
        std::fs::write(bin.folder.join(format!("$I{id}")), b"where it was").unwrap();
        for (name, size) in files {
            let path = bin.folder.join(format!("$R{id}")).join(name);
            let path = if name.is_empty() { bin.folder.join(format!("$R{id}")) } else { path };
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, vec![0; *size]).unwrap();
        }
    }

    pub fn names(bin: &Bin) -> Vec<String> {
        let mut names: Vec<String> =
            list::read(&bin.folder).unwrap().iter().map(|e| e.name.to_string()).collect();
        names.sort();
        names
    }

    fn counted(bin: &Bin) -> (Contents, (u64, u64)) {
        let tally = Tally::default();
        let contents = count(vec![bin.clone()], &tally);
        assert!(tally.is_done());
        (contents, tally.now())
    }

    fn emptied(bin: &Bin) -> Tally {
        let tally = Tally::default();
        empty(&counted(bin).0, &tally);
        assert!(tally.is_done());
        tally
    }

    fn junction(link: &Path, to: &Path) {
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(link)
            .arg(to)
            .output();
        assert!(made.unwrap().status.success());
    }

    #[test]
    fn everything_goes_except_what_belongs_to_windows() {
        let s = Scratch::new("bin");
        let bin = pretend(&s);
        throw_away(&bin, "AAA.txt", &[("", 10)]);
        throw_away(&bin, "BBB", &[("one.txt", 20), (r"deep\er\ü 漢字.txt", 30)]);
        std::fs::write(bin.folder.join("desktop.ini"), b"x").unwrap();
        // Just being thrown away: the one is there, the other not yet.
        std::fs::write(bin.folder.join("$IALONE.txt"), b"x").unwrap();
        std::fs::write(bin.folder.join("$ROTHER.txt"), b"x").unwrap();
        let locked = bin.folder.join(r"$RBBB\one.txt");
        let mut rights = std::fs::metadata(&locked).unwrap().permissions();
        rights.set_readonly(true);
        std::fs::set_permissions(&locked, rights).unwrap();

        assert_eq!(counted(&bin).1, (3, 60));
        let tally = emptied(&bin);
        assert_eq!((tally.now(), tally.left.load(Relaxed)), ((3, 60), 0));
        assert_eq!(names(&bin), ["$IALONE.txt", "$ROTHER.txt", "desktop.ini"]);
    }

    #[test]
    fn links_are_cut_but_never_followed() {
        let s = Scratch::new("bin-link");
        let bin = pretend(&s);
        let precious = s.file(r"home\precious.txt", b"mine");
        throw_away(&bin, "CCC", &[("a.txt", 1)]);
        junction(&bin.folder.join(r"$RCCC\link"), &s.path().join("home"));
        junction(&bin.folder.join("$RDDD"), &s.path().join("home"));
        std::fs::write(bin.folder.join("$IDDD"), b"where it was").unwrap();
        // Needs rights that not everyone has.
        let to = s.path().join("home");
        let extra = std::os::windows::fs::symlink_dir(&to, bin.folder.join(r"$RCCC\soft")).is_ok();
        assert_eq!(counted(&bin).1.0, 3 + u64::from(extra), "a file and the links");
        emptied(&bin);
        assert!(names(&bin).is_empty());
        assert_eq!(std::fs::read(&precious).unwrap(), b"mine");
    }

    #[test]
    fn a_bin_that_is_a_link_is_left_alone() {
        let s = Scratch::new("bin-fake");
        let precious = s.file(r"home\$Rprecious.txt", b"mine");
        s.file(r"home\$Iprecious.txt", b"note");
        std::fs::create_dir(s.path().join("$Recycle.Bin")).unwrap();
        let folder = s.path().join(r"$Recycle.Bin\S-1-5-21-test");
        junction(&folder, &s.path().join("home"));
        emptied(&Bin { folder });
        // And with the folder above it as the link.
        let above = s.path().join("above");
        std::fs::create_dir(&above).unwrap();
        junction(&above.join("$Recycle.Bin"), s.path());
        emptied(&Bin { folder: above.join(r"$Recycle.Bin\home") });
        assert!(precious.exists());
    }

    #[test]
    fn what_is_in_use_stays_and_can_be_put_back() {
        use std::os::windows::fs::OpenOptionsExt;
        let s = Scratch::new("bin-busy");
        let bin = pretend(&s);
        throw_away(&bin, "EEE", &[("busy.txt", 5), ("free.txt", 5)]);
        throw_away(&bin, "FFF.txt", &[("", 5)]);
        let busy = bin.folder.join(r"$REEE\busy.txt");
        let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&busy).unwrap();
        let tally = emptied(&bin);
        drop(held);
        assert_eq!((tally.now().0, tally.left.load(Relaxed)), (2, 1));
        assert_eq!(names(&bin), ["$IEEE", "$REEE"], "with the note of where it was");
        assert!(busy.exists());
    }

    #[test]
    fn stops_when_told_to() {
        let s = Scratch::new("bin-stop");
        let bin = pretend(&s);
        throw_away(&bin, "GGG.txt", &[("", 5)]);
        let tally = Tally::default();
        tally.cancel.cancel();
        let contents = counted(&bin).0;
        empty(&contents, &tally);
        assert_eq!((names(&bin).len(), tally.now().0, tally.is_done()), (2, 0, true));

        // Now in the middle of a large folder.
        let many: Vec<String> = (0..6000).map(|i| format!("{}\\{i}", i % 30)).collect();
        let many: Vec<(&str, usize)> = many.iter().map(|n| (n.as_str(), 1)).collect();
        throw_away(&bin, "HALF", &many);
        let contents = counted(&bin).0;
        let tally = Tally::default();
        std::thread::scope(|scope| {
            scope.spawn(|| empty(&contents, &tally));
            while tally.now().0 < 50 && !tally.is_done() {
                std::hint::spin_loop();
            }
            tally.cancel.cancel();
        });
        let left = counted(&bin).1.0;
        assert_eq!(tally.now().0 + left, 6001, "every file is either gone or still there");
        assert!(left > 0 && names(&bin).contains(&"$IHALF".to_owned()), "{left} left");
        assert_eq!(tally.left.load(Relaxed), 0, "what was not tried has not failed");
    }

    #[test]
    fn only_what_was_counted_is_deleted() {
        let s = Scratch::new("bin-later");
        let bin = pretend(&s);
        throw_away(&bin, "OLD.txt", &[("", 10)]);
        throw_away(&bin, "SWAP.txt", &[("", 10)]);
        let contents = counted(&bin).0;
        // Between the question and the answer.
        throw_away(&bin, "NEW", &[("a.txt", 10)]);
        std::fs::remove_file(bin.folder.join("$RSWAP.txt")).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        std::fs::write(bin.folder.join("$RSWAP.txt"), b"another one").unwrap();
        let tally = Tally::default();
        empty(&contents, &tally);
        assert_eq!(tally.now(), (1, 10));
        assert_eq!(names(&bin), ["$INEW", "$ISWAP.txt", "$RNEW", "$RSWAP.txt"]);
    }

    /// As someone would do who wants others to delete their own files: a folder in the bin is
    /// replaced by a link while it is being emptied.
    #[test]
    fn a_folder_that_becomes_a_link_leads_nowhere() {
        let s = Scratch::new("bin-swap");
        let bin = pretend(&s);
        let precious = s.file(r"home\same.txt", b"mine");
        throw_away(&bin, "JJJ", &[(r"sub\same.txt", 1), (r"sub2\same.txt", 1)]);
        let folder = open_bin(&bin).unwrap();
        let none = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES;
        let name = |n: &str| n.encode_utf16().collect::<Vec<u16>>();
        let open = |up: HANDLE, n: &str| {
            open_in(up, &name(n), none, SHARE, FILE_DIRECTORY_FILE).unwrap().unwrap()
        };
        let it = open(folder.0, "$RJJJ");
        let sub = open(it.0, "sub");
        let home = s.path().join("home");
        for n in ["sub", "sub2"] {
            let real = bin.folder.join("$RJJJ").join(n);
            std::fs::rename(&real, s.path().join(format!("aside-{n}"))).unwrap();
            junction(&real, &home);
        }
        let tally = Tally::default();
        let work = Work { pool: &POOL, tally: &tally, delete: true, old_way: false };
        // One was open before it was replaced, the other is only opened now.
        let up = Folder::new(it, None, None);
        let same = Found { name: name("same.txt"), folder: false, size: 1 };
        work.file(&Folder::new(sub, None, None), &same);
        assert_eq!(tally.now().0, 1, "the one in the bin");
        let sub2 = open(up.raw, "sub2");
        assert!(is_link(&sub2), "opened as the link that it is");
        drop(sub2);
        drop(up);
        emptied(&bin);
        assert_eq!(std::fs::read(&precious).unwrap(), b"mine");
        assert!(names(&bin).is_empty());
    }

    #[test]
    fn nobody_can_put_back_what_is_being_deleted() {
        let s = Scratch::new("bin-hold");
        let bin = pretend(&s);
        throw_away(&bin, "KKK", &[("a.txt", 1)]);
        let folder = open_bin(&bin).unwrap();
        let it: Vec<u16> = "$RKKK".encode_utf16().collect();
        let access = DELETE | FILE_LIST_DIRECTORY;
        let held = open_in(folder.0, &it, access, HOLD, FILE_DIRECTORY_FILE).unwrap();
        let back = || std::fs::rename(bin.folder.join("$RKKK"), s.path().join("back"));
        assert!(back().is_err());
        drop(held);
        assert!(back().is_ok());
    }

    #[test]
    fn very_deep_folders_do_not_use_up_the_stack() {
        let s = Scratch::new("bin-deep");
        let bin = pretend(&s);
        throw_away(&bin, "DEEP", &[("x.txt", 1)]);
        // Windows takes longer for every file the deeper it is, so this has few levels, but threads
        // with hardly any stack. Calling itself for each level would end this at once.
        const LEVELS: usize = 600;
        let bottom = (0..LEVELS).fold(long(&bin.folder.join("$RDEEP")), |p, _| p.join("d"));
        std::fs::create_dir_all(&bottom).unwrap();
        std::fs::write(bottom.join("f"), b"bottom").unwrap();
        let pool =
            rayon::ThreadPoolBuilder::new().num_threads(3).stack_size(80 << 10).build().unwrap();
        let folder = || open_bin(&bin).unwrap();
        let thrown = thrown(folder().0).unwrap();
        for delete in [false, true] {
            let tally = Tally::default();
            let begin = std::time::Instant::now();
            Work { pool: &pool, tally: &tally, delete, old_way: false }.all(folder(), &thrown);
            println!("{LEVELS} levels, delete {delete}: {:.2?}", begin.elapsed());
            assert_eq!((tally.now().0, tally.left.load(Relaxed)), (2, 0));
        }
        assert!(names(&bin).is_empty());
    }

    #[test]
    fn drives_without_the_new_way_work_too() {
        let s = Scratch::new("bin-old");
        let bin = pretend(&s);
        throw_away(&bin, "MMM", &[("a.txt", 1), (r"deep\locked.txt", 1), (r"deep\busy.txt", 1)]);
        let locked = bin.folder.join(r"$RMMM\deep\locked.txt");
        let busy = bin.folder.join(r"$RMMM\deep\busy.txt");
        for path in [&locked, &busy] {
            let mut rights = std::fs::metadata(path).unwrap().permissions();
            rights.set_readonly(true);
            std::fs::set_permissions(path, rights).unwrap();
        }
        let run = || {
            let tally = Tally::default();
            let work = Work { pool: &POOL, tally: &tally, delete: true, old_way: true };
            let folder = open_bin(&bin).unwrap();
            let thrown = thrown(folder.0).unwrap();
            work.all(folder, &thrown);
            (tally.now().0, tally.left.load(Relaxed))
        };
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&busy).unwrap();
            assert_eq!(run(), (2, 1));
            drop(held);
        }
        assert!(std::fs::metadata(&busy).unwrap().permissions().readonly(), "left as it was");
        assert_eq!(run(), (1, 0));
        assert!(names(&bin).is_empty());
    }

    #[test]
    fn a_drive_with_two_letters_counts_once() {
        let s = Scratch::new("bin-twice");
        let bin = pretend(&s);
        assert_eq!(different(vec![bin.folder.clone(), bin.folder.clone()]), [bin]);
    }

    /// Only looks.
    #[test]
    fn the_real_bins_are_those_of_this_user() {
        let user = user().unwrap();
        assert!(user.starts_with("S-1-"));
        for bin in all() {
            let text = bin.folder.to_string_lossy().into_owned();
            assert!(text[1..].starts_with(r":\$Recycle.Bin\S-1-") && text.ends_with(&user));
        }
    }

    /// `cargo test --release --lib how_fast_a_bin -- --ignored --nocapture`
    #[test]
    #[ignore = "measures how fast this PC is"]
    fn how_fast_a_bin() {
        use std::time::Instant;
        const FOLDERS: usize = 400;
        const EACH: usize = 40;
        let fill = |bin: &Bin| {
            (0..FOLDERS).into_par_iter().for_each(|f| {
                let folder =
                    bin.folder.join("$RHHH").join(format!("{}", f % 20)).join(format!("{f}"));
                std::fs::create_dir_all(&folder).unwrap();
                (0..EACH).for_each(|i| {
                    std::fs::write(folder.join(format!("{i}.js")), [b'x'; 3000]).unwrap()
                });
            });
        };
        for round in 1..=2 {
            let s = Scratch::new("bin-fast");
            let bin = pretend(&s);
            fill(&bin);
            std::fs::write(bin.folder.join("$IHHH"), b"note").unwrap();
            let begin = Instant::now();
            let tally = emptied(&bin);
            let ours = begin.elapsed().as_secs_f64();
            assert_eq!(tally.now().0 as usize, FOLDERS * EACH);
            fill(&bin);
            let begin = Instant::now();
            let quiet = super::super::ops::Owner { window: 0, quiet: true };
            super::super::ops::Op::Erase(vec![bin.folder.join("$RHHH")]).run(quiet).unwrap();
            let theirs = begin.elapsed().as_secs_f64();
            let n = (FOLDERS * EACH) as f64;
            println!(
                "round {round}, {n} files: here {ours:.2} s ({:.0} a second), Windows {theirs:.2} s ({:.0} a second), {:.1} times",
                n / ours,
                n / theirs,
                theirs / ours
            );
        }
    }
}
