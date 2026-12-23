//! Windows itself: whether it still gets updates, whether they arrive, and its safety nets.

use super::{Check, Judged, READ_FROM, check, day, fine, found, known, moment, times};
use crate::model::facts::Facts;
use crate::model::finding::{Area, Finding, Outcome, Severity, join, join_some};
use crate::model::fix::{Action, Fix, Page, Tool};
use crate::model::happenings::What;
use crate::model::known::{self, WINDOWS_10, needs_repair, update_error};
use crate::sys::upkeep::Updates;
use crate::sys::{self, DAY, LocalTime, plain_date};

const AREA: Area = Area::Windows;

pub const CHECKS: &[Check] = &[
    check("support", AREA, "Support for this version", support),
    check("updates", AREA, "Automatic updates", updates),
    check("update-age", AREA, "Last monthly update", update_age),
    check("failed-updates", AREA, "Updates that fail", failed_updates),
    check("restart", AREA, "Waiting for a restart", restart),
    check("insider", AREA, "Test versions of Windows", insider),
    check("activation", AREA, "Activation", activation),
    check("profile", AREA, "Your user profile", profile),
    check("restore-points", AREA, "Restore points", restore_points),
    check("dumps", AREA, "Records of blue screens", dumps),
];

fn date(at: i64) -> String {
    LocalTime::from_filetime(at).map(|t| t.date()).unwrap_or_default()
}

fn support(f: &Facts) -> Judged {
    let w = &f.machine.windows;
    if w.build == 0 {
        return Err(Outcome::Unknown("The version could not be read".into()));
    }
    let name = format!("{} {}", w.name, w.version);
    if w.insider || w.edition.contains("Server") || w.edition.contains("EnterpriseS") {
        return Err(Outcome::Unknown(format!("No support dates for {name}")));
    }
    let Some(known) = known::support(w.build, &w.edition) else {
        return Err(Outcome::Unknown(format!("No support dates for {name}, build {}", w.build)));
    };
    let left = (known.until - f.now) / DAY;
    if left > 60 {
        return fine(format!("{name}, with updates until {}", plain_date(known.until)));
    }
    let ten = w.build == WINDOWS_10;
    let over = left < 0;
    let severity = if over { Severity::Serious } else { Severity::Warning };
    let mut out = Finding::new(
        "support",
        AREA,
        severity,
        match (ten, over) {
            (true, _) => "Windows 10 no longer gets updates for everybody".to_owned(),
            (_, true) => format!("Windows {} no longer gets updates", known.version),
            (_, false) => {
                format!("Windows {} only gets updates for {left} more days", known.version)
            }
        },
        "Holes that are found from then on stay open, and attackers look for PCs like that.",
    )
    .evidence("This PC", format!("{name}, build {}.{}", w.build, w.revision))
    .evidence("Last day with updates", plain_date(known.until));
    out = if ten {
        out.step("Move to Windows 11 if this PC can run it. Windows Update offers it then.").step(
            "If it cannot, Microsoft sells further updates for a while, called Extended Security \
             Updates.",
        )
    } else {
        out.step("Install the newest version of Windows from Windows Update. Your files stay.")
    };
    found(out.fix(Fix::settings("windowsupdate")))
}

fn updates(f: &Facts) -> Judged {
    match &known(&f.upkeep)?.updates {
        Updates::On => fine("On"),
        Updates::Off(_) if f.machine.managed => fine("Looked after by your company or school"),
        Updates::Off(why) => found(
            Finding::new(
                "updates",
                AREA,
                Severity::Serious,
                "Windows does not update itself",
                "Somebody or some tool switched updates off, so holes in Windows stay open.",
            )
            .evidence("Why", *why)
            .step(
                "If you used a tool to switch them off, switch them on again with it. If not, start \
                 a full scan, as malware does this too.",
            )
            .fix(Fix::settings("windowsupdate"))
            .fix(Fix::Do(Action::FullScan)),
        ),
        Updates::Paused(until) => found(
            Finding::new(
                "updates",
                AREA,
                Severity::Tip,
                format!("Updates are paused until {}", day(*until)),
                "Until then Windows does not close any holes.",
            )
            .evidence("Paused until", date(*until))
            .step("Resume them as soon as the reason for the pause is gone.")
            .fix(Fix::settings("windowsupdate")),
        ),
    }
}

