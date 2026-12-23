//! Turns what was typed into one list, best first.

use super::commands::{Command, PAGES, Page};
use super::config::Web;
use super::index::{self, Index, Item, Only};
use super::text::{Name, Needle, fit, folded};
use super::usage::Usage;
use super::{calc, format, units};
use crate::sys::apps::App;
use crate::sys::winlist::WindowInfo;
use std::collections::HashMap;

/// What Enter acts on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    App {
        id: String,
        path: Option<String>,
    },
    File {
        path: String,
        dir: bool,
    },
    Window {
        hwnd: isize,
        path: Option<String>,
    },
    Command(Command),
    /// A page of Windows Settings.
    Page(&'static str),
    /// An address that was typed.
    Url(String),
    Web(String),
    /// Copied.
    Answer(String),
    /// A command line for a terminal.
    Run(String),
}

impl Target {
    /// To recognise it by the next time. Things that will not come again have none.
    pub fn id(&self) -> Option<String> {
        Some(match self {
            Self::App { id, .. } => format!("app:{id}"),
            Self::File { path, dir: false } => format!("file:{path}"),
            Self::File { path, dir: true } => format!("folder:{path}"),
            Self::Command(c) => format!("command:{c:?}"),
            Self::Page(uri) => format!("page:{uri}"),
            _ => return None,
        })
    }

    /// Something on a drive that can be shown in its folder.
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::App { path, .. } | Self::Window { path, .. } => path.as_deref(),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::App { .. } => "App",
            Self::File { dir: true, .. } => "Folder",
            Self::File { .. } => "File",
            Self::Window { .. } => "Open window",
            Self::Command(_) => "Command",
            Self::Page(uri) if Page::is_tool(uri) => "Tool",
            Self::Page(_) => "Setting",
            Self::Url(_) | Self::Web(_) => "Web",
            Self::Answer(_) => "Copy",
            Self::Run(_) => "Terminal",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub target: Target,
    pub title: String,
    pub detail: String,
    /// Which characters of the title were typed.
    pub marks: Vec<u32>,
    pub score: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scope {
    #[default]
    All,
    Apps,
    Files,
    Folders,
    Windows,
    Settings,
}

impl Scope {
    pub const ALL: [Self; 6] =
        [Self::All, Self::Apps, Self::Files, Self::Folders, Self::Windows, Self::Settings];

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "Everything",
            Self::Apps => "Apps",
            Self::Files => "Files",
            Self::Folders => "Folders",
            Self::Windows => "Open windows",
            Self::Settings => "Settings",
        }
    }

    pub fn next(self, back: bool) -> Self {
        let n = Self::ALL.len();
        let at = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[(at + if back { n - 1 } else { 1 }) % n]
    }
}

/// An app with its name taken apart.
pub struct KnownApp {
    pub app: App,
    name: Name,
    /// The name of its program file, when that is another one: `winword`.
    file: Option<Name>,
}

impl From<App> for KnownApp {
    fn from(app: App) -> Self {
        let file = app.path.as_deref().and_then(|p| p.rsplit('\\').next());
        let stem = file.and_then(|f| f.rsplit_once('.')).map(|(stem, _)| stem);
        let file = stem.filter(|s| !s.eq_ignore_ascii_case(&app.name)).map(Name::new);
        Self { name: Name::new(&app.name), file, app }
    }
}

/// Everything there is to find.
pub struct World<'a> {
    pub apps: &'a [KnownApp],
    pub windows: &'a [WindowInfo],
    pub index: &'a Index,
    pub usage: &'a Usage,
    pub web: Web,
    /// Seconds since 1970.
    pub now: i64,
    /// What `~` stands for.
    pub home: &'a str,
    /// What is in a folder.
    pub list: &'a (dyn Fn(&str) -> Option<Vec<Item>> + Sync),
    /// Whether a picked file is still there.
    pub exists: &'a (dyn Fn(&str) -> bool + Sync),
}

pub const MOST: usize = 50;
/// The web search stays among the rows that can be seen without scrolling.
const WEB_ROW: usize = 7;

