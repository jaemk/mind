//! `mind hooks run` and `mind hooks list` -- on-demand hook execution and
//! inspection, outside the meld/learn/forget/upgrade flows.
//!
//! spec: HOOK-100..105, CLI-194..196

use serde::Serialize;

use crate::cli::HookEventArg;
use crate::commands::hooks::record_install_hook;
use crate::discovery::catalog::{self, CatalogItem};
use crate::discovery::mindfile::{HookEvent, ResolvedHook};
use crate::error::{MindError, Result};
use crate::hook::log::{HookRecord, Outcome};
use crate::manifest::{InstalledItem, Manifest};
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Pin, RecordedEvent, RecordedHook, Registry, Source};

use crate::resolve::{
    HookTarget, parse_hook_target, parse_item_ref, select_installed, source_matches_glob,
};

mod execute;
mod history;
mod list;
mod records;

use execute::*;
pub use history::*;
use list::*;
use records::*;

/// Emit a result document through [`crate::commands`]'s `print_json`, which
/// records it when stdout is reserved (CLI-217) and adds the run's hook
/// results either way (HOOK-161).
fn emit_json<T: Serialize>(value: &T) -> Result<()> {
    crate::commands::print_json(value)
}

/// `mind hooks run --json`'s result document (CLI-222): the HOOK-107/HOOK-108
/// tally for the invocation, so a script can tell "nothing to do" from "ran N
/// hooks" without scraping stderr notes.
#[derive(Serialize, Debug, PartialEq, Eq)]
struct HooksRunResult {
    schema: u8,
    action: &'static str,
    target: String,
    event: &'static str,
    existed: usize,
    ran: usize,
    skipped: usize,
}

/// `mind hooks list --json`'s result document (CLI-220). Exactly one of
/// `sources`/`items` is populated, depending on whether `<target>` resolved
/// to a source or to an item ref (HOOK-104's two branches).
#[derive(Serialize, Debug, PartialEq)]
struct HooksListResult {
    schema: u8,
    action: &'static str,
    target: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sources: Vec<SourceHooksJson>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    items: Vec<ItemHooksJson>,
    /// The matched sources that could not be read (HOOK-204).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    errors: Vec<serde_json::Value>,
}

/// One matched source's hooks and installed items, for `hooks list --json`'s
/// `sources` array.
#[derive(Serialize, Debug, PartialEq)]
struct SourceHooksJson {
    source: String,
    hooks: Vec<SourceHookJson>,
    items: Vec<ItemHooksJson>,
}

/// One source-level hook entry (CLI-220).
#[derive(Serialize, Debug, PartialEq)]
struct SourceHookJson {
    event: &'static str,
    required: bool,
    command: String,
    /// The CLI-196 pending/last-ran status; present only for a recorded
    /// install- or update-event hook (HOOK-124; an uninstall hook carries no
    /// recorded run state).
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    /// The consumer's `--install-hook` command that runs in this hook's place
    /// (HOOK-206).
    #[serde(skip_serializing_if = "Option::is_none")]
    replaced_by: Option<String>,
    /// `accepted` or `forbidden` when the managed policy settles whether it
    /// runs (POL-77, POL-78).
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<&'static str>,
    /// The hook's newest history record (HOOK-168); absent when the history
    /// holds none.
    #[serde(skip_serializing_if = "Option::is_none")]
    last: Option<HookRecord>,
}

/// One item's hooks -- either nested under a `SourceHooksJson` (its `source`
/// is the enclosing object, so omitted) or a top-level entry for an item-ref
/// target (its `source` is set). A list of objects, not bare strings, so a
/// later addition (e.g. an item-level install/uninstall disclosure record)
/// has somewhere to go.
#[derive(Serialize, Debug, PartialEq)]
struct ItemHooksJson {
    item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    hooks: Vec<ItemHookJson>,
}

/// One item-level hook entry (CLI-220).
#[derive(Serialize, Debug, PartialEq)]
struct ItemHookJson {
    event: &'static str,
    required: bool,
    command: String,
    /// As for a source hook.
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<&'static str>,
    /// The hook's newest history record (HOOK-168).
    #[serde(skip_serializing_if = "Option::is_none")]
    last: Option<HookRecord>,
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// `mind hooks run <target>` -- run hooks on demand.
///
/// Reuses the same disclosure + consent + run machinery as the automatic flows,
/// so it is neither more nor less guarded (HOOK-100).
// spec: HOOK-100 HOOK-101 HOOK-102 HOOK-103 CLI-194 CLI-195 HOOK-105 CLI-222
pub fn run(
    paths: &Paths,
    target: &str,
    event: HookEventArg,
    force: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    let resolved = resolve_hook_target(paths, target)?;
    refuse_by_policy(paths, &resolved, event)?;
    refuse_unreadable(paths, &resolved)?;
    let tally = match resolved {
        HookTarget::Source(selector) => {
            // spec: HOOK-103 CLI-195 - --event build is invalid for a source target.
            if event == HookEventArg::Build {
                return Err(MindError::BuildEventRequiresItemTarget);
            }
            run_source_hooks(paths, &selector, event, force, accept)?
        }
        HookTarget::Item(item_ref) => {
            // spec: HOOK-196 -- an item target never runs an items hook.
            if event == HookEventArg::Items {
                return Err(MindError::ItemsEventRequiresSourceTarget);
            }
            run_item_hooks(paths, &item_ref, target, event, force, accept)?
        }
    };

    // spec: CLI-222 -- a successful run answers `--json` with the HOOK-107/108
    // tally rather than nothing, so a script sees "ran 2, skipped 0" instead
    // of an empty stdout.
    if crate::render::ctx().json {
        emit_json(&HooksRunResult {
            schema: 1,
            action: "hooks-run",
            target: target.to_string(),
            event: event_label(event),
            existed: tally.existed,
            ran: tally.ran,
            skipped: tally.skipped_for_consent,
        })?;
    }
    Ok(())
}

/// `mind hooks list <target>` -- report declared hooks without running any.
///
/// For a source target, lists the source's hooks (with pending/last-ran info
/// for the recorded events, install and update) and the hooks of its installed
/// items. For an item ref, lists only that item's hooks. Every event is
/// reported: `hooks list` takes no `--event` filter (CLI-196, HOOK-126).
// spec: HOOK-104 CLI-196 HOOK-105 CLI-220 HOOK-126
pub fn list(paths: &Paths, target: &str) -> Result<()> {
    match resolve_hook_target(paths, target)? {
        HookTarget::Source(selector) => list_source_hooks(paths, target, &selector),
        HookTarget::Item(item_ref) => list_item_hooks(paths, target, &item_ref),
    }
}

#[cfg(test)]
mod tests;
