//! Settings, kept in `%APPDATA%\vocs-spotlight\config.json`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

/// What opens the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hotkey {
    #[default]
    WinSpace,
    AltSpace,
    CtrlSpace,
}

impl Hotkey {
    pub fn name(self) -> &'static str {
        match self {
            Self::WinSpace => "Win+Space",
            Self::AltSpace => "Alt+Space",
            Self::CtrlSpace => "Ctrl+Space",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Web {
    #[default]
    Google,
    Bing,
    DuckDuckGo,
}

impl Web {
    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Bing => "Bing",
            Self::DuckDuckGo => "DuckDuckGo",
        }
    }

    pub fn address(self, text: &str) -> String {
        let base = match self {
            Self::Google => "https://www.google.com/search?q=",
            Self::Bing => "https://www.bing.com/search?q=",
            Self::DuckDuckGo => "https://duckduckgo.com/?q=",
        };
        let mut out = base.to_owned();
        for b in text.bytes() {
            match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(b as char);
                }
                b' ' => out.push('+'),
                _ => out.push_str(&format!("%{b:02X}")),
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkey: Hotkey,
    pub theme: Theme,
    /// Names of the themes for dark and for light.
    pub dark_theme: String,
    pub light_theme: String,
    /// Lets what is behind the window shine through.
    pub glass: bool,
    /// Multiplies the size of everything, on top of the Windows display scale.
    pub zoom: f32,
    pub web: Web,
    /// The part on the right that shows what is in a file.
    pub preview: bool,
    /// Opens folders in vocs-explorer, if there is one.
    pub use_explorer: bool,
    /// Where it was when it was last seen running.
    pub explorer: Option<String>,
    /// Folders with these names are found, but not what is in them.
    pub skip: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: Hotkey::WinSpace,
            theme: Theme::System,
            dark_theme: String::new(),
            light_theme: String::new(),
            glass: true,
            zoom: 1.0,
            web: Web::Google,
            preview: false,
            use_explorer: true,
            explorer: None,
            skip: SKIP.iter().map(|s| (*s).to_owned()).collect(),
        }
    }
}

/// Full of files that nobody looks for by name.
const SKIP: [&str; 18] = [
    "node_modules",
    ".git",
    ".pnpm-store",
    "__pycache__",
    ".venv",
    "site-packages",
    ".mypy_cache",
    ".gradle",
    ".nuget",
    "$Recycle.Bin",
    "System Volume Information",
    "WinSxS",
    "servicing",
    "DriverStore",
    "assembly",
    "Package Cache",
    "$WinREAgent",
    "Windows.old",
];

impl Config {
    pub fn path() -> Option<PathBuf> {
        // Lets tests and portable copies keep their settings elsewhere.
        if let Some(path) = std::env::var_os("VOCS_SPOTLIGHT_CONFIG") {
            return Some(path.into());
        }
        let folder = std::env::var_os("APPDATA")?;
        Some(Path::new(&folder).join("vocs-spotlight").join("config.json"))
    }

    /// The list of all files. It can be made again, so it does not belong with the settings.
    pub fn index_path() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("VOCS_SPOTLIGHT_CONFIG") {
            return Some(Path::new(&path).with_file_name("index.bin"));
        }
        let folder = std::env::var_os("LOCALAPPDATA")?;
        Some(Path::new(&folder).join("vocs-spotlight").join("index.bin"))
    }

    /// Falls back to defaults. A file that cannot be read is set aside, not overwritten.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(config) => config.repaired(),
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("json.bad"));
                Self::default()
            }
        }
    }

    /// Hand-edited values must not make the window unusable.
    fn repaired(mut self) -> Self {
        self.zoom = if self.zoom.is_finite() { self.zoom.clamp(0.7, 2.0) } else { 1.0 };
        for name in &mut self.skip {
            *name = name.trim().to_owned();
        }
        self.skip.retain(|s| !s.is_empty());
        self
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_whole(path, &serde_json::to_vec_pretty(self)?)
    }
}

pub(super) fn staging(path: &Path) -> PathBuf {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".new");
    temporary.into()
}

/// Writes beside it and swaps, so a crash or power cut never leaves half a file.
pub fn write_whole(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = staging(path);
    std::fs::write(&temporary, data)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vsp-config-{name}-{}.json", std::process::id()))
    }

    #[test]
    fn survives_a_round_trip() {
        let path = scratch("round");
        let config = Config { hotkey: Hotkey::AltSpace, web: Web::Bing, ..Default::default() };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn odd_values_are_repaired_and_missing_ones_filled_in() {
        let path = scratch("odd");
        std::fs::write(&path, r#"{"zoom":99,"skip":[" a ",""],"unknown":1}"#).unwrap();
        let c = Config::load(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!((c.zoom, c.skip), (2.0, vec!["a".to_owned()]));
        assert_eq!(c.hotkey, Hotkey::WinSpace);
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        let path = scratch("broken");
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Config::load(&path), Config::default());
        let aside = path.with_extension("json.bad");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ not json");
        std::fs::remove_file(&aside).unwrap();
    }

    #[test]
    fn web_searches_are_escaped() {
        assert_eq!(Web::Bing.address("a&b c+é"), "https://www.bing.com/search?q=a%26b+c%2B%C3%A9");
    }
}