/// `None` if `stopped` said so, because something else was typed by now.
pub fn search(
    world: &World<'_>,
    typed: &str,
    scope: Scope,
    stopped: &(dyn Fn() -> bool + Sync),
) -> Option<Vec<Hit>> {
    let text = typed.trim();
    if text.is_empty() {
        return Some(recent(world, scope));
    }
    if let Some(line) = text.strip_prefix('>') {
        let line = line.trim();
        let hit = |line: &str| Hit {
            target: Target::Run(line.to_owned()),
            title: line.to_owned(),
            detail: "Run in a terminal".into(),
            marks: Vec::new(),
            score: 0,
        };
        return Some(if line.is_empty() { Vec::new() } else { vec![hit(line)] });
    }
    if let Some(path) = as_path(typed.trim_start(), world.home) {
        return Some(browse(&path, scope, world.list, world.exists));
    }
    let needle = Needle::new(text);
    let as_typed: String = needle.whole.iter().collect();
    let in_scope = |s: Scope| scope == Scope::All || scope == s;
    let mut hits = Vec::new();
    if scope == Scope::All {
        hits.extend(answers(text));
        hits.extend(address(text));
    }
    if in_scope(Scope::Apps) {
        hits.extend(world.apps.iter().filter_map(|a| app(a, &needle)));
    }
    if in_scope(Scope::Windows) {
        hits.extend(world.windows.iter().filter_map(|w| window(w, &needle)));
    }
    if in_scope(Scope::Settings) {
        hits.extend(settings(&needle, world.apps));
    }
    if stopped() {
        return None;
    }
    if in_scope(Scope::Files) || in_scope(Scope::Folders) {
        let only = match scope {
            Scope::Files => Only::Files,
            Scope::Folders => Only::Folders,
            _ => Only::All,
        };
        let found = world.index.find(&needle, only, world.now as u32, MOST, stopped)?;
        let picked = picked_files(world, &needle, only);
        hits.extend(found.into_iter().map(|f| {
            let path = world.index.path(f.id);
            file(path, world.index.is_dir(f.id), f.score, &needle)
        }));
        for hit in picked {
            if !hits.iter().any(|h| h.target == hit.target) {
                hits.push(hit);
            }
        }
    }
    for hit in &mut hits {
        if let Some(id) = hit.target.id() {
            hit.score += world.usage.bonus(&id, &as_typed, world.now);
        }
    }
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.title.len().cmp(&b.title.len())));
    let mut hits = varied(hits);
    hits.truncate(MOST);
    if scope == Scope::All && !matches!(hits.first(), Some(h) if matches!(h.target, Target::Url(_)))
    {
        hits.insert(hits.len().min(WEB_ROW), web(world.web, text));
    }
    Some(hits)
}

/// Twenty files called `index.ts` must not hide everything else, so most of them go to the end.
fn varied(hits: Vec<Hit>) -> Vec<Hit> {
    const SAME: usize = 3;
    let mut seen: HashMap<String, usize> = HashMap::new();
    let (mut first, rest): (Vec<Hit>, Vec<Hit>) = hits.into_iter().partition(|h| {
        let times = seen.entry(folded(&h.title)).or_default();
        *times += 1;
        *times <= SAME
    });
    first.extend(rest);
    first
}

fn web(web: Web, text: &str) -> Hit {
    Hit {
        target: Target::Web(web.address(text)),
        title: format!("Search the web for “{text}”"),
        detail: web.name().into(),
        marks: Vec::new(),
        score: 0,
    }
}

fn answers(text: &str) -> Option<Hit> {
    let hit = |title: String, detail: String, copy: String| Hit {
        target: Target::Answer(copy),
        title,
        detail,
        marks: Vec::new(),
        score: 3000,
    };
    if let Some(value) = calc::answer(text) {
        let title = format::number(value);
        let copy = title.replace(',', "");
        return Some(hit(title, format!("= {}", text.trim_end_matches('=').trim()), copy));
    }
    let c = units::convert(text)?;
    let value = format::number(round(c.to.0));
    let from = format!("{} {}", format::number(c.from.0), c.from.1);
    Some(hit(format!("{value} {}", c.to.1), format!("= {from}"), value.replace(',', "")))
}

