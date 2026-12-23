//! Lets every core do sums whose results are known, and looks for a wrong one.
//!
//! All cores at once make it hot. One core alone runs the fastest, which is where worn processors
//! fail first. So it does both in turns.

use super::{State, Verdict, Watch};
use crate::model::finding::{Area, Finding, Severity, join_some};
use crate::model::format::{count, duration, plural};
use crate::model::known;
use crate::sys::cpu::{Cpu, Logical};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::System::SystemInformation::GROUP_AFFINITY;
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadGroupAffinity};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Processor {
    pub name: String,
    pub seconds: f64,
    pub planned: f64,
    /// One for each thread of the processor.
    pub threads: Vec<Thread>,
    /// The only one at work right now, or nothing while all of them are.
    pub alone: Option<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    /// Two threads can share a core.
    pub core: u16,
    pub efficient: bool,
    pub right: u64,
    pub wrong: u64,
}

/// The sums, and what they have to come to. The numbers come from a second program, written in
/// Python after the description of these, so that a broken processor cannot confirm itself.
const SUMS: [(fn() -> u64, u64); 4] = [
    (whole_numbers, 0x87C3_234A_DCE4_F852),
    (fractions, 0x55A6_1E74_5F84_29AB),
    (packing, 0xF9C3_5F2E_7008_36BB),
    (sorting, 0x07BF_C096_2BA9_9619),
];

struct Noise(u64);

impl Noise {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn mix(sum: u64, value: u64) -> u64 {
    (sum ^ value).wrapping_mul(0x0000_0100_0000_01B3).rotate_left(23)
}

fn whole_numbers() -> u64 {
    let mut noise = Noise(0x1234_5678_9ABC_DEF1);
    let mut table: Vec<u64> = (0..4096).map(|_| noise.next()).collect();
    let mut sum = 0xCBF2_9CE4_8422_2325;
    for round in 0..160u64 {
        for i in 0..table.len() {
            let other = table[(i * 7 + round as usize) & 4095];
            let a = table[i].wrapping_mul(other | 1).rotate_left((other & 63) as u32);
            table[i] = a ^ (a >> 29) ^ round;
            sum = mix(sum, table[i]);
        }
    }
    sum
}

/// Steps through a system that never settles, so a single wrong bit grows until nobody can miss
/// it. The rules for these numbers are strict, so every processor gets the same.
fn fractions() -> u64 {
    let mut x: Vec<f64> = (0..2048).map(|i| 0.1 + i as f64 / 4096.0).collect();
    let mut y: Vec<f64> = x.iter().map(|v| 1.0 - v).collect();
    for _ in 0..500 {
        for (a, b) in x.iter_mut().zip(&mut y) {
            let next = 3.99 * *a * (1.0 - *a);
            *b = (*b + next * 0.5) / 1.5;
            *a = next;
        }
    }
    x.iter().zip(&y).fold(17, |sum, (a, b)| mix(mix(sum, a.to_bits()), b.to_bits()))
}

/// Packs text and unpacks it again. Unpacking games and programs is what worn processors get wrong.
fn packing() -> u64 {
    let mut noise = Noise(0xFEED_FACE_CAFE_BEEF);
    let words: Vec<Vec<u8>> = (0..64)
        .map(|_| (0..3 + noise.next() % 9).map(|_| b'a' + (noise.next() % 26) as u8).collect())
        .collect();
    let mut text = Vec::with_capacity(70_000);
    while text.len() < 65_536 {
        text.extend(&words[(noise.next() % 64) as usize]);
        text.push(b' ');
    }
    let packed = pack(&text);
    let same = unpack(&packed) == text;
    packed.iter().fold(u64::from(same), |sum, b| mix(sum, u64::from(*b)))
}

/// Either a letter, or how far back and how long something is the same.
fn pack(text: &[u8]) -> Vec<u8> {
    let mut seen = vec![usize::MAX; 1 << 13];
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let mut found = (0, 0);
        if at + 4 <= text.len() {
            let four = u32::from_le_bytes(text[at..at + 4].try_into().unwrap());
            let slot = (four.wrapping_mul(2_654_435_761) >> 19) as usize;
            let before = std::mem::replace(&mut seen[slot], at);
            if before != usize::MAX && at - before < 65_536 {
                let same = text[before..].iter().zip(&text[at..]).take_while(|(a, b)| a == b);
                found = (at - before, same.take(255).count());
            }
        }
        match found {
            (back, long @ 5..) => {
                out.push(1);
                out.extend((back as u16).to_le_bytes());
                out.push(long as u8);
                at += long;
            }
            _ => {
                out.extend([0, text[at]]);
                at += 1;
            }
        }
    }
    out
}

