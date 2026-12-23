//! Writes patterns into the memory that is free and looks whether they are still the same.
//!
//! It cannot reach what Windows and other programs are using. A clean result is good news, but no
//! proof. A single wrong bit is proof enough of the opposite.

use super::{State, Verdict, Watch};
use crate::model::finding::{Area, Finding, Severity};
use crate::model::fix::{Fix, Page, Tool};
use crate::model::format::{bytes, count, plural};
use crate::sys::load;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualLock,
};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};

const GB: u64 = 1 << 30;
const BLOCK: usize = 64 << 20;
const WORDS: usize = BLOCK / 8;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// How much is being tested, and how much the PC has.
    pub bytes: u64,
    pub total: u64,
    /// Finished rounds through all patterns.
    pub rounds: u32,
    pub pattern: String,
    pub seconds: f64,
    pub planned: f64,
    pub errors: u64,
    /// The first few, for somebody who wants to see them.
    pub examples: Vec<Fault>,
    /// There was no room for a test.
    pub no_room: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    pub pattern: String,
    pub expected: u64,
    pub found: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pattern {
    Same(u64),
    /// Every place holds a number made from its own address, which finds wires that are mixed up.
    Address(u64),
    /// Looks random, but can be made again.
    Noise(u64),
}

const PATTERNS: [(&str, Pattern); 8] = [
    ("All off", Pattern::Same(0)),
    ("All on", Pattern::Same(u64::MAX)),
    ("Every other", Pattern::Same(0xAAAA_AAAA_AAAA_AAAA)),
    ("The others", Pattern::Same(0x5555_5555_5555_5555)),
    ("Addresses", Pattern::Address(0)),
    ("Addresses reversed", Pattern::Address(u64::MAX)),
    ("Noise", Pattern::Noise(0x9E37_79B9_7F4A_7C15)),
    ("More noise", Pattern::Noise(0xD1B5_4A32_D192_ED03)),
];

/// The names of all of them, in the order they are used.
pub fn patterns() -> [&'static str; 8] {
    PATTERNS.map(|(name, _)| name)
}

impl Pattern {
    /// What belongs into the place with this number.
    #[inline(always)]
    fn at(self, place: u64) -> u64 {
        match self {
            Self::Same(value) => value,
            Self::Address(flip) => place.wrapping_mul(0x0001_0001_0001_0001) ^ flip,
            Self::Noise(seed) => {
                // SplitMix64, which has no two places with the same number.
                let mut z = seed.wrapping_add(place.wrapping_mul(0x9E37_79B9_7F4A_7C15));
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^ (z >> 31)
            }
        }
    }

    /// `first` is the number of the first place in here.
    fn fill(self, words: &mut [u64], first: u64) {
        for (i, word) in words.iter_mut().enumerate() {
            // Must really go out to the memory, whatever the compiler thinks of it.
            unsafe { std::ptr::write_volatile(word, self.at(first + i as u64)) };
        }
    }

    fn verify(self, words: &[u64], first: u64, mut wrong: impl FnMut(u64, u64)) {
        for (i, word) in words.iter().enumerate() {
            let found = unsafe { std::ptr::read_volatile(word) };
            let expected = self.at(first + i as u64);
            if found != expected {
                wrong(expected, found);
            }
        }
    }
}

/// A piece of memory straight from Windows.
struct Block(*mut u64);

// SAFETY: every block is worked on by one thread at a time.
unsafe impl Send for Block {}
unsafe impl Sync for Block {}

