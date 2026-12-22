//! Store apps: real names and programs instead of package identifiers.

use super::registry::{self, Key};
use std::path::PathBuf;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

const PACKAGES: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

/// Something a Store app may start with Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartupTask {
    pub name: String,
    pub publisher: String,
    pub exe: Option<PathBuf>,
    /// The app is not installed, or no longer has this task. Updates leave such entries behind.
    pub gone: bool,
}

/// The packages installed for this user, by full name.
pub struct Installed(Vec<String>);

impl Installed {
    pub fn read() -> Self {
        Self(Key::open(HKEY_CURRENT_USER, PACKAGES).map(|k| k.subkeys()).unwrap_or_default())
    }

    pub fn startup_task(&self, family: &str, id: &str) -> StartupTask {
        let short = family.split('_').next().unwrap_or(family);
        let mut app = String::new();
        let mut gone = true;
        for full in self.0.iter().filter(|full| belongs_to(full, family)) {
            let key = format!("{PACKAGES}\\{full}");
            let text = |name| registry::read_string(HKEY_CURRENT_USER, &key, name);
            if let Some(name) = text("DisplayName").filter(|_| app.is_empty()) {
                app = resolve(&name, full);
            }
            let root = PathBuf::from(text("PackageRootFolder").unwrap_or_default());
            let Ok(manifest) = std::fs::read(root.join("AppxManifest.xml")) else {
                // Installed in a way that hides its details, so there is no telling.
                gone = false;
                continue;
            };
            if let Some(task) = find_task(&String::from_utf8_lossy(&manifest), id) {
                return StartupTask {
                    name: full_name(&app, &resolve(&task.name, full)),
                    publisher: resolve(&task.publisher, full),
                    exe: task.exe.map(|exe| root.join(exe)),
                    gone: false,
                };
            }
        }
        let name = if app.is_empty() { short.to_owned() } else { app };
        StartupTask { name, gone, ..Default::default() }
    }
}

/// Some tasks are called `StartUpService`, which says little without the app.
fn full_name(app: &str, task: &str) -> String {
    let (a, t) = (app.to_lowercase(), task.to_lowercase());
    match () {
        _ if task.is_empty() => app.to_owned(),
        _ if t.contains(&a) || a.contains(&t) => task.to_owned(),
        _ => format!("{app}: {task}"),
    }
}

/// `Name_1.0.0.0_x64__hash` belongs to the family `Name_hash`.
fn belongs_to(full: &str, family: &str) -> bool {
    let (mut full, family) = (full.split('_'), family.rsplit_once('_'));
    family.is_some_and(|(name, hash)| full.next() == Some(name) && full.next_back() == Some(hash))
}

/// Names can be references to a translation inside the package.
fn resolve(text: &str, full_name: &str) -> String {
    let Some(resource) = text.strip_prefix("ms-resource:") else { return text.to_owned() };
    let package = full_name.split('_').next().unwrap_or(full_name);
    let address = match resource {
        r if r.starts_with("//") => format!("ms-resource:{r}"),
        r if r.contains('/') => format!("ms-resource://{package}/{r}"),
        r => format!("ms-resource://{package}/Resources/{r}"),
    };
    registry::load_indirect(&format!("@{{{full_name}?{address}}}"))
        .unwrap_or_else(|| package.to_owned())
}

/// Reads one task out of a manifest. Its program is named by the element around it, or else by
/// the app around that.
fn find_task(manifest: &str, id: &str) -> Option<StartupTask> {
    let (mut app, mut extension) = (None, None);
    let mut publisher = String::new();
    let mut found = None;
    for tag in Tags(manifest) {
        match tag.name {
            "PublisherDisplayName" => publisher = unescape(tag.text),
            "Application" => app = tag.attribute("Executable"),
            "Extension" => extension = tag.attribute("Executable"),
            "StartupTask" if tag.attribute("TaskId").as_deref() == Some(id) => {
                found = Some(StartupTask {
                    name: tag.attribute("DisplayName").unwrap_or_default(),
                    exe: extension.clone().or_else(|| app.clone()).map(PathBuf::from),
                    ..Default::default()
                });
            }
            _ => {}
        }
    }
    found.map(|task| StartupTask { publisher, ..task })
}

/// Just enough XML for a manifest that Windows has already checked: opening tags in order.
struct Tags<'a>(&'a str);

struct Tag<'a> {
    /// Without its namespace.
    name: &'a str,
    attributes: &'a str,
    /// What follows, up to the next tag.
    text: &'a str,
}

