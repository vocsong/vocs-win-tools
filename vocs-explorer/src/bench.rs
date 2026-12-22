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

/// What was done, and how much of it.
type Work<'a> = Box<dyn FnMut() -> usize + 'a>;

/// Prints one line for `bench/report.py`. `alike` says how close the results have to be.
fn compare(what: &str, alike: f64, mut ours: Work<'_>, windows: &str, mut theirs: Work<'_>) {
    let mut times = [Vec::new(), Vec::new()];
    let mut results = [0, 0];
    for turn in 0..=TURNS {
        // Who goes first changes, as whoever is second finds the disk cache warmer.
        for side in if turn % 2 == 0 { [0, 1] } else { [1, 0] } {
            let begin = Instant::now();
            results[side] = if side == 0 { ours() } else { theirs() };
            if turn > 0 {
                times[side].push(begin.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
    let [a, b] = results.map(|n| n as f64);
    assert!(a > 0.0 && (a - b).abs() <= a.max(b) * alike, "{what}: not the same work, {results:?}");
    let shown = times.map(|mut t| {
        t.sort_by(f64::total_cmp);
        [t[t.len() / 2], t[0], t[t.len() - 1]].map(|t| format!("{t:.1}")).join("/")
    });
    println!("BENCH|{what}|ms|{}|{}|{windows}|{}|{}", shown[0], results[0], shown[1], results[1]);
}

fn found(root: &Path, query: &str) -> usize {
    let (out, results) = channel();
    walk::search(root, Query::parse(query), true, Cancel::default(), out, || {});
    let count = |f| if let Found::Some(list) = f { list.len() } else { 0 };
    results.into_iter().map(count).sum()
}

fn lines(command: &mut Command) -> usize {
    let out = command.output().expect("comes with Windows");
    out.stdout.split(|b| *b == b'\n').filter(|l| l.len() > 2).count()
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
        Box::new(sorted),
        "Windows shell",
        Box::new(|| through_the_shell(system)),
    );
    let code = crates();
    compare(
        "Find files by name in a source tree",
        0.001,
        Box::new(|| found(&code, "*build.rs") + usize::from(code.join("build.rs").exists())),
        "dir /s",
        Box::new(|| {
            let mut dir = Command::new("cmd");
            lines(dir.args(["/d", "/c", "dir", "/s", "/b", "/a"]).arg(code.join("*build.rs")))
        }),
    );
    compare(
        "Find a word inside source files",
        0.03,
        Box::new(|| found(&code, "text:catch_unwind ext:rs")),
        "findstr /s",
        Box::new(|| {
            let mut find = Command::new("findstr");
            lines(find.args(["/s", "/m", "/i", "/l", "/c:catch_unwind"]).arg(code.join("*.rs")))
        }),
    );
    compare(
        "Add up a source tree",
        0.001,
        Box::new(|| {
            let last = Mutex::new(Measured::default());
            walk::measure(&code, &Cancel::default(), |m| *last.lock().unwrap() = m);
            last.into_inner().unwrap().files as usize
        }),
        "robocopy /l",
        Box::new(|| {
            // Only counts and adds up. Nothing is copied.
            let mut robocopy = Command::new("robocopy");
            let nowhere = std::env::temp_dir().join("vocs-explorer-nowhere");
            let how = ["/l", "/e", "/bytes", "/nfl", "/ndl", "/njh", "/r:0", "/w:0", "/xj"];
            let out = robocopy.arg(&code).arg(nowhere).args(how).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let files =
                text.lines().find(|l| l.trim_start().starts_with("Files :")).expect("a sum");
            files.split_whitespace().nth(2).unwrap().parse().unwrap()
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
                Op::Erase(vec![folder.join("$RAAA")]).run(quiet).unwrap();
            }
            times[side].push(begin.elapsed().as_secs_f64() * 1000.0);
            assert!(!folder.join("$RAAA").exists());
        }
    }
    let shown = times.map(|mut t| {
        t.sort_by(f64::total_cmp);
        [t[t.len() / 2], t[0], t[t.len() - 1]].map(|t| format!("{t:.1}")).join("/")
    });
    let n = FOLDERS * EACH;
    println!(
        "BENCH|Empty a recycle bin with 6,000 small files|ms|{}|{n}|Windows shell|{}|{n}",
        shown[0], shown[1]
    );
}
