//! Learns what is picked, so it comes first next time.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const DAY: f32 = 86_400.0;
/// Older picks make room for newer ones.
const MOST: usize = 600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    /// See `Target::id`.
    pub id: String,
    pub times: u32,
    /// Seconds since 1970.
    pub last: i64,
    /// What was typed to find it. The latest is at the end.
    #[serde(default)]
    pub typed: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    picks: Vec<Pick>,
}

impl Usage {
    pub fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        super::config::write_whole(path, &serde_json::to_vec(self)?)
    }

    pub fn path() -> Option<PathBuf> {
        super::config::Config::path().map(|p| p.with_file_name("picks.json"))
    }

    pub fn add(&mut self, id: String, typed: &str, now: i64) {
        let typed = super::text::folded(typed.trim());
        let known = self.picks.iter().position(|p| p.id == id);
        let mut pick = match known {
            Some(i) => self.picks.remove(i),
            None => Pick { id, times: 0, last: now, typed: Vec::new() },
        };
        pick.times = pick.times.saturating_add(1);
        pick.last = now;
        if !typed.is_empty() {
            pick.typed.retain(|t| *t != typed);
            pick.typed.push(typed);
            let extra = pick.typed.len().saturating_sub(8);
            pick.typed.drain(..extra);
        }
        // Kept in order of use, so the oldest are at the front.
        self.picks.push(pick);
        let extra = self.picks.len().saturating_sub(MOST);
        self.picks.drain(..extra);
    }

    pub fn forget(&mut self, id: &str) {
        self.picks.retain(|p| p.id != id);
    }

    pub fn clear(&mut self) {
        self.picks.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.picks.is_empty()
    }

    /// What to add to the score of a result for this (folded) text. Picking a file once is enough to
    /// put it before an app the next time the same is typed.
    pub fn bonus(&self, id: &str, typed: &str, now: i64) -> i32 {
        self.picks.iter().rev().find(|p| p.id == id).map_or(0, |p| p.bonus(typed, now))
    }

    /// Picks, best first.
    pub fn best(&self, now: i64) -> Vec<&Pick> {
        let mut all: Vec<&Pick> = self.picks.iter().rev().collect();
        all.sort_by(|a, b| b.habit(now).total_cmp(&a.habit(now)));
        all
    }

    pub fn all(&self) -> impl Iterator<Item = &Pick> {
        self.picks.iter().rev()
    }
}

impl Pick {
    /// Often and lately. Half as much after two weeks.
    fn habit(&self, now: i64) -> f32 {
        let days = (now - self.last).max(0) as f32 / DAY;
        (1.0 + self.times as f32).ln() * 0.5f32.powf(days / 14.0)
    }

    fn bonus(&self, typed: &str, now: i64) -> i32 {
        let habit = (self.habit(now) * 60.0).min(180.0) as i32;
        let newest = self.typed.len().saturating_sub(1);
        let same = |t: &String| {
            !typed.is_empty() && (t.starts_with(typed) || typed.starts_with(t.as_str()))
        };
        let taught = match self.typed.iter().rposition(same) {
            Some(i) if self.typed[i] == typed => 460 - 10 * (newest - i) as i32,
            // `chr` after `chrome` was used, or the other way round.
            Some(_) => 160,
            None => 0,
        };
        habit + taught
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000;

    #[test]
    fn a_pick_counts_most_for_the_same_letters() {
        let mut usage = Usage::default();
        usage.add("app:code".into(), "Co", NOW);
        let same = usage.bonus("app:code", "co", NOW);
        let longer = usage.bonus("app:code", "cod", NOW);
        let other = usage.bonus("app:code", "vis", NOW);
        assert!(same > longer && longer > other && other > 0);
        assert_eq!(usage.bonus("app:paint", "co", NOW), 0);
    }

    #[test]
    fn habits_fade() {
        let mut usage = Usage::default();
        for _ in 0..5 {
            usage.add("app:old".into(), "", NOW - 90 * 86_400);
        }
        usage.add("app:new".into(), "", NOW);
        assert_eq!(usage.best(NOW)[0].id, "app:new");
        assert!(usage.bonus("app:old", "", NOW) < usage.bonus("app:old", "", NOW - 89 * 86_400));
    }

    #[test]
    fn stays_small() {
        let mut usage = Usage::default();
        for i in 0..MOST + 50 {
            usage.add(format!("file:{i}"), "x", NOW + i as i64);
        }
        assert_eq!(usage.picks.len(), MOST);
        assert_eq!(usage.bonus("file:0", "x", NOW), 0, "the oldest went");
        for i in 0..20 {
            usage.add("app:a".into(), &format!("a{i}"), NOW);
        }
        assert_eq!(usage.picks.last().unwrap().typed.len(), 8);
        usage.forget("app:a");
        assert_eq!(usage.picks.len(), MOST - 1);
    }
}