fn update_age(f: &Facts) -> Judged {
    let last = known(&f.upkeep)?.last_update;
    if last == 0 {
        return Err(Outcome::Unknown("Windows does not tell when it was".into()));
    }
    let days = (f.now - last) / DAY;
    if days <= 60 {
        return fine(format!("Installed on {}", date(last)));
    }
    let severity = if days > 120 { Severity::Serious } else { Severity::Warning };
    found(
        Finding::new(
            "update-age",
            AREA,
            severity,
            format!("The last monthly update is {days} days old"),
            "Microsoft closes holes in Windows every month, and tells everybody what they were. \
             Attackers read that too.",
        )
        .evidence("Installed on", date(last))
        .step("Look for updates now, and restart when Windows asks for it.")
        .fix(Fix::settings("windowsupdate")),
    )
}

fn failed_updates(f: &Facts) -> Judged {
    known(&f.happenings)?;
    // Title, how often, the last error, and when. One that worked in the end is forgotten.
    let mut failing: Vec<(&str, usize, u32, i64)> = Vec::new();
    for h in f.lately(30) {
        match &h.what {
            What::UpdateFailed { title, code } => {
                match failing.iter_mut().find(|(t, ..)| t == title) {
                    Some(entry) => *entry = (title, entry.1 + 1, *code, h.at),
                    None => failing.push((title, 1, *code, h.at)),
                }
            }
            What::UpdateInstalled { title } => failing.retain(|(t, ..)| t != title),
            _ => {}
        }
    }
    let often: Vec<_> = failing.iter().filter(|(_, count, ..)| *count >= 3).collect();
    if often.is_empty() {
        let names: Vec<&str> = failing.iter().map(|(t, ..)| *t).collect();
        return fine(match names.is_empty() {
            true => "None in the last 30 days".to_owned(),
            false => format!("Only now and then: {}", join_some(&names, 3)),
        });
    }
    let apps = often.iter().all(|(title, ..)| title.ends_with("(Store app)"));
    let repair = often.iter().any(|(_, _, code, _)| needs_repair(*code));
    let mut out = Finding::new(
        "failed-updates",
        AREA,
        if apps { Severity::Tip } else { Severity::Warning },
        match (apps, &often[..]) {
            (_, [(title, count, ..)]) => format!("{title} failed to update {}", times(*count)),
            (true, _) => format!("{} apps from the Store fail to update", often.len()),
            (false, _) => format!("{} updates fail again and again", often.len()),
        },
        if apps {
            "They keep working, but stay on an old version."
        } else {
            "Windows tries again by itself, but does not get further."
        },
    );
    for (title, count, code, at) in often.iter().take(8) {
        let why = update_error(*code).map_or_else(|| sys::message(*code), str::to_owned);
        out = out.evidence(
            *title,
            format!("{}, last on {}: {why} (0x{code:X})", times(*count), moment(*at).trim()),
        );
    }
    let open = often.iter().any(|(_, _, code, _)| *code == 0x8007_3D02);
    if open {
        out = out.step("Close these apps, then update them in the Microsoft Store.");
    }
    if !apps {
        out = out.step("Restart Windows and look for updates again.");
        if repair {
            out = out
                .step("Repair the files of Windows, then try again.")
                .fix(Fix::Do(Action::RepairWindows));
        }
        out = out.fix(Fix::settings("windowsupdate"));
    } else {
        out = out
            .step("Open the downloads in the Microsoft Store, and update them there.")
            .step("If one still fails, uninstall it and install it again.")
            .fix(Fix::Open(Page::Web("ms-windows-store://downloadsandupdates".into())));
    }
    found(out)
}

