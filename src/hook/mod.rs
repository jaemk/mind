//! Lifecycle hooks: source-declared (`[[hooks]]`) or
//! item-declared (`[[items.hooks]]`, HOOK-86) shell commands that run at
//! install, update, or uninstall, plus the per-item `build` step. Because each
//! is arbitrary code from the source, `mind` discloses it and prompts before
//! running (see spec/install-hooks.md).
//!
//! Submodules: [`consent`] (the unified install plan's answer), [`items`]
//! (items hooks), and [`log`] (hook result records).

mod decide;
mod env;
mod gate;
mod prompt;
mod run;

pub use decide::*;
pub use env::*;
pub use gate::*;
pub use prompt::*;
pub use run::*;

pub mod consent;
pub mod items;
pub mod log;

#[cfg(test)]
use std::io::BufRead;
use std::io::IsTerminal;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::error::{MindError, Result};

#[cfg(test)]
mod tests;
