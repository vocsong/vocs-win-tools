//! What was changed with this app, to be able to take it back.

use super::fix::Action;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// FILETIME.
    pub at: i64,
    pub action: Action,
    #[serde(default)]
    pub undone: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Changes(pub Vec<Change>);

impl Changes {
    pub fn load(path: &Path) -> Self {
        super::config::load(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        super::config::save(self, path)
    }

    /// Writes down that something was done. If it takes back an earlier change, that one is marked
    /// instead.
    pub fn add(&mut self, at: i64, action: Action) {
        const MOST: usize = 200;
        let earlier = self
            .0
            .iter_mut()
            .rev()
            .find(|c| !c.undone && c.action.undo().as_ref() == Some(&action));
        match earlier {
            Some(change) => change.undone = true,
            None => self.0.push(Change { at, action, undone: false }),
        }
        let extra = self.0.len().saturating_sub(MOST);
        self.0.drain(..extra);
    }

    /// What can still be taken back, the last one first.
    pub fn undoable(&self) -> impl Iterator<Item = (&Change, Action)> {
        self.0.iter().rev().filter(|c| !c.undone).filter_map(|c| Some((c, c.action.undo()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taking_something_back_closes_the_entry() {
        let mut c = Changes::default();
        c.add(1, Action::Trim(true));
        c.add(2, Action::QuickScan);
        assert_eq!(c.undoable().count(), 1, "a scan has nothing to take back");
        let (_, back) = c.undoable().next().unwrap();
        c.add(3, back);
        assert_eq!((c.0.len(), c.undoable().count()), (2, 0));
        assert!(c.0[0].undone);
        // Done once more later, it is a change again.
        c.add(4, Action::Trim(true));
        assert_eq!(c.undoable().count(), 1);
    }

    #[test]
    fn the_list_does_not_grow_forever() {
        let mut c = Changes::default();
        for at in 0..500 {
            c.add(at, Action::QuickScan);
        }
        assert_eq!((c.0.len(), c.0[0].at), (200, 300));
    }
}
