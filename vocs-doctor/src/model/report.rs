//! A check-up to hand to somebody else: a friend, a forum, or an AI. Names of people, PCs and
//! networks are taken out first.

use super::checkup::{CheckUp, verdict};
use super::finding::{Finding, Outcome};
use super::format::plural;
use crate::sys::LocalTime;
use std::fmt::Write;
use std::net::IpAddr;

/// What must not leave this PC.
#[derive(Clone, Debug, Default)]
pub struct Mask {
    /// Words of this PC, and what to put in their place.
    words: Vec<(String, &'static str)>,
}

impl Mask {
    pub fn of_this_pc() -> Self {
        let mut words = Vec::new();
        for (var, instead) in [
            ("COMPUTERNAME", "<this PC>"),
            ("USERNAME", "<user>"),
            ("USERDOMAIN", "<domain>"),
            ("USERDNSDOMAIN", "<domain>"),
        ] {
            let word = std::env::var(var).unwrap_or_default();
            // Short or common ones would take out half of the text.
            if word.len() >= 3
                && !["user", "admin", "windows"].contains(&word.to_lowercase().as_str())
            {
                words.push((word, instead));
            }
        }
        Self { words }
    }

    #[cfg(test)]
    fn with(words: &[(&str, &'static str)]) -> Self {
        Self { words: words.iter().map(|(w, i)| ((*w).to_owned(), *i)).collect() }
    }

    pub fn hide(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        // A folder anywhere on a drive can identify someone. Spaces are valid in
        // paths, so discard through the end of the field, not just the first word.
        for line in text.split_inclusive('\n') {
            let mut rest = line;
            while let Some(at) = [r":\", ":/", r"\\"].iter().filter_map(|p| rest.find(p)).min() {
                out.push_str(&rest[..at]);
                out.push_str("<path>");
                rest = &rest[at + 2..];
                rest = &rest[rest.find(['\n', '\r', '|', '"']).unwrap_or(rest.len())..];
            }
            out.push_str(rest);
        }
        // The longest first, so that a name within another one does not leave the rest behind.
        let mut words: Vec<&(String, &str)> = self.words.iter().collect();
        words.sort_by_key(|(word, _)| std::cmp::Reverse(word.len()));
        for (word, instead) in words {
            out = replace_word(&out, word, instead);
        }
        hide_numbers(&out)
    }
}

fn find_ignoring_case(text: &str, what: &str) -> Option<usize> {
    let (text, what) = (text.as_bytes(), what.as_bytes());
    text.windows(what.len()).position(|w| w.eq_ignore_ascii_case(what))
}

/// These are nobody's name, also if somebody is called like they begin.
const OURS: [&str; 5] =
    ["vocs-doctor", "vocs-explorer", "vocs-spotlight", "vocs-taskmgr", "vocs-win-tools"];

/// Whether one word ends and another begins here. `PaulaClock` is two words, `Paulaner` is one.
fn is_seam(before: Option<char>, after: Option<char>) -> bool {
    let (Some(a), Some(b)) = (before, after) else { return true };
    !a.is_alphanumeric()
        || !b.is_alphanumeric()
        || a.is_lowercase() && b.is_uppercase()
        || a.is_numeric() != b.is_numeric()
}

fn replace_word(text: &str, word: &str, instead: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = find_ignoring_case(rest, word) {
        let end = at + word.len();
        // Only ASCII is folded, so these are always whole letters.
        let (before, found, after) = (&rest[..at], &rest[at..end], &rest[end..]);
        let whole = is_seam(before.chars().next_back(), found.chars().next())
            && is_seam(found.chars().next_back(), after.chars().next());
        let ours = OURS.iter().any(|name| rest[at..].starts_with(name));
        out.push_str(before);
        out.push_str(if whole && !ours { instead } else { found });
        rest = &rest[end..];
    }
    out + rest
}

/// Numbers that belong to one PC or person: addresses in the internet, of network cards, and of
/// accounts, and mail addresses.
fn hide_numbers(text: &str) -> String {
    let part =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '-' | '@' | '_' | '+');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
        if end > 0 {
            out.push_str(&hide_token(&rest[..end]));
        }
        let gap = rest[end..].find(part).map_or(rest.len(), |g| end + g);
        out.push_str(&rest[end..gap]);
        rest = &rest[gap..];
    }
    out
}

fn hide_token(token: &str) -> String {
    let bare = token.trim_end_matches(['.', ':', '-']);
    let tail = &token[bare.len()..];
    let hex_pairs = |by: char| {
        let parts: Vec<&str> = bare.split(by).collect();
        parts.len() == 6
            && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    const ACCOUNT: &str = "S-1-5-21-";
    if let Some((before, _)) = bare.split_once(ACCOUNT) {
        return format!("{before}{ACCOUNT}…{tail}");
    }
    let instead = match () {
        () if hex_pairs('-') || hex_pairs(':') => "<address>",
        () if bare.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.')) => {
            "<mail>"
        }
        () if is_personal(bare) => "<address>",
        () => return token.to_owned(),
    };
    format!("{instead}{tail}")
}

/// An address in the internet, as opposed to one at home or of a well-known name server.
fn is_personal(text: &str) -> bool {
    // Versions such as 32.0.16.2147 have parts that are too large, and are no addresses.
    match text.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let home =
                ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified();
            // The first number of a version is often small.
            !home && ip.octets()[0] >= 11 && super::known::name_server(text).is_none()
        }
        Ok(IpAddr::V6(ip)) => {
            !ip.is_loopback() && !ip.is_unspecified() && super::known::name_server(text).is_none()
        }
        Err(_) => false,
    }
}

