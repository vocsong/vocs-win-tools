//! `vdr`: the same checks as the app, for terminals and scripts.

use doctor::model::checks::Checked;
use doctor::model::checkup::{CheckUp, verdict};
use doctor::model::config::{self, Config};
use doctor::model::doctor::{Doctor, check_once};
use doctor::model::finding::{Area, Finding, Outcome, Severity};
use doctor::model::fix::Trial;
use doctor::model::format::plural;
use doctor::model::report::{self, Mask};
use doctor::model::scan::{self, Progress};
use doctor::model::timeline::{Lane, days_ago};
use doctor::model::trial::{self, Running, State, Task, Verdict};
use doctor::sys::LocalTime;
use serde_json::{Value, json};
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

const HELP: &str = "\
vdr - the vocs-doctor command line

  vdr [check] [area]      Check this PC, and say what is wrong. Areas: stability,
                          drivers, security, performance, storage, network, windows
  vdr all [area]          Every check, also those that found nothing
  vdr timeline [days]     What happened when, and what was new before it
  vdr pc                  What this PC is made of
  vdr test connection     Find out where the connection breaks
  vdr test memory         Look for mistakes in the memory that is free
  vdr test processor      Let every core do sums whose results are known
  vdr test drive [C:]     See how fast a drive is, and whether it keeps what it gets
  vdr report [file]       A check-up to hand to somebody, as .md or .html. Names of
                          people, PCs and networks are taken out
  vdr bench               How long each part of a check-up takes here

  -v, --verbose           Tips with all details too
  -t, --time <time>       How long to test the memory or the processor: 30s, 10m, 2h
                          (default: 1m)
      --json              Machine-readable output

  It only looks. Changes are made in the app, which asks first.
  Exit code: 0 if nothing needs attention, 1 if something does, 2 if it could not run.
";

const FINE: u8 = 0;
const FOUND: u8 = 1;
const FAILED: u8 = 2;

#[derive(Debug, PartialEq)]
struct Options {
    json: bool,
    verbose: bool,
    /// Seconds.
    time: u64,
    words: Vec<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A test runs in a copy of this program.
    if let [flag, task] = &args[..]
        && flag == trial::TRIAL_FLAG
    {
        return ExitCode::from(trial::serve(task) as u8);
    }
    let out = Out::new();
    let options = match parse(args.into_iter()) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("vdr: {message}\nTry vdr help.");
            return ExitCode::from(FAILED);
        }
    };
    match run(&options, &out) {
        Ok(code) => ExitCode::from(code),
        Err(message) => {
            eprintln!("vdr: {message}");
            ExitCode::from(FAILED)
        }
    }
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut out = Options { json: false, verbose: false, time: 60, words: Vec::new() };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--json" => out.json = true,
            "-v" | "--verbose" => out.verbose = true,
            "-t" | "--time" => {
                let text = args.next().ok_or("--time needs a value, such as 10m.")?;
                out.time =
                    seconds(&text).ok_or(format!("{text} is no time. Try 30s, 10m or 2h."))?;
            }
            "-h" | "--help" | "/?" => out.words = vec!["help".into()],
            other if other.starts_with('-') => return Err(format!("There is no option {other}.")),
            _ => out.words.push(arg),
        }
    }
    Ok(out)
}

/// `90`, `30s`, `10m`, `2h`.
fn seconds(text: &str) -> Option<u64> {
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit = match &text[digits.len()..] {
        "" | "s" => 1,
        "m" | "min" => 60,
        "h" => 3600,
        _ => return None,
    };
    let time = digits.parse::<u64>().ok()?.checked_mul(unit)?;
    (1..=7 * 24 * 3600).contains(&time).then_some(time)
}

