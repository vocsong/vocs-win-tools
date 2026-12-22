//! vocs-explorer: a quiet, fast file explorer for Windows that previews nearly everything.
//!
//! `model` knows about files but not about Windows calls or drawing, `sys` talks to Windows,
//! `preview` turns a file into something to look at, and `ui` draws.

#[cfg(test)]
mod bench;
pub mod model;
pub mod preview;
pub mod sys;
pub mod ui;