fn when(at: i64) -> String {
    LocalTime::from_filetime(at).map(|t| format!("{}, {}", t.date(), t.clock())).unwrap_or_default()
}

/// Everything in Markdown, which forums and AIs both read.
pub fn text(c: &CheckUp, findings: &[Finding], mask: &Mask) -> String {
    let mut out = String::new();
    let _ = write_text(&mut out, c, findings);
    mask.hide(&out)
}

const MADE: &str = concat!(
    "Made with vocs-doctor ",
    env!("CARGO_PKG_VERSION"),
    ". Names of people, PCs and networks were taken out."
);

fn write_text(out: &mut String, c: &CheckUp, findings: &[Finding]) -> std::fmt::Result {
    writeln!(out, "# Check-up of a Windows PC\n")?;
    writeln!(out, "{}. {}.\n", when(c.at), about(c))?;
    writeln!(out, "**{}**", verdict(c, findings))?;
    for f in findings {
        writeln!(out, "\n## {}: {}\n\n{}", f.severity.label(), f.title, f.detail)?;
        if !f.clues.is_empty() {
            writeln!(out)?;
            f.clues.iter().try_for_each(|clue| writeln!(out, "- {clue}"))?;
        }
        if !f.evidence.is_empty() && !private_network(&f.id) {
            writeln!(out, "\n| Seen | |\n| --- | --- |")?;
            for e in &f.evidence {
                writeln!(
                    out,
                    "| {} | {} |",
                    e.label.trim().replace('|', "\\|"),
                    e.value.replace('|', "\\|")
                )?;
            }
        }
        if !f.steps.is_empty() {
            writeln!(out, "\nSuggested:\n")?;
            for (i, step) in f.steps.iter().enumerate() {
                writeln!(out, "{}. {step}", i + 1)?;
            }
        }
    }
    writeln!(out, "\n## This PC")?;
    for g in &c.pc {
        writeln!(out, "\n**{}**\n", g.name)?;
        g.rows.iter().try_for_each(|(label, value)| writeln!(out, "- {label}: {value}"))?;
    }
    writeln!(out, "\n## Everything else that was checked\n")?;
    for check in &c.checked {
        match &check.outcome {
            Outcome::Fine(_) if private_network(&check.id) => {
                writeln!(out, "- {}: checked (details hidden)", check.name)?
            }
            Outcome::Fine(text) => writeln!(out, "- {}: {text}", check.name)?,
            Outcome::NeedsAdmin => {
                writeln!(out, "- {}: not known, needs administrator rights", check.name)?
            }
            Outcome::Unknown(why) => writeln!(out, "- {}: not known. {why}", check.name)?,
            Outcome::Found(_) => {}
        }
    }
    writeln!(out, "\n---\n\n{MADE}")
}