impl Block {
    fn new() -> Option<Self> {
        unsafe {
            let at = VirtualAlloc(None, BLOCK, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
            if at.is_null() {
                return None;
            }
            // Keeps it from being moved to the page file. Works without it too, only less surely.
            let _ = VirtualLock(at, BLOCK);
            Some(Self(at.cast()))
        }
    }

    #[allow(clippy::mut_from_ref)]
    fn words(&self) -> &mut [u64] {
        // SAFETY: the block has this size, and the caller has it for itself.
        unsafe { std::slice::from_raw_parts_mut(self.0, WORDS) }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        unsafe {
            let _ = VirtualFree(self.0.cast(), 0, MEM_RELEASE);
        }
    }
}

/// As much as can be taken without anybody else noticing.
fn room(m: &load::Memory) -> u64 {
    let keep = (2 * GB).max(m.total / 10);
    let free = m.available.saturating_sub(keep);
    // Windows also has to promise it, and other programs need promises too.
    let promise = m.commit_limit.saturating_sub(m.commit).saturating_sub(4 * GB);
    free.min(promise)
}

/// Other programs are about to run out, of memory or of Windows' promises for it.
fn is_tight(m: &load::Memory) -> bool {
    m.available < GB || m.commit_limit.saturating_sub(m.commit) < 2 * GB
}

pub fn run(time: Duration, watch: Watch<'_, Memory>) {
    let now = load::memory().unwrap_or_default();
    run_with(time, room(&now), &|_| {}, watch);
}

/// `sabotage` gets every block after it was written, so a test can break something.
fn run_with(
    time: Duration,
    room: u64,
    sabotage: &(dyn Fn(&mut [u64]) + Sync),
    watch: Watch<'_, Memory>,
) {
    let begin = Instant::now();
    let total = load::memory().unwrap_or_default().total;
    let mut state = Memory { total, planned: time.as_secs_f64(), ..Memory::default() };
    unsafe {
        // Allows for as much locked memory. Fine if Windows says no.
        let size = room as usize;
        let _ =
            SetProcessWorkingSetSize(GetCurrentProcess(), size + (64 << 20), size + (256 << 20));
    }
    let mut blocks: Vec<Block> = (0..room as usize / BLOCK).map_while(|_| Block::new()).collect();
    if blocks.is_empty() {
        state.no_room = true;
        watch(&state);
        return;
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2)).min(12);
    let stop = AtomicBool::new(false);
    let faults: Mutex<Vec<Fault>> = Mutex::new(Vec::new());
    let errors = AtomicU64::new(0);
    'rounds: loop {
        for (name, pattern) in PATTERNS {
            // Others come first. Gives memory back when it gets tight.
            if load::memory().is_ok_and(|m| is_tight(&m)) && blocks.len() > 4 {
                blocks.truncate(blocks.len() * 3 / 4);
            }
            state.bytes = blocks.len() as u64 * BLOCK as u64;
            state.pattern = name.into();
            // All of it is written before any of it is read. By then nothing is left in the caches,
            // so what is read really comes from the memory.
            for write in [true, false] {
                let done = AtomicU64::new(0);
                let next = AtomicU64::new(0);
                std::thread::scope(|scope| {
                    for _ in 0..threads {
                        scope.spawn(|| {
                            loop {
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                let Some(block) = blocks.get(i as usize) else { break };
                                if stop.load(Ordering::Relaxed) {
                                    break;
                                }
                                let first = i * WORDS as u64;
                                if write {
                                    pattern.fill(block.words(), first);
                                    sabotage(block.words());
                                } else {
                                    pattern.verify(block.words(), first, |expected, found| {
                                        errors.fetch_add(1, Ordering::Relaxed);
                                        let mut list = faults.lock().unwrap();
                                        if list.len() < 20 {
                                            let pattern = name.to_owned();
                                            list.push(Fault { pattern, expected, found });
                                        }
                                    });
                                }
                                done.fetch_add(1, Ordering::Relaxed);
                            }
                        });
                    }
                    while done.load(Ordering::Relaxed) < blocks.len() as u64
                        && !stop.load(Ordering::Relaxed)
                    {
                        std::thread::sleep(Duration::from_millis(50));
                        state.seconds = begin.elapsed().as_secs_f64();
                        state.errors = errors.load(Ordering::Relaxed);
                        state.examples.clone_from(&faults.lock().unwrap());
                        // The first round is always finished, or it would have seen only a part.
                        let over = begin.elapsed() >= time && state.rounds > 0;
                        if !watch(&state) || over {
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                });
                if stop.load(Ordering::Relaxed) {
                    break 'rounds;
                }
            }
        }
        state.rounds += 1;
        if begin.elapsed() >= time {
            break;
        }
    }
    state.seconds = begin.elapsed().as_secs_f64();
    state.errors = errors.load(Ordering::Relaxed);
    state.examples.clone_from(&faults.lock().unwrap());
    watch(&state);
}

impl State for Memory {
    fn progress(&self) -> f32 {
        if self.planned <= 0.0 { 0.0 } else { (self.seconds / self.planned).min(1.0) as f32 }
    }

