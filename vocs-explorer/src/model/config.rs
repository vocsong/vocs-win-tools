//! Settings, kept in `%APPDATA%\vocs-explorer\config.json`.

use super::sort::Sort;
use super::visits::Visit;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum View {
    #[default]
    List,
    Tiles,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: Theme,
    /// Names of the themes for dark and for light.
    pub dark_theme: String,
    pub light_theme: String,
    pub zoom: f32,
    pub hidden_files: bool,
    pub sidebar: bool,
    pub preview: bool,
    pub preview_share: f32,
    pub tile: f32,
    /// How folders full of pictures and films are shown, and how all others.
    pub visual_view: View,
    pub view: View,
    /// Only folders whose order was changed.
    pub sorts: BTreeMap<PathBuf, Sort>,
    pub pinned: Vec<PathBuf>,
    pub visits: Vec<Visit>,
    /// Open when the window was closed.
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    pub volume: f32,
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
            hidden_files: false,
            sidebar: true,
            preview: true,
            preview_share: 0.42,
            tile: 150.0,
            visual_view: View::Tiles,
            view: View::List,
            sorts: BTreeMap::new(),
            pinned: Vec::new(),
            visits: Vec::new(),
            tabs: Vec::new(),
            active: 0,
            volume: 0.8,
            window: None,
            maximized: false,
        }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        // Lets tests and portable copies keep their settings elsewhere.
        if let Some(path) = std::env::var_os("VOCS_EXPLORER_CONFIG") {
            return Some(path.into());
        }
        let folder = std::env::var_os("APPDATA")?;
        Some(Path::new(&folder).join("vocs-explorer").join("config.json"))
    }

    /// Falls back to defaults. A file that cannot be read is set aside, not overwritten.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else { return Self::default() };
        match serde_json::from_str::<Self>(&text) {
            Ok(config) => config.repaired(),
            Err(_) => {
                let _ = std::fs::rename(path, path.with_extension("json.bad"));
                Self::default()
            }
        }
    }

    /// Hand-edited or outdated values must not make the window unusable.
    fn repaired(mut self) -> Self {
        let within = |v: f32, least: f32, most: f32, default: f32| {
            if v.is_finite() { v.clamp(least, most) } else { default }
        };
        self.zoom = within(self.zoom, 0.6, 2.5, 1.0);
        self.preview_share = within(self.preview_share, 0.15, 0.8, 0.42);
        self.tile = within(self.tile, 80.0, 400.0, 150.0);
        self.volume = within(self.volume, 0.0, 1.0, 0.8);
        self
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Write beside it and swap, so a crash or power cut never leaves half a file.
        let temporary = path.with_extension("json.new");
        std::fs::write(&temporary, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&temporary, path)
    }
}

#[cfg(test)]
mod tests {
    use super::super::sort::By;
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vocs-explorer-{name}-{}.json", std::process::id()))
    }

    #[test]
    fn survives_a_round_trip() {
        let path = scratch("round");
        let mut config = Config { zoom: 1.2, pinned: vec!["C:\\x".into()], ..Config::default() };
        config.sorts.insert("C:\\y".into(), Sort { by: By::Size, descending: true });
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn odd_values_are_repaired_and_a_broken_file_is_kept() {
        let path = scratch("odd");
        std::fs::write(&path, r#"{"zoom":99,"preview_share":-1,"unknown":true}"#).unwrap();
        let c = Config::load(&path);
        assert_eq!((c.zoom, c.preview_share, c.sidebar), (2.5, 0.15, true));
        std::fs::write(&path, "{ no").unwrap();
        assert_eq!(Config::load(&path), Config::default());
        let aside = path.with_extension("json.bad");
        assert_eq!(std::fs::read_to_string(&aside).unwrap(), "{ no");
        std::fs::remove_file(&aside).unwrap();
    }
}