// Host aliases and proxy endpoints may be arbitrary single words. Mask by
// source rather than guessing which strings are names after formatting.
fn private_network(id: &str) -> bool {
    matches!(id, "hosts" | "proxy")
}

fn about(c: &CheckUp) -> String {
    let hidden = c.need_admin();
    let hidden = if hidden == 0 {
        String::new()
    } else {
        format!(", {hidden} of them only as administrator")
    };
    format!("{}{hidden}", plural(c.checked.len(), "check", "checks"))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A page of its own, which loads nothing from anywhere.
pub fn html(c: &CheckUp, findings: &[Finding], mask: &Mask) -> String {
    let mut out = String::new();
    let _ = write_html(&mut out, c, findings, mask);
    out
}

const STYLE: &str = "\
:root{color-scheme:light dark;--page:#f3f4f6;--card:#fff;--text:#191919;--dim:#5f6368;--line:#dfe2e7;\
--tip:#1b64be;--warning:#b97a00;--serious:#c2541d;--critical:#c62f30;--good:#008a17}\
@media(prefers-color-scheme:dark){:root{--page:#0f1115;--card:#1b1e24;--text:#efefef;--dim:#9c9c9c;\
--line:#2a2d35;--tip:#338ced;--warning:#fbb315;--serious:#f18a59;--critical:#eb6263;--good:#0aac23}}\
*{box-sizing:border-box}body{margin:0;padding:40px 20px;background:var(--page);color:var(--text);\
font:15px/1.5 'Segoe UI Variable Text','Segoe UI',system-ui,sans-serif}main{max-width:860px;margin:auto}\
h1{font-size:28px;margin:0 0 4px}h2{font-size:18px;margin:36px 0 12px}h3{font-size:16px;margin:0 0 4px}\
p{margin:0 0 10px}.dim{color:var(--dim)}section{background:var(--card);border-radius:12px;padding:20px 22px;\
margin:0 0 12px;border-left:4px solid var(--edge,transparent)}.level{font-weight:600;font-size:13px;\
color:var(--edge)}table{width:100%;border-collapse:collapse;margin:10px 0;font-size:14px}td{padding:6px 12px 6px 0;\
border-top:1px solid var(--line);vertical-align:top;overflow-wrap:anywhere}td:first-child{color:var(--dim);width:30%}\
ul,ol{margin:8px 0;padding-left:22px}li{margin:3px 0}";

fn write_html(
    out: &mut String,
    c: &CheckUp,
    findings: &[Finding],
    mask: &Mask,
) -> std::fmt::Result {
    let t = |text: &str| escape(&mask.hide(text));
    write!(
        out,
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width\"><title>Check-up of a Windows PC</title><style>{STYLE}</style>\
         <main><h1>{}</h1><p class=\"dim\">{}. {}.</p>",
        t(&verdict(c, findings)),
        t(&when(c.at)),
        t(&about(c))
    )?;
    for f in findings {
        let color = f.severity.label().to_lowercase();
        write!(
            out,
            "<section style=\"--edge:var(--{color})\"><div class=\"level\">{}</div><h3>{}</h3><p>{}</p>",
            f.severity.label(),
            t(&f.title),
            t(&f.detail)
        )?;
        list(out, "ul", &f.clues, &t)?;
        if !private_network(&f.id) {
            table(out, f.evidence.iter().map(|e| (e.label.trim(), e.value.as_str())), &t)?;
        }
        if !f.steps.is_empty() {
            write!(out, "<p><b>What to do</b></p>")?;
            list(out, "ol", &f.steps, &t)?;
        }
        write!(out, "</section>")?;
    }
    write!(out, "<h2>This PC</h2>")?;
    for g in &c.pc {
        write!(out, "<section><h3>{}</h3>", t(&g.name))?;
        table(out, g.rows.iter().map(|(l, v)| (l.as_str(), v.as_str())), &t)?;
        write!(out, "</section>")?;
    }
    write!(out, "<h2>Everything else that was checked</h2><section>")?;
    let rest: Vec<(&str, String)> = c
        .checked
        .iter()
        .filter_map(|check| {
            let text = match &check.outcome {
                Outcome::Fine(_) if private_network(&check.id) => "Checked (details hidden)".into(),
                Outcome::Fine(text) => text.clone(),
                Outcome::NeedsAdmin => "Not known, needs administrator rights".into(),
                Outcome::Unknown(why) => format!("Not known. {why}"),
                Outcome::Found(_) => return None,
            };
            Some((check.name.as_str(), text))
        })
        .collect();
    table(out, rest.iter().map(|(name, text)| (*name, text.as_str())), &t)?;
    write!(out, "</section><p class=\"dim\">{MADE}</p></main></html>")
}

fn list(
    out: &mut String,
    tag: &str,
    items: &[String],
    t: &dyn Fn(&str) -> String,
) -> std::fmt::Result {
    if items.is_empty() {
        return Ok(());
    }
    write!(out, "<{tag}>")?;
    items.iter().try_for_each(|item| write!(out, "<li>{}</li>", t(item)))?;
    write!(out, "</{tag}>")
}

fn table<'a>(
    out: &mut String,
    rows: impl Iterator<Item = (&'a str, &'a str)>,
    t: &dyn Fn(&str) -> String,
) -> std::fmt::Result {
    let mut rows = rows.peekable();
    if rows.peek().is_none() {
        return Ok(());
    }
    write!(out, "<table>")?;
    for (label, value) in rows {
        write!(out, "<tr><td>{}</td><td>{}</td></tr>", t(label), t(value))?;
    }
    write!(out, "</table>")
}

