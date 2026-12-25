//! Command implementations: one submodule per verb, plus the helpers they share.
//!
//! Submodules re-export into this module for `main` and the TUI; within
//! `commands`, each submodule imports what it uses from its defining sibling.

// Verbs with their own entry point, reached by path (`commands::dump::run`)
// rather than re-exported.
pub mod curate;
pub mod dump;
pub mod evolve;
pub mod hooks_run;

mod absorb;
mod auto_update;
mod collisions;
mod config;
mod forget;
mod homes;
mod hooks;
mod init_source;
mod introspect;
mod learn;
mod link;
mod lobes;
mod meld;
mod missing_deps;
mod pin;
mod probe;
mod profiles;
mod recall;
mod refresh;
mod review;
mod shared;
mod source_meta;
mod sync;
#[cfg(test)]
mod test_support;
mod tracking;
mod unmeld;
mod upgrade;
mod warnings;

pub use absorb::*;
pub use auto_update::*;
pub use config::*;
pub use forget::*;
pub(crate) use homes::*;
pub(crate) use hooks::*;
pub use init_source::*;
pub use introspect::*;
pub use learn::*;
pub use link::*;
pub use lobes::*;
pub use meld::*;
pub use pin::*;
pub use probe::*;
pub use profiles::*;
pub use recall::*;
pub use review::*;
pub use shared::*;
pub use sync::*;
pub use unmeld::*;
pub use upgrade::*;
