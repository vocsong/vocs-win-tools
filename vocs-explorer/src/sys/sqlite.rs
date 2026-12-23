//! Looking into SQLite databases with the SQLite that comes with Windows. Only reads.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::LazyLock;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, w};

type Raw = *mut c_void;

struct Library {
    open: unsafe extern "system" fn(*const c_char, *mut Raw, c_int, *const c_char) -> c_int,
    close: unsafe extern "system" fn(Raw) -> c_int,
    prepare:
        unsafe extern "system" fn(Raw, *const c_char, c_int, *mut Raw, *mut *const c_char) -> c_int,
    step: unsafe extern "system" fn(Raw) -> c_int,
    finalize: unsafe extern "system" fn(Raw) -> c_int,
    column_count: unsafe extern "system" fn(Raw) -> c_int,
    column_name: unsafe extern "system" fn(Raw, c_int) -> *const c_char,
    column_type: unsafe extern "system" fn(Raw, c_int) -> c_int,
    column_text: unsafe extern "system" fn(Raw, c_int) -> *const c_char,
    column_bytes: unsafe extern "system" fn(Raw, c_int) -> c_int,
    progress:
        unsafe extern "system" fn(Raw, c_int, Option<unsafe extern "system" fn(Raw) -> c_int>, Raw),
}

// Every field names the type of what it is made into.
#[allow(clippy::missing_transmute_annotations)]
static LIBRARY: LazyLock<Option<Library>> = LazyLock::new(|| unsafe {
    let module = LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
    macro_rules! get {
        ($name:literal) => {
            // SAFETY: the signatures are those of the SQLite C interface, which never change.
            std::mem::transmute(GetProcAddress(module, PCSTR(concat!($name, "\0").as_ptr()))?)
        };
    }
    Some(Library {
        open: get!("sqlite3_open_v2"),
        close: get!("sqlite3_close"),
        prepare: get!("sqlite3_prepare_v2"),
        step: get!("sqlite3_step"),
        finalize: get!("sqlite3_finalize"),
        column_count: get!("sqlite3_column_count"),
        column_name: get!("sqlite3_column_name"),
        column_type: get!("sqlite3_column_type"),
        column_text: get!("sqlite3_column_text"),
        column_bytes: get!("sqlite3_column_bytes"),
        progress: get!("sqlite3_progress_handler"),
    })
});

pub struct Database {
    raw: Raw,
    library: &'static Library,
    // Keep the file stable until SQLite has closed its last statement.
    _guard: std::fs::File,
    steps: Box<std::cell::Cell<u32>>,
}

impl Drop for Database {
    fn drop(&mut self) {
        unsafe { (self.library.close)(self.raw) };
    }
}