fn restart(f: &Facts) -> Judged {
    let why = &known(&f.upkeep)?.restart;
    if why.is_empty() {
        return fine("Nothing is");
    }
    let mut reasons = join(why);
    reasons[..1].make_ascii_uppercase();
    found(
        Finding::new(
            "restart",
            AREA,
            Severity::Tip,
            "Windows wants to be restarted",
            "Something was changed that is only finished then. Until that, the old files stay in \
             use.",
        )
        .evidence("Why", reasons)
        .step("Save your work and restart Windows.")
        .fix(Fix::settings("windowsupdate")),
    )
}

fn insider(f: &Facts) -> Judged {
    if !f.machine.windows.insider {
        return fine("This is a finished one");
    }
    found(
        Finding::new(
            "insider",
            AREA,
            Severity::Tip,
            "This is an unfinished version of Windows",
            "This PC takes part in the Windows Insider Program. Crashes and slow parts are to be \
             expected, so keep that in mind when you look for the cause of something.",
        )
        .evidence("Build", format!("{}.{}", f.machine.windows.build, f.machine.windows.revision))
        .step("To get back to a finished version, leave the program in Settings.")
        .fix(Fix::settings("windowsinsider")),
    )
}

fn activation(f: &Facts) -> Judged {
    match known(&f.upkeep)?.genuine {
        Some(true) => fine("Activated"),
        None => Err(Outcome::Unknown("Windows does not tell".into())),
        Some(false) => found(
            Finding::new(
                "activation",
                AREA,
                Severity::Tip,
                "Windows is not activated",
                "It works and gets updates, but its look cannot be changed.",
            )
            .evidence(READ_FROM, "slmgr.vbs /xpr")
            .step("After replacing the motherboard, use the troubleshooter on that page.")
            .fix(Fix::settings("activation")),
        ),
    }
}

fn profile(f: &Facts) -> Judged {
    super::application_log(f)?;
    let last = f.lately(14).rev().find(|h| h.what == What::TemporaryProfile);
    let Some(last) = last else { return fine("Windows could always load it") };
    found(
        Finding::new(
            "profile",
            AREA,
            Severity::Serious,
            "Windows could not load your user profile",
            "It signed you in with an empty one. Whatever you save there is gone the next time.",
        )
        .evidence("Last time", moment(last.at))
        .step("Do not save anything important. Restart Windows and sign in again.")
        .step("If your files are still not there, they are most likely safe in C:\\Users. Search the web for \"temporary profile\" for how to get them back.")
        .step("Look at the findings about storage, as a failing drive can be the cause.")
        .fix(Fix::Open(Page::Folder(r"C:\Users".into())))
        .fix(Fix::search("windows signed in with a temporary profile fix")),
    )
}

fn restore_points(f: &Facts) -> Judged {
    if known(&f.upkeep)?.restore_points {
        return fine("On");
    }
    found(
        Finding::new(
            "restore-points",
            AREA,
            Severity::Tip,
            "Windows makes no restore points",
            "With them, a bad driver or update can be undone in a few minutes. They take a few \
             gigabytes.",
        )
        .evidence("System protection", "Off")
        .step("Choose the drive with Windows, then Configure, and turn on system protection.")
        .fix(Fix::Open(Page::Tool(Tool::SystemProtection))),
    )
}

