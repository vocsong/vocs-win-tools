//! What a check can come back with.

use super::fix::Fix;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Area {
    Stability,
    Drivers,
    Security,
    Performance,
    Storage,
    Network,
    Windows,
}

impl Area {
    pub const ALL: [Self; 7] = [
        Self::Stability,
        Self::Drivers,
        Self::Security,
        Self::Performance,
        Self::Storage,
        Self::Network,
        Self::Windows,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Stability => "Stability",
            Self::Drivers => "Drivers",
            Self::Security => "Security",
            Self::Performance => "Performance",
            Self::Storage => "Storage",
            Self::Network => "Network",
            Self::Windows => "Windows",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name().eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Severity {
    /// Nothing is wrong, but something could be better.
    Tip,
    Warning,
    Serious,
    /// Data, money or the whole PC is at risk right now.
    Critical,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tip => "Tip",
            Self::Warning => "Warning",
            Self::Serious => "Serious",
            Self::Critical => "Critical",
        }
    }
}

/// One thing that a finding rests on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub label: String,
    pub value: String,
    /// What can be done about just this one.
    pub fix: Option<Fix>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// The same in every check-up, so it can be ignored for good and compared with the last one.
    pub id: String,
    pub area: Area,
    pub severity: Severity,
    pub title: String,
    /// What it means, in a sentence or two.
    pub detail: String,
    /// Why this is thought to be so, where that takes some explaining.
    #[serde(default)]
    pub clues: Vec<String>,
    pub evidence: Vec<Evidence>,
    /// What to do, the most useful first.
    pub steps: Vec<String>,
    pub fixes: Vec<Fix>,
}

impl Finding {
    pub fn new(
        id: impl Into<String>,
        area: Area,
        severity: Severity,
        title: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            area,
            severity,
            title: title.into(),
            detail: detail.into(),
            clues: Vec::new(),
            evidence: Vec::new(),
            steps: Vec::new(),
            fixes: Vec::new(),
        }
    }

    pub fn clue(mut self, clue: impl Into<String>) -> Self {
        self.clues.push(clue.into());
        self
    }

    pub fn evidence(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.evidence.push(Evidence { label: label.into(), value: value.into(), fix: None });
        self
    }

    pub fn evidence_with(
        mut self,
        label: impl Into<String>,
        value: impl Into<String>,
        fix: Fix,
    ) -> Self {
        self.evidence.push(Evidence { label: label.into(), value: value.into(), fix: Some(fix) });
        self
    }

    pub fn step(mut self, step: impl Into<String>) -> Self {
        self.steps.push(step.into());
        self
    }

    pub fn fix(mut self, fix: Fix) -> Self {
        self.fixes.push(fix);
        self
    }

    pub fn is_problem(&self) -> bool {
        self.severity > Severity::Tip
    }

    /// Every finding says what it means, what it rests on, and what to do about it. Tests call this
    /// for each one they come across.
    #[cfg(test)]
    #[track_caller]
    pub fn assert_complete(&self) {
        let Self { id, title, detail, evidence, clues, steps, .. } = self;
        assert!(!title.is_empty() && !title.ends_with('.'), "{id}: {title:?} is no title");
        assert!(detail.ends_with('.'), "{id}: {detail:?} is no sentence");
        assert!(!evidence.is_empty() || !clues.is_empty(), "{id} rests on nothing");
        assert!(evidence.iter().all(|e| !e.value.trim().is_empty()), "{id}: {evidence:?}");
        assert!(!steps.is_empty(), "{id} does not say what to do");
        let sentence = |text: &String| text.ends_with(['.', '?', ')']);
        assert!(clues.iter().chain(steps).all(sentence), "{id}: {clues:?} {steps:?}");
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    /// Nothing wrong, and what was seen.
    Fine(String),
    Found(Vec<Finding>),
    /// Windows only shows it to administrators.
    NeedsAdmin,
    /// Could not be checked, and why.
    Unknown(String),
}

/// `a`, `a and b`, `a, b and c`.
pub fn join<S: AsRef<str>>(names: &[S]) -> String {
    match names {
        [] => String::new(),
        [one] => one.as_ref().to_owned(),
        [head @ .., last] => {
            let head: Vec<&str> = head.iter().map(AsRef::as_ref).collect();
            format!("{} and {}", head.join(", "), last.as_ref())
        }
    }
}

/// Like `join`, but only the first few by name.
pub fn join_some<S: AsRef<str>>(names: &[S], most: usize) -> String {
    if names.len() <= most {
        return join(names);
    }
    let head: Vec<&str> = names.iter().take(most).map(AsRef::as_ref).collect();
    format!("{} and {} more", head.join(", "), names.len() - most)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_read_naturally() {
        assert_eq!(join::<&str>(&[]), "");
        assert_eq!(join(&["a"]), "a");
        assert_eq!(join(&["a", "b", "c"]), "a, b and c");
        assert_eq!(join_some(&["a", "b", "c"], 3), "a, b and c");
        assert_eq!(join_some(&["a", "b", "c", "d"], 2), "a, b and 2 more");
    }

    #[test]
    fn areas_are_found_by_name() {
        for area in Area::ALL {
            assert_eq!(Area::named(&area.name().to_lowercase()), Some(area));
        }
        assert_eq!(Area::named("nothing"), None);
        assert!(Severity::Critical > Severity::Serious && Severity::Warning > Severity::Tip);
    }
}
