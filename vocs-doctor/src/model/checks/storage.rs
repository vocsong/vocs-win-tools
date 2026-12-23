//! Drives, the file systems on them, and how full they are.

use super::{Check, Judged, check, day, fine, found, known, moment, times};
use crate::model::facts::Facts;
use crate::model::finding::{Area, Finding, Outcome, Severity, join, join_some};
use crate::model::fix::{Action, Fix, Page, Tool, Trial};
use crate::model::format::{bytes, count, plural};
use crate::model::happenings::{Trouble, What};
use crate::model::known::firmware;
use crate::sys::drives::{Alarm, Drive};
use crate::sys::space::Kind;
use crate::sys::system_drive;

const AREA: Area = Area::Storage;
const GB: u64 = 1 << 30;

pub const CHECKS: &[Check] = &[
    check("drive-health", AREA, "Health of the drives", health),
    check("drive-heat", AREA, "Temperature of the drives", heat),
    check("firmware", AREA, "Firmware of the drives", drive_firmware),
    check("drive-errors", AREA, "Errors of the drives", errors),
    check("file-system", AREA, "Damaged file systems", file_system),
    check("full-drives", AREA, "Free space", full),
    check("reclaimable", AREA, "What could be cleaned up", reclaimable),
];

/// One reason to worry about a drive.
type Worry = (Severity, String);

fn windows_state(f: &Facts, d: &Drive) -> Option<u64> {
    let mut states = f.verdicts.iter().flatten().filter(|(m, _)| *m == d.model);
    let state = states.next()?.1;
    (states.next().is_none() && f.drives.iter().filter(|other| other.model == d.model).count() == 1)
        .then_some(state)
}

fn worries(f: &Facts, d: &Drive) -> Vec<Worry> {
    let h = &d.health;
    let mut out: Vec<Worry> = Vec::new();
    match h.alarm {
        Some(Alarm::ReadOnly) => {
            out.push((Severity::Critical, "it no longer accepts any data".into()));
        }
        Some(Alarm::Unreliable) => {
            out.push((Severity::Critical, "it says itself that it is no longer reliable".into()));
        }
        Some(Alarm::Failing) => {
            out.push((Severity::Critical, "it says itself that it will fail soon".into()));
        }
        _ => {}
    }
    let errors = h.errors.unwrap_or(0);
    let spare = h.spare.unwrap_or(100);
    if spare <= h.least_spare.unwrap_or(0).max(20) {
        out.push((Severity::Critical, format!("only {spare}% of its spare blocks are left")));
    } else if spare < 60 || (errors > 0 && spare < 90) {
        out.push((Severity::Serious, format!("only {spare}% of its spare blocks are left")));
    }
    if errors > 0 {
        // A handful in years, with all spare blocks still there, is no trend.
        let severity =
            if errors < 10 && spare >= 95 { Severity::Warning } else { Severity::Serious };
        let times = if errors == 1 { "time" } else { "times" };
        out.push((
            severity,
            format!("it could not read or write data correctly {} {times}", count(errors)),
        ));
    }
    if let Some(waiting) = h.waiting.filter(|n| *n > 0) {
        out.push((
            Severity::Serious,
            format!("{} cannot be read", plural(waiting as usize, "place", "places")),
        ));
    }
    if let Some(replaced) = h.replaced.filter(|n| *n > 0) {
        let severity = if replaced >= 50 { Severity::Serious } else { Severity::Warning };
        out.push((
            severity,
            format!("it replaced {}", plural(replaced as usize, "bad place", "bad places")),
        ));
    }
    if let Some(worn) = h.worn.filter(|w| *w >= 90) {
        let severity = if worn >= 100 { Severity::Serious } else { Severity::Warning };
        out.push((severity, format!("it has used {worn}% of the life its maker expects")));
    }
    if let Some(slips) = h.cable_errors.filter(|n| *n >= 100) {
        out.push((
            Severity::Warning,
            format!("{} went wrong on its cable", plural(slips as usize, "transfer", "transfers")),
        ));
    }
    match windows_state(f, d) {
        Some(1) => out.push((Severity::Serious, "Windows calls its state a warning".into())),
        Some(2) => out.push((Severity::Critical, "Windows calls it unhealthy".into())),
        _ => {}
    }
    out
}

