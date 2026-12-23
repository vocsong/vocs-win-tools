//! How fast this is next to what comes with Windows, on this PC:
//!
//! ```text
//! cargo test --release --lib bench -- --ignored --nocapture --test-threads 1
//! ```
//!
//! Both sides do the same work on the same files, take turns, and are checked to have come to the
//! same result. The first turn of each only warms up the disk cache and is not counted.

use crate::model::query::Query;
use crate::model::sort;
use crate::model::walk::{self, Cancel, Found, Measured};
use crate::sys::com::Com;
use crate::sys::testing::Scratch;
use crate::sys::{Wide, list};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::Instant;

const TURNS: usize = 5;

#[derive(Debug, Default, PartialEq)]
struct Sample {
    count: usize,
    bytes: Option<u64>,
    paths: Vec<PathBuf>,
}

impl Sample {
    fn count(count: usize) -> Self {
        Self { count, ..Self::default() }
    }

    fn paths(paths: Vec<PathBuf>) -> Self {
        Self { count: paths.len(), paths, ..Self::default() }
    }
}

type Work<'a> = Box<dyn FnMut() -> Sample + 'a>;

fn compare(what: &str, alike: f64, mut ours: Work<'_>, windows: &str, mut theirs: Work<'_>) {
    let mut times = [Vec::new(), Vec::new()];
    let mut counts = [0, 0];
    for turn in 0..=TURNS {
        let mut results = [Sample::default(), Sample::default()];
        let mut elapsed = [0.0; 2];
        for side in if turn % 2 == 0 { [0, 1] } else { [1, 0] } {
            let begin = Instant::now();
            results[side] = if side == 0 { ours() } else { theirs() };
            elapsed[side] = begin.elapsed().as_secs_f64() * 1000.0;
            results[side].paths.sort_unstable();
            counts[side] = results[side].count;
        }
        let [a, b] = counts.map(|n| n as f64);
        assert!(
            a > 0.0 && (a - b).abs() <= a.max(b) * alike,
            "{what}: different counts on turn {turn}: {counts:?}"
        );
        assert_eq!(results[0].bytes, results[1].bytes, "{what}: different bytes on turn {turn}");
        assert_eq!(results[0].paths, results[1].paths, "{what}: different paths on turn {turn}");
        if turn > 0 {
            times[0].push(elapsed[0]);
            times[1].push(elapsed[1]);
        }
    }
    let shown = times.map(|mut t| {
        t.sort_by(f64::total_cmp);
        [t[t.len() / 2], t[0], t[t.len() - 1]].map(|t| format!("{t:.1}")).join("/")
    });
    println!("BENCH|{what}|ms|{}|{}|{windows}|{}|{}", shown[0], counts[0], shown[1], counts[1]);
}

#[test]
#[should_panic(expected = "different counts on turn 1")]
fn a_bad_early_sample_cannot_hide_behind_the_final_pair() {
    let mut turn = 0;
    compare(
        "count",
        0.0,
        Box::new(move || {
            turn += 1;
            Sample::count(if turn == 2 { 7 } else { 10 })
        }),
        "reference",
        Box::new(|| Sample::count(10)),
    );
}

#[test]
#[should_panic(expected = "different bytes")]
fn size_requires_identical_byte_totals() {
    let sample = |n| Sample { bytes: Some(n), ..Sample::count(1) };
    compare("size", 0.0, Box::new(|| sample(1)), "reference", Box::new(|| sample(2)));
}

fn found(root: &Path, query: &str) -> Vec<PathBuf> {
    let (out, results) = channel();
    walk::search(root, Query::parse(query), true, Cancel::default(), out, || {});
    let mut paths = Vec::new();
    for result in results {
        match result {
            Found::Some(list) => paths.extend(list.iter().map(|e| e.path(root))),
            Found::Done { more, partial, .. } => assert!(!more && !partial, "incomplete search"),
        }
    }
    paths
}

fn lines(command: &mut Command) -> Sample {
    let out = command.output().expect("comes with Windows");
    assert!(out.status.success(), "reference command failed: {:?}", out.status);
    let text = String::from_utf8(out.stdout).expect("reference paths need UTF-8 output");
    Sample::paths(text.lines().filter(|s| !s.is_empty()).map(PathBuf::from).collect())
}

/// The names in a folder through the interface that Explorer gets them from.
fn through_the_shell(folder: &Path) -> usize {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName,
        SIGDN_PARENTRELATIVEPARSING,
    };
    let name = Wide::new(folder);
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(name.as_pcwstr(), None).unwrap();
        let all: IEnumShellItems = item.BindToHandler(None, &BHID_EnumItems).unwrap();
        let mut n = 0;
        loop {
            let mut some = [None];
            let mut got = 0;
            if all.Next(&mut some, Some(&mut got)).is_err() || got == 0 {
                return n;
            }
            let text =
                some[0].as_ref().unwrap().GetDisplayName(SIGDN_PARENTRELATIVEPARSING).unwrap();
            assert!(!text.is_null());
            CoTaskMemFree(Some(text.0.cast()));
            n += 1;
        }
    }
}

/// Real source code: every crate that this was built from.
fn crates() -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap();
    Path::new(&home).join(r".cargo\registry\src")
}

