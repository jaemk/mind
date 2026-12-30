//! Source profiles: enabling, disabling, listing, and installing them (spec/profiles.md).

use std::collections::{BTreeSet, HashSet};

use serde::Serialize;

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::discovery::mindfile::MindToml;
use crate::error::{MindError, Result};
use crate::manifest::{InstalledIndex, Manifest};
use crate::paths::Paths;
use crate::resolve::{is_glob, parse_item_ref, resolve, select_by_bare_refs};
use crate::sanitize::strip_ansi;
use crate::source::Registry;

use super::forget::{KeptRow, ProfilePreview, preview_removals};
use super::hooks::meld_hook_env;
use super::learn::{
    InstallFlow, LearnTarget, Selection, exact_index, learn_collecting, learn_plans,
    learn_selected, learn_targets, meld_can_ask, uninstall_item,
};
use super::shared::{
    MutationResult, NOT_ALLOWED, PlanItems, PlanOutcome, SkippedEntry, ask_plan, confirm,
    item_install_plan, json_mode, print_json, print_json_envelope, prompt_line, single,
    warn_manifest_save_also_failed,
};
use super::upgrade::{NewItems, declares_prune};

mod forget;
mod install;
mod learn;
mod listing;
mod plan;

pub use forget::*;
pub(crate) use install::*;
pub use learn::*;
pub use listing::*;
pub(super) use plan::*;

/// What [`install_source_profiles`] installs for one registered source
/// (PROF-9..15): the expansion of the profiles `selection` enables, unioned
/// with the `--learn` matches (PROF-15).
pub(crate) struct ProfileInstall<'a> {
    /// The registered source identity (STO-58).
    pub source_name: &'a str,
    /// The consumer's selection (flags, the PROF-13 picker, or a curator
    /// entry via [`crate::profile::Selection::from_nested`]).
    pub selection: &'a crate::profile::Selection,
    /// `meld --learn` patterns (CLI-236) whose matches join the batch.
    pub learn_patterns: &'a [String],
    /// Offer only expansion members missing from the source's recorded
    /// snapshot (PROF-21, PROF-23, PROF-27): `curate` sets this so a member
    /// the consumer forgot is not re-proposed.
    pub only_missing_from_snapshot: bool,
    /// Applying the install makes the selection's enabled set the source's
    /// whole recorded set instead of adding to it (PROF-40, PROF-41): a
    /// re-meld with profile flags, or a curator entry.
    pub replace: bool,
}

/// The result of [`install_source_profiles`] / its `--json` twin.
#[derive(Debug, Default)]
pub(crate) struct ProfileInstallOutcome {
    /// The enabled profile names, sorted (PROF-18).
    pub enabled: Vec<String>,
    /// Effective keys installed in this call, closure items included.
    pub installed_keys: Vec<String>,
    /// Whether the install was applied and recorded on the source (PROF-19):
    /// false for a declined prompt and an empty enabled set (PROF-10).
    pub applied: bool,
}

/// One item of a profile install batch.
pub(super) struct ProfileMember {
    pub(super) target: LearnTarget,
    /// The bare `kind:name` key in source truth (PROF-3), recorded in the
    /// snapshot. `None` for a `--learn`-only match outside the expansion.
    pub(super) bare_key: Option<String>,
    /// The enabled profiles this member came through; empty for a
    /// `--learn`-only match.
    pub(super) profiles: BTreeSet<String>,
    /// Matched a `--learn` pattern: named by the consumer (PROF-20).
    by_name: bool,
    /// The key of the item that made it count as installed before this call
    /// (tagged, not reinstalled): an older name of its own, or of an item of
    /// another source.
    pub(super) installed_as: Option<String>,
}

impl ProfileMember {
    pub(super) fn is_installed(&self) -> bool {
        self.installed_as.is_some()
    }

    /// The manifest key it has once the plan is applied.
    pub(super) fn manifest_key(&self) -> &str {
        self.installed_as.as_deref().unwrap_or(&self.target.key)
    }
}

