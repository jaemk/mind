//! `mind upgrade`.

use std::collections::HashSet;

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::discovery::mindfile::{HookEvent, MindToml};
use crate::error::{MindError, Result};
use crate::install;
use crate::kind::ItemKind;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::policy::Policy;
use crate::resolve::parse_item_ref;
use crate::sanitize::strip_ansi;
use crate::source::{HookOrigin, Pin, RecordedEvent, Registry};

use super::absorb::item_catalog_match;
use super::collisions::refuse_link_conflicts;
use super::homes::{HomeMoveJson, clone_dir_checked, follow_declared_homes, item_in_other_home};
use super::hooks::{hook_ran_at, record_install_hook, source_hook_env};
use super::init_source::read_item_text;
use super::learn::{
    Clobber, InstallFlow, InstallOpts, LearnTarget, install_item, learn_plans, report_left_out,
    uninstall_item,
};
use super::link::{link_reconciled, siblings_of};
use super::missing_deps::missing_dependencies;
use super::pin::{
    BreakingMoveJson, SourceVersionJson, pin_description, release_version, settle_breaking_moves,
    source_versions,
};
use super::profiles::{apply_profile_plan, manifest_graph, profile_leftovers};
use super::shared::{
    MutationResult, NOT_ALLOWED, PlanItems, PlanOutcome, SkippedEntry, ask_plan, item_install_plan,
    item_uninstall_plan, json_confirmation_action, multi_source_upgrade_note, policy_admits,
    print_json, short,
};
use super::sync::{select_sources, sync_sources_for_upgrade_scoped};
use super::tracking::{
    NewItem, ProfileTracking, WholeTracking, apply_whole_additions, note_unproposed_new_items,
    print_profile_additions, print_whole_additions, record_whole_sources,
    track_profiles_for_upgrade, track_whole_for_upgrade,
};
use super::warnings::{save_and_warn_workflows, warn_workflows};

mod apply;
mod hooks;
mod plan;
mod preview;
mod report;

use apply::*;
pub(super) use hooks::*;
use plan::*;
use preview::*;
pub(crate) use report::*;

/// What an upgrade pass does with an item new to a whole-tracked source
/// (LIFE-54) or newly in an enabled profile (PROF-21).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NewItems {
    /// Propose it under the upgrade gate (the default).
    #[default]
    Install,
    /// `--skip-new`: leave it out of this run; it is offered again next time.
    Skip,
    /// `--ignore-new`: record it as seen without installing it.
    Ignore,
}

impl NewItems {
    /// The mode for the `--skip-new` / `--ignore-new` pair (clap rejects both).
    pub fn from_flags(skip: bool, ignore: bool) -> Self {
        if skip {
            NewItems::Skip
        } else if ignore {
            NewItems::Ignore
        } else {
            NewItems::Install
        }
    }
}

/// `mind upgrade` as the invoked verb: run one pass (see [`UpgradeOpts`]) and
/// print its `--json` result.
///
/// Callers that fold the pass into a result of their own (`sync --upgrade`,
/// `learn`, the homes move) call [`upgrade_pass`] instead.
pub fn upgrade(paths: &Paths, opts: UpgradeOpts<'_>) -> Result<()> {
    emit_upgrade_result(upgrade_pass(paths, opts)?)
}

/// Resolve `upgrade`'s positional target (CLI-262): an item filter
/// (CLI-63, CLI-65), or, when it matches no installed item but does match a
/// melded source, the `--source` filter (CLI-244). An item match wins, with a
/// note naming the `--source` spelling. One that matches neither, or that with
/// `--source` matches no installed item of those sources, is an error
/// (CLI-305). Returns `(item, source)`.
// spec: CLI-262 CLI-305
pub fn upgrade_target(
    paths: &Paths,
    item: Option<String>,
    source: Option<String>,
) -> Result<(Option<String>, Option<String>)> {
    let Some(target) = item.as_deref() else {
        return Ok((item, source));
    };
    crate::resolve::validate_source_selector(target)?;
    let registry = Registry::load(paths)?;
    if let Some(filter) = source.as_deref() {
        crate::resolve::validate_source_selector(filter)?;
        let sources = select_sources(&registry, filter)?;
        let parsed = parse_item_ref(target)?;
        let matched = Manifest::load(paths)?.items.values().any(|it| {
            sources.contains(&it.source) && crate::resolve::installed_matches_glob(it, &parsed)
        });
        if !matched {
            return Err(MindError::upgrade_target_not_found(target, Some(filter)));
        }
        return Ok((item, source));
    }
    let names_source = registry
        .sources
        .iter()
        .any(|s| crate::resolve::source_matches_glob(&s.name, target));
    let names_item = match parse_item_ref(target) {
        Ok(parsed) => Manifest::load(paths)?
            .items
            .values()
            .any(|it| crate::resolve::installed_matches_glob(it, &parsed)),
        // The upgrade pass reports the malformed ref.
        Err(_) if !names_source => return Ok((item, source)),
        Err(_) => false,
    };
    if !names_source {
        if !names_item {
            return Err(MindError::upgrade_target_not_found(target, None));
        }
        return Ok((item, source));
    }
    if names_item {
        // A glob (`mind upgrade '*'`) was written as an item filter; only a
        // plain name can be meant as the source it also names.
        if crate::resolve::is_glob(target) {
            return Ok((item, source));
        }
        eprintln!(
            "note: {} also names a melded source; `mind upgrade --source {}` upgrades that source",
            strip_ansi(target),
            crate::sanitize::shell_quote(target)
        );
        return Ok((item, source));
    }
    Ok((None, Some(target.to_string())))
}