fn run(o: &Options, out: &Out) -> Result<u8, String> {
    let words: Vec<&str> = o.words.iter().map(String::as_str).collect();
    let area = |name: &str| {
        Area::named(name).ok_or(format!("There is no area {name}. Try security or network."))
    };
    match words[..] {
        ["help"] => {
            out.say(HELP.trim_end());
            Ok(FINE)
        }
        [] | ["check"] => check(o, out, None),
        ["check", name] => check(o, out, Some(area(name)?)),
        ["all"] => all(o, out, None),
        ["all", name] => all(o, out, Some(area(name)?)),
        ["timeline"] => timeline(o, out, 30),
        ["timeline", days] => {
            let days = days.parse().ok().filter(|d| (1..=i64::from(scan::DAYS)).contains(d));
            timeline(o, out, days.ok_or(format!("It goes back 1 to {} days.", scan::DAYS))?)
        }
        ["pc"] => pc(o, out),
        ["test", what] => test(o, out, what, None),
        ["test", "drive", letter] => test(o, out, "drive", Some(letter)),
        ["report"] => write_report(out, None),
        ["report", file] => write_report(out, Some(file)),
        ["bench"] => bench(o, out),
        // `vdr security` is what people will type.
        [name] if Area::named(name).is_some() => check(o, out, Area::named(name)),
        [name, ..] => Err(format!("There is no command {name}. Try vdr help.")),
    }
}

/// Writes for people on a screen, in colour and wrapped, and plainly everywhere else.
struct Out {
    color: bool,
    /// How many letters fit in a line, or nothing if that does not matter.
    width: Option<usize>,
}

impl Out {
    fn new() -> Self {
        let screen = std::io::stdout().is_terminal();
        let color = screen && std::env::var_os("NO_COLOR").is_none();
        Self { color: color && understands_colors(), width: screen.then(screen_width) }
    }

    fn say(&self, text: &str) {
        // Whoever reads this may have enough, as `more` and `head` do.
        if writeln!(std::io::stdout(), "{text}").is_err() {
            std::process::exit(i32::from(FAILED));
        }
    }

    fn paint(&self, code: &str, text: &str) -> String {
        if self.color { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_owned() }
    }

    fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    fn dim(&self, text: &str) -> String {
        self.paint("90", text)
    }

    /// A paragraph after a sign, with the following lines below its first letter.
    fn after(&self, sign: &str, long: usize, text: &str) {
        let lines = wrap(text, self.width.map(|w| w.saturating_sub(long + 1).max(20)));
        for (i, line) in lines.iter().enumerate() {
            let before = if i == 0 { sign.to_owned() } else { " ".repeat(long) };
            self.say(&format!("{before}{line}"));
        }
    }

    fn json(&self, value: &Value) {
        self.say(&serde_json::to_string_pretty(value).unwrap_or_default());
    }
}

/// Cuts text into lines at its spaces. Words that are longer than a line stay whole.
fn wrap(text: &str, width: Option<usize>) -> Vec<String> {
    let Some(width) = width else { return vec![text.to_owned()] };
    let mut out = vec![String::new()];
    for word in text.split(' ') {
        let line = out.last_mut().expect("there is always one");
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > width {
            out.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    out
}

fn screen_width() -> usize {
    use windows::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    let known = unsafe {
        GetStdHandle(STD_OUTPUT_HANDLE).and_then(|h| GetConsoleScreenBufferInfo(h, &mut info))
    };
    let width = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    // Longer lines than this are hard to read.
    if known.is_ok() { width.clamp(40, 110) as usize } else { 100 }
}

/// Older console windows have to be told.
fn understands_colors() -> bool {
    use windows::Win32::System::Console::{
        CONSOLE_MODE, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle,
        STD_OUTPUT_HANDLE, SetConsoleMode,
    };
    let mut mode = CONSOLE_MODE::default();
    unsafe {
        GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| {
            GetConsoleMode(h, &mut mode).is_ok()
                && SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING).is_ok()
        })
    }
}

/// A line that is replaced again and again, for whoever is waiting.
fn waiting(text: &str) {
    if std::io::stderr().is_terminal() {
        let text: String = text.chars().take(70).collect();
        eprint!("\r{text:<72}");
        if text.is_empty() {
            eprint!("\r");
        }
    }
}