fn unpack(packed: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(70_000);
    let mut at = 0;
    while let Some(kind) = packed.get(at) {
        if *kind == 0 {
            out.extend(packed.get(at + 1));
            at += 2;
        } else {
            let Some(&[a, b, long]) = packed.get(at + 1..at + 4) else { break };
            let back = u16::from_le_bytes([a, b]) as usize;
            for _ in 0..long {
                // A wrong number must lead to a wrong result, not to a crash.
                let letter = out.len().checked_sub(back).and_then(|i| out.get(i)).copied();
                out.push(letter.unwrap_or(0));
            }
            at += 4;
        }
    }
    out
}

fn sorting() -> u64 {
    let mut noise = Noise(0x0DDB_1A5E_5BAD_5EED);
    let mut list: Vec<u64> = (0..40_000).map(|_| noise.next() >> 20).collect();
    list.sort_unstable();
    list.iter().step_by(97).fold(3, |sum, n| mix(sum, *n))
}

/// Keeps this thread on one thread of the processor.
fn stay_on(l: &Logical) {
    let place = GROUP_AFFINITY { Mask: 1usize << l.number, Group: l.group, ..Default::default() };
    unsafe {
        let _ = SetThreadGroupAffinity(GetCurrentThread(), &place, None);
    }
}

pub fn run(time: Duration, watch: Watch<'_, Processor>) {
    run_with(time, &|_, result| result, watch);
}

/// All at once for this long, then each core alone.
const TOGETHER: Duration = Duration::from_secs(20);
const ALONE: Duration = Duration::from_millis(1200);

