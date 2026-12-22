//! Settings, kept in `%APPDATA%\vocs-win-tools\config.json`.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: Theme,
    /// Names of the themes for dark and for light.
    pub dark_theme: String,
    pub light_theme: String,
}

impl Config {
    /// Falls back to defaults. A file that cannot be read is set aside, not overwritten.
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            let _ = std::fs::rename(path, path.with_extension("json.bad"));
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_whole(path, &serde_json::to_vec_pretty(self)?)
    }
}

/// Writes beside it and swaps, so a crash or power cut never leaves half a file.
pub fn write_whole(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".new");
    std::fs::write(&temporary, data)?;
    std::fs::rename(&temporary, path)
}