    fn judge(&self, complete: bool) -> Verdict {
        if self.no_room {
            return Verdict::Unknown(
                "There is not enough free memory for a test. Close some programs and try again."
                    .into(),
            );
        }
        if self.errors == 0 {
            let part = self.bytes as f64 * 100.0 / self.total.max(1) as f64;
            let how = match (complete || self.rounds > 0, self.rounds) {
                (false, _) => return super::too_early(),
                (_, n) => plural(n.max(1) as usize, "round", "rounds"),
            };
            return Verdict::Good(format!(
                "No mistake in {how} through {} of {} ({part:.0}%). The rest was in use, so this is \
                 good news, but no proof.",
                bytes(self.bytes),
                bytes(self.total),
            ));
        }
        let mut out = Finding::new(
            "memory-test",
            Area::Stability,
            Severity::Critical,
            format!("The memory made {}", plural(self.errors as usize, "mistake", "mistakes")),
            "Something came back different from what was written. That damages files without \
             anybody noticing, and makes programs and Windows crash.",
        )
        .evidence("Tested", format!("{} of {}", bytes(self.bytes), bytes(self.total)));
        for f in self.examples.iter().take(4) {
            let bits = (f.expected ^ f.found).count_ones();
            out = out.evidence(
                &f.pattern,
                format!(
                    "{:016X} became {:016X}, {}",
                    f.expected,
                    f.found,
                    plural(bits as usize, "bit", "bits")
                ),
            );
        }
        if self.errors > 4 {
            out = out.evidence("In all", count(self.errors));
        }
        Verdict::Bad(vec![
            out.step("Copy what matters to you to another drive or PC, while you can still trust most of it.")
                .step("Switch off XMP or EXPO in the BIOS and run this test again. If it is clean then, the memory was too fast.")
                .step("If not, take out all modules but one, and test them one after the other. Replace the one that makes mistakes.")
                .step("If every module makes mistakes, the processor or the motherboard is at fault.")
                .fix(Fix::Open(Page::Tool(Tool::MemoryDiagnostic))),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_find_a_single_bit() {
        for (name, pattern) in PATTERNS {
            let mut words = vec![0u64; 4096];
            pattern.fill(&mut words, 77);
            let count = |words: &[u64]| {
                let mut wrong = Vec::new();
                pattern.verify(words, 77, |expected, found| wrong.push(expected ^ found));
                wrong
            };
            assert!(count(&words).is_empty(), "{name}");
            words[1234] ^= 1 << 17;
            assert_eq!(count(&words), [1 << 17], "{name}");
        }
    }

    #[test]
    fn addresses_and_noise_differ_from_place_to_place() {
        for pattern in [Pattern::Address(0), Pattern::Noise(5)] {
            let mut seen: Vec<u64> = (0..10_000).map(|i| pattern.at(i)).collect();
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen.len(), 10_000, "{pattern:?}");
        }
    }

    fn test(sabotage: &(dyn Fn(&mut [u64]) + Sync)) -> Memory {
        let mut last = Memory::default();
        run_with(Duration::ZERO, 3 * BLOCK as u64, sabotage, &mut |s| {
            last = s.clone();
            true
        });
        last
    }

    #[test]
    fn good_memory_passes() {
        let state = test(&|_| {});
        assert_eq!((state.errors, state.rounds, state.bytes), (0, 1, 3 * BLOCK as u64));
        let Verdict::Good(text) = state.judge(true) else { panic!("{state:?}") };
        assert!(text.starts_with("No mistake in 1 round through 192 MB"), "{text}");
    }

    #[test]
    fn a_stuck_bit_is_found() {
        // Like a cell that always reads as one.
        let state = test(&|words| words[5000] |= 1 << 40);
        assert!(state.errors > 0 && !state.examples.is_empty());
        let Verdict::Bad(found) = state.judge(true) else { panic!("{state:?}") };
        found.iter().for_each(Finding::assert_complete);
        assert_eq!(found[0].severity, Severity::Critical);
        assert!(found[0].evidence[1].value.ends_with("1 bit"), "{:?}", found[0].evidence);
    }

    #[test]
    fn it_takes_only_what_nobody_needs() {
        let m = |available, commit| load::Memory {
            total: 32 * GB,
            available,
            commit,
            commit_limit: 40 * GB,
        };
        assert_eq!(room(&m(20 * GB, 10 * GB)), 20 * GB - 32 * GB / 10);
        assert_eq!(room(&m(20 * GB, 35 * GB)), GB, "little can still be promised");
        assert_eq!(room(&m(GB, 10 * GB)), 0);
        // And gives it back when that changes.
        assert!(!is_tight(&m(20 * GB, 10 * GB)));
        assert!(is_tight(&m(GB / 2, 10 * GB)) && is_tight(&m(20 * GB, 39 * GB)));
        assert!(
            matches!(Memory { no_room: true, ..Memory::default() }.judge(true), Verdict::Unknown(t) if t.contains("Close some"))
        );
    }

    #[test]
    fn stopping_it_early_says_so() {
        let state = Memory { bytes: GB, total: 32 * GB, ..Memory::default() };
        assert_eq!(state.judge(false), super::super::too_early());
    }
}