fn health(f: &Facts) -> Judged {
    if f.drives.is_empty() {
        return Err(Outcome::Unknown("No drive could be read".into()));
    }
    let mut findings = Vec::new();
    let mut healthy = Vec::new();
    let mut missing = Vec::new();
    for (index, d) in f.drives.iter().enumerate() {
        if windows_state(f, d).is_none()
            && !f.drives[..index].iter().any(|other| other.model == d.model)
            && let Some(state) = f
                .verdicts
                .iter()
                .flatten()
                .filter(|(m, s)| *m == d.model && matches!(s, 1 | 2))
                .map(|v| v.1)
                .max()
        {
            findings.push(Finding::new(format!("drive-group:{}",d.model), AREA,
                if state == 2 { Severity::Critical } else { Severity::Serious },
                format!("Windows reports trouble with a {} drive", d.model),
                "Several drives have this model name. Windows did not identify which one is affected.")
                .evidence("Windows drive health", if state == 2 { "Unhealthy" } else { "Warning" })
                .step("Copy important files from all matching drives now. Use the maker's diagnostics to identify the drive."));
        }
        let worries = worries(f, d);
        let Some(mut severity) = worries.iter().map(|(severity, _)| *severity).max() else {
            let h = &d.health;
            if windows_state(f, d) != Some(0)
                && h.errors.is_none()
                && h.spare.is_none()
                && h.worn.is_none()
                && h.waiting.is_none()
                && h.replaced.is_none()
            {
                missing.push(d.title());
                continue;
            }
            healthy.push(match d.health.worn {
                Some(worn) => format!("{}, {worn}% worn", d.model),
                None => d.model.clone(),
            });
            continue;
        };
        let reasons: Vec<&str> = worries.iter().map(|(_, why)| why.as_str()).collect();
        // What Windows noted about the same drive is a part of the same trouble.
        let noted: Vec<Noted> =
            noted(f).into_iter().filter(|n| n.drive == Some(d.index) && n.is_hard()).collect();
        if !noted.is_empty() {
            let forecast = noted.iter().any(|n| *n.trouble == Trouble::Forecast);
            severity = severity.max(if forecast { Severity::Critical } else { Severity::Serious });
        }
        let h = &d.health;
        let mut out = Finding::new(
            format!("drive:{}", d.model.to_lowercase()),
            AREA,
            severity,
            match severity {
                Severity::Critical => format!("The drive {} is failing", d.title()),
                Severity::Serious => format!("The drive {} is getting unreliable", d.title()),
                _ => format!("The drive {} shows its age", d.title()),
            },
            {
                let mut text = join(&reasons);
                text[..1].make_ascii_uppercase();
                format!("{text}.")
            },
        );
        for (label, value) in [
            ("Life used", h.worn.map(|n| format!("{n}%"))),
            ("Spare blocks left", h.spare.map(|n| format!("{n}%"))),
            ("Errors", h.errors.map(count)),
            ("Running for", h.hours.map(|n| format!("{} hours", count(n)))),
            ("Temperature", h.temperature.map(|n| format!("{n} °C"))),
            ("Firmware", Some(d.firmware.clone()).filter(|v| !v.is_empty())),
        ] {
            if let Some(value) = value {
                out = out.evidence(label, value);
            }
        }
        if windows_state(f, d) == Some(0) {
            out = out.clue(
                "Windows still calls this drive healthy, as it does not look at these numbers.",
            );
        }
        if let Some(last) = noted.last() {
            out = out.clue(format!(
                "Windows noted {} with it in the last 30 days, the last one on {}.",
                plural(noted.len(), "error", "errors"),
                day(last.at)
            ));
        }
        if severity >= Severity::Serious {
            out = out
                .step("Copy what matters to you to another drive now, before anything else.")
                .step(
                    "Plan to replace it. If it is still under warranty, its maker may do that for \
                     free.",
                );
        } else {
            out = out.step("Make sure that you have a copy of what matters to you.");
        }
        if d.health.cable_errors.is_some_and(|n| n >= 100) {
            out = out.step("Replace the SATA cable. That alone often helps.");
        }
        findings.push(
            out.step("Look for newer firmware from its maker, as that can be the cause.")
                .fix(Fix::Try(Trial::Drive))
                .fix(Fix::search(format!("{} firmware {}", d.model, d.firmware))),
        );
    }
    if findings.is_empty() && !missing.is_empty() {
        return Err(Outcome::Unknown(format!("No health reading for {}", join(&missing))));
    }
    if findings.is_empty() { fine(join(&healthy)) } else { Ok(Outcome::Found(findings)) }
}

