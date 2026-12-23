//! Tests that somebody starts: of the memory, the processor, a drive and the connection.
//!
//! Each runs in a process of its own. Broken memory or a broken processor can take a program down,
//! and then that is the result, instead of the end of this app. It also gives back all of its
//! memory at once when it is stopped.

pub mod connection;
pub mod drive;
pub mod memory;
pub mod processor;

use super::finding::Finding;
use super::fix::Trial;
use super::format::exit_code;
use crate::sys::power::Awake;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, GetCurrentProcess, SetPriorityClass,
};

/// Starts a copy of this program for one test.
pub const TRIAL_FLAG: &str = "--trial";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Task {
    Memory {
        seconds: u64,
    },
    Processor {
        seconds: u64,
    },
    /// The letter of a volume on it, `C:`.
    Drive {
        letter: String,
    },
    Connection,
}

/// Takes the state of a test every now and then, and says whether to go on.
pub type Watch<'a, S> = &'a mut dyn FnMut(&S) -> bool;

/// What a test found out.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Everything as it should be, in a sentence.
    Good(String),
    Bad(Vec<Finding>),
    /// It could not say anything, and why.
    Unknown(String),
}

/// What it says when somebody was too quick.
fn too_early() -> Verdict {
    Verdict::Unknown("Stopped before it could say anything.".into())
}

pub trait State: Clone + Default + Send + Serialize + DeserializeOwned + 'static {
    /// What it means, once the test is over. `complete` is false if somebody stopped it.
    fn judge(&self, complete: bool) -> Verdict;
    /// How far it is, from 0 to 1.
    fn progress(&self) -> f32;
}

/// The process that does the test: runs it and writes its state to the output, a line each time.
pub fn serve(task: &str) -> i32 {
    let Ok(task) = serde_json::from_str::<Task>(task) else { return 2 };
    unsafe {
        // Whoever uses the PC meanwhile goes first.
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
    let _awake = Awake::keep();
    fn tell<S: Serialize>(state: &S) -> bool {
        let mut out = std::io::stdout().lock();
        // Nobody listens any more once this fails.
        serde_json::to_writer(&mut out, state).is_ok()
            && out.write_all(b"\n").is_ok()
            && out.flush().is_ok()
    }
    match task {
        Task::Memory { seconds } => memory::run(Duration::from_secs(seconds), &mut |s| tell(s)),
        Task::Processor { seconds } => {
            processor::run(Duration::from_secs(seconds), &mut |s| tell(s));
        }
        Task::Drive { letter } => drive::run(&letter, &mut |s| tell(s)),
        Task::Connection => connection::run(&mut |s| tell(s)),
    }
    0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Complete,
    Stopped,
    /// The test program itself broke off, with this exit code.
    Crashed(u32),
}

/// A test that is running, or has run.
pub struct Running<S> {
    shared: Arc<Shared<S>>,
}

struct Shared<S> {
    state: Mutex<S>,
    child: Mutex<Option<Child>>,
    end: Mutex<Option<End>>,
    stopped: Mutex<bool>,
}

impl<S: State> Running<S> {
    /// Starts a copy of this program for the test. `wake` is called whenever there is news.
    pub fn start(task: &Task, wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let task = serde_json::to_string(task).map_err(|e| e.to_string())?;
        let mut child = Command::new(exe)
            .args([TRIAL_FLAG, &task])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map_err(|e| format!("The test could not be started: {e}"))?;
        let out = child.stdout.take().expect("it was asked for");
        let shared = Arc::new(Shared {
            state: Mutex::new(S::default()),
            child: Mutex::new(Some(child)),
            end: Mutex::new(None),
            stopped: Mutex::new(false),
        });
        let own = shared.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(state) = serde_json::from_str(&line) {
                    *own.state.lock().unwrap() = state;
                    wake();
                }
            }
            let status = own.child.lock().unwrap().take().and_then(|mut c| c.wait().ok());
            let code = status.and_then(|s| s.code()).unwrap_or(1);
            *own.end.lock().unwrap() = Some(match code {
                _ if *own.stopped.lock().unwrap() => End::Stopped,
                0 => End::Complete,
                code => End::Crashed(code as u32),
            });
            wake();
        });
        Ok(Self { shared })
    }

    /// One that does nothing, in a certain state.
    #[cfg(test)]
    pub fn still(state: S, end: Option<End>) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(state),
                child: Mutex::new(None),
                end: Mutex::new(end),
                stopped: Mutex::new(false),
            }),
        }
    }

    pub fn state(&self) -> S {
        self.shared.state.lock().unwrap().clone()
    }

    /// How it ended, once it has.
    pub fn end(&self) -> Option<End> {
        *self.shared.end.lock().unwrap()
    }

    /// What it found out, once it is over.
    pub fn verdict(&self, trial: Trial) -> Option<Verdict> {
        let state = self.state();
        Some(match self.end()? {
            End::Complete => state.judge(true),
            End::Stopped => state.judge(false),
            End::Crashed(code) => match (state.judge(false), trial) {
                (found @ Verdict::Bad(_), _) => found,
                (_, Trial::Memory) if is_crash(code) => crashed("memory", code),
                (_, Trial::Processor) if is_crash(code) => crashed("processor", code),
                _ => Verdict::Unknown(format!("The test broke off: {}.", crash_reason(code))),
            },
        })
    }

    pub fn stop(&self) {
        *self.shared.stopped.lock().unwrap() = true;
        if let Some(child) = self.shared.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }
}

