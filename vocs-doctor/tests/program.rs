//! `vdr` as somebody runs it: what it prints, and what its exit code says.

use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Output};

/// A folder for the files of one test, gone again afterwards.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("vdr-program-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_vdr"))
            .args(args)
            .env("VOCS_DOCTOR_HOME", &self.0)
            .output()
            .expect("vdr starts")
    }

    /// The exit code, and what it wrote as JSON.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let out = self.run(args);
        let text = String::from_utf8(out.stdout).expect("UTF-8");
        let value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e} in {text}"));
        (out.status.code().unwrap(), value)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

#[test]
fn a_check_up_as_json_and_its_exit_code() {
    let home = Home::new("json");
    let (code, all) = home.json(&["check", "--json"]);
    let checks = all["checks"].as_array().unwrap();
    assert!(checks.len() > 75, "{} checks", checks.len());
    let words = ["fine", "found", "unknown", "needs admin"];
    assert!(checks.iter().all(|c| words.contains(&c["outcome"].as_str().unwrap())));
    let findings = all["findings"].as_array().unwrap();
    let problem = |f: &&Value| f["severity"] != "Tip";
    assert_eq!(code, i32::from(findings.iter().any(|f| problem(&f))), "{}", all["verdict"]);
    for f in findings {
        assert!(
            !f["title"].as_str().unwrap().is_empty() && !f["detail"].as_str().unwrap().is_empty()
        );
        let says_why = |part: &str| !f[part].as_array().unwrap().is_empty();
        assert!(says_why("evidence") || says_why("clues"), "{f} rests on nothing");
        assert!(says_why("steps"), "{f} does not say what to do");
    }
    assert!(!home.0.join("last.json").exists(), "only the app keeps check-ups");
}

#[test]
fn one_area_alone() {
    let home = Home::new("area");
    let (_, all) = home.json(&["all", "Storage", "--json"]);
    let checks = all.as_array().unwrap();
    assert!(checks.len() > 5 && checks.iter().all(|c| c["area"] == "Storage"));
}

#[test]
fn what_it_does_not_understand() {
    let home = Home::new("wrong");
    for args in [&["nonsense"][..], &["--wat"], &["check", "moon"], &["test", "drive", "1:"]] {
        let out = home.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty() && text(&out.stderr).starts_with("vdr: There is no "));
    }
    let help = home.run(&["help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(text(&help.stdout).contains("vdr test connection"));
}

/// The test runs in a copy of the program, so this only works with the real one.
#[test]
fn a_test_of_the_processor() {
    let home = Home::new("processor");
    let (code, all) = home.json(&["test", "processor", "-t", "2s", "--json"]);
    // The processor that runs this may really be broken. Then it has to say so.
    let good = all["outcome"] == "fine";
    assert_eq!(code, i32::from(!good), "{all}");
    let threads = all["measured"]["threads"].as_array().unwrap();
    assert_eq!(threads.len(), std::thread::available_parallelism().unwrap().get());
    assert!(threads.iter().any(|t| t["right"].as_u64() > Some(0)), "{all}");
    let kept = std::fs::read_to_string(home.0.join("tests.json")).unwrap();
    assert!(kept.contains("Processor"), "the app shows it too: {kept}");
}

#[test]
fn a_report_names_nobody() {
    let home = Home::new("report");
    let file = home.0.join("check-up.md");
    let out = home.run(&["report", file.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let report = std::fs::read_to_string(&file).unwrap().to_lowercase();
    assert!(report.starts_with("# check-up of a windows pc"));
    // Programs of this repository are nobody's name.
    let ours = ["doctor", "explorer", "spotlight", "taskmgr", "win-tools"];
    let body = ours.iter().fold(report, |text, tool| text.replace(&format!("vocs-{tool}"), ""));
    for var in ["USERNAME", "COMPUTERNAME"] {
        let name = std::env::var(var).unwrap_or_default().to_lowercase();
        let plain = ["user", "admin", "windows", "runneradmin"].contains(&name.as_str());
        let word = |c: char| !c.is_alphanumeric();
        assert!(name.len() < 3 || plain || !body.split(word).any(|w| w == name), "{var} is in it");
    }
}