/// Looks at this PC, and leaves out what somebody does not want to hear about any more.
fn look() -> (CheckUp, Vec<Finding>, usize) {
    let home = config::home();
    let last = check_once(home.as_deref(), |g: &Progress| {
        let what = g.waiting_for.last().copied().unwrap_or("the rest");
        waiting(&format!("{} of {}: reading {what}", g.done, g.all));
    });
    waiting("");
    let path = home.map(|h| h.join("config.json"));
    let config = path.filter(|p| p.exists()).map(|p| Config::load(&p)).unwrap_or_default();
    let (ignored, findings): (Vec<Finding>, _) =
        last.findings().into_iter().partition(|f| config.ignores(f));
    (last, findings, ignored.len())
}

fn code_for(findings: &[Finding]) -> u8 {
    if findings.iter().any(Finding::is_problem) { FOUND } else { FINE }
}

fn check(o: &Options, out: &Out, area: Option<Area>) -> Result<u8, String> {
    let (last, mut findings, ignored) = look();
    findings.retain(|f| area.is_none_or(|a| a == f.area));
    let code = code_for(&findings);
    let checks = last.checked.iter().filter(|c| area.is_none_or(|a| a == c.area));
    if o.json {
        out.json(&json!({
            "checked": when(last.at),
            "seconds": last.took_ms as f64 / 1000.0,
            "elevated": last.elevated,
            "verdict": verdict(&last, &findings),
            "findings": findings.iter().map(finding_json).collect::<Vec<_>>(),
            "checks": checks.map(check_json).collect::<Vec<_>>(),
            "new": last.new,
            "gone": last.gone,
        }));
        return Ok(code);
    }
    out.say(&out.bold(&verdict(&last, &findings)));
    let hidden = checks.clone().filter(|c| c.outcome == Outcome::NeedsAdmin).count();
    let mut about = plural(checks.count(), "check", "checks");
    about += &format!(" in {:.1} s", last.took_ms as f32 / 1000.0);
    if hidden > 0 {
        about += &format!(", {hidden} of them only as administrator");
    }
    if ignored > 0 {
        about += &format!(", {} ignored", plural(ignored, "finding", "findings"));
    }
    out.say(&out.dim(&about));
    let (problems, tips): (Vec<&Finding>, Vec<&Finding>) =
        findings.iter().partition(|f| f.is_problem());
    for f in &problems {
        show(out, f, last.new.contains(&f.id));
    }
    if o.verbose {
        tips.iter().for_each(|f| show(out, f, last.new.contains(&f.id)));
    } else if !tips.is_empty() {
        out.say(&format!("\n{}", out.bold("Tips")));
        for f in tips {
            out.after("  · ", 4, &f.title);
        }
        out.say(&out.dim("  vdr -v says more about them."));
    }
    for title in &last.gone {
        out.after(&format!("{} ", out.paint("32", "Solved:")), 8, title);
    }
    Ok(code)
}

fn tint(severity: Severity) -> &'static str {
    match severity {
        Severity::Tip => "34",
        Severity::Warning => "33",
        Severity::Serious => "91",
        Severity::Critical => "1;31",
    }
}

fn show(out: &Out, f: &Finding, new: bool) {
    let level = f.severity.label();
    let head = format!("\n{} {}", out.paint(tint(f.severity), level), out.bold(&f.title));
    let new = if new { out.paint("36", " new") } else { String::new() };
    out.say(&format!("{head}{new} {}", out.dim(&format!("({})", f.area.name()))));
    out.after("  ", 2, &f.detail);
    for clue in &f.clues {
        out.after("  - ", 4, clue);
    }
    let label = |e: &str| e.trim().chars().count();
    let wide = f.evidence.iter().map(|e| label(&e.label)).max().unwrap_or(0).min(34);
    for e in &f.evidence {
        let gap = " ".repeat(wide.saturating_sub(label(&e.label)) + 2);
        let sign = format!("    {}{gap}", out.dim(e.label.trim()));
        out.after(&sign, 4 + wide.max(label(&e.label)) + 2, &e.value);
    }
    for (i, step) in f.steps.iter().enumerate() {
        out.after(&format!("  {}. ", i + 1), 5, step);
    }
}