impl<S> Drop for Running<S> {
    /// Nobody would see the result any more.
    fn drop(&mut self) {
        if let Some(child) = self.shared.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }
}

/// Why the test program may have broken off, in words.
fn crash_reason(code: u32) -> String {
    exit_code(code).map_or_else(|| format!("exit code 0x{code:X}"), str::to_owned)
}

/// Whether Windows ended it for a mistake. Smaller numbers are from somebody who ended it by hand.
fn is_crash(code: u32) -> bool {
    code >= 0xC000_0000
}

fn crashed(what: &str, code: u32) -> Verdict {
    Verdict::Bad(vec![processor::crashed(what, code)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_survive_the_command_line() {
        for task in [
            Task::Memory { seconds: 60 },
            Task::Processor { seconds: 5 },
            Task::Drive { letter: "C:".into() },
            Task::Connection,
        ] {
            let text = serde_json::to_string(&task).unwrap();
            assert_eq!(serde_json::from_str::<Task>(&text).unwrap(), task);
        }
        assert_eq!(serve("nonsense"), 2);
    }

    fn ended<S: State>(state: S, trial: Trial, end: End) -> Option<Verdict> {
        Running::still(state, Some(end)).verdict(trial)
    }

    #[test]
    fn a_test_that_breaks_off_is_a_result_too() {
        const ILLEGAL: End = End::Crashed(0xC000_001D);
        let of = |end| ended(memory::Memory::default(), Trial::Memory, end);
        assert!(matches!(of(ILLEGAL), Some(Verdict::Bad(f)) if f[0].id == "trial-crashed"));
        assert!(matches!(of(End::Crashed(1)), Some(Verdict::Unknown(_))), "ended by hand");
        assert!(matches!(of(End::Stopped), Some(Verdict::Unknown(_))));
        // No processor is to blame if the test of the connection has a mistake.
        let connection = ended(connection::Connection::default(), Trial::Connection, ILLEGAL);
        assert!(matches!(connection, Some(Verdict::Unknown(_))));
        // What it had seen before counts more.
        let seen = memory::Memory { errors: 3, ..memory::Memory::default() };
        let seen = ended(seen, Trial::Memory, ILLEGAL);
        assert!(matches!(seen, Some(Verdict::Bad(f)) if f[0].id == "memory-test"));
        let running = Running::still(memory::Memory::default(), None);
        assert_eq!(running.verdict(Trial::Memory), None);
    }
}
