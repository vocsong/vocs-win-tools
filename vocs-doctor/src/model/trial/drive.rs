//! Writes a file and reads it back, past all caches, to see how fast a drive is and whether what
//! comes back is what was written.

use super::{State, Verdict, Watch};
use crate::model::finding::{Area, Finding, Severity};
use crate::model::format::bytes;
use crate::sys::{Handle, Wide, drives, message};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_DISK_FULL, GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_NO_BUFFERING, FILE_FLAG_OVERLAPPED, FILE_FLAG_WRITE_THROUGH, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::PCWSTR;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DriveTest {
    pub letter: String,
    pub model: String,
    /// `None` when the drive does not say.
    pub solid_state: Option<bool>,
    pub bus: String,
    pub step: String,
    pub done: f32,
    /// Bytes per second. 0 until it is known.
    pub write: f64,
    pub read: f64,
    /// Milliseconds until a small piece from anywhere arrives.
    pub answer: f64,
    pub worst_answer: f64,
    /// Pieces that came back different.
    pub wrong: u64,
    /// Why it could not be tested.
    pub problem: Option<String>,
    /// How it failed during the test, which a healthy drive never does.
    pub fault: Option<String>,
    pub finished: bool,
}

const PIECE: usize = 1 << 20;
const SMALL: usize = 4096;
const LARGEST: u64 = 1 << 30;
/// So many requests at once are what fast drives need to show what they can.
const AT_ONCE: usize = 8;

/// Memory that starts where the drive wants it to.
struct Aligned(Vec<u64>, usize);

impl Aligned {
    fn new(size: usize) -> Self {
        let words = vec![0u64; (size + SMALL) / 8];
        let skip = words.as_ptr().cast::<u8>().align_offset(SMALL);
        Self(words, skip)
    }

    fn bytes(&mut self, size: usize) -> &mut [u8] {
        // SAFETY: `new` left room for the part that is skipped.
        unsafe {
            std::slice::from_raw_parts_mut(self.0.as_mut_ptr().cast::<u8>().add(self.1), size)
        }
    }
}

struct TestFile(Handle);

impl TestFile {
    /// Vanishes by itself, also if this program is ended.
    fn new(path: &Path) -> windows::core::Result<Self> {
        let path = Wide::new(path);
        let flags = FILE_ATTRIBUTE_TEMPORARY
            | FILE_FLAG_DELETE_ON_CLOSE
            | FILE_FLAG_NO_BUFFERING
            | FILE_FLAG_WRITE_THROUGH
            | FILE_FLAG_OVERLAPPED;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let access = GENERIC_READ.0 | GENERIC_WRITE.0;
        let file = unsafe {
            CreateFileW(path.as_pcwstr(), access, share, None, CREATE_ALWAYS, flags, None)
        };
        Ok(Self(Handle(file?)))
    }

    /// Several threads may do this at the same time, each with its own event.
    fn transfer(
        &self,
        at: u64,
        buffer: &mut [u8],
        write: bool,
        event: &Handle,
    ) -> windows::core::Result<()> {
        let mut o = OVERLAPPED { hEvent: event.0, ..Default::default() };
        o.Anonymous.Anonymous.Offset = at as u32;
        o.Anonymous.Anonymous.OffsetHigh = (at >> 32) as u32;
        let mut moved = 0;
        unsafe {
            // Both say "pending", which is no error. Whether it worked is known at the end.
            let _ = match write {
                true => WriteFile(self.0.0, Some(buffer), None, Some(&mut o)),
                false => ReadFile(self.0.0, Some(buffer), None, Some(&mut o)),
            };
            GetOverlappedResult(self.0.0, &o, &mut moved, true)
        }
    }
}

fn event() -> windows::core::Result<Handle> {
    unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(Handle)
}

/// Different for each piece, so that no drive can pack or guess it.
fn content(piece: u64, buffer: &mut [u8]) {
    let mut x = (piece + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for word in buffer.as_chunks_mut::<8>().0 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *word = x.to_le_bytes();
    }
}

/// A folder on this volume where everybody may write.
fn folder_on(letter: &str) -> PathBuf {
    let temporary = std::env::temp_dir();
    let own = temporary.to_string_lossy().to_uppercase().starts_with(&letter.to_uppercase());
    if own { temporary } else { PathBuf::from(format!("{letter}\\")) }
}

