//! Thin wrapper around the `git` CLI, surfacing failures as [`MindError::Git`].

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{MindError, Result};
use crate::source::Pin;

mod classify;
mod clone;
mod env;
mod exec;
mod query;
mod sync;

pub use classify::*;
pub use clone::*;
pub use env::*;
use exec::*;
pub use query::*;
pub use sync::*;

#[cfg(test)]
mod tests;