/// Six digits are plenty for a conversion.
fn round(value: f64) -> f64 {
    if value == 0.0 {
        return 0.0;
    }
    let step = 10f64.powi(5 - value.abs().log10().floor() as i32);
    let rounded = (value * step).round() / step;
    if value.abs() >= 1e6 { value.round() } else { rounded }
}

fn address(text: &str) -> Option<Hit> {
    const ENDINGS: [&str; 26] = [
        "com", "org", "net", "io", "dev", "app", "ai", "co", "sg", "uk", "de", "fr", "eu", "us",
        "jp", "au", "ca", "in", "gov", "edu", "me", "tv", "gg", "xyz", "info", "sh",
    ];
    if text.contains(char::is_whitespace) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let known = lower.starts_with("https://") || lower.starts_with("http://");
    let host = lower.split(['/', '?', '#']).next().unwrap_or_default();
    let (name, port) = host.split_once(':').unwrap_or((host, ""));
    let local = name == "localhost" && port.parse::<u16>().is_ok();
    let labels: Vec<&str> = name.split('.').collect();
    let part =
        |l: &&str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let named = labels.len() > 1
        && labels.iter().all(part)
        && labels.last().is_some_and(|l| ENDINGS.contains(l));
    if !(known && lower.len() > 10 || local || named) {
        return None;
    }
    let url = match known {
        true => text.to_owned(),
        false if local => format!("http://{text}"),
        false => format!("https://{text}"),
    };
    Some(Hit {
        title: format!("Open {text}"),
        detail: "In your browser".into(),
        target: Target::Url(url),
        marks: Vec::new(),
        score: 2000,
    })
}

fn app(known: &KnownApp, needle: &Needle) -> Option<Hit> {
    let by_name = known.name.fit(needle);
    let by_file = known.file.as_ref().and_then(|f| f.fit(needle)).filter(|f| f.score > 700);
    let (score, marks) = match (by_name, by_file) {
        (Some(name), Some(file)) if file.score - 60 > name.score => (file.score - 60, name.marks),
        (Some(name), _) => (name.score, name.marks),
        (None, Some(file)) => (file.score - 60, Vec::new()),
        (None, None) => return None,
    };
    let app = &known.app;
    Some(Hit {
        target: Target::App { id: app.id.clone(), path: app.path.clone() },
        title: app.name.clone(),
        detail: String::new(),
        marks,
        score: score + 200,
    })
}

fn program(w: &WindowInfo) -> &str {
    let file = w.path.as_deref().and_then(|p| p.rsplit('\\').next()).unwrap_or_default();
    match file.rsplit_once('.').map_or(file, |(stem, _)| stem) {
        // The frame around minimised Store apps. It says nothing about them.
        "ApplicationFrameHost" => "",
        program => program,
    }
}

fn window(w: &WindowInfo, needle: &Needle) -> Option<Hit> {
    let program = program(w);
    let title = fit(needle, &w.title).filter(|f| f.score > 500);
    let (score, marks) = match (title, fit(needle, program).filter(|f| f.score > 700)) {
        (Some(t), _) => (t.score, t.marks),
        (None, Some(p)) => (p.score - 100, Vec::new()),
        (None, None) => return None,
    };
    Some(Hit {
        target: Target::Window { hwnd: w.hwnd, path: w.path.clone() },
        title: w.title.clone(),
        detail: program.to_owned(),
        marks,
        score: score + 150,
    })
}

fn settings(needle: &Needle, apps: &[KnownApp]) -> Vec<Hit> {
    let fits = |name: &str, words: &str| {
        let by_name = fit(needle, name);
        let by_words = fit(needle, words).filter(|f| f.score > 700).map(|f| f.score - 90);
        match (by_name, by_words) {
            (Some(n), w) if n.score >= w.unwrap_or(0) => Some((n.score, n.marks)),
            (_, w) => w.map(|w| (w, Vec::new())),
        }
    };
    let commands = Command::ALL.into_iter().filter_map(|c| {
        let (score, marks) = fits(c.name(), c.words())?;
        let target = Target::Command(c);
        Some(Hit {
            target,
            title: c.name().into(),
            detail: String::new(),
            marks,
            score: score + 80,
        })
    });
    let is_app = |name: &str| apps.iter().any(|a| a.app.name.eq_ignore_ascii_case(name));
    let pages = PAGES.iter().filter(|p| !is_app(p.name)).filter_map(|p| {
        let (score, marks) = fits(p.name, p.words)?;
        let target = Target::Page(p.uri);
        Some(Hit { target, title: p.name.into(), detail: String::new(), marks, score: score + 60 })
    });
    commands.chain(pages).collect()
}