fn dumps(f: &Facts) -> Judged {
    if known(&f.upkeep)?.keeps_dumps {
        return fine("Kept, so that their cause can be found");
    }
    found(
        Finding::new(
            "dumps",
            AREA,
            Severity::Tip,
            "Windows keeps no record of blue screens",
            "If one happens, nobody can find out which driver it was.",
        )
        .evidence(
            READ_FROM,
            r"HKLM\SYSTEM\CurrentControlSet\Control\CrashControl, CrashDumpEnabled: 0",
        )
        .step(
            "Open the advanced system settings. Under Startup and Recovery, choose \"Automatic \
             memory dump\".",
        )
        .fix(Fix::search("windows 11 enable automatic memory dump")),
    )
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::model::facts::testing::*;

    #[test]
    fn versions_without_updates() {
        let mut f = healthy();
        let version = |f: &mut Facts, build, edition: &str| {
            f.machine.windows.build = build;
            f.machine.windows.edition = edition.into();
        };
        assert!(nothing(&f, "support").ends_with("until 12 October 2027"));
        version(&mut f, 26_100, "Core");
        let found = one(&f, "support");
        assert_eq!(
            (found.severity, found.title.as_str()),
            (Severity::Serious, "Windows 24H2 no longer gets updates")
        );
        version(&mut f, 26_100, "Enterprise");
        nothing(&f, "support");
        version(&mut f, 19_045, "Core");
        assert!(one(&f, "support").steps[1].contains("Extended Security Updates"));
        for build in [19_044, 99_000] {
            version(&mut f, build, "Core");
            assert!(matches!(outcome(&f, "support"), Outcome::Unknown(_)));
        }
        f.now = crate::sys::filetime_of(2027, 9, 12, 0);
        version(&mut f, 26_200, "Core");
        assert_eq!(one(&f, "support").severity, Severity::Warning);
    }

    #[test]
    fn updates_that_are_off_paused_or_old() {
        let mut f = healthy();
        let set = |f: &mut Facts, u| f.upkeep.as_mut().unwrap().updates = u;
        set(&mut f, Updates::Off("a policy"));
        assert_eq!(one(&f, "updates").severity, Severity::Serious);
        f.machine.managed = true;
        nothing(&f, "updates");
        set(&mut f, Updates::Paused(now() + 9 * DAY));
        assert_eq!(one(&f, "updates").severity, Severity::Tip);
        let age = |days| {
            let mut f = healthy();
            f.upkeep.as_mut().unwrap().last_update = ago(days);
            f
        };
        nothing(&age(45), "update-age");
        assert_eq!(one(&age(70), "update-age").severity, Severity::Warning);
        assert_eq!(one(&age(200), "update-age").severity, Severity::Serious);
    }

    #[test]
    fn updates_that_fail_until_they_do_not() {
        let failed = |title: &str, code| What::UpdateFailed { title: title.into(), code };
        let mut f = healthy();
        for days in [5, 4, 3] {
            f = f.happened(days, failed("KB5000001", 0x8007_3712));
        }
        let found = one(&f, "failed-updates");
        assert_eq!(
            (found.severity, found.title.as_str()),
            (Severity::Warning, "KB5000001 failed to update 3 times")
        );
        assert!(found.fixes.contains(&Fix::Do(Action::RepairWindows)));
        assert!(
            found.evidence[0].value.contains("missing or damaged (0x80073712)"),
            "{:?}",
            found.evidence
        );
        let f = f.happened(1, What::UpdateInstalled { title: "KB5000001".into() });
        nothing(&f, "failed-updates");

        let mut f = healthy();
        for days in [5, 4, 3] {
            f = f.happened(days, failed("Terminal (Store app)", 0x8007_3D02));
        }
        let found = one(&f, "failed-updates");
        assert_eq!(found.severity, Severity::Tip);
        assert!(found.steps[0].starts_with("Close these apps"));
    }

    #[test]
    fn safety_nets_and_the_rest() {
        let set = |edit: fn(&mut Facts)| {
            let mut f = healthy();
            edit(&mut f);
            f
        };
        let upkeep = |edit: fn(&mut crate::sys::upkeep::Upkeep)| {
            let mut f = healthy();
            edit(f.upkeep.as_mut().unwrap());
            f
        };
        assert_eq!(
            one(&upkeep(|u| u.restart = vec!["an update is waiting"]), "restart").evidence[0].value,
            "An update is waiting"
        );
        assert_eq!(
            one(&upkeep(|u| u.restore_points = false), "restore-points").severity,
            Severity::Tip
        );
        assert_eq!(one(&upkeep(|u| u.keeps_dumps = false), "dumps").severity, Severity::Tip);
        assert_eq!(one(&upkeep(|u| u.genuine = Some(false)), "activation").severity, Severity::Tip);
        assert_eq!(
            one(&set(|f| f.machine.windows.insider = true), "insider").severity,
            Severity::Tip
        );
        assert_eq!(
            one(&healthy().happened(1, What::TemporaryProfile), "profile").severity,
            Severity::Serious
        );
    }
}