/// A resolved profile install, before any gate.
pub(super) struct ProfilePlan {
    /// The declared profile names, sorted (for the PROF-12 header).
    pub(super) declared: Vec<String>,
    /// The profiles this install enables.
    pub(super) enabled: Vec<String>,
    /// Every profile enabled once this is applied, sorted: `enabled`, plus the
    /// ones recorded earlier unless this replaces them (PROF-17, PROF-40).
    pub(super) all_enabled: Vec<String>,
    pub(super) members: Vec<ProfileMember>,
    /// Effective key -> the profiles of every fresh member whose closure
    /// reaches it (PROF-6: a closure item carries its member's reasons).
    pub(super) reasons: std::collections::BTreeMap<String, BTreeSet<String>>,
    /// The union of the fresh members' closures, first-seen order (PROF-18).
    pub(super) pending: Vec<String>,
    /// Dependency trees of the fresh members that add dependencies (DEP-31).
    pub(super) trees: Vec<String>,
    /// The enabled set's whole expansion, snapshotted members included.
    pub(super) expansion: crate::profile::Expansion,
    /// [`ProfileInstall::replace`].
    pub(super) replace: bool,
}

impl ProfilePlan {
    pub(super) fn fresh(&self) -> impl Iterator<Item = &ProfileMember> {
        self.members.iter().filter(|m| !m.is_installed())
    }
}

/// The `[profiles]` table of a registered source's root `mind.toml` (PROF-1),
/// or `None` when it declares none. An item link has none (PROF-8), nor has a
/// plugin in a directory of its repo (MKT-19).
pub(crate) fn source_profile_table(
    paths: &Paths,
    source: &crate::source::Source,
) -> Result<Option<crate::profile::ProfileTable>> {
    if !source.is_whole_repo() {
        return Ok(None);
    }
    Ok(MindToml::load(&source.clone_dir(paths))?.and_then(|m| m.profiles))
}

/// What the recorded profiles of `source` that it still declares expand to in
/// `catalog`. `BadReference` when an exact member names no item (PROF-5).
pub(in crate::commands) fn expand_enabled(
    paths: &Paths,
    source: &crate::source::Source,
    catalog: &[CatalogItem],
) -> Result<crate::profile::Expansion> {
    let table = source_profile_table(paths, source)?.unwrap_or_default();
    let enabled: Vec<String> = source
        .profiles
        .iter()
        .flatten()
        .filter(|p| table.contains_key(*p))
        .cloned()
        .collect();
    crate::profile::expand(&table, &enabled, catalog, &source.name)
}

/// Whether a meld of `source_name` routes through the profile install
/// (PROF-9, PROF-12) rather than the CLI-23 install-all offer: a profile flag
/// was given, or the source declares a `default` profile. A source with no
/// `[profiles]`, or one whose table has no `default`, keeps install-all when
/// no flag is given (PROF-7).
pub(crate) fn meld_uses_profiles(
    paths: &Paths,
    source_name: &str,
    flags_given: bool,
) -> Result<bool> {
    if flags_given {
        return Ok(true);
    }
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(source_name) else {
        return Ok(false);
    };
    Ok(source_profile_table(paths, source)?
        .is_some_and(|t| t.contains_key(crate::profile::DEFAULT)))
}

/// The PROF-13 profile picker: on an interactive meld with no profile flag,
/// no `--learn`, and no `--yes`, of a source declaring profiles but no
/// `default`, ask which profiles to enable. The answer is the enabled set,
/// exactly as `--profile <answer>` would give it; an empty answer returns
/// `None`, keeping the CLI-23 install-all offer. A source that declares
/// `default` is never asked (PROF-12).
///
/// `table` is the source's `[profiles]`, read from the fresh clone: `meld`
/// asks before the source's install hooks run, so they see the answer
/// (HOOK-142).
fn pick_profiles_from(
    source_name: &str,
    table: Option<&crate::profile::ProfileTable>,
    skip: bool,
) -> Result<Option<crate::profile::Selection>> {
    // spec: PROF-13
    if skip || json_mode() || !crate::hook::is_tty() {
        return Ok(None);
    }
    let Some(table) = table.filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if table.contains_key(crate::profile::DEFAULT) {
        return Ok(None);
    }
    let declared: Vec<&str> = table.keys().map(String::as_str).collect();
    println!(
        "{} declares profiles: {}",
        strip_ansi(source_name),
        declared.join(", ")
    );
    let answer =
        prompt_line("enable which profiles? (comma-separated; Enter offers every item): ")?;
    let answer = answer.trim();
    if answer.is_empty() {
        return Ok(None);
    }
    let named = crate::profile::parse_cli_names(&[answer.to_string()])?;
    Ok(Some(crate::profile::Selection {
        include_default: false,
        named,
        all: false,
    }))
}