#[test]
#[ignore = "measures how fast this PC is"]
fn bench_reading() {
    let _com = Com::shell();
    let system = Path::new(r"C:\Windows\System32");
    let sorted = || {
        let e = list::read(system).unwrap();
        sort::order(&e, (0..e.len() as u32).collect(), Default::default()).len()
    };
    compare(
        "List a folder with 5,000 entries",
        0.02,
        Box::new(|| Sample::count(sorted())),
        "Windows shell",
        Box::new(|| Sample::count(through_the_shell(system))),
    );
    let code = crates();
    compare(
        "Find files by name in a source tree",
        0.0,
        Box::new(|| {
            let mut paths = found(&code, "*build.rs");
            paths.extend(std::fs::read_dir(&code).unwrap().flatten().map(|e| e.path()).filter(
                |p| p.file_name().unwrap().to_string_lossy().to_lowercase().ends_with("build.rs"),
            ));
            Sample::paths(paths)
        }),
        "dir /s",
        Box::new(|| {
            let mut dir = Command::new("cmd");
            lines(dir.args(["/d", "/c", "dir", "/s", "/b", "/a"]).arg(code.join("*build.rs")))
        }),
    );
    compare(
        "Find a word inside source files",
        0.0,
        Box::new(|| Sample::paths(found(&code, "text:catch_unwind ext:rs"))),
        "findstr /s",
        Box::new(|| {
            let mut find = Command::new("findstr");
            lines(find.args(["/s", "/m", "/i", "/l", "/c:catch_unwind"]).arg(code.join("*.rs")))
        }),
    );
    compare(
        "Add up a source tree",
        0.0,
        Box::new(|| {
            let last = Mutex::new(Measured::default());
            walk::measure(&code, &Cancel::default(), |m| *last.lock().unwrap() = m);
            let measured = last.into_inner().unwrap();
            assert!(measured.done && !measured.partial);
            Sample { bytes: Some(measured.logical), ..Sample::count(measured.files as usize) }
        }),
        "robocopy /l",
        Box::new(|| {
            // Only counts and adds up. Nothing is copied.
            let mut robocopy = Command::new("robocopy");
            let nowhere = std::env::temp_dir().join("vocs-explorer-nowhere");
            let how = ["/l", "/e", "/bytes", "/nfl", "/ndl", "/njh", "/r:0", "/w:0", "/xj"];
            let out = robocopy.arg(&code).arg(nowhere).args(how).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(out.status.code().is_some_and(|n| (0..8).contains(&n)));
            let total = |label: &str| -> u64 {
                let row = text.lines().find(|l| l.trim_start().starts_with(label)).expect("a sum");
                row.split_whitespace().nth(2).unwrap().parse().unwrap()
            };
            Sample { bytes: Some(total("Bytes :")), ..Sample::count(total("Files :") as usize) }
        }),
    );
}

#[test]
#[ignore = "measures how fast this PC is"]
fn bench_deleting() {
    use crate::sys::bin::{self, Tally};
    use crate::sys::ops::{Op, Owner};
    use rayon::prelude::*;
    const FOLDERS: usize = 150;
    const EACH: usize = 40;
    let s = Scratch::new("bench-bin");
    let made = bin::tests::pretend(&s);
    let folder = s.path().join(r"$Recycle.Bin\S-1-5-21-test");
    let fill = || {
        (0..FOLDERS).into_par_iter().for_each(|f| {
            let folder = folder.join("$RAAA").join(format!("{}", f % 20)).join(format!("{f}"));
            std::fs::create_dir_all(&folder).unwrap();
            (0..EACH).for_each(|i| {
                std::fs::write(folder.join(format!("{i}.js")), [b'x'; 3000]).unwrap();
            });
        });
        std::fs::write(folder.join("$IAAA"), b"note").unwrap();
    };
    // Filling takes time too, which is not what this is about, so it is timed by itself.
    let mut times = [Vec::new(), Vec::new()];
    for turn in 0..TURNS {
        for side in if turn % 2 == 0 { [0, 1] } else { [1, 0] } {
            fill();
            let begin = Instant::now();
            if side == 0 {
                let contents = bin::count(vec![made.clone()], &Tally::default());
                let tally = Tally::default();
                bin::empty(&contents, &tally);
                assert_eq!(tally.now().0 as usize, FOLDERS * EACH);
            } else {
                let quiet = Owner { window: 0, quiet: true };
                Op::Erase(vec![folder.join("$RAAA"), folder.join("$IAAA")]).run(quiet).unwrap();
            }
            times[side].push(begin.elapsed().as_secs_f64() * 1000.0);
            assert!(!folder.join("$RAAA").exists() && !folder.join("$IAAA").exists());
        }
    }
    let shown = times.map(|mut t| {
        t.sort_by(f64::total_cmp);
        [t[t.len() / 2], t[0], t[t.len() - 1]].map(|t| format!("{t:.1}")).join("/")
    });
    let n = FOLDERS * EACH;
    println!(
        "BENCH|Delete one tree of 6,000 small files|ms|{}|{n}|Windows shell|{}|{n}",
        shown[0], shown[1]
    );
}