pub struct Rows {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

const READ_ONLY: c_int = 1;
const URI: c_int = 0x40;
const OK: c_int = 0;
const ROW: c_int = 100;
const BLOB: c_int = 4;
const NULL: c_int = 5;

impl Database {
    /// immutable=1 suppresses helper files but also ignores the journal. Only use it while we
    /// can guarantee a closed, stable file with no pending journal. Decline a live database.
    pub fn open(path: &Path) -> Option<Self> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let library = LIBRARY.as_ref()?;
        let guard = std::fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(super::long(path))
            .ok()?;
        for suffix in ["-wal", "-journal"] {
            let mut side = super::long(path).into_os_string();
            side.push(suffix);
            match std::fs::metadata(side) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Ok(m) if m.len() == 0 => {}
                _ => return None,
            }
        }
        let mut uri = "file:///".to_owned();
        for b in path.to_string_lossy().replace('\\', "/").bytes() {
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'-' | b'_' => {
                    uri.push(b as char);
                }
                b => uri.push_str(&format!("%{b:02X}")),
            }
        }
        uri.push_str("?immutable=1");
        let uri = CString::new(uri).ok()?;
        let mut db = std::ptr::null_mut();
        let result =
            unsafe { (library.open)(uri.as_ptr(), &mut db, READ_ONLY | URI, std::ptr::null()) };
        if db.is_null() {
            return None;
        }
        let db = Self { raw: db, library, _guard: guard, steps: Box::default() };
        // Gives up on queries that take forever, such as counting a table of many gigabytes.
        unsafe extern "system" fn enough(steps: Raw) -> c_int {
            // SAFETY: the owning Database keeps this counter alive until sqlite3_close.
            let counter = unsafe { &*steps.cast::<std::cell::Cell<u32>>() };
            counter.set(counter.get().saturating_add(1));
            c_int::from(counter.get() > 4000)
        }
        let counter = std::ptr::from_ref(&*db.steps).cast_mut().cast();
        unsafe { (library.progress)(db.raw, 10_000, Some(enough), counter) };
        (result == OK).then_some(db)
    }

    pub fn ask(&self, sql: &str, most: usize) -> Option<Rows> {
        let l = self.library;
        let sql = CString::new(sql).ok()?;
        let mut query = std::ptr::null_mut();
        unsafe {
            let made = (l.prepare)(self.raw, sql.as_ptr(), -1, &mut query, std::ptr::null_mut());
            if made != OK || query.is_null() {
                return None;
            }
            let count = (l.column_count)(query);
            let text = |p: *const c_char| {
                if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().into_owned()
                }
            };
            let columns = (0..count).map(|i| text((l.column_name)(query, i))).collect();
            let mut rows = Vec::new();
            while rows.len() < most && (l.step)(query) == ROW {
                let cell = |i| match (l.column_type)(query, i) {
                    NULL => String::new(),
                    BLOB => format!("({} bytes)", (l.column_bytes)(query, i)),
                    _ => text((l.column_text)(query, i)),
                };
                rows.push((0..count).map(cell).collect());
            }
            ((l.finalize)(query) == OK).then_some(Rows { columns, rows })
        }
    }

    /// Tables first, then views.
    pub fn tables(&self) -> Vec<String> {
        let sql = "SELECT name FROM sqlite_master WHERE type IN ('table','view') \
                   AND name NOT LIKE 'sqlite_%' ORDER BY type, name";
        self.ask(sql, 500).map_or_else(Vec::new, |r| r.rows.into_iter().flatten().collect())
    }
}

pub fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

#[cfg(test)]
pub mod tests {
    use super::super::testing::Scratch;
    use super::*;

    /// Made by Python, which has its own SQLite.
    pub fn sample(s: &Scratch) -> Option<std::path::PathBuf> {
        let path = s.path().join("a b.db");
        let script = "import sqlite3,sys\nc=sqlite3.connect(sys.argv[1])\n\
            c.execute('create table \"odd \"\"name\" (id integer, name text, data blob)')\n\
            c.executemany('insert into \"odd \"\"name\" values (?,?,?)',\
            [(1,'\\u00fc',b'xyz'),(2,None,b'')])\nc.commit()\n";
        let ran = std::process::Command::new("python").arg("-c").arg(script).arg(&path).status();
        ran.is_ok_and(|s| s.success()).then_some(path)
    }

    #[test]
    fn refuses_a_live_or_uncheckpointed_database() {
        let s = Scratch::new("sqlite-live");
        let Some(path) = sample(&s) else { return };
        let writer = std::fs::File::options().write(true).open(&path).unwrap();
        assert!(Database::open(&path).is_none());
        drop(writer);
        for suffix in ["-wal", "-journal"] {
            let side = s.file(&format!("a b.db{suffix}"), b"pending");
            assert!(Database::open(&path).is_none());
            assert_eq!(std::fs::read_dir(s.path()).unwrap().count(), 2);
            std::fs::remove_file(side).unwrap();
        }
        assert!(Database::open(&path).is_some());
    }

    #[test]
    fn reads_tables_and_leaves_no_trace() {
        let s = Scratch::new("sqlite");
        let Some(path) = sample(&s) else {
            eprintln!("not tested: there is no Python to make a database");
            return;
        };
        let before = std::fs::read(&path).unwrap();
        let db = Database::open(&path).unwrap();
        let tables = db.tables();
        assert_eq!(tables, ["odd \"name"]);
        let rows = db.ask(&format!("SELECT * FROM {}", quoted(&tables[0])), 10).unwrap();
        assert_eq!(rows.columns, ["id", "name", "data"]);
        assert_eq!(rows.rows, [["1", "ü", "(3 bytes)"], ["2", "", "(0 bytes)"]]);
        assert!(db.ask("DELETE FROM x", 1).is_none());
        drop(db);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(std::fs::read_dir(s.path()).unwrap().count(), 1);
        let other = Database::open(&s.file("no.db", b"plain text that is no database"));
        assert!(other.is_none_or(|db| db.tables().is_empty()));
    }
}