fn finding_json(f: &Finding) -> Value {
    json!({
        "id": f.id,
        "area": f.area.name(),
        "severity": f.severity.label(),
        "title": f.title,
        "detail": f.detail,
        "clues": f.clues,
        "evidence": f.evidence.iter()
            .map(|e| json!({ "label": e.label.trim(), "value": e.value }))
            .collect::<Vec<_>>(),
        "steps": f.steps,
    })
}

/// One word for what came out, and the text that goes with it.
fn outcome(c: &Checked) -> (&'static str, String) {
    match &c.outcome {
        Outcome::Fine(text) => ("fine", text.clone()),
        Outcome::Unknown(why) => ("unknown", why.clone()),
        Outcome::NeedsAdmin => ("needs admin", "Only an administrator can see this.".into()),
        Outcome::Found(all) => {
            let titles: Vec<&str> = all.iter().map(|f| f.title.as_str()).collect();
            ("found", titles.join("; "))
        }
    }
}

fn check_json(c: &Checked) -> Value {
    let (state, text) = outcome(c);
    json!({ "id": c.id, "area": c.area.name(), "name": c.name, "outcome": state, "text": text })
}

fn all(o: &Options, out: &Out, area: Option<Area>) -> Result<u8, String> {
    let (last, mut findings, _) = look();
    findings.retain(|f| area.is_none_or(|a| a == f.area));
    let wanted = |c: &&Checked| area.is_none_or(|a| a == c.area);
    if o.json {
        out.json(&last.checked.iter().filter(wanted).map(check_json).collect());
        return Ok(code_for(&findings));
    }
    let long = |c: &Checked| c.name.chars().count();
    let wide = last.checked.iter().filter(wanted).map(long).max().unwrap_or(0);
    for (n, area) in Area::ALL.into_iter().filter(|a| area.is_none_or(|w| w == *a)).enumerate() {
        out.say(&format!("{}{}", if n > 0 { "\n" } else { "" }, out.bold(area.name())));
        for c in last.checked.iter().filter(|c| c.area == area) {
            let (sign, tint) = match &c.outcome {
                Outcome::Fine(_) => ("ok   ", "32"),
                Outcome::Found(all) => {
                    let worst = all.iter().map(|f| f.severity).max().unwrap_or(Severity::Tip);
                    (if worst > Severity::Tip { "!    " } else { "tip  " }, tint(worst))
                }
                Outcome::Unknown(_) => ("?    ", "90"),
                Outcome::NeedsAdmin => ("admin", "90"),
            };
            let gap = " ".repeat(wide - long(c) + 2);
            let before = format!("  {} {}{gap}", out.paint(tint, sign), c.name);
            out.after(&before, 8 + wide + 2, &outcome(c).1);
        }
    }
    Ok(code_for(&findings))
}

fn when(at: i64) -> String {
    LocalTime::from_filetime(at).map(|t| format!("{} {}", t.date(), t.clock())).unwrap_or_default()
}

fn lane(lane: Lane) -> (&'static str, &'static str) {
    match lane {
        Lane::Crash => ("blue screen", "91"),
        Lane::Program => ("crash", "33"),
        Lane::Trouble => ("trouble", "33"),
        Lane::Installed => ("installed", "34"),
        Lane::Restart => ("restart", "90"),
        Lane::Yours => ("changed", "35"),
    }
}