fn file(path: String, dir: bool, score: i32, needle: &Needle) -> Hit {
    let (folder, name) = split(&path);
    Hit {
        title: name.to_owned(),
        detail: folder.to_owned(),
        marks: index::marks(needle, name),
        target: Target::File { dir, path },
        score,
    }
}

/// The folder and the name. A drive has no folder.
fn split(path: &str) -> (&str, &str) {
    match path.trim_end_matches('\\').rsplit_once('\\') {
        Some((folder, name)) if folder.ends_with(':') => (&path[..folder.len() + 1], name),
        Some((folder, name)) => (folder, name),
        None => ("", path),
    }
}

/// Files that were opened from here before are found wherever they are, also in skipped folders.
fn picked_files(world: &World<'_>, needle: &Needle, only: Only) -> Vec<Hit> {
    let mut out = Vec::new();
    for pick in world.usage.all() {
        let Some((path, dir)) = file_of(&pick.id) else { continue };
        if (dir && only == Only::Files) || (!dir && only == Only::Folders) {
            continue;
        }
        let Some(fit) = fit(needle, split(path).1).filter(|f| f.score > 540) else { continue };
        if (world.exists)(path) {
            out.push(file(path.to_owned(), dir, fit.score - 80, needle));
        }
    }
    out
}

fn file_of(id: &str) -> Option<(&str, bool)> {
    let file = id.strip_prefix("file:").map(|p| (p, false));
    file.or_else(|| Some((id.strip_prefix("folder:")?, true)))
}

/// What was picked most, for when nothing is typed yet.
fn recent(world: &World<'_>, scope: Scope) -> Vec<Hit> {
    let hit = |id: &str| -> Option<Hit> {
        let none = Needle::default();
        let plain = |target: Target, title: &str| Hit {
            target,
            title: title.to_owned(),
            detail: String::new(),
            marks: Vec::new(),
            score: 0,
        };
        if let Some((path, dir)) = file_of(id) {
            let wanted = match scope {
                Scope::All => true,
                Scope::Files => !dir,
                Scope::Folders => dir,
                _ => false,
            };
            return (wanted && (world.exists)(path)).then(|| file(path.to_owned(), dir, 0, &none));
        }
        if let Some(id) = id.strip_prefix("app:") {
            let app = &world.apps.iter().find(|a| a.app.id == id)?.app;
            let target = Target::App { id: app.id.clone(), path: app.path.clone() };
            return matches!(scope, Scope::All | Scope::Apps).then(|| plain(target, &app.name));
        }
        // Nobody wants to find "Shut down" on top because they do it every day.
        let page = PAGES.iter().find(|p| id.strip_prefix("page:") == Some(p.uri))?;
        let wanted = matches!(scope, Scope::All | Scope::Settings);
        wanted.then(|| plain(Target::Page(page.uri), page.name))
    };
    if scope == Scope::Windows {
        let every = world.windows.iter().map(|w| Hit {
            target: Target::Window { hwnd: w.hwnd, path: w.path.clone() },
            title: w.title.clone(),
            detail: program(w).to_owned(),
            marks: Vec::new(),
            score: 0,
        });
        return every.take(MOST).collect();
    }
    world.usage.best(world.now).into_iter().filter_map(|p| hit(&p.id)).take(8).collect()
}