impl<'a> Iterator for Tags<'a> {
    type Item = Tag<'a>;

    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            let rest = &self.0[self.0.find('<')? + 1..];
            if let Some(comment) = rest.strip_prefix("!--") {
                self.0 = &comment[comment.find("-->")? + 3..];
                continue;
            }
            let end = rest.find('>')?;
            let (inside, after) = (&rest[..end], &rest[end + 1..]);
            self.0 = after;
            if inside.starts_with(['/', '?', '!']) {
                continue;
            }
            let (name, attributes) = inside.split_once(char::is_whitespace).unwrap_or((inside, ""));
            let name = name.trim_end_matches('/');
            return Some(Tag {
                name: name.rsplit(':').next().unwrap_or(name),
                attributes,
                text: after.split('<').next().unwrap_or_default().trim(),
            });
        }
    }
}

impl Tag<'_> {
    fn attribute(&self, name: &str) -> Option<String> {
        let mut rest = self.attributes;
        loop {
            let (key, after) = rest.split_once('=')?;
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let (value, after) = after[1..].split_once(quote)?;
            if key.trim() == name {
                return Some(unescape(value));
            }
            rest = after;
        }
    }
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let decoded = after.split_once(';').and_then(|(entity, after)| {
            let c = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = entity.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => number.parse(),
                    };
                    char::from_u32(code.ok()?)?
                }
            };
            Some((c, after))
        });
        match decoded {
            Some((c, after)) => {
                out.push(c);
                rest = after;
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<Package xmlns:uap5="http://schemas.microsoft.com/appx/manifest/uap/windows10/5">
  <Properties><PublisherDisplayName>Smith &amp; Co&#174;</PublisherDisplayName></Properties>
  <!-- <uap5:StartupTask TaskId="Old" DisplayName="Commented out" /> -->
  <Applications>
    <Application Id="App" Executable="app\Main.exe" EntryPoint='Windows.FullTrustApplication'>
      <Extensions>
        <uap5:Extension Category="windows.startupTask" Executable="app\Tray.exe">
          <uap5:StartupTask TaskId="Tray" Enabled="true" DisplayName="Tray &quot;helper&quot;" />
        </uap5:Extension>
        <uap5:Extension Category="windows.startupTask">
          <uap5:StartupTask TaskId="Main" DisplayName="Main"/>
        </uap5:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>"#;

    #[test]
    fn finds_the_program_behind_a_task() {
        let tray = find_task(MANIFEST, "Tray").unwrap();
        assert_eq!(tray.name, "Tray \"helper\"");
        assert_eq!(tray.publisher, "Smith & Co®");
        assert_eq!(tray.exe, Some(r"app\Tray.exe".into()));
        // Without a program of its own, a task starts the app itself.
        assert_eq!(find_task(MANIFEST, "Main").unwrap().exe, Some(r"app\Main.exe".into()));
        assert_eq!(find_task(MANIFEST, "Old"), None);
        assert_eq!(find_task("<broken", "Main"), None);
    }

    #[test]
    fn package_names_match_their_family() {
        let full = "AppleInc.iCloud_15.11.50.0_x64__nzyj5cx40ttqa";
        assert!(belongs_to(full, "AppleInc.iCloud_nzyj5cx40ttqa"));
        assert!(!belongs_to(full, "AppleInc.iCloudPlus_nzyj5cx40ttqa"));
        assert!(!belongs_to(full, "AppleInc.iCloud_8wekyb3d8bbwe"));
        assert!(!belongs_to(full, "nothing"));
    }

    #[test]
    fn odd_entities_are_left_alone() {
        assert_eq!(unescape("a & b &unknown; &#x41;&#0;"), "a & b &unknown; A\u{0}");
        assert_eq!(resolve("Plain name", "X_1_x64__h"), "Plain name");
        assert_eq!(resolve("ms-resource:Nope", "X_1_x64__h"), "X", "falls back to the package");
    }

    #[test]
    fn task_names_make_sense_on_their_own() {
        assert_eq!(full_name("iCloud", "iCloud Drive"), "iCloud Drive");
        assert_eq!(full_name("Photos", "StartUpService"), "Photos: StartUpService");
        assert_eq!(full_name("Photos", ""), "Photos");
        assert_eq!(full_name("", "Tray"), "Tray");
    }

    #[test]
    fn a_missing_app_is_gone() {
        let task = Installed(Vec::new()).startup_task("Some.App_hash", "x");
        assert_eq!((task.name.as_str(), task.gone), ("Some.App", true));
    }
}