fn timeline(o: &Options, out: &Out, days: i64) -> Result<u8, String> {
    let (last, ..) = look();
    let marks = last.marks.iter().filter(|m| days_ago(m.at, last.at) < days);
    if o.json {
        let rows = marks.map(|m| {
            let kind = lane(m.lane).0;
            json!({ "at": when(m.at), "kind": kind, "title": m.title, "detail": m.detail })
        });
        out.json(&rows.collect());
        return Ok(FINE);
    }
    for m in marks {
        let (kind, tint) = lane(m.lane);
        let time = LocalTime::from_filetime(m.at).map(|t| t.short()).unwrap_or_default();
        let kind = out.paint(tint, &format!("{kind:<12}"));
        let text = format!("{}  {}", m.title, m.detail);
        out.after(&format!("{time:<13} {kind}"), 26, text.trim_end());
    }
    Ok(FINE)
}

fn pc(o: &Options, out: &Out) -> Result<u8, String> {
    let (last, ..) = look();
    if o.json {
        let groups = last.pc.iter().map(|g| {
            let rows =
                g.rows.iter().map(|(label, value)| json!({ "label": label, "value": value }));
            json!({ "name": g.name, "rows": rows.collect::<Vec<_>>() })
        });
        out.json(&groups.collect());
        return Ok(FINE);
    }
    for (n, g) in last.pc.iter().enumerate() {
        out.say(&format!("{}{}", if n > 0 { "\n" } else { "" }, out.bold(&g.name)));
        let wide = g.rows.iter().map(|(l, _)| l.chars().count()).max().unwrap_or(0);
        for (label, value) in &g.rows {
            let gap = " ".repeat(wide - label.chars().count() + 2);
            out.after(&format!("  {}{gap}", out.dim(label)), wide + 4, value);
        }
    }
    Ok(FINE)
}

fn write_report(out: &Out, file: Option<&str>) -> Result<u8, String> {
    let (last, findings, _) = look();
    let mask = Mask::of_this_pc();
    let Some(file) = file else {
        out.say(&report::text(&last, &findings, &mask));
        return Ok(FINE);
    };
    let page = file.to_lowercase().ends_with(".html") || file.to_lowercase().ends_with(".htm");
    let text = match page {
        true => report::html(&last, &findings, &mask),
        false => report::text(&last, &findings, &mask),
    };
    std::fs::write(file, text).map_err(|e| format!("{file} could not be written: {e}"))?;
    out.say(&format!("Saved as {file}"));
    Ok(FINE)
}

fn bench(o: &Options, out: &Out) -> Result<u8, String> {
    let begin = std::time::Instant::now();
    let (facts, mut times) = scan::read(|_| {});
    let read = begin.elapsed();
    let checked = doctor::model::checks::run(&facts);
    let judged = begin.elapsed() - read;
    times.sort_by_key(|(_, took)| std::cmp::Reverse(*took));
    let ms = |t: Duration| t.as_secs_f64() * 1000.0;
    if o.json {
        let parts = times.iter().map(|(name, took)| json!({ "name": name, "ms": ms(*took) }));
        out.json(&json!({
            "read_ms": ms(read),
            "judge_ms": ms(judged),
            "parts": parts.collect::<Vec<_>>(),
        }));
        return Ok(FINE);
    }
    out.say(&format!("Read in {:.0} ms, all parts at the same time:", ms(read)));
    for (name, took) in times {
        out.say(&format!("{:>8.0} ms  {name}", ms(took)));
    }
    out.say(&format!(
        "{} judged in {:.1} ms",
        plural(checked.len(), "check", "checks"),
        ms(judged)
    ));
    Ok(FINE)
}

