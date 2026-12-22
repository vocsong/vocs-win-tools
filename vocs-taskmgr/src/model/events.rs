//! What started, stopped, crashed or froze while the app was running.

use crate::sys::process::ProcKey;
use crate::sys::services::ServiceState;
use std::collections::VecDeque;
use std::sync::Arc;

const CAPACITY: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EventKind {
    Started,
    Exited {
        /// `None` when Windows would not say.
        code: Option<u32>,
        seconds: f64,
    },
    Froze,
    Recovered {
        seconds: f64,
    },
    Service(ServiceState),
}

impl EventKind {
    /// Ended in a way that is worth a look.
    pub fn is_problem(&self) -> bool {
        match self {
            Self::Exited { code: Some(c), .. } => is_crash(*c),
            Self::Froze => true,
            _ => false,
        }
    }
}

/// A crash or a failed start, as opposed to a tool reporting failure or being stopped with Ctrl+C.
pub fn is_crash(code: u32) -> bool {
    super::format::exit_code(code)
        .is_some_and(|text| text.starts_with("crashed") || text.starts_with("failed to start"))
}

#[derive(Clone, Debug)]
pub struct Event {
    pub seq: u64,
    /// FILETIME.
    pub at: i64,
    pub kind: EventKind,
    pub key: ProcKey,
    pub name: Arc<str>,
    pub parent: Option<Arc<str>>,
    pub command: Option<Arc<str>>,
}

#[derive(Default)]
pub struct EventLog {
    pub items: VecDeque<Event>,
    seq: u64,
}

impl EventLog {
    pub fn push(&mut self, mut event: Event) {
        self.seq += 1;
        event.seq = self.seq;
        self.items.push_back(event);
        if self.items.len() > CAPACITY {
            self.items.pop_front();
        }
    }

    /// Changes whenever something was added.
    pub fn revision(&self) -> u64 {
        self.seq
    }

    /// Newest first, no older than `since`.
    pub fn since(&self, since: i64) -> impl Iterator<Item = &Event> {
        self.items.iter().rev().take_while(move |e| e.at >= since)
    }

    pub fn clear(&mut self) {
        self.items.clear();
        self.seq += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(at: i64, kind: EventKind) -> Event {
        Event {
            seq: 0,
            at,
            kind,
            key: ProcKey::default(),
            name: "x".into(),
            parent: None,
            command: None,
        }
    }

    #[test]
    fn crashes_are_told_apart_from_normal_ends() {
        let ended = |code| EventKind::Exited { code: Some(code), seconds: 1.0 };
        assert!(ended(0xC000_0005).is_problem());
        assert!(ended(0xE06D_7363).is_problem());
        assert!(!ended(0).is_problem());
        assert!(!ended(1).is_problem(), "plain failure codes are everyday events for dev tools");
        assert!(!ended(0xC000_013A).is_problem(), "Ctrl+C is not a crash");
        assert!(!ended(0xFFFF_FFFF).is_problem(), "-1 is a habit, not a crash");
        assert!(!EventKind::Exited { code: None, seconds: 1.0 }.is_problem());
    }

    #[test]
    fn the_log_is_bounded_and_newest_first() {
        let mut log = EventLog::default();
        for i in 0..CAPACITY as i64 + 10 {
            log.push(event(i, EventKind::Started));
        }
        assert_eq!(log.items.len(), CAPACITY);
        let recent: Vec<_> = log.since(CAPACITY as i64 + 8).map(|e| e.at).collect();
        assert_eq!(recent, [CAPACITY as i64 + 9, CAPACITY as i64 + 8]);
    }
}