/// `sabotage` gets every result, so a test can break one.
fn run_with(
    time: Duration,
    sabotage: &(dyn Fn(usize, u64) -> u64 + Sync),
    watch: Watch<'_, Processor>,
) {
    const NOBODY: usize = usize::MAX;
    let begin = Instant::now();
    let cpu = Cpu::read();
    let mut state = Processor {
        name: cpu.name,
        planned: time.as_secs_f64(),
        threads: cpu
            .logical
            .iter()
            .map(|l| Thread { core: l.core, efficient: l.efficient, ..Thread::default() })
            .collect(),
        ..Processor::default()
    };
    // The first thread of each core. The second one would not make it any faster.
    let mut firsts: Vec<usize> = Vec::new();
    for (i, l) in cpu.logical.iter().enumerate() {
        if firsts.iter().all(|f| cpu.logical[*f].core != l.core) {
            firsts.push(i);
        }
    }
    let counts: Vec<(AtomicU64, AtomicU64)> =
        cpu.logical.iter().map(|_| (AtomicU64::new(0), AtomicU64::new(0))).collect();
    let stop = AtomicBool::new(false);
    // Which one works alone. Everybody does while it is nobody.
    let alone = AtomicUsize::new(NOBODY);
    std::thread::scope(|scope| {
        for (i, l) in cpu.logical.iter().enumerate() {
            let (stop, alone, counts) = (&stop, &alone, &counts);
            scope.spawn(move || {
                stay_on(l);
                let mut turn = i;
                while !stop.load(Ordering::Relaxed) {
                    let who = alone.load(Ordering::Relaxed);
                    if who != NOBODY && who != i {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    let (sum, expected) = SUMS[turn % SUMS.len()];
                    let result = sabotage(i, std::hint::black_box(sum)());
                    let (right, wrong) = &counts[i];
                    (if result == expected { right } else { wrong })
                        .fetch_add(1, Ordering::Relaxed);
                    turn += 1;
                }
            });
        }
        let mut phase = Instant::now();
        let mut next = 0;
        while begin.elapsed() < time {
            std::thread::sleep(Duration::from_millis(100));
            let now = alone.load(Ordering::Relaxed);
            let long = if now == NOBODY { TOGETHER } else { ALONE };
            if phase.elapsed() >= long {
                // After the last one, all of them again.
                let who = firsts.get(next).copied().unwrap_or(NOBODY);
                next = if who == NOBODY { 0 } else { next + 1 };
                alone.store(who, Ordering::Relaxed);
                phase = Instant::now();
            }
            state.alone = Some(alone.load(Ordering::Relaxed)).filter(|who| *who != NOBODY);
            note(&mut state, &counts, begin);
            if !watch(&state) {
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
    });
    note(&mut state, &counts, begin);
    watch(&state);
}

fn note(state: &mut Processor, counts: &[(AtomicU64, AtomicU64)], begin: Instant) {
    state.seconds = begin.elapsed().as_secs_f64();
    for (thread, (right, wrong)) in state.threads.iter_mut().zip(counts) {
        thread.right = right.load(Ordering::Relaxed);
        thread.wrong = wrong.load(Ordering::Relaxed);
    }
}

impl State for Processor {
    fn progress(&self) -> f32 {
        if self.planned <= 0.0 { 0.0 } else { (self.seconds / self.planned).min(1.0) as f32 }
    }

    fn judge(&self, complete: bool) -> Verdict {
        let right: u64 = self.threads.iter().map(|t| t.right).sum();
        let wrong: u64 = self.threads.iter().map(|t| t.wrong).sum();
        if wrong == 0 {
            if !complete && self.seconds < 30.0 {
                return super::too_early();
            }
            return Verdict::Good(format!(
                "All {} sums were right in {}. A worn processor often fails only now and then, so a \
                 longer test says more.",
                count(right),
                duration(self.seconds)
            ));
        }
        let mut cores: Vec<u16> =
            self.threads.iter().filter(|t| t.wrong > 0).map(|t| t.core).collect();
        cores.dedup();
        let names: Vec<String> = cores.iter().map(|c| format!("core {c}")).collect();
        let mut out = Finding::new(
            "processor-test",
            Area::Stability,
            Severity::Critical,
            format!("The processor got {} wrong", plural(wrong as usize, "sum", "sums")),
            "A healthy processor never does. Programs and Windows crash because of this, and files \
             get damaged without anybody noticing.",
        )
        .evidence("Where", join_some(&names, 6))
        .evidence("Right", count(right))
        .evidence("Wrong", count(wrong))
        .step("Take back any overclocking in the BIOS, also that of the memory (XMP, EXPO), and run this test again.")
        .step("Check that its cooler sits firmly and the fan turns.");
        out = if known::wears_out(&self.name) {
            out.step(
                "This processor is of a series that wears out from too much voltage. Install the \
                 newest BIOS, then ask the shop or Intel for another one. Intel extended the \
                 warranty of these by two years, to at most five.",
            )
        } else {
            out.step("If it still gets sums wrong, have the processor replaced under warranty.")
        };
        Verdict::Bad(vec![out])
    }
}

/// The finding when the test program itself broke off.
pub fn crashed(what: &str, code: u32) -> Finding {
    Finding::new(
        "trial-crashed",
        Area::Stability,
        Severity::Serious,
        format!("The test of the {what} crashed"),
        "It is a small program that does nothing but simple sums over and over. If it cannot do \
         that, the processor or the memory is most likely unstable.",
    )
    .evidence("How it ended", super::crash_reason(code))
    .step("Run it again. If it crashes again, take back any overclocking, also that of the memory (XMP, EXPO).")
    .step("Then run both tests, of the memory and of the processor.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sums_come_to_what_they_must() {
        for (i, (sum, expected)) in SUMS.iter().enumerate() {
            let (first, second) = (sum(), sum());
            assert_eq!(first, second, "sum {i} is not always the same");
            assert_eq!(first, *expected, "sum {i} is {first:#018x}");
        }
    }

    #[test]
    fn packing_makes_it_smaller_and_loses_nothing() {
        let text =
            b"one fish two fish red fish blue fish one fish two fish red fish blue fish".repeat(20);
        let packed = pack(&text);
        assert!(packed.len() < text.len() / 2, "{} of {}", packed.len(), text.len());
        assert_eq!(unpack(&packed), text);
        // What comes out of a broken processor must not take this program down.
        assert_eq!(unpack(&[1, 255, 255, 3]), [0, 0, 0]);
        assert!(unpack(&[1, 2]).is_empty());
    }

    #[test]
    fn a_healthy_processor_passes_and_a_bad_core_is_named() {
        let test = |sabotage: &(dyn Fn(usize, u64) -> u64 + Sync)| {
            let mut last = Processor::default();
            run_with(Duration::from_millis(900), sabotage, &mut |s| {
                last = s.clone();
                true
            });
            last
        };
        let good = test(&|_, result| result);
        assert!(good.threads.iter().map(|t| t.right).sum::<u64>() > 10, "{good:?}");
        assert!(matches!(good.judge(true), Verdict::Good(text) if text.starts_with("All ")));
        // One thread of the processor flips a bit in every result.
        let bad = test(&|thread, result| if thread == 1 { result ^ 4 } else { result });
        let Verdict::Bad(found) = bad.judge(true) else { panic!("{bad:?}") };
        found.iter().for_each(Finding::assert_complete);
        let core = bad.threads[1].core;
        assert_eq!(found[0].evidence[0].value, format!("core {core}"));
        assert_eq!(bad.threads.iter().filter(|t| t.wrong > 0).count(), 1);
    }

    #[test]
    fn advice_fits_the_processor() {
        let thread = Thread { wrong: 1, ..Thread::default() };
        let of = |name: &str| {
            let state =
                Processor { name: name.into(), threads: vec![thread], ..Processor::default() };
            match state.judge(true) {
                Verdict::Bad(found) => found[0].steps.join(" "),
                other => panic!("{other:?}"),
            }
        };
        assert!(of("Intel(R) Core(TM) i7-14700K").contains("Intel extended the warranty"));
        assert!(!of("AMD Ryzen 7 7700X").contains("Intel"));
        assert!(
            crashed("processor", 0xC000_0005).evidence[0].value.contains("invalid memory access")
        );
    }
}
