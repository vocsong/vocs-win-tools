//! Settings, kept in `%APPDATA%\vocs-doctor\config.json`, and how all files of this app are written.

use super::finding::{Finding, Severity};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

/// A finding that somebody does not want to see again, unless it gets worse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ignored {
    pub id: String,
    /// As it was called then, to recognise it in the settings.
    pub title: String,
    pub severity: Severity,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: Theme,
    /// Names of the themes for dark and for light.
    pub dark_theme: String,
    pub light_theme: String,
    /// Multiplies the size of everything, on top of the Windows display scale.
    pub zoom: f32,
    pub check_on_open: bool,
    pub ignored: Vec<Ignored>,
    /// Outer position and size, in physical pixels.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            dark_theme: String::new(),
            light_theme: String::new(),
            zoom: 1.0,
            check_on_open: true,
            ignored: Vec::new(),
            window: None,
            maximized: false,
        }
    }
}

impl Config {
    /// The first time, it looks like vocs-taskmgr if that is there.
    pub fn load(path: &Path) -> Self {
        if path.exists() {
            let mut config: Self = load(path);
            // Somebody may have edited the file.
            if !config.zoom.is_finite() || !(0.5..=3.0).contains(&config.zoom) {
                config.zoom = 1.0;
            }
            return config;
        }
        let sibling = folder_of("vocs-taskmgr").map(|f| f.join("config.json"));
        sibling.map(|path| Self::like(&path)).unwrap_or_default()
    }

    fn like(sibling: &Path) -> Self {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Look {
            theme: Theme,
            dark_theme: String,
            light_theme: String,
        }
        let text = std::fs::read_to_string(sibling).unwrap_or_default();
        let look: Look = serde_json::from_str(&text).unwrap_or_default();
        Self {
            theme: look.theme,
            dark_theme: look.dark_theme,
            light_theme: look.light_theme,
            ..Self::default()
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        save(self, path)
    }

    pub fn ignore(&mut self, f: &Finding) {
        self.ignored.retain(|i| i.id != f.id);
        let (id, title) = (f.id.clone(), f.title.clone());
        self.ignored.push(Ignored { id, title, severity: f.severity });
    }

    pub fn ignores(&self, f: &Finding) -> bool {
        self.ignored.iter().any(|i| i.id == f.id && f.severity <= i.severity)
    }
}

fn folder_of(app: &str) -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|base| Path::new(&base).join(app))
}

/// Where this app keeps its files. `VOCS_DOCTOR_HOME` puts them somewhere else.
pub fn home() -> Option<PathBuf> {
    match std::env::var_os("VOCS_DOCTOR_HOME") {
        Some(folder) => Some(folder.into()),
        None => folder_of("vocs-doctor"),
    }
}

/// Falls back to defaults. A file that cannot be understood is set aside, not overwritten.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(text) = std::fs::read_to_string(path) else {
        return T::default();
    };
    serde_json::from_str(&text).unwrap_or_else(|_| {
        let _ = std::fs::rename(path, path.with_extension("json.bad"));
        T::default()
    })
}

/// Writes beside it and swaps, so a crash or power cut never leaves half a file.
pub fn save<T: Serialize>(value: &T, path: &Path) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".new");
    std::fs::write(&temporary, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::super::finding::Area;
    use super::*;

    fn folder(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vdr-config-{name}-{}", std::process::id()))
    }

    #[test]
    fn survives_being_saved_and_damaged() {
        let folder = folder("saved");
        let path = folder.join("config.json");
        let of = |id: &str, severity| Finding::new(id, Area::Storage, severity, "X", "");
        let mut config = Config { theme: Theme::Light, zoom: 1.25, ..Config::default() };
        config.ignore(&of("x", Severity::Warning));
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
        assert!(
            config.ignores(&of("x", Severity::Tip)) && !config.ignores(&of("y", Severity::Tip))
        );
        assert!(!config.ignores(&of("x", Severity::Serious)), "it got worse");
        config.ignore(&of("x", Severity::Serious));
        assert!(config.ignores(&of("x", Severity::Serious)) && config.ignored.len() == 1);
        std::fs::write(&path, "{ not json").unwrap();
        assert_eq!(Config::load(&path), Config::default());
        assert!(path.with_extension("json.bad").exists(), "kept, not lost");
        std::fs::write(&path, r#"{"zoom": 400.0, "unknown": 1}"#).unwrap();
        assert_eq!(Config::load(&path).zoom, 1.0);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn looks_like_its_sibling_at_first() {
        let folder = folder("sibling");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("config.json");
        std::fs::write(&path, r#"{"theme":"Dark","dark_theme":"Nord","columns":[]}"#).unwrap();
        let config = Config::like(&path);
        assert_eq!((config.theme, config.dark_theme.as_str()), (Theme::Dark, "Nord"));
        assert_eq!(Config::like(&folder.join("none.json")), Config::default());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
