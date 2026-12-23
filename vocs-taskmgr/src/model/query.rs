//! The search box language.
//!
//! Plain words match anything visible. Fields narrow it down: `port:3000`, `cpu>5`, `mem>500m`,
//! `cwd:vocs`, `is:orphan`. Words are combined with AND, `|` means OR, and `-` excludes.

use super::snapshot::{Proc, Status};
use crate::sys::procinfo::{Arch, Integrity};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Compare {
    Less,
    LessOrEqual,
    Equal,
    GreaterOrEqual,
    Greater,
}

impl Compare {
    fn test(self, a: f64, b: f64) -> bool {
        match self {
            Self::Less => a < b,
            Self::LessOrEqual => a <= b,
            Self::Equal => a == b,
            Self::GreaterOrEqual => a >= b,
            Self::Greater => a > b,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Number {
    Pid,
    Parent,
    Cpu,
    Memory,
    Commit,
    Disk,
    Net,
    Gpu,
    GpuMemory,
    Threads,
    Handles,
    Port,
    Connections,
    Age,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Text {
    Name,
    User,
    Path,
    Command,
    Folder,
    Title,
    Service,
    Company,
    Description,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Flag {
    App,
    Service,
    Elevated,
    Suspended,
    Hung,
    Orphan,
    New,
    Critical,
    Restricted,
    Bits32,
    Store,
}

#[derive(Clone, Debug, PartialEq)]
enum Test {
    Any(String),
    Number(Number, Compare, f64),
    Text(Text, String),
    Flag(Flag),
}

#[derive(Clone, Debug, PartialEq)]
struct Term {
    negate: bool,
    test: Test,
}

/// Alternatives, each a list of terms that must all hold.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    any_of: Vec<Vec<Term>>,
    /// Something that looks like a field but is not one, to tell the user.
    pub problem: Option<String>,
}

const FLAGS: [(&str, Flag); 16] = [
    ("app", Flag::App),
    ("service", Flag::Service),
    ("elevated", Flag::Elevated),
    ("admin", Flag::Elevated),
    ("suspended", Flag::Suspended),
    ("hung", Flag::Hung),
    ("frozen", Flag::Hung),
    ("orphan", Flag::Orphan),
    ("new", Flag::New),
    ("critical", Flag::Critical),
    ("restricted", Flag::Restricted),
    ("32bit", Flag::Bits32),
    ("x86", Flag::Bits32),
    ("store", Flag::Store),
    ("uwp", Flag::Store),
    ("packaged", Flag::Store),
];

fn number_field(name: &str) -> Option<Number> {
    Some(match name {
        "pid" => Number::Pid,
        "ppid" | "parent" => Number::Parent,
        "cpu" => Number::Cpu,
        "mem" | "memory" | "ram" => Number::Memory,
        "commit" | "private" => Number::Commit,
        "disk" | "io" => Number::Disk,
        "net" | "network" => Number::Net,
        "gpu" => Number::Gpu,
        "vram" | "gpumem" => Number::GpuMemory,
        "threads" => Number::Threads,
        "handles" => Number::Handles,
        "port" => Number::Port,
        "conns" | "connections" => Number::Connections,
        "age" => Number::Age,
        _ => return None,
    })
}

fn text_field(name: &str) -> Option<Text> {
    Some(match name {
        "name" => Text::Name,
        "user" => Text::User,
        "path" | "exe" => Text::Path,
        "cmd" | "command" | "args" => Text::Command,
        "cwd" | "dir" | "folder" | "project" => Text::Folder,
        "title" | "window" => Text::Title,
        "svc" | "service" => Text::Service,
        "company" | "publisher" => Text::Company,
        "desc" | "description" => Text::Description,
        _ => return None,
    })
}

/// Splits on spaces, keeping `"quoted text"` together.
fn words(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in input.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            '|' if !quoted => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                out.push("|".into());
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// `500m` is a size for memory, but five hundred minutes for age.
fn parse_number(field: Number, text: &str) -> Option<f64> {
    let text = text.trim_end_matches('%').trim_end_matches("/s");
    let split = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let value: f64 = text[..split].parse().ok()?;
    let unit = text[split..].trim_end_matches('b');
    let scale = match (field, unit) {
        (_, "") => 1.0,
        (Number::Age, "s") => 1.0,
        (Number::Age, "m" | "min") => 60.0,
        (Number::Age, "h") => 3600.0,
        (Number::Age, "d") => 86_400.0,
        (Number::Age, _) => return None,
        (_, "k") => 1024.0,
        (_, "m") => 1024.0 * 1024.0,
        (_, "g") => 1024.0 * 1024.0 * 1024.0,
        (_, "t") => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some(value * scale)
}

fn parse_test(word: &str) -> Result<Test, String> {
    let Some(at) = word.find([':', '>', '<', '=']) else {
        return Ok(Test::Any(word.to_owned()));
    };
    let (field, rest) = word.split_at(at);
    // `C:\...` and `http://...` are text to look for, not fields.
    if field.len() <= 1 || rest.starts_with(":\\") || rest.starts_with(":/") {
        return Ok(Test::Any(word.to_owned()));
    }
    let (compare, value) = if let Some(v) = rest.strip_prefix(">=") {
        (Compare::GreaterOrEqual, v)
    } else if let Some(v) = rest.strip_prefix("<=") {
        (Compare::LessOrEqual, v)
    } else if let Some(v) = rest.strip_prefix('>') {
        (Compare::Greater, v)
    } else if let Some(v) = rest.strip_prefix('<') {
        (Compare::Less, v)
    } else {
        (Compare::Equal, &rest[1..])
    };
    if value.is_empty() {
        // Still typing. Match everything rather than flashing an empty list.
        return Ok(Test::Any(String::new()));
    }
    if field == "is" {
        return FLAGS
            .iter()
            .find(|(name, _)| *name == value)
            .map(|(_, flag)| Test::Flag(*flag))
            .ok_or_else(|| format!("is:{value} is not known. Try is:app, is:service, is:orphan, is:elevated, is:hung or is:new."));
    }
    if let Some(n) = number_field(field) {
        return parse_number(n, value)
            .map(|v| Test::Number(n, compare, v))
            .ok_or_else(|| format!("\"{value}\" is not a number I can use with {field}."));
    }
    if let Some(t) = text_field(field) {
        return Ok(Test::Text(t, value.to_owned()));
    }
    // Command lines are full of `a=b` and `x:y`, so an unknown field is just text.
    Ok(Test::Any(word.to_owned()))
}

impl Query {
    pub fn parse(input: &str) -> Self {
        Self::parse_inner(input, false)
    }

    /// A filter for a destructive command must never silently drop a predicate.
    pub fn for_termination(input: &str) -> Result<Self, String> {
        if !input.matches('"').count().is_multiple_of(2) {
            return Err("Unclosed quote in the process filter.".into());
        }
        let mut query = Self::parse_inner(input, true);
        if let Some(problem) = query.problem.take() {
            return Err(problem);
        }
        // Everything that was not left out would end.
        if query.any_of.iter().any(|terms| terms.iter().all(|t| t.negate)) {
            return Err("This only says what to leave out. Say what to end as well.".into());
        }
        Ok(query)
    }

    fn parse_inner(input: &str, strict: bool) -> Self {
        let mut out = Self::default();
        let mut group = Vec::new();
        for word in words(&input.to_lowercase()) {
            if word == "|" || word == "or" {
                if strict && group.is_empty() {
                    out.problem = Some("Missing filter before OR.".into());
                }
                if !group.is_empty() {
                    out.any_of.push(std::mem::take(&mut group));
                }
                continue;
            }
            let (negate, body) = match word.strip_prefix(['-', '!']) {
                // `--port` and a lone dash are ordinary text.
                Some(rest) if !rest.is_empty() && !rest.starts_with('-') => (true, rest),
                _ => (false, word.as_str()),
            };
            if strict
                && (body.trim().is_empty()
                    || matches!(body, "-" | "!")
                    || body.trim_end().ends_with([':', '<', '>', '=']))
            {
                out.problem = Some(format!("Incomplete process filter: {word}"));
                continue;
            }
            match parse_test(body) {
                Ok(Test::Any(text)) if text.is_empty() => {}
                Ok(Test::Number(_, _, value)) if strict && !value.is_finite() => {
                    out.problem = Some(format!("Number out of range: {word}"));
                }
                Ok(test) => group.push(Term { negate, test }),
                Err(problem) => out.problem = Some(problem),
            }
        }
        if !group.is_empty() {
            out.any_of.push(group);
        } else if strict && out.problem.is_none() {
            out.problem = Some("A complete process filter is required after each OR.".into());
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.any_of.is_empty()
    }

    pub fn matches(&self, p: &Proc, now: i64) -> bool {
        self.any_of.is_empty()
            || self
                .any_of
                .iter()
                .any(|terms| terms.iter().all(|t| t.test.matches(p, now) != t.negate))
    }
}

/// Case-insensitive search. `needle` is already lowercase.
pub fn contains(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle.is_ascii() {
        let (h, n) = (haystack.as_bytes(), needle.as_bytes());
        return h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle)
}

fn opt(text: &Option<std::sync::Arc<str>>) -> &str {
    text.as_deref().unwrap_or("")
}

impl Test {
    fn matches(&self, p: &Proc, now: i64) -> bool {
        match self {
            Self::Any(needle) => {
                contains(&p.name, needle)
                    || contains(opt(&p.info.cmdline), needle)
                    || contains(opt(&p.info.path), needle)
                    || contains(p.description(), needle)
                    || contains(opt(&p.info.cwd), needle)
                    || p.titles.iter().any(|t| contains(t, needle))
                    || p.services.iter().any(|s| contains(s, needle))
                    || needle.parse::<u32>().is_ok_and(|n| {
                        n == p.key.pid || p.ports.iter().any(|port| *port as u32 == n)
                    })
            }
            Self::Number(Number::Port, compare, value) => {
                p.ports.iter().any(|port| compare.test(*port as f64, *value))
            }
            Self::Number(field, compare, value) => {
                let actual = match field {
                    Number::Pid => p.key.pid as f64,
                    Number::Parent => p.ppid as f64,
                    Number::Cpu => p.usage.cpu_smooth as f64,
                    Number::Memory => p.usage.memory as f64,
                    Number::Commit => p.usage.commit as f64,
                    Number::Disk => p.usage.disk(),
                    Number::Net => p.usage.net.unwrap_or(0.0),
                    Number::Gpu => p.usage.gpu as f64,
                    Number::GpuMemory => p.usage.gpu_memory as f64,
                    Number::Threads => p.usage.threads as f64,
                    Number::Handles => p.usage.handles as f64,
                    Number::Connections => p.connections as f64,
                    Number::Age => p.age(now),
                    Number::Port => unreachable!("handled above"),
                };
                compare.test(actual, *value)
            }
            Self::Text(field, needle) => match field {
                Text::Name => contains(&p.name, needle),
                Text::User => contains(opt(&p.info.user), needle),
                Text::Path => contains(opt(&p.info.path), needle),
                Text::Command => contains(opt(&p.info.cmdline), needle),
                Text::Folder => contains(opt(&p.info.cwd), needle),
                Text::Title => p.titles.iter().any(|t| contains(t, needle)),
                Text::Service => p.services.iter().any(|s| contains(s, needle)),
                Text::Company => contains(p.company(), needle),
                Text::Description => contains(p.description(), needle),
            },
            Self::Flag(flag) => match flag {
                Flag::App => p.is_app(),
                Flag::Service => !p.services.is_empty(),
                Flag::Elevated => {
                    p.info.elevated == Some(true) || p.info.integrity >= Integrity::High
                }
                Flag::Suspended => p.status == Status::Suspended,
                Flag::Hung => p.status == Status::NotResponding,
                Flag::Orphan => p.is_orphan(),
                Flag::New => p.fresh,
                Flag::Critical => p.info.critical,
                Flag::Restricted => p.info.restricted,
                Flag::Bits32 => p.info.arch == Arch::X86,
                Flag::Store => p.info.package.is_some(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::snapshot::testing::proc;
    use super::*;
    use crate::sys::procinfo::ProcInfo;
    use std::sync::Arc;

    fn node() -> Proc {
        let mut p = proc(4242, 1, "node.exe");
        p.usage.cpu_smooth = 7.5;
        p.usage.memory = 600 << 20;
        p.ports = vec![3000, 9229].into();
        p.info = Arc::new(ProcInfo {
            cmdline: Some(r"node C:\work\Shop\server.js --port=3000".into()),
            cwd: Some(r"C:\work\Shop".into()),
            user: Some("vocs".into()),
            ..Default::default()
        });
        p
    }

    fn hit(query: &str) -> bool {
        Query::parse(query).matches(&node(), 4242 + 600 * 10_000_000)
    }

    #[test]
    fn words_and_fields() {
        assert!(hit(""));
        assert!(hit("NODE shop"));
        assert!(!hit("node python"));
        assert!(hit("port:3000") && !hit("port:300"));
        assert!(hit("3000") && hit("4242") && !hit("4243"));
        assert!(hit("cwd:shop user:vocs"));
        assert!(!hit("cwd:server.js"));
    }

    #[test]
    fn comparisons_and_units() {
        assert!(hit("cpu>5") && !hit("cpu>7.5") && hit("cpu>=7.5"));
        assert!(hit("mem>500m") && hit("mem<1gb") && !hit("mem>1g"));
        assert!(hit("age>9m") && !hit("age>11m") && hit("age<1h"));
        assert!(hit("port>3000") && !hit("port>9229"));
    }

    #[test]
    fn exclusion_and_alternatives() {
        assert!(!hit("-node") && hit("-python") && hit("!python"));
        assert!(hit("python | node") && hit("python|node"));
        assert!(hit("python or cpu>5"));
        assert!(!hit("python | ruby"));
        assert!(!hit("node -port:3000"));
        // A dangling OR while typing changes nothing.
        assert!(hit("node |") && hit("| node"));
    }

    #[test]
    fn text_that_only_looks_like_a_field() {
        assert!(hit(r"C:\work"));
        assert!(hit("--port=3000"));
        assert!(!hit("http://localhost"));
        assert!(hit("\"shop\\server.js --port\""));
    }

    #[test]
    fn half_typed_and_wrong_input() {
        assert!(hit("cpu>") && hit("is:"));
        let q = Query::parse("is:banana");
        assert!(q.problem.unwrap().contains("is:app"));
        assert!(Query::parse("cpu>lots").problem.is_some());
        assert!(Query::parse("age>5g").problem.is_some());
        assert!(Query::parse("node").problem.is_none());
    }

    /// Everything else would end, as with `vtm kill -9`, which means something else on other systems.
    #[test]
    fn leaving_something_out_is_not_enough_to_end_the_rest() {
        for invalid in ["-9", "-node", "!node -python", "node | -python", "-python or node"] {
            assert!(Query::for_termination(invalid).is_err(), "{invalid}");
        }
        for valid in ["node -python", "-python node", "node -a | python -b", "--port"] {
            assert_eq!(Query::for_termination(valid).err(), None, "{valid}");
        }
        assert!(Query::parse("-node").problem.is_none(), "fine for looking at the list");
    }

    #[test]
    fn termination_requires_complete_alternatives() {
        for invalid in [
            "",
            " ",
            "name:",
            "name:\"   \"",
            "or",
            "cpu>",
            "cpu>=",
            "node |",
            "or node",
            "node || pid:2",
            "node -name:",
            "node or mem<",
            "-is:",
            "node \"foo",
            "node or cpu>lots",
            "!",
        ] {
            assert!(Query::for_termination(invalid).is_err(), "{invalid}");
        }
        let q = Query::for_termination("pid:4242 name:node | is:app").unwrap();
        assert!(q.matches(&node(), 0));
        assert!(!q.matches(&proc(100, 1, "node.exe"), 0));
    }

    #[test]
    fn flags() {
        assert!(hit("is:orphan"), "parent 1 is not running");
        assert!(!hit("is:app") && !hit("is:elevated"));
        let mut p = node();
        p.titles = vec!["Dev".into()].into();
        p.status = Status::Suspended;
        assert!(Query::parse("is:app is:suspended title:dev").matches(&p, 0));
    }

    #[test]
    fn case_folding() {
        assert!(contains("Straße ÜBER", "über"));
        assert!(contains("ABC", "") && contains("ABC", "bc") && !contains("AB", "abc"));
    }
}
