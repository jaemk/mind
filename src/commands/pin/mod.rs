//! Source pins and versions: resolving, syncing a clone to a pin, and breaking moves.

use serde::Serialize;

use crate::discovery::mindfile::MindToml;
use crate::error::{MindError, Result};
use crate::git;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Pin, Registry};

use super::homes::clone_dir_checked;
use super::shared::{confirm, short};

mod release;
mod repin;
mod request;
mod sync;
mod version;

pub(in crate::commands) use release::*;
pub(crate) use repin::*;
pub use request::*;
pub(in crate::commands) use sync::*;
pub(in crate::commands) use version::*;

#[cfg(test)]
mod tests;