fn heat(f: &Facts) -> Judged {
    let known: Vec<(&Drive, i32)> =
        f.drives.iter().filter_map(|d| Some((d, d.health.temperature?))).collect();
    if known.is_empty() {
        return Err(Outcome::Unknown("The drives do not tell".into()));
    }
    let most = |d: &Drive| if d.solid_state == Some(false) { 55 } else { 75 };
    let hot: Vec<_> = known.iter().filter(|(d, t)| *t >= most(d)).collect();
    if hot.is_empty() {
        let list: Vec<String> = known.iter().map(|(_, t)| format!("{t} °C")).collect();
        return fine(join(&list));
    }
    let mut out = Finding::new(
        "drive-heat",
        AREA,
        Severity::Warning,
        match hot[..] {
            [(d, t)] => format!("The drive {} is {t} °C hot", d.title()),
            _ => format!("{} drives are too hot", hot.len()),
        },
        "Solid state drives slow down to protect themselves. Heat also makes them wear out faster.",
    );
    for (d, t) in &hot {
        out = out.evidence(d.title(), format!("{t} °C"));
    }
    found(
        out.step("Give it a heat sink, and take off the plastic film if there is one below it.")
            .step("See to it that air can move through the case."),
    )
}

fn drive_firmware(f: &Facts) -> Judged {
    let mut findings = Vec::new();
    for d in &f.drives {
        let Some(known) = firmware(&d.model, &d.firmware) else { continue };
        let (severity, title) = match known.dangerous {
            true => (
                Severity::Serious,
                format!("The drive {} can fail because of its firmware", d.title()),
            ),
            false => {
                (Severity::Tip, format!("There is newer firmware for the drive {}", d.title()))
            }
        };
        findings.push(
            Finding::new(
                format!("firmware:{}", d.model.to_lowercase()),
                AREA,
                severity,
                title,
                format!("{}.", known.why),
            )
            .evidence("Now", &d.firmware)
            .evidence("Newest", known.newest)
            .step("Copy what matters to you to another drive first.")
            .step("Update it with Samsung Magician, and restart the PC.")
            .fix(Fix::Open(Page::Web(
                "https://semiconductor.samsung.com/consumer-storage/support/tools/".into(),
            ))),
        );
    }
    if findings.is_empty() {
        return fine("No version with a known fault");
    }
    Ok(Outcome::Found(findings))
}

/// Something that Windows noted about a drive.
struct Noted<'a> {
    at: i64,
    /// The number of the drive, if it says so.
    drive: Option<u32>,
    trouble: &'a Trouble,
}

impl Noted<'_> {
    /// More than having to be asked again.
    fn is_hard(&self) -> bool {
        *self.trouble != Trouble::Retried
    }
}

/// What was noted in the last 30 days. Pulling out a stick without asking first is no error.
fn noted(f: &Facts) -> Vec<Noted<'_>> {
    f.lately(30)
        .filter_map(|h| match &h.what {
            What::Drive { drive, trouble } if *trouble != Trouble::Vanished => {
                Some(Noted { at: h.at, drive: *drive, trouble })
            }
            _ => None,
        })
        .collect()
}