/// `C:\x`, `~\x` or `\\server\x`, with backslashes.
pub fn as_path(text: &str, home: &str) -> Option<String> {
    let text = text.trim_start_matches('"').trim_end_matches('"');
    let slashed = text.replace('/', "\\");
    match slashed.as_bytes() {
        [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() => Some(slashed),
        [b'~'] => Some(format!("{home}\\")),
        [b'~', b'\\', ..] => Some(format!("{home}{}", &slashed[1..])),
        // Only once the share is complete. Asking for half a name takes seconds.
        [b'\\', b'\\', rest @ ..] => {
            (rest.iter().filter(|&&b| b == b'\\').count() >= 2).then_some(slashed)
        }
        _ => None,
    }
}

/// What a path that is being typed may become.
pub(super) fn browse(
    path: &str,
    scope: Scope,
    list: &dyn Fn(&str) -> Option<Vec<Item>>,
    exists: &dyn Fn(&str) -> bool,
) -> Vec<Hit> {
    if !matches!(scope, Scope::All | Scope::Files | Scope::Folders) {
        return Vec::new();
    }
    let (folder, start) = path.rsplit_once('\\').unwrap_or((path, ""));
    let folder = if folder.ends_with(':') { format!("{folder}\\") } else { folder.to_owned() };
    let needle = Needle::new(start);
    let mut hits = Vec::new();
    let base = folder.trim_end_matches('\\');
    for item in list(&folder).unwrap_or_default() {
        if (scope == Scope::Files && item.dir) || (scope == Scope::Folders && !item.dir) {
            continue;
        }
        let score = match needle.is_empty() {
            true => 0,
            false => match fit(&needle, &item.name).filter(|f| f.score > 500) {
                Some(fit) => fit.score,
                None => continue,
            },
        };
        let score = score - if item.hidden { 400 } else { 0 } + if item.dir { 50 } else { 0 };
        let mut hit = file(format!("{base}\\{}", item.name), item.dir, score, &needle);
        hit.detail.clear();
        hits.push(hit);
    }
    hits.sort_by(|a, b| {
        b.score.cmp(&a.score).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    // The folder itself comes first until something in it was asked for.
    if scope != Scope::Files && start.is_empty() && exists(&folder) {
        hits.insert(0, file(folder, true, 0, &needle));
    }
    hits.truncate(200);
    hits
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::index::tests::{garden, plant};

    const NOW: i64 = 1_790_000_000;

    /// A small made-up PC.
    pub struct Pc {
        pub apps: Vec<KnownApp>,
        pub windows: Vec<WindowInfo>,
        pub index: Index,
        pub usage: Usage,
    }

    pub fn pc() -> Pc {
        let app = |name: &str, path: &str| App {
            name: name.into(),
            id: format!("id.{name}"),
            path: (!path.is_empty()).then(|| path.to_owned()),
        };
        let window = |hwnd, title: &str, path: &str| WindowInfo {
            hwnd,
            title: title.into(),
            path: Some(path.into()),
        };
        let mut index = garden(&[
            r"C:\Users\me\Documents\Budget 2026.xlsx",
            r"C:\Users\me\Documents\Visual notes.txt",
            r"C:\Users\me\Pictures\Holiday\beach.jpg",
            r"C:\Windows\System32\notepad.exe",
            r"C:\Windows\System32\calc.exe",
            r"D:\code\spotlight\main.rs",
        ]);
        plant(&mut index, r"C:\Users\me\Downloads\budget draft.pdf", 0);
        Pc {
            apps: [
                app("Visual Studio Code", r"C:\apps\Code.exe"),
                app("Word", r"C:\office\WINWORD.EXE"),
                app("Notepad", ""),
                app("Calculator", ""),
                app("Google Chrome", r"C:\apps\chrome.exe"),
            ]
            .map(KnownApp::from)
            .into(),
            windows: vec![window(7, "Inbox - Mail", r"C:\apps\mail.exe")],
            index,
            usage: Usage::default(),
        }
    }

    impl Pc {
        pub fn world(&self) -> World<'_> {
            World {
                apps: &self.apps,
                windows: &self.windows,
                index: &self.index,
                usage: &self.usage,
                web: Web::Google,
                now: NOW,
                home: r"C:\Users\me",
                list: &|path| {
                    let item = |name: &str, dir| Item {
                        name: name.into(),
                        dir,
                        hidden: name.starts_with('.'),
                        link: false,
                        time: 0,
                    };
                    (path == r"C:\Users\me").then(|| {
                        vec![
                            item("notes.txt", false),
                            item(".cache", true),
                            item("Downloads", true),
                        ]
                    })
                },
                exists: &|path| !path.contains("gone"),
            }
        }

        fn search(&self, typed: &str, scope: Scope) -> Vec<Hit> {
            search(&self.world(), typed, scope, &|| false).unwrap()
        }

        #[track_caller]
        fn first(&self, typed: &str) -> String {
            self.search(typed, Scope::All)[0].title.clone()
        }
    }

    #[test]
    fn apps_come_before_files_of_the_same_name() {
        let pc = pc();
        assert_eq!(pc.first("notepad"), "Notepad");
        assert_eq!(pc.first("calc"), "Calculator");
        assert_eq!(pc.first("vsc"), "Visual Studio Code");
        assert_eq!(pc.first("winword"), "Word", "by its program file");
        assert_eq!(pc.first("code"), "Visual Studio Code");
        assert_eq!(pc.first("chorme"), "Google Chrome");
    }

    #[test]
    fn files_windows_and_settings_are_found_too() {
        let pc = pc();
        assert_eq!(pc.first("budget"), "budget draft.pdf", "the newer one");
        assert_eq!(pc.first("beach"), "beach.jpg");
        assert_eq!(pc.first("inbox"), "Inbox - Mail");
        assert_eq!(pc.first("bluetooth"), "Bluetooth & devices");
        assert_eq!(pc.first("wallpaper"), "Background");
        assert_eq!(pc.first("reboot"), "Restart");
        assert_eq!(pc.first("lock"), "Lock");
        assert_eq!(pc.first("taskmgr"), "Task Manager");
    }

    #[test]
    fn many_files_of_one_name_leave_room_for_others() {
        let mut pc = pc();
        for i in 0..20 {
            plant(&mut pc.index, &format!(r"D:\code\p{i}\index.ts"), 0);
        }
        plant(&mut pc.index, r"D:\code\my index of things.txt", 900);
        let titles: Vec<_> =
            pc.search("index", Scope::Files).into_iter().map(|h| h.title).collect();
        assert_eq!(titles[2..5], ["index.ts", "my index of things.txt", "index.ts"]);
        assert_eq!(titles.len(), 21);
    }

    #[test]
    fn a_choice_is_remembered() {
        let mut pc = pc();
        assert_eq!(pc.first("vis"), "Visual Studio Code");
        let notes = pc.search("visual notes", Scope::All)[0].target.id().unwrap();
        pc.usage.add(notes, "vis", NOW);
        assert_eq!(pc.first("vis"), "Visual notes.txt");
        assert_eq!(pc.first("visual studio"), "Visual Studio Code");
    }

    #[test]
    fn sums_and_units_are_answered_first() {
        let pc = pc();
        let hit = &pc.search("1200 * 3 =", Scope::All)[0];
        assert_eq!((hit.title.as_str(), hit.detail.as_str()), ("3,600", "= 1200 * 3"));
        assert_eq!(hit.target, Target::Answer("3600".into()), "without the comma");
        assert_eq!(pc.first("10 km to miles"), "6.21371 mi");
        assert_eq!(pc.first("100 c in f"), "212 °F");
    }

    #[test]
    fn the_web_is_always_there_but_never_in_the_way() {
        let pc = pc();
        let hits = pc.search("how to boil an egg", Scope::All);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Search the web for “how to boil an egg”");
        assert_eq!(pc.search("notepad", Scope::All).last().unwrap().target.kind(), "Web");
        assert_eq!(pc.search("xyzzy", Scope::Files), []);
    }

    #[test]
    fn addresses_open_but_file_names_do_not() {
        let url = |text| match address(text).map(|h| h.target) {
            Some(Target::Url(url)) => Some(url),
            _ => None,
        };
        assert_eq!(url("github.com/vocsong").as_deref(), Some("https://github.com/vocsong"));
        assert_eq!(url("localhost:3000").as_deref(), Some("http://localhost:3000"));
        assert_eq!(url("http://Example.test/A").as_deref(), Some("http://Example.test/A"));
        for text in ["report.pdf", "main.rs", "node.js", "https://", "a b.com", ".com", "3.5"] {
            assert_eq!(url(text), None, "{text}");
        }
    }

    #[test]
    fn a_path_shows_what_is_in_it() {
        let pc = pc();
        let titles = |typed| -> Vec<String> {
            pc.search(typed, Scope::All).into_iter().map(|h| h.title).collect()
        };
        assert_eq!(titles("~"), ["me", "Downloads", "notes.txt", ".cache"]);
        assert_eq!(titles(r"~/dow"), ["Downloads"]);
        assert_eq!(titles(r"C:\Users\me\NOT"), ["notes.txt"]);
        assert_eq!(titles(r"C:\gone\"), [""; 0]);
        assert_eq!(as_path(r"\\nas", ""), None);
        assert_eq!(as_path("//nas/share/", "").as_deref(), Some(r"\\nas\share\"));
    }

    #[test]
    fn paths_are_filtered_before_ranking_or_limiting() {
        let pc = pc();
        let path = r"C:\Users\me\";
        let titles =
            |scope| pc.search(path, scope).into_iter().map(|h| h.title).collect::<Vec<_>>();
        assert_eq!(titles(Scope::Files), ["notes.txt"]);
        assert_eq!(titles(Scope::Folders), ["me", "Downloads", ".cache"]);
        for scope in [Scope::Apps, Scope::Settings, Scope::Windows] {
            assert!(titles(scope).is_empty());
        }
        let crowded = |_: &str| {
            Some(
                (0..=210)
                    .map(|i| Item {
                        name: format!("{i}"),
                        dir: i < 210,
                        hidden: false,
                        link: false,
                        time: 0,
                    })
                    .collect(),
            )
        };
        let hits = browse(path, Scope::Files, &crowded, &|_| panic!("folder outside scope"));
        assert_eq!(hits[0].title, "210");
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn a_line_for_the_terminal_is_kept_as_it_is() {
        let hits = pc().search("> ping -n 1 host", Scope::All);
        assert_eq!(hits[0].target, Target::Run("ping -n 1 host".into()));
        assert_eq!(pc().search(">", Scope::All), []);
    }

    #[test]
    fn nothing_typed_shows_what_is_used_most() {
        let mut pc = pc();
        assert_eq!(pc.search("", Scope::All), []);
        pc.usage.add("app:id.Notepad".into(), "n", NOW - 86_400);
        pc.usage.add(r"file:C:\gone.txt".into(), "g", NOW);
        pc.usage.add("command:ShutDown".into(), "s", NOW);
        pc.usage.add(r"file:C:\Users\me\a.txt".into(), "a", NOW);
        let titles: Vec<_> = pc.search(" ", Scope::All).into_iter().map(|h| h.title).collect();
        assert_eq!(titles, ["a.txt", "Notepad"]);
        assert_eq!(pc.search("", Scope::Apps).len(), 1);
        assert_eq!(pc.search("", Scope::Windows)[0].title, "Inbox - Mail");
    }

    #[test]
    fn a_scope_keeps_everything_else_out() {
        let pc = pc();
        for scope in [Scope::Apps, Scope::Files, Scope::Folders, Scope::Windows, Scope::Settings] {
            for typed in ["o", "no", "e"] {
                let kinds = pc.search(typed, scope).into_iter().map(|h| h.target.kind());
                let allowed: &[&str] = match scope {
                    Scope::Apps => &["App"],
                    Scope::Files => &["File"],
                    Scope::Folders => &["Folder"],
                    Scope::Windows => &["Open window"],
                    _ => &["Setting", "Command", "Tool"],
                };
                assert!(kinds.into_iter().all(|k| allowed.contains(&k)), "{typed} in {scope:?}");
            }
        }
        assert_eq!(Scope::All.next(true), Scope::Settings);
        assert_eq!(Scope::Settings.next(false), Scope::All);
    }

    #[test]
    fn a_drive_and_its_folders_are_named() {
        assert_eq!(split(r"C:\"), ("", r"C:\"));
        assert_eq!(split(r"C:\Users"), (r"C:\", "Users"));
        assert_eq!(split(r"C:\Users\me"), (r"C:\Users", "me"));
    }
}
