//! Settings, kept in `%APPDATA%\vocs-taskmgr\config.json`.

use super::rows::{Column, GroupBy};
use crate::sys::actions::{Action, Priority};
use crate::sys::process::ProcKey;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnState {
    pub column: Column,
    pub width: f32,
}

/// Settings applied to a program every time it starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// Full path, or just a file name to match it anywhere.
    pub program: String,
    pub priority: Option<Priority>,
    pub efficiency: bool,
    pub affinity: Option<u64>,
}

impl Rule {
    pub fn matches(&self, name: &str, path: Option<&str>) -> bool {
        let same = |text: &str| text.eq_ignore_ascii_case(&self.program);
        same(name) || path.is_some_and(same)
    }

    pub fn is_empty(&self) -> bool {
        self.priority.is_none() && !self.efficiency && self.affinity.is_none()
    }

    pub fn actions(&self, key: ProcKey) -> Vec<Action> {
        let mut out = Vec::new();
        if self.efficiency {
            out.push(Action::SetEfficiency(key, true));
        }
        // After efficiency mode, which sets a priority of its own.
        if let Some(p) = self.priority {
            out.push(Action::SetPriority(key, p));
        }
        if let Some(mask) = self.affinity {
            out.push(Action::SetAffinity(key, mask));
        }
        out
    }

    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if self.efficiency {
            parts.push("efficiency mode".to_owned());
        }
        if let Some(p) = self.priority {
            parts.push(format!("{} priority", p.label().to_lowercase()));
        }
        if let Some(mask) = self.affinity {
            parts.push(format!("{} processors", mask.count_ones()));
        }
        parts.join(", ")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Which look the columns were chosen for. Missing in files from before there were two.
    #[serde(default)]
    pub look: u32,
    pub interval_ms: u64,
    pub theme: Theme,
    /// Names of the themes for dark and for light.
    pub dark_theme: String,
    pub light_theme: String,
    /// Multiplies the size of everything, on top of the Windows display scale.
    pub zoom: f32,
    pub columns: Vec<ColumnState>,
    pub sort: Column,
    pub descending: bool,
    pub group: GroupBy,
    pub details_open: bool,
    pub details_width: f32,
    pub always_on_top: bool,
    /// Closing the window keeps the app recording in the notification area.
    pub close_to_tray: bool,
    pub confirm_end: bool,
    /// Outer position and size, in physical pixels.
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
    pub page: String,
    pub rules: Vec<Rule>,
    /// Advice the user does not want to see again.
    pub ignored: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            look: LOOK,
            interval_ms: 1000,
            theme: Theme::System,
            dark_theme: String::new(),
            light_theme: String::new(),
            zoom: 1.0,
            columns: default_columns(),
            sort: Column::Cpu,
            descending: true,
            group: GroupBy::App,
            details_open: true,
            details_width: 420.0,
            always_on_top: false,
            close_to_tray: false,
            confirm_end: true,
            window: None,
            maximized: false,
            page: String::new(),
            rules: Vec::new(),
            ignored: Vec::new(),
        }
    }
}

/// Goes up when the default columns change.
const LOOK: u32 = 2;