pub fn run(letter: &str, watch: Watch<'_, DriveTest>) {
    let mut state = DriveTest { letter: letter.to_owned(), ..DriveTest::default() };
    if let Some(d) = drives::list().into_iter().find(|d| d.holds(letter)) {
        (state.model, state.solid_state, state.bus) = (d.model, d.solid_state, d.bus.into());
    }
    let free = drives::volumes().into_iter().find(|v| v.letter.eq_ignore_ascii_case(letter));
    let free = free.map_or(0, |v| v.free);
    let size = LARGEST.min(free / 10) / PIECE as u64 * PIECE as u64;
    if size < 64 << 20 {
        state.problem = Some("There is not enough free space on it for a test.".into());
        watch(&state);
        return;
    }
    let name = format!("vocs-doctor-test-{}.tmp", std::process::id());
    measure(&folder_on(letter).join(name), size, state, watch);
}

fn measure(path: &Path, size: u64, mut state: DriveTest, watch: Watch<'_, DriveTest>) {
    let file = match TestFile::new(path) {
        Ok(file) => file,
        Err(e) => {
            state.problem = Some(format!("No file could be made on it: {}", e.message()));
            watch(&state);
            return;
        }
    };
    for write in [true, false] {
        state.step = if write { "Writing" } else { "Reading" }.into();
        match stream(&file, size, write, &mut state, watch) {
            Ok(Some(speed)) if write => state.write = speed,
            Ok(Some(speed)) => state.read = speed,
            // Stopped.
            Ok(None) => return,
            Err(e) => {
                state.failed(if write { "written to" } else { "read from" }, &e);
                watch(&state);
                return;
            }
        }
    }
    state.step = "Looking for small pieces".into();
    if let Err(e) = small_pieces(&file, size, &mut state, watch) {
        state.failed("read from", &e);
    }
    (state.done, state.finished) = (1.0, true);
    watch(&state);
}

impl DriveTest {
    fn failed(&mut self, what: &str, e: &windows::core::Error) {
        let text = format!("It could not be {what}: {}", message(e.code().0 as u32));
        // Somebody else filled it up meanwhile. That is no fault of the drive.
        let full = e.code() == ERROR_DISK_FULL.to_hresult();
        *(if full { &mut self.problem } else { &mut self.fault }) = Some(text);
    }
}

/// Goes through the whole file, and says how fast that was. `None` if somebody stopped it.
fn stream(
    file: &TestFile,
    size: u64,
    write: bool,
    state: &mut DriveTest,
    watch: Watch<'_, DriveTest>,
) -> windows::core::Result<Option<f64>> {
    let pieces = size / PIECE as u64;
    let (next, done, wrong) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let stop = AtomicBool::new(false);
    let begin = Instant::now();
    let mut took = Duration::ZERO;
    let result = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..AT_ONCE)
            .map(|_| {
                scope.spawn(|| -> windows::core::Result<()> {
                    let event = event()?;
                    let (mut memory, mut expected) = (Aligned::new(PIECE), vec![0u8; PIECE]);
                    let buffer = memory.bytes(PIECE);
                    loop {
                        let piece = next.fetch_add(1, Ordering::Relaxed);
                        if piece >= pieces || stop.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        if write {
                            content(piece, buffer);
                        }
                        file.transfer(piece * PIECE as u64, buffer, write, &event)?;
                        if !write {
                            content(piece, &mut expected);
                            wrong.fetch_add(
                                u64::from(buffer[..] != expected[..]),
                                Ordering::Relaxed,
                            );
                        }
                        done.fetch_add(1, Ordering::Relaxed);
                    }
                })
            })
            .collect();
        while workers.iter().any(|w| !w.is_finished()) {
            std::thread::sleep(Duration::from_millis(20));
            took = begin.elapsed();
            let share = done.load(Ordering::Relaxed) as f32 / pieces as f32;
            state.done = if write { share * 0.4 } else { 0.4 + share * 0.4 };
            if !watch(state) {
                stop.store(true, Ordering::Relaxed);
            }
        }
        workers
            .into_iter()
            .map(|w| w.join().unwrap_or_else(|_| Err(windows::core::Error::empty())))
            .collect::<windows::core::Result<Vec<()>>>()
    });
    if !write {
        state.wrong = wrong.load(Ordering::Relaxed);
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(None);
    }
    result?;
    Ok(Some(size as f64 / took.as_secs_f64().max(0.001)))
}