fn test(o: &Options, out: &Out, what: &str, letter: Option<&str>) -> Result<u8, String> {
    use doctor::model::trial::{connection, drive, memory, processor};
    let seconds = o.time;
    match what {
        "connection" | "network" => {
            let words = |_: &connection::Connection| "asking around".to_owned();
            conduct(o, out, Trial::Connection, &Task::Connection, words)
        }
        "memory" | "ram" => {
            let words = |m: &memory::Memory| {
                let mistakes = plural(m.errors as usize, "mistake", "mistakes");
                format!("round {}, {}, {mistakes}", m.rounds + 1, m.pattern.to_lowercase())
            };
            conduct(o, out, Trial::Memory, &Task::Memory { seconds }, words)
        }
        "processor" | "cpu" => {
            let words = |c: &processor::Processor| {
                let wrong: u64 = c.threads.iter().map(|t| t.wrong).sum();
                let who = c.alone.and_then(|i| c.threads.get(i));
                let who = who.map_or("all cores".into(), |t| format!("core {} alone", t.core));
                format!("{who}, {wrong} wrong")
            };
            conduct(o, out, Trial::Processor, &Task::Processor { seconds }, words)
        }
        "drive" | "disk" => {
            let letter = letter.unwrap_or("C:").trim_end_matches(['\\', ':']).to_uppercase() + ":";
            let known = doctor::sys::drives::letters();
            if !known.contains(&letter) {
                return Err(format!("There is no drive {letter} here, only {}", known.join(", ")));
            }
            let words = |d: &drive::DriveTest| d.step.to_lowercase();
            conduct(o, out, Trial::Drive, &Task::Drive { letter }, words)
        }
        _ => Err(format!("There is no test {what}. Try connection, memory, processor or drive.")),
    }
}

/// Runs a test, says how far it is, and keeps what it found for the app.
fn conduct<S: State>(
    o: &Options,
    out: &Out,
    trial: Trial,
    task: &Task,
    words: fn(&S) -> String,
) -> Result<u8, String> {
    let running = Running::<S>::start(task, || {})?;
    let verdict = loop {
        if let Some(verdict) = running.verdict(trial) {
            break verdict;
        }
        let state = running.state();
        waiting(&format!("{:>3.0}%  {}", state.progress() * 100.0, words(&state)));
        std::thread::sleep(Duration::from_millis(100));
    };
    waiting("");
    let (state, text, found, code) = match &verdict {
        Verdict::Good(text) => ("fine", text.as_str(), &[][..], FINE),
        Verdict::Bad(found) => ("found", "", &found[..], FOUND),
        Verdict::Unknown(why) => ("unknown", why.as_str(), &[][..], FAILED),
    };
    if o.json {
        out.json(&json!({
            "outcome": state,
            "text": text,
            "findings": found.iter().map(finding_json).collect::<Vec<_>>(),
            "measured": running.state(),
        }));
    } else {
        if !text.is_empty() {
            out.after("", 0, text);
        }
        found.iter().for_each(|f| show(out, f, false));
    }
    let doctor = Doctor::new(config::home(), Arc::new(|| {}));
    doctor.finished(trial, verdict);
    match doctor.take_problem() {
        Some(problem) => Err(problem),
        None => Ok(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Options, String> {
        parse(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn options_and_words() {
        let o = parsed("test memory --time 10m --json").unwrap();
        assert_eq!((o.time, o.json, o.verbose), (600, true, false));
        assert_eq!(o.words, ["test", "memory"]);
        assert_eq!(parsed("check --help").unwrap().words, ["help"]);
        assert!(
            parsed("--nonsense").is_err() && parsed("-t").is_err() && parsed("-t soon").is_err()
        );
    }

    #[test]
    fn times() {
        assert_eq!(seconds("90"), Some(90));
        assert_eq!(seconds("30s"), Some(30));
        assert_eq!(seconds("2h"), Some(7200));
        for wrong in ["", "0", "m", "5 m", "-3", "9999999h", "1d"] {
            assert_eq!(seconds(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn long_lines_are_cut_at_spaces() {
        assert_eq!(wrap("one two three", Some(8)), ["one two", "three"]);
        assert_eq!(wrap("extraordinary words", Some(5)), ["extraordinary", "words"]);
        assert_eq!(wrap("one two three", None), ["one two three"]);
        assert_eq!(wrap("", Some(8)), [""]);
    }
}