fn errors(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let drive = |n: &Noted| f.drives.iter().find(|d| Some(d.index) == n.drive);
    let mut all = noted(f);
    let before = all.len();
    // Drives that are in bad health have a finding of their own, which mentions these.
    all.retain(|n| drive(n).is_none_or(|d| worries(f, d).is_empty()));
    let hard = all.iter().filter(|n| n.is_hard()).count();
    let retried = all.len() - hard;
    if hard == 0 && retried < 10 {
        return fine(match retried {
            0 if before > 0 => "Only of a drive whose health is listed above".to_owned(),
            0 => "None in the last 30 days".to_owned(),
            n => format!(
                "{} in 30 days, which is nothing to worry about",
                plural(n, "repeated request", "repeated requests")
            ),
        });
    }
    let forecast = all.iter().any(|n| *n.trouble == Trouble::Forecast);
    let severity = match () {
        () if forecast => Severity::Critical,
        () if hard > 0 => Severity::Serious,
        () => Severity::Warning,
    };
    // All from the same one, or nobody in particular.
    let first = drive(&all[0]).filter(|_| all.iter().all(|n| n.drive == all[0].drive));
    let who = first.map_or("drive".to_owned(), |d| format!("drive {}", d.title()));
    let one = if first.is_some() { "the" } else { "a" };
    let start = if first.is_some() { "The" } else { "A" };
    let mut out = Finding::new(
        "drive-errors",
        AREA,
        severity,
        match (forecast, hard) {
            (true, _) => format!("{start} {who} expects to fail soon"),
            (_, 0) => format!("Windows had to ask {one} {who} again {retried} times"),
            (_, n) => format!("{start} {who} reported errors {} in 30 days", times(n)),
        },
        "The drive itself, its cable or its slot is at fault. The PC stops for seconds each time, \
         and data can get lost.",
    );
    for n in all.iter().rev().take(8) {
        let name = drive(n).map(Drive::title);
        let what = match n.trouble {
            Trouble::BadBlock => "A place could not be read",
            Trouble::Forecast => "The drive expects to fail",
            Trouble::Failed => "The drive reported a fault",
            Trouble::Retried | Trouble::Vanished => "It had to be asked again",
        };
        let name = name.map(|n| format!(": {n}")).unwrap_or_default();
        out = out.evidence(moment(n.at), format!("{what}{name}"));
    }
    found(
        out.step("Copy what matters to you to another drive now, before anything else.")
            .step("Check that the drive sits firmly in its slot, or replace its cable.")
            .step("If it goes on, replace the drive.")
            .fix(Fix::Try(Trial::Drive)),
    )
}