#[cfg(test)]
mod tests {
    use super::super::checks;
    use super::super::facts::testing::*;
    use super::*;
    use std::time::Duration;

    fn mask() -> Mask {
        Mask::with(&[("PAULA-PC", "<this PC>"), ("paula", "<user>")])
    }

    #[test]
    fn neither_export_includes_private_paths_or_network_names() {
        let mut f = healthy();
        let net = f.net.as_mut().unwrap();
        net.hosts.push(("192.168.0.9".into(), "family-nas.home".into()));
        net.proxy.on = true;
        net.proxy.server = "private-gateway:3128".into();
        let mut c = CheckUp::new(&f, checks::run(&f), Duration::ZERO, &[]);
        for path in [
            r"C:\Users\Alice\Documents\ClientName",
            r"D:\Clients\Jane Doe\Medical",
            r"\\family-server\Secret",
            "E:/Private/Archive",
        ] {
            c.pc[0].rows.push(("Folder".into(), path.into()));
        }
        for report in [text(&c, &c.findings(), &mask()), html(&c, &c.findings(), &mask())] {
            for private in [
                "ClientName",
                "Alice",
                "Jane Doe",
                "Medical",
                "family-server",
                "Archive",
                "family-nas",
                "private-gateway",
            ] {
                assert!(!report.contains(private), "left {private} in the report");
            }
        }
    }

