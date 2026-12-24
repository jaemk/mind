//! Implementation of `mind curate` (spec/curate.md, CUR-1..CUR-21).
//!
//! One pass over every registered curator: read what each declares now, compare
//! it against what is registered and installed, report the difference as a plan,
//! and (unless `--check`) offer to apply it.
//!
//! `curate` owns no lifecycle mechanics of its own. Every change it applies is
//! an ordinary verb's path -- the nested meld the DSC-57 re-walk uses, `learn`'s
//! install, `meld --pin`'s re-pin, the `upgrade` pass, `unmeld` -- so a curated
//! source ends in exactly the state the equivalent hand-run commands would
//! leave it in (CUR-3, CUR-5, CUR-6, CUR-7).

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::commands::{self, InstallFlow, PinRequest, SkippedEntry};
use crate::discovery::catalog;
use crate::discovery::mindfile::{MindToml, NestedSource};
use crate::error::{MindError, Result};
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Pin, Registry, Source, parse_spec_quiet};

mod adopt;
mod apply;
mod plan;
mod report;
#[cfg(test)]
mod tests;

use adopt::*;
use apply::*;
use plan::*;
use report::*;

/// The flags `curate` reads, as one value (the CLI has six and they compose).
#[derive(Clone, Default)]
pub struct CurateFlags {
    /// Report the plan and apply nothing (CUR-9). Outranks `yes`.
    pub check: bool,
    /// Apply without the confirmation prompt (CUR-9).
    pub yes: bool,
    /// Also apply `unlist` changes, which uninstall and drop a source (CUR-7).
    pub prune: bool,
    /// Plan against the clones on disk instead of fetching first (CUR-2).
    pub no_sync: bool,
    /// CUR-16: stamp provenance on one unowned identity instead of planning.
    pub adopt: Option<String>,
    /// The hook events run without the safety prompt (`--accept-hooks`).
    pub accept: crate::hook::Accept,
}

/// One proposed change, in the shape `--json` emits (CUR-13). `action` carries
/// what applying it does and is not serialized. Every field that can carry
/// curator-controlled text -- `curator`, `source`, and `detail` -- is
/// sanitized (`strip_ansi`) at construction (CUR-18), via [`Change::new`]: the
/// plan is the consent surface for the single `[Y/n]` prompt, so a curated
/// repo must not be able to spoof what another line says.
#[derive(Serialize)]
struct Change {
    kind: &'static str,
    curator: String,
    source: String,
    detail: String,
    #[serde(skip)]
    action: Action,
}

impl Change {
    /// Build a `Change`, sanitizing every curator-controlled string field
    /// (CUR-18). This is the ONLY place a `Change` is constructed, so a new
    /// field added here is sanitized for free rather than depending on every
    /// call site remembering to do it.
    fn new(
        kind: &'static str,
        curator: impl Into<String>,
        source: impl Into<String>,
        detail: impl Into<String>,
        action: Action,
    ) -> Change {
        Change {
            kind,
            curator: strip_ansi(&curator.into()),
            source: strip_ansi(&source.into()),
            detail: strip_ansi(&detail.into()),
            action,
        }
    }
}

/// What applying a change does. Each variant maps to one existing verb path.
enum Action {
    /// Register a listed-but-unregistered entry (CUR-3), then install per CUR-4.
    Register {
        curator: String,
        toml_path: std::path::PathBuf,
        entry: Box<NestedSource>,
    },
    /// Install the entry's declared items into an already-registered source
    /// (CUR-4). `refs` is the DSC-62 subset, or `None` for DSC-58 "all".
    Install {
        source: String,
        refs: Option<Vec<String>>,
    },
    /// Install an entry's profile members missing from the source's snapshot
    /// (PROF-27) and record the entry's profiles on the source.
    InstallProfiles {
        source: String,
        selection: crate::profile::Selection,
        install_items: Option<Vec<String>>,
    },
    /// Re-pin a curated source to the entry's directive (CUR-5).
    /// `url` is set when the pin is a link URL's ref, still to be looked up as
    /// a branch or a tag on that remote (LNK-3).
    Repin {
        source: String,
        pin: Pin,
        url: Option<String>,
    },
    /// Upgrade a curated source's out-of-date items (CUR-6).
    Upgrade { source: String },
    /// Uninstall and drop a source no curator lists (CUR-7). `--prune` only.
    Unlist { source: String },
    /// Reported, never applied (CUR-8, CUR-16).
    Advisory,
}

