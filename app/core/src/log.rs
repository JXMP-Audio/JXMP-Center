//! The console: every step of a download, install or uninstall is reported as a line.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// A main step ("Downloading PatchCore …")
    Step,
    /// What happens inside a step (each file, each shortcut)
    Detail,
    Ok,
    Warn,
    Error,
}

pub type Log<'a> = &'a mut dyn FnMut(Level, &str);

/// A log that drops everything (tests, helpers)
pub fn quiet(_: Level, _: &str) {}