pub fn default_columns() -> Vec<ColumnState> {
    Column::DEFAULT
        .into_iter()
        .map(|column| ColumnState { column, width: column.default_width() })
        .collect()
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        // Lets tests and portable copies keep their settings elsewhere.
        if let Some(path) = std::env::var_os("VOCS_TASKMGR_CONFIG") {
            return Some(path.into());
        }
        let folder = std::env::var_os("APPDATA")?;
        Some(Path::new(&folder).join("vocs-taskmgr").join("config.json"))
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

    /// Hand-edited or outdated values must not make the window unusable.
    fn repaired(mut self) -> Self {
        // Whoever never chose columns gets the new ones. A choice of one's own stays.
        let columns = self.columns.iter().map(|c| c.column);
        if self.look < LOOK && columns.eq(Column::FORMER_DEFAULT) {
            self.columns = default_columns();
        }
        self.look = LOOK;
        self.interval_ms = self.interval_ms.clamp(250, 60_000);
        self.zoom = if self.zoom.is_finite() { self.zoom.clamp(0.6, 2.5) } else { 1.0 };
        self.details_width = self.details_width.clamp(280.0, 1200.0);
        let mut seen = std::collections::HashSet::new();
        self.columns.retain(|c| seen.insert(c.column));
        for c in &mut self.columns {
            c.width = c.width.clamp(36.0, 2000.0);
        }
        if !self.columns.iter().any(|c| c.column == Column::Name) {
            self.columns.insert(
                0,
                ColumnState { column: Column::Name, width: Column::Name.default_width() },
            );
        }
        self.rules.retain(|r| !r.program.is_empty() && !r.is_empty());
        let mut ignored = std::collections::HashSet::new();
        self.ignored.retain(|id| ignored.insert(id.clone()));
        self
    }

    pub fn ignore(&mut self, id: &str) {
        if !self.ignored.iter().any(|old| old == id) {
            self.ignored.push(id.to_owned());
        }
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
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vtm-config-{name}-{}.json", std::process::id()))
    }

    #[test]
    fn survives_a_round_trip() {
        let path = scratch("round");
        let config = Config {
            interval_ms: 500,
            group: GroupBy::Tree,
            rules: vec![Rule {
                program: "node.exe".into(),
                priority: Some(Priority::BelowNormal),
                affinity: Some(0xF0000),
                efficiency: false,
            }],
            ..Default::default()
        };
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path), config);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn odd_values_are_repaired_and_missing_ones_filled_in() {
        let path = scratch("odd");
        std::fs::write(
            &path,
            r#"{"interval_ms":1,"zoom":99,"columns":[{"column":"Cpu","width":1},{"column":"Cpu","width":80}],"rules":[{"program":""}],"unknown":true}"#,
        )
        .unwrap();
        let c = Config::load(&path);
        std::fs::remove_file(&path).unwrap();
        assert_eq!((c.interval_ms, c.zoom), (250, 2.5));
        let columns: Vec<_> = c.columns.iter().map(|c| (c.column, c.width)).collect();
        assert_eq!(columns, [(Column::Name, 250.0), (Column::Cpu, 36.0)]);
        assert!(c.rules.is_empty() && c.confirm_end);
    }

    #[test]
    fn columns_from_before_change_only_if_nobody_chose_them() {
        let load = |columns: &[Column]| {
            let config = Config {
                look: 0,
                columns: columns
                    .iter()
                    .map(|&column| ColumnState { column, width: 90.0 })
                    .collect(),
                ..Default::default()
            };
            let mut old = serde_json::to_value(&config).unwrap();
            old.as_object_mut().unwrap().remove("look");
            let config = serde_json::from_value::<Config>(old).unwrap().repaired();
            config.columns.iter().map(|c| c.column).collect::<Vec<_>>()
        };
        assert_eq!(load(&Column::FORMER_DEFAULT), Column::DEFAULT);
        let own = [Column::Name, Column::Pid, Column::Cpu];
        assert_eq!(load(&own), own);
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
    fn rules_match_by_path_or_name() {
        let by_name = Rule { program: "Node.exe".into(), ..Default::default() };
        assert!(by_name.matches("node.exe", None));
        let by_path = Rule { program: r"C:\a\node.exe".into(), ..Default::default() };
        assert!(by_path.matches("node.exe", Some(r"c:\A\node.exe")));
        assert!(!by_path.matches("node.exe", Some(r"C:\b\node.exe")));
        let rule = Rule { efficiency: true, priority: Some(Priority::Normal), ..by_path };
        let actions = rule.actions(ProcKey::default());
        assert!(matches!(actions[..], [Action::SetEfficiency(..), Action::SetPriority(..)]));
        assert_eq!(rule.describe(), "efficiency mode, normal priority");
    }
}

#[cfg(test)]
#[test]
fn repeated_ignored_insights_stay_unique() {
    let mut config =
        Config { ignored: vec!["hung".into(), "busy".into(), "hung".into()], ..Default::default() }
            .repaired();
    config.ignore("busy");
    config.ignore("hung");
    assert_eq!(config.ignored, ["hung", "busy"]);
}