#[derive(Serialize)]
struct CurateResult {
    schema: u8,
    action: &'static str,
    outcome: &'static str,
    // spec: CUR-13 -- `changes`, `applied`, and `skipped` are all always
    // present, including `[]` on a clean run: "always lists the whole plan"
    // would otherwise mean something different for the empty case than every
    // other one, and a caller checking `doc["applied"]` should never have to
    // distinguish an absent key from an empty list.
    changes: Vec<Change>,
    applied: Vec<String>,
    skipped: Vec<SkippedEntry>,
    /// The profile leftovers (PROF-37) the applied profile changes left
    /// installed for `prune`, after the run's upgrade pass (PROF-41).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    profile_leftovers: Vec<String>,
}

/// Run `mind curate`.
pub fn run(paths: &Paths, flags: CurateFlags) -> Result<()> {
    paths.ensure_layout()?;

    // spec: CUR-16 -- `--adopt` is a distinct, narrow sub-mode: it stamps
    // provenance on one identity and does nothing else, so it never mutates
    // anything under an unattended `--yes` run that did not ask for it by name.
    // spec: CUR-9 -- `--check` outranks it too: the flag's promise is that a
    // `--check` run is always safe to paste, which cannot depend on which
    // other flags happen to accompany it.
    if let Some(identity) = &flags.adopt {
        return run_adopt(paths, identity, flags.check);
    }

    let out = crate::render::ctx();
    let mut registry = Registry::load(paths)?;

    // spec: CUR-19 -- scope the CUR-2 refresh to curators and curated sources,
    // not the whole registry: an unrelated directly-melded source has no
    // reason to be re-fetched (network calls, a rewritten `commit`) just
    // because the consumer also happens to run `curate`. Read from the clones
    // already on disk: membership (is this a curator? is that a curated
    // source?) changes slowly, so a pre-sync read is a fine basis for scoping
    // the sync that follows.
    if !flags.no_sync {
        let scope = sync_scope(paths, &registry);
        commands::sync_sources_for_upgrade_scoped(paths, &mut registry, None, Some(&scope), &out)?;
    }

    let (plan, mut skipped) = build_plan(paths, &registry)?;

    if plan.is_empty() {
        if out.json {
            return commands::print_json(&CurateResult {
                schema: 1,
                action: "curate",
                outcome: "clean",
                changes: Vec::new(),
                applied: Vec::new(),
                skipped,
                profile_leftovers: Vec::new(),
            });
        }
        // spec: CUR-22
        if skipped.is_empty() {
            println!("{} curated sources are up to date", out.ok());
        } else {
            println!("{} no changes in what could be checked", out.warn());
        }
        report_skipped(&skipped);
        return Ok(());
    }

    report(&plan, flags.prune);

    // spec: CUR-9 -- `--check` reports and applies nothing, and outranks `--yes`.
    if flags.check {
        return finish(&plan, Vec::new(), skipped, Vec::new(), flags);
    }
    if !should_apply(&plan, &flags)? {
        return finish(&plan, Vec::new(), skipped, Vec::new(), flags);
    }

    let (applied, apply_skipped, leftovers) = apply(paths, plan_in_apply_order(&plan), &flags)?;
    skipped.extend(apply_skipped);
    finish(&plan, applied, skipped, leftovers, flags)
}