    #[test]
    fn people_and_pcs_are_taken_out() {
        let hide = |text: &str| mask().hide(text);
        assert_eq!(hide(r"C:\Users\Jo Doe\AppData\x.exe"), "C<path>");
        assert_eq!(hide(r"c:\users\Public\x.exe"), "c<path>");
        assert_eq!(hide(r"D:\Paula\tools on paula-pc"), "D<path>");
        assert_eq!(hide("Paulaner stays"), "Paulaner stays", "a word that only begins like it");
        assert_eq!(hide("PaulaClockApp, myPaula, paula24"), "<user>ClockApp, my<user>, <user>24");
        assert_eq!(hide("OneDrive-S-1-5-21-18-20-22-1001 a"), "OneDrive-S-1-5-21-… a");
        assert_eq!(hide("task S-1-5-21-18-20-22-1001."), "task S-1-5-21-….");
        assert_eq!(hide("mail a.b@example.com now"), "mail <mail> now");
    }

    #[test]
    fn addresses_in_the_internet_are_taken_out_and_versions_are_not() {
        let hide = |text: &str| mask().hide(text);
        assert_eq!(hide("203.0.113.5, most likely"), "<address>, most likely");
        assert_eq!(hide("2001:db8::7 and fe80::1"), "<address> and <address>");
        assert_eq!(hide("00-00-5E-00-53-01"), "<address>");
        for kept in [
            "192.168.0.1 and 1.1.1.1",
            "version 32.0.16.2147",
            "10.0.26100.1",
            "1.467.127.0",
            "16 Dec 02:16",
            "0x80073D02: x",
        ] {
            assert_eq!(hide(kept), kept);
        }
    }

    fn sample() -> (CheckUp, Vec<Finding>) {
        let mut f = healthy();
        f.doors.old_file_sharing = true;
        f.exclusions = Err(crate::sys::Missing::NeedsAdmin);
        f.programs[0].name = "AnyDesk <beta> of Paula".into();
        f.roots = Ok(vec!["Root | of paula-pc <x>".into()]);
        let c = CheckUp::new(&f, checks::run(&f), Duration::from_secs(4), &[]);
        let findings = c.findings();
        (c, findings)
    }

    #[test]
    fn a_report_says_everything_but_who() {
        let (c, findings) = sample();
        let text = text(&c, &findings, &mask());
        for part in [
            "# Check-up of a Windows PC",
            "**One thing needs attention**",
            "## Serious: The old way of sharing files is switched on",
            r"| Trusted | Root \| of <this PC> <x> |",
            "- Version: Windows 11 Pro 25H2",
            "- What the antivirus leaves out: not known, needs administrator rights",
        ] {
            assert!(text.contains(part), "{part} is missing in:\n{text}");
        }
        assert!(!text.to_lowercase().contains("paula"), "{text}");
    }

    #[test]
    fn somebody_may_be_called_like_this_app() {
        let (c, findings) = sample();
        let mask = Mask::with(&[("vocs", "<user>")]);
        assert!(text(&c, &findings, &mask).contains("Made with vocs-doctor "));
        assert!(html(&c, &findings, &mask).contains("Made with vocs-doctor "));
        assert_eq!(mask.hide("Vocs and vocs-tools"), "<user> and <user>-tools");
    }

    #[test]
    fn the_page_loads_nothing_and_shows_names_as_text() {
        let (c, findings) = sample();
        let page = html(&c, &findings, &mask());
        assert!(page.contains("Root | of &lt;this PC&gt; &lt;x&gt;"), "{page}");
        for bad in ["<script", "http:", "https:", "src=", "url(", "@import"] {
            assert!(!page.contains(bad), "{bad}");
        }
        assert!(!page.to_lowercase().contains("paula"));
        for tag in ["section", "table", "main", "ul", "ol"] {
            let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
            assert_eq!(page.matches(&open).count(), page.matches(&close).count(), "{tag}");
        }
    }

    #[test]
    fn this_pc_is_known_to_the_mask() {
        let mask = Mask::of_this_pc();
        if let Ok(name) = std::env::var("COMPUTERNAME")
            && name.len() >= 3
        {
            assert!(!mask.hide(&format!("on {name}.")).contains(&name));
        }
    }
}