fn file_system(f: &Facts) -> Judged {
    known(&f.happenings)?;
    let mut volumes: Vec<(String, usize, bool)> = Vec::new();
    for h in f.lately(30) {
        let What::DamagedFiles { volume, for_good } = &h.what else { continue };
        // Snapshots and drives without a letter have long names.
        let name = volume.trim_start_matches(r"\\?\").trim_end_matches('\\');
        match volumes.iter_mut().find(|(v, ..)| v == name) {
            Some(entry) => (entry.1, entry.2) = (entry.1 + 1, entry.2 || *for_good),
            None => volumes.push((name.to_owned(), 1, *for_good)),
        }
    }
    if volumes.is_empty() {
        return fine("None in the last 30 days");
    }
    let letter = |name: &str| matches!(name.as_bytes(), [b'A'..=b'Z', b':']);
    let names: Vec<&str> = volumes.iter().map(|(name, ..)| name.as_str()).collect();
    let mut out = Finding::new(
        "file-system",
        AREA,
        Severity::Serious,
        format!("The file system of {} is damaged", join_some(&names, 3)),
        "Files can be missing or have the wrong content. It comes from a PC that was switched off \
         too early, from a drive that is failing, or from bad memory.",
    );
    for (name, times, for_good) in &volumes {
        let state = if *for_good { ", which Windows could not repair" } else { "" };
        out = out.evidence(name, format!("Found {}{state}", super::times(*times)));
    }
    out = out
        .step("Copy what matters to you to another drive.")
        .step("Check the file system. That also repairs what it can.")
        .step("If damage comes back, look at the health of the drive, and test the memory.");
    for name in names.iter().filter(|n| letter(n)) {
        out = out.fix(Fix::Do(Action::CheckVolume((*name).to_owned())));
    }
    found(out)
}

fn full(f: &Facts) -> Judged {
    let volumes: Vec<_> = f.volumes.iter().filter(|v| v.total > 8 * GB).collect();
    if volumes.is_empty() {
        return Err(Outcome::Unknown("No drive could be read".into()));
    }
    let share = |v: &crate::sys::drives::Volume| v.free as f64 * 100.0 / v.total as f64;
    let mut findings = Vec::new();
    for v in &volumes {
        let system = v.letter.eq_ignore_ascii_case(&system_drive());
        let low = v.free < 5 * GB
            || (share(v) < 5.0 && v.free < 30 * GB)
            || (system && share(v) < 10.0 && v.free < 40 * GB);
        if !low {
            continue;
        }
        let severity = match v.free {
            n if n < GB => Severity::Critical,
            n if system && n < 10 * GB => Severity::Serious,
            _ => Severity::Warning,
        };
        findings.push(
            Finding::new(
                format!("full:{}", v.letter),
                AREA,
                severity,
                format!("{} has only {} left", v.letter, bytes(v.free)),
                if system {
                    "Windows needs room here for updates, the page file and temporary files. When \
                     it runs out, programs fail in odd ways."
                } else {
                    "Programs that write to this drive fail when it is full."
                },
            )
            .evidence("Size", bytes(v.total))
            .step("Empty the recycle bin and remove what you no longer need.")
            .step("vocs-explorer shows which folders are the largest.")
            .fix(if system { Fix::CleanUp } else { Fix::settings("storagesense") })
            .fix(Fix::Open(Page::Tool(Tool::DiskCleanup))),
        );
    }
    if !findings.is_empty() {
        return Ok(Outcome::Found(findings));
    }
    let list: Vec<String> =
        volumes.iter().map(|v| format!("{} {} free", v.letter, bytes(v.free))).collect();
    fine(join_some(&list, 6))
}

fn reclaimable(f: &Facts) -> Judged {
    let safe: u64 = f.space.iter().filter(|p| p.kind == Kind::Safe).map(|p| p.bytes).sum();
    let tight = f.volumes.iter().any(|v| {
        v.letter.eq_ignore_ascii_case(&system_drive()) && v.free * 5 < v.total && v.free < 100 * GB
    });
    let worth = safe >= 20 * GB || (tight && safe >= 2 * GB);
    if !worth {
        return fine(match safe {
            0 => "Nothing worth the effort".to_owned(),
            n => format!("About {}, but there is no need to", bytes(n)),
        });
    }
    let mut out = Finding::new(
        "reclaimable",
        AREA,
        Severity::Tip,
        format!("About {} could be cleaned up", bytes(safe)),
        "Windows and programs make these files again when they need them.",
    );
    for p in f.space.iter().filter(|p| p.kind == Kind::Safe).take(12) {
        let more = if p.partly { "more than " } else { "" };
        let folder = Fix::Open(Page::Folder(p.path.to_string_lossy().into_owned()));
        out = out.evidence_with(p.name, format!("{more}{}", bytes(p.bytes)), folder);
    }
    let yours: Vec<String> = f
        .space
        .iter()
        .filter(|p| p.kind == Kind::Yours && p.bytes > 5 * GB)
        .map(|p| format!("{} ({})", p.name, bytes(p.bytes)))
        .collect();
    if !yours.is_empty() {
        out = out
            .clue(format!("Also large, but only you know whether you need it: {}.", join(&yours)));
    }
    found(
        out.step(
            "Choose on the page Clean up what to remove. It leaves alone what is still in use.",
        )
        .step("Caches of programs for developers have to be downloaded again when needed.")
        .fix(Fix::CleanUp)
        .fix(Fix::settings("storagesense"))
        .fix(Fix::Open(Page::Tool(Tool::DiskCleanup))),
    )
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::model::facts::testing::healthy;
    use crate::sys::space::Place;

    fn with(edit: impl FnOnce(&mut crate::sys::drives::Health)) -> Facts {
        let mut f = healthy();
        edit(&mut f.drives[0].health);
        f
    }

    #[test]
    fn missing_drive_health_is_not_good_health() {
        let mut f = with(|h| *h = Default::default());
        nothing(&f, "drive-health"); // Windows still has a verdict.
        f.verdicts = Facts::nothing(1).verdicts;
        assert!(matches!(outcome(&f, "drive-health"), Outcome::Unknown(_)));
        f.drives[0].health.temperature = Some(30);
        f.verdicts = Ok(vec![(f.drives[0].model.clone(), 5)]);
        assert!(matches!(outcome(&f, "drive-health"), Outcome::Unknown(_)));
    }

    #[test]
    fn identical_drives_do_not_share_a_verdict() {
        let mut f = healthy();
        let d = f.drives[0].clone();
        f.drives.push(Drive { index: 1, letters: "D:".into(), ..d.clone() });
        for states in [[0, 2], [2, 0]] {
            f.verdicts = Ok(states.map(|state| (d.model.clone(), state)).to_vec());
            let alert = one(&f, "drive-health");
            assert_eq!(alert.severity, Severity::Critical);
            assert!(!alert.title.contains(":)"));
            assert!(alert.detail.contains("which"));
        }
    }

    #[test]
    fn failing_drives_by_how_bad_it_is() {
        let severity = |f: &Facts| one(f, "drive-health").severity;
        assert_eq!(severity(&with(|h| h.alarm = Some(Alarm::ReadOnly))), Severity::Critical);
        assert_eq!(severity(&with(|h| h.spare = Some(9))), Severity::Critical);
        assert_eq!(severity(&with(|h| h.spare = Some(50))), Severity::Serious);
        assert_eq!(severity(&with(|h| h.errors = Some(3))), Severity::Warning);
        assert_eq!(severity(&with(|h| h.errors = Some(276))), Severity::Serious);
        assert_eq!(severity(&with(|h| h.worn = Some(93))), Severity::Warning);
        assert_eq!(severity(&with(|h| h.waiting = Some(8))), Severity::Serious);
        nothing(&with(|h| h.worn = Some(60)), "drive-health");
        let mut f = healthy();
        f.verdicts = Ok(vec![("Contoso SSD 1TB".into(), 2)]);
        assert_eq!(severity(&f), Severity::Critical);
    }

    #[test]
    fn a_failing_drive_is_described_in_one_finding() {
        let f = with(|h| (h.errors, h.spare) = (Some(276), Some(61)));
        let found = one(&f, "drive-health");
        assert_eq!(found.title, "The drive Contoso SSD 1TB (C:) is getting unreliable");
        assert_eq!(
            found.detail,
            "Only 61% of its spare blocks are left and it could not read or write data correctly 276 times."
        );
        assert!(found.steps[0].starts_with("Copy what matters"));
    }

    #[test]
    fn hot_drives() {
        nothing(&with(|h| h.temperature = Some(70)), "drive-heat");
        assert_eq!(
            one(&with(|h| h.temperature = Some(78)), "drive-heat").severity,
            Severity::Warning
        );
        let mut f = with(|h| h.temperature = Some(58));
        f.drives[0].solid_state = Some(false);
        assert_eq!(one(&f, "drive-heat").severity, Severity::Warning, "hard disks stand less");
    }

    #[test]
    fn firmware_with_a_fault() {
        let mut f = healthy();
        f.drives[0].model = "Samsung SSD 980 PRO 2TB".into();
        f.drives[0].firmware = "3B2QGXA7".into();
        assert_eq!(one(&f, "firmware").severity, Severity::Serious);
        f.drives[0].firmware = "2B2QGXA7".into();
        assert_eq!(one(&f, "firmware").severity, Severity::Tip);
    }

    fn trouble(trouble: Trouble) -> What {
        What::Drive { drive: Some(0), trouble }
    }

    #[test]
    fn errors_that_windows_noted() {
        let mut f = healthy().happened(1, trouble(Trouble::Vanished));
        assert_eq!(nothing(&f, "drive-errors"), "None in the last 30 days");
        for _ in 0..9 {
            f = f.happened(1, trouble(Trouble::Retried));
        }
        nothing(&f, "drive-errors");
        f = f.happened(1, trouble(Trouble::Retried));
        assert_eq!(one(&f, "drive-errors").severity, Severity::Warning);
        f = f.happened(1, trouble(Trouble::BadBlock));
        let found = one(&f, "drive-errors");
        assert_eq!(found.severity, Severity::Serious);
        assert!(found.evidence[0].value.contains("Contoso SSD"), "{:?}", found.evidence);
        f = f.happened(1, trouble(Trouble::Forecast));
        assert_eq!(one(&f, "drive-errors").severity, Severity::Critical);
    }

    #[test]
    fn errors_of_a_worn_drive_belong_to_its_health() {
        let mut f = healthy()
            .happened(3, trouble(Trouble::BadBlock))
            .happened(1, trouble(Trouble::BadBlock));
        assert_eq!(
            one(&f, "drive-errors").title,
            "The drive Contoso SSD 1TB (C:) reported errors twice in 30 days"
        );
        // It shows its age, which alone would be a warning.
        f.drives[0].health.worn = Some(95);
        let found = one(&f, "drive-health");
        assert_eq!(found.severity, Severity::Serious);
        assert!(found.clues.iter().any(|c| c.starts_with("Windows noted 2 errors with it")));
        assert_eq!(nothing(&f, "drive-errors"), "Only of a drive whose health is listed above");
        // Those of another one are still told.
        let other = What::Drive { drive: Some(7), trouble: Trouble::Failed };
        let found = one(&f.happened(2, other), "drive-errors");
        assert_eq!(found.title, "A drive reported errors once in 30 days");
        assert_eq!(found.evidence.len(), 1);
    }

    #[test]
    fn damaged_file_systems() {
        let damaged = |volume: &str| What::DamagedFiles { volume: volume.into(), for_good: false };
        let f = healthy()
            .happened(1, damaged("D:"))
            .happened(2, damaged("D:"))
            .happened(2, damaged(r"\\?\Volume{1}"));
        let found = one(&f, "file-system");
        assert_eq!(found.title, r"The file system of D: and Volume{1} is damaged");
        assert_eq!(
            found.fixes,
            [Fix::Do(Action::CheckVolume("D:".into()))],
            "only what has a letter"
        );
    }

    #[test]
    fn drives_that_are_full() {
        let mut f = healthy();
        f.volumes[0].letter = system_drive();
        f.volumes[0].free = 8 * GB;
        assert_eq!(one(&f, "full-drives").severity, Severity::Serious);
        f.volumes[0].free = GB / 2;
        assert_eq!(one(&f, "full-drives").severity, Severity::Critical);
        f.volumes[0].free = 60 * GB;
        nothing(&f, "full-drives");
        f.volumes[0].letter = "Q:".into();
        f.volumes[0].free = 25 * GB;
        assert_eq!(one(&f, "full-drives").severity, Severity::Warning);
    }

    #[test]
    fn cleaning_up_only_when_it_is_worth_it() {
        let place = |name, kind, gb| Place {
            name,
            path: r"C:\x".into(),
            kind,
            bytes: gb * GB,
            partly: false,
        };
        let mut f = healthy();
        f.space =
            vec![place("Temporary files", Kind::Safe, 6), place("Page file", Kind::System, 30)];
        assert_eq!(nothing(&f, "reclaimable"), "About 6.00 GB, but there is no need to");
        f.space.push(place("Cache", Kind::Safe, 15));
        f.space.push(place("Downloads", Kind::Yours, 40));
        let found = one(&f, "reclaimable");
        assert_eq!(
            (found.title.as_str(), found.evidence.len()),
            ("About 21.0 GB could be cleaned up", 2)
        );
        assert!(found.clues[0].contains("Downloads (40.0 GB)"));
        assert_eq!(found.fixes[0], Fix::CleanUp, "leads to where it can be done");
        f.space.truncate(1);
        f.volumes[0].letter = system_drive();
        f.volumes[0].free = 50 * GB;
        one(&f, "reclaimable");
    }
}