fn small_pieces(
    file: &TestFile,
    size: u64,
    state: &mut DriveTest,
    watch: Watch<'_, DriveTest>,
) -> windows::core::Result<()> {
    const TIME: Duration = Duration::from_secs(2);
    let event = event()?;
    let mut memory = Aligned::new(SMALL);
    let buffer = memory.bytes(SMALL);
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut times = Vec::new();
    let begin = Instant::now();
    let mut told = begin;
    while begin.elapsed() < TIME {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let at = x % (size / SMALL as u64) * SMALL as u64;
        let one = Instant::now();
        file.transfer(at, buffer, false, &event)?;
        times.push(one.elapsed().as_secs_f64() * 1000.0);
        if told.elapsed() > Duration::from_millis(100) {
            told = Instant::now();
            state.done = 0.8 + 0.2 * begin.elapsed().as_secs_f32() / TIME.as_secs_f32();
            if !watch(state) {
                break;
            }
        }
    }
    times.sort_by(f64::total_cmp);
    state.answer = times.get(times.len() / 2).copied().unwrap_or(0.0);
    // One in a hundred takes longer than this.
    state.worst_answer = times.get(times.len() * 99 / 100).copied().unwrap_or(0.0);
    Ok(())
}

pub fn speed(bytes_per_second: f64) -> String {
    format!("{}/s", bytes(bytes_per_second as u64))
}

impl State for DriveTest {
    fn progress(&self) -> f32 {
        self.done
    }

