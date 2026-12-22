//! Facts about program files, read in the background and remembered.
//!
//! Reading an icon or checking a signature touches the disk and can take anything from a
//! millisecond to seconds, so callers get an answer when there is one and ask again later.

use crate::sys::icons::{self, IconImage};
use crate::sys::signature::{self, Signature};
use crate::sys::version::{self, VersionInfo};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

struct State<V> {
    known: HashMap<Arc<str>, Option<V>>,
    queue: Vec<Arc<str>>,
    stop: bool,
}

struct Shared<V> {
    state: Mutex<State<V>>,
    ready: Condvar,
}

/// A lookup that answers from memory and fills itself on a thread of its own.
pub struct Lazy<V> {
    shared: Arc<Shared<V>>,
}

impl<V: Clone + Send + 'static> Lazy<V> {
    pub fn new(name: &str, wake: Wake, load: impl Fn(&str) -> V + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { known: HashMap::new(), queue: Vec::new(), stop: false }),
            ready: Condvar::new(),
        });
        let worker = shared.clone();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                loop {
                    let mut state = worker.state.lock().unwrap();
                    // Newest first: that is what the user is looking at now.
                    let key = loop {
                        if state.stop {
                            return;
                        }
                        match state.queue.pop() {
                            Some(key) => break key,
                            None => state = worker.ready.wait(state).unwrap(),
                        }
                    };
                    drop(state);
                    let value = load(&key);
                    let mut state = worker.state.lock().unwrap();
                    state.known.insert(key, Some(value));
                    let idle = state.queue.is_empty();
                    let batch = state.known.len().is_multiple_of(16);
                    drop(state);
                    if idle || batch {
                        wake();
                    }
                }
            })
            .expect("Windows can start a thread");
        Self { shared }
    }

    /// The answer, or `None` while it is being worked out.
    pub fn get(&self, key: &Arc<str>) -> Option<V> {
        let mut state = self.shared.state.lock().unwrap();
        if let Some(known) = state.known.get(key) {
            return known.clone();
        }
        state.known.insert(key.clone(), None);
        state.queue.push(key.clone());
        drop(state);
        self.shared.ready.notify_one();
        None
    }

    /// An answer to give without looking.
    #[cfg(test)]
    pub fn set(&self, key: &Arc<str>, value: V) {
        self.shared.state.lock().unwrap().known.insert(key.clone(), Some(value));
    }
}

impl<V> Drop for Lazy<V> {
    fn drop(&mut self) {
        self.shared.state.lock().unwrap().stop = true;
        self.shared.ready.notify_all();
    }
}

pub type Versions = Lazy<Option<Arc<VersionInfo>>>;

pub struct Files {
    pub versions: Versions,
    pub icons: Lazy<Option<Arc<IconImage>>>,
    /// Twice the size, for headings.
    pub large_icons: Lazy<Option<Arc<IconImage>>>,
    pub signatures: Lazy<Signature>,
}

impl Files {
    /// `icon_size` is in physical pixels.
    pub fn new(icon_size: i32, wake: Wake) -> Self {
        Self {
            versions: Lazy::new("versions", wake.clone(), |path| version::read(path).map(Arc::new)),
            icons: Lazy::new("icons", wake.clone(), move |path| {
                icons::load(path, icon_size).map(Arc::new)
            }),
            large_icons: Lazy::new("large icons", wake.clone(), move |path| {
                icons::load(path, icon_size * 2).map(Arc::new)
            }),
            signatures: Lazy::new("signatures", wake, signature::verify),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn loads_once_in_the_background() {
        let loads = Arc::new(AtomicUsize::new(0));
        let wakes = Arc::new(AtomicUsize::new(0));
        let (l, w) = (loads.clone(), wakes.clone());
        let lazy = Lazy::new(
            "test",
            Arc::new(move || {
                w.fetch_add(1, Ordering::SeqCst);
            }),
            move |key| {
                l.fetch_add(1, Ordering::SeqCst);
                key.len()
            },
        );
        let key: Arc<str> = "four".into();
        assert_eq!(lazy.get(&key), None, "never waits");
        let started = Instant::now();
        while lazy.get(&key).is_none() {
            assert!(started.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(lazy.get(&key), Some(4));
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert!(wakes.load(Ordering::SeqCst) >= 1);
    }
}