/// Emit an upgrade pass's result when `upgrade` was the verb the user invoked.
///
/// [`upgrade_pass`] RETURNS its `--json` result rather than printing it,
/// because it is also the `--upgrade` pass inside `sync`, where the caller
/// invoked `sync` and CLI-217 allows exactly one document. Only [`upgrade`] --
/// the real `upgrade` verb -- prints it.
// spec: CLI-217
fn emit_upgrade_result(result: Option<MutationResult>) -> Result<()> {
    match result {
        Some(r) => print_json(&r),
        None => Ok(()),
    }
}

/// Which sources an upgrade pass may touch (CLI-232, CLI-244).
#[derive(Clone, Copy)]
pub(crate) enum SourceScope<'a> {
    /// Every source: an unscoped `mind upgrade`.
    All,
    /// Names the caller already resolved, plus the filter text that produced
    /// them when there is one (`sync <source> --upgrade`; `curate` has none).
    /// `curate` passes its curated set (CUR-6), so an item installed from a
    /// directly-melded source is never touched by a command about curated
    /// ones.
    Names(&'a [String], Option<&'a str>),
    /// An `upgrade --source <filter>` (CLI-244), resolved against the registry
    /// the pass itself loads (CLI-231 matching).
    Filter(&'a str),
}

impl<'a> SourceScope<'a> {
    /// The filter text that chose the sources, when there is one.
    fn filter(self) -> Option<&'a str> {
        match self {
            SourceScope::All => None,
            SourceScope::Names(_, text) => text,
            SourceScope::Filter(text) => Some(text),
        }
    }
}

/// How one upgrade pass runs. `sources` restricts the pre-pass fetch, the
/// per-item delta loop, AND the HOOK-11 install-hook re-run to the scoped
/// sources (CLI-232, CLI-244), so `sync <source> --upgrade` or `upgrade
/// --source` cannot silently upgrade items from (or re-run install hooks
/// for) a source the caller never named. Its filter text, when there is one,
/// is echoed in the CLI-234/CLI-235 disclosure (M19), alongside `item_ref`,
/// which doubles as its own filter text.
#[derive(Clone, Copy)]
pub(crate) struct UpgradeOpts<'a> {
    pub(crate) yes: bool,
    pub(crate) item_ref: Option<&'a str>,
    /// Skip the pre-pass fetch (CLI-169): `--no-sync`, or a caller that has
    /// already fetched (`curate`, CUR-2; `sync --upgrade`).
    pub(crate) no_sync: bool,
    pub(crate) sources: SourceScope<'a>,
    /// Restrict the pass to these exact item KEYS (`kind:name`) rather than
    /// the glob `item_ref` restricts by; `None` is unrestricted.
    ///
    /// The TUI's `u` action applies through this (TUI-72, TUI-73): `app.rs`'s
    /// `initiate_upgrade` stashes the exact keys its confirm modal listed, so
    /// the applied set equals the confirmed set BY CONSTRUCTION rather than by
    /// two independent computations happening to agree. A confirmed key that
    /// is no longer applicable by the time the pass runs (forgotten, its
    /// source unmelded, or no longer out of date) is silently skipped, exactly
    /// like an out-of-scope item is for a glob-filtered `mind upgrade <item>`:
    /// the confirm-to-apply window is real and a benign race must not abort
    /// the whole batch.
    // spec: TUI-72 TUI-73
    pub(crate) keys: Option<&'a [String]>,
    pub(crate) accept: crate::hook::Accept,
    /// `upgrade --dry-run` (CLI-263): report what the pass would do, from the
    /// current checkouts, and change nothing.
    pub(crate) preview: bool,
    /// `upgrade --allow-breaking` (VER-63): take every in-scope breaking
    /// release without asking.
    pub(crate) allow_breaking: bool,
    /// `--skip-new` / `--ignore-new` on `upgrade` and `sync --upgrade`
    /// (LIFE-55).
    pub(crate) new_items: NewItems,
}

impl<'a> UpgradeOpts<'a> {
    /// An unscoped, applying pass that syncs first (CLI-169).
    pub(crate) fn new(yes: bool, accept: crate::hook::Accept) -> Self {
        UpgradeOpts {
            yes,
            item_ref: None,
            no_sync: false,
            sources: SourceScope::All,
            keys: None,
            accept,
            preview: false,
            allow_breaking: false,
            new_items: NewItems::Install,
        }
    }

    /// What the pass was asked to upgrade, as the `--json` `target`: the item
    /// filter, else the source filter, else `*`.
    // spec: CLI-153
    fn target(&self) -> &'a str {
        self.item_ref.or(self.sources.filter()).unwrap_or("*")
    }
}

/// The upgrade pass: [`plan_upgrade`] computes what is pending, then
/// [`preview_upgrade`] reports it (`--dry-run`) or [`apply_upgrade`] confirms
/// and applies it. Returns the `--json` result object (`None` in text mode, or
/// when the pass ended on a path with nothing to report) for the caller to
/// emit or fold into its own; see [`emit_upgrade_result`].
pub(super) fn upgrade_pass(paths: &Paths, opts: UpgradeOpts<'_>) -> Result<Option<MutationResult>> {
    // spec: HOOK-181 -- the plan's answer lasts for this pass only.
    let _answers = crate::hook::consent::scope();
    let plan = plan_upgrade(paths, &opts)?;
    // spec: CLI-263 -- stop before consent or any hooks or installs. The
    // tracking routines in the plan compute the same selections without
    // saving them.
    if opts.preview {
        preview_upgrade(paths, &opts, plan)?;
        return Ok(None);
    }
    apply_upgrade(paths, &opts, plan)
}

#[cfg(test)]
mod tests;