    fn judge(&self, _complete: bool) -> Verdict {
        const MB: f64 = 1024.0 * 1024.0;
        let name = if self.model.is_empty() { &self.letter } else { &self.model };
        if self.wrong > 0 {
            return Verdict::Bad(vec![
                Finding::new(
                    "drive-test",
                    Area::Storage,
                    Severity::Critical,
                    format!("The drive {name} gives back something else than was written"),
                    "Whatever is on it can be damaged without anybody noticing.",
                )
                .evidence("Different", format!("{} of 1 MB each", self.wrong))
                .step("Copy what matters to you to another drive now.")
                .step("Test the memory too, as the mistake can also happen on the way.")
                .step("Replace the drive if the memory is fine."),
            ]);
        }
        if let Some(fault) = &self.fault {
            return Verdict::Bad(vec![
                Finding::new(
                    "drive-test",
                    Area::Storage,
                    Severity::Serious,
                    format!("The drive {name} failed during the test"),
                    "Unless somebody unplugged it, that should never happen. Some of what is on it \
                     may not be readable any more.",
                )
                .evidence("What happened", fault)
                .step("Copy what matters to you to another drive now.")
                .step("Try another cable or slot, and test it again.")
                .step("Replace the drive if it fails again."),
            ]);
        }
        if let Some(problem) = &self.problem {
            return Verdict::Unknown(problem.clone());
        }
        if !self.finished {
            return super::too_early();
        }
        // Far below what even the cheapest of their kind do.
        let (least, slowest) = match (self.bus.as_str(), self.solid_state) {
            ("NVMe", _) => (500.0 * MB, 2.0),
            ("USB" | "SD", _) => (10.0 * MB, 60.0),
            (_, Some(true)) => (150.0 * MB, 3.0),
            _ => (40.0 * MB, 60.0),
        };
        let numbers = format!(
            "Reads {}, writes {}, and answers in {:.2} ms",
            speed(self.read),
            speed(self.write),
            self.answer
        );
        if self.read >= least && self.answer <= slowest {
            return Verdict::Good(format!("{numbers}. That is as it should be."));
        }
        Verdict::Bad(vec![
            Finding::new(
                "drive-test",
                Area::Storage,
                Severity::Warning,
                format!("The drive {name} is much slower than it should be"),
                "It was busy with something else, it is nearly full, too hot, badly connected, or \
                 worn out.",
            )
            .evidence("Reading", speed(self.read))
            .evidence("Writing", speed(self.write))
            .evidence("Answers in", format!("{:.2} ms, one in a hundred in {:.1} ms", self.answer, self.worst_answer))
            .step("Close programs that use it, and test it again.")
            .step("Look at the findings about storage: its health, its temperature and its free space.")
            .step("If it is still slow, try another slot or cable."),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> DriveTest {
        DriveTest {
            letter: "C:".into(),
            model: "Contoso SSD".into(),
            solid_state: Some(true),
            bus: "NVMe".into(),
            write: 3e9,
            read: 5e9,
            answer: 0.06,
            worst_answer: 0.2,
            finished: true,
            ..DriveTest::default()
        }
    }

    #[test]
    fn measures_a_real_file_and_leaves_nothing_behind() {
        let path = std::env::temp_dir().join(format!("vdr-drive-{}.tmp", std::process::id()));
        let mut steps = Vec::new();
        let mut last = DriveTest::default();
        measure(&path, 64 << 20, DriveTest::default(), &mut |s| {
            if steps.last() != Some(&s.step) {
                steps.push(s.step.clone());
            }
            last = s.clone();
            true
        });
        assert_eq!(steps, ["Writing", "Reading", "Looking for small pieces"]);
        assert!(last.finished && last.problem.is_none() && last.wrong == 0, "{last:?}");
        assert!(last.read > 1e6 && last.write > 1e6 && last.answer > 0.0, "{last:?}");
        assert!(!path.exists());
    }

    #[test]
    fn can_be_stopped() {
        let path = std::env::temp_dir().join(format!("vdr-drive-stop-{}.tmp", std::process::id()));
        let mut last = DriveTest::default();
        measure(&path, 64 << 20, DriveTest::default(), &mut |s| {
            last = s.clone();
            false
        });
        assert!(!last.finished && !path.exists());
    }

    #[test]
    fn places_that_cannot_be_written_to() {
        let mut last = DriveTest::default();
        measure(Path::new(r"C:\no such folder\x.tmp"), 64 << 20, DriveTest::default(), &mut |s| {
            last = s.clone();
            true
        });
        assert!(last.problem.as_ref().unwrap().starts_with("No file could be made"));
        assert!(matches!(last.judge(true), Verdict::Unknown(_)), "says nothing about the drive");
    }

    #[test]
    fn a_drive_that_fails_is_not_a_drive_that_cannot_be_tested() {
        let after = |code: u32| {
            let mut test = DriveTest { finished: false, ..good() };
            let e = windows::Win32::Foundation::WIN32_ERROR(code).to_hresult().into();
            test.failed("read from", &e);
            test.judge(true)
        };
        // Data error (cyclic redundancy check).
        let Verdict::Bad(found) = after(23) else { panic!() };
        found.iter().for_each(Finding::assert_complete);
        assert_eq!((found[0].severity, found.len()), (Severity::Serious, 1));
        assert!(found[0].evidence[0].value.starts_with("It could not be read from: "));
        assert!(matches!(after(112), Verdict::Unknown(_)), "it is only full");
    }

    #[test]
    fn content_is_different_everywhere() {
        let (mut a, mut b) = (vec![0u8; 64], vec![0u8; 64]);
        content(1, &mut a);
        content(2, &mut b);
        assert_ne!(a, b);
        content(1, &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn slow_drives() {
        assert!(matches!(good().judge(true), Verdict::Good(t) if t.ends_with("as it should be.")));
        let slow = DriveTest { read: 90e6, ..good() };
        let Verdict::Bad(found) = slow.judge(true) else { panic!() };
        found.iter().for_each(Finding::assert_complete);
        assert_eq!(found[0].severity, Severity::Warning);
        // The same is fine for a hard disk.
        let disk = DriveTest { bus: "SATA".into(), solid_state: Some(false), answer: 9.0, ..slow };
        assert!(matches!(disk.judge(true), Verdict::Good(_)));
    }

    #[test]
    fn detects_a_planted_bit_flip_in_a_real_file() {
        let path = std::env::temp_dir().join(format!("vdr-drive-flip-{}.tmp", std::process::id()));
        let file = TestFile::new(&path).unwrap();
        let mut state = DriveTest::default();
        let size = 3 * PIECE as u64;
        stream(&file, size, true, &mut state, &mut |_| true).unwrap().unwrap();
        // Change just the last bit of the middle piece, leaving both neighbours intact.
        let mut memory = Aligned::new(SMALL);
        let buffer = memory.bytes(SMALL);
        let at = (2 * PIECE - SMALL) as u64;
        let event = event().unwrap();
        file.transfer(at, buffer, false, &event).unwrap();
        buffer[SMALL - 1] ^= 0x80;
        file.transfer(at, buffer, true, &event).unwrap();
        stream(&file, size, false, &mut state, &mut |_| true).unwrap().unwrap();
        drop(file);
        assert!(!path.exists());
        assert_eq!(state.wrong, 1);
        let Verdict::Bad(found) = state.judge(true) else { panic!() };
        found.iter().for_each(Finding::assert_complete);
        assert_eq!(found[0].severity, Severity::Critical);
    }
}
