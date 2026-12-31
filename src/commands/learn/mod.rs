//! `mind learn` and the item install path shared by meld, sync, and curate.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::error::{LinkConflict, MindError, Result};
use crate::hook::consent::PlannedHook;
use crate::install;
use crate::manifest::{InstalledIndex, InstalledItem, Manifest};
use crate::paths::Paths;
use crate::resolve::{
    is_glob, parse_item_ref, resolve, select, select_by_bare_refs, source_matches,
};
use crate::sanitize::{display_path, strip_ansi};
use crate::source::Registry;

use super::collisions::{AgentLinks, refuse_link_conflicts};
use super::hooks::{catalog_item_hook_env, item_hook_env};
use super::link::{link_reconciled, siblings_of};
use super::pin::release_version;
use super::shared::{
    MutationResult, NOT_ALLOWED, PlanItems, PlanOutcome, SkippedEntry, ask_plan, item_install_plan,
    json_mode, print_json, short, single,
};
use super::tracking::record_whole_sources;
use super::upgrade::{SourceScope, UpgradeOpts, policy_identity, upgrade_pass};
use super::warnings::{warn_forged_namespaces, warn_workflows};

mod flow;
mod items;
mod resolve;
mod run;
mod source_items;

pub use flow::*;
pub use items::*;
pub use resolve::*;
pub use run::*;
pub use source_items::*;

/// The dependency-aware plan for a `learn` selection: the rendered dependency
/// tree, whether the closure adds items beyond the explicit selection, and how
/// many items would actually be installed (the install-order length, which
/// excludes already-installed items per DEP-23).
///
/// Computed without installing, so the CLI and the interactive TUI confirm step
/// share one resolution (DEP-21): the TUI calls [`learn_plan`] for its tree.
pub struct LearnPlan {
    pub tree: String,
    pub adds_dependencies: bool,
    pub install_count: usize,
    /// The effective `kind:name` keys that would install, in dependency-first
    /// order (the same set `install_count` counts). Lets a caller union the
    /// closures of several selections instead of summing counts, which would
    /// double-count a shared dependency (CLI-236).
    pub keys: Vec<String>,
    /// The catalog items behind `keys`, in the same order: what the plan's
    /// hooks are read from (HOOK-180).
    pub items: Vec<CatalogItem>,
    /// What the selection covers and would not install.
    pub(super) left_out: Vec<LeftOut>,
}

/// An item a selection covers that is not installed with the rest.
#[derive(Debug)]
pub(super) enum LeftOut {
    /// A locked policy keeps its source from installing (POL-12).
    NotAllowed { item: String, source: String },
    /// An agent of a marketplace, with its link taken by one of another plugin
    /// (MKT-23).
    LinkTaken(LinkConflict),
}

impl LearnPlan {
    fn new(
        items: &[CatalogItem],
        resolution: &crate::deps::Resolution,
        left_out: Vec<LeftOut>,
    ) -> LearnPlan {
        let order = resolution.install_order();
        LearnPlan {
            tree: resolution.render_tree(items),
            adds_dependencies: resolution.adds_dependencies(),
            install_count: order.len(),
            keys: order
                .iter()
                .map(|&i| items[i].key().as_str().to_string())
                .collect(),
            items: order.iter().map(|&i| items[i].clone()).collect(),
            left_out,
        }
    }

    /// Every hook installing this closure would offer.
    pub(super) fn hooks(
        &self,
        paths: &Paths,
        accept: crate::hook::Accept,
    ) -> Result<Vec<PlannedHook>> {
        let registry = Registry::load(paths)?;
        closure_hooks(
            paths,
            &registry,
            &self.items.iter().collect::<Vec<_>>(),
            accept,
        )
    }
}

/// Every hook installing `closure` would offer (HOOK-180). A closure never
/// holds an installed item (DEP-23), so none is a re-install.
fn closure_hooks(
    paths: &Paths,
    registry: &Registry,
    closure: &[&CatalogItem],
    accept: crate::hook::Accept,
) -> Result<Vec<PlannedHook>> {
    let gates = crate::hook::Gates::load(paths, registry)?;
    let mut hooks: Vec<PlannedHook> = closure
        .iter()
        .flat_map(|it| item_install_plan(paths, &gates, it, false, accept))
        .collect();
    // spec: HOOK-198 -- then the items hooks of the sources it installs into.
    let sources: Vec<&str> = closure.iter().map(|it| it.source.as_str()).collect();
    hooks.extend(crate::hook::items::planned(
        paths,
        registry,
        &sources,
        crate::hook::items::PlanWhen::Touched,
        accept,
    ));
    Ok(hooks)
}

/// One item of one melded source, selected by identity rather than by a ref
/// string (CLI-236).
///
/// `key` is `CatalogItem::key()`, i.e. `kind:<effective name>`. The pair is
/// carried as two fields on purpose: joining them into `<source>#<key>` and
/// re-splitting on the last `#` is lossy, because `is_safe_item_name` permits
/// `#` in an item name (it rejects path separators and the DSC-96 classes), so
/// a skill named `x#skill:review` would split as source `<src>#skill:x` and key
/// `skill:review` -- two identities that both exist and are both wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LearnTarget {
    pub source: String,
    pub key: String,
}

impl LearnTarget {
    /// The `<source>#<key>` spelling, for display and for a pasteable
    /// `mind learn` remedy. Never re-parsed by mind itself.
    ///
    /// spec: DSC-95 -- both halves are source-controlled, so each is sanitized
    /// BEFORE the join: running `strip_ansi` over the joined string instead
    /// would let a dangling escape in the source name swallow the `#<key>`
    /// behind it, printing a bare, unscoped `mind learn <name>`.
    ///
    /// spec: CLI-236 -- the KEY is additionally glob-escaped. mind never
    /// re-parses this string, but the user does: it is printed as a
    /// `mind learn '<source>#<key>'` they are invited to paste, and `learn`
    /// reads `*`/`?`/`[` in the name half as glob syntax (CLI-31). Unescaped,
    /// the suggested command for a matched skill named `pdf[x]` would install
    /// `pdfx` instead. Escaping is a no-op for an ordinary name. The SOURCE
    /// half is left alone: it is matched by `source_matches`, not as a glob,
    /// once the ref is split at the last `#`.
    pub(super) fn display(&self) -> String {
        format!(
            "{}#{}",
            strip_ansi(&self.source),
            glob::Pattern::escape(&strip_ansi(&self.key))
        )
    }
}

/// How a `learn` call names what it installs.
///
/// spec: CLI-236 -- a `Ref` is the user's own argument, parsed by CLI-5's
/// grammar, where `*`, `?` and `[` are glob syntax. An `Exact` selection is one
/// mind composed itself from a catalog it had just scanned, so it resolves by
/// identity: no parse, no `is_glob` test, and no round trip through a string.
/// Without that split, a `--learn` match on a skill named `pdf[x]` came back
/// through `learn` as a pattern and installed `pdfx` instead, and a match on a
/// name containing `#` resolved to a different item or to no source at all.
#[derive(Clone, Copy)]
pub(crate) enum Selection<'a> {
    Ref(&'a str),
    Exact(&'a LearnTarget),
    /// Several exact targets installed as one closure, so a profile's members
    /// (PROF-35) or the `--learn` matches of a `meld` share one catalog scan,
    /// one plan, and one manifest write.
    ExactMany(&'a [LearnTarget]),
}

impl Selection<'_> {
    /// Whether the selection is qualified to the source `name`.
    pub(super) fn names_source(&self, name: &str) -> bool {
        match self {
            Selection::Ref(r) => parse_item_ref(r)
                .ok()
                .and_then(|r| r.source)
                .is_some_and(|s| source_matches(name, &s)),
            Selection::Exact(t) => t.source == name,
            Selection::ExactMany(ts) => ts.iter().any(|t| t.source == name),
        }
    }

    /// Whether the selection names its one item, rather than covering it with
    /// others.
    fn names_its_item(&self) -> bool {
        match self {
            Selection::Ref(r) => parse_item_ref(r).is_ok_and(|r| !is_glob(&r.name)),
            Selection::Exact(_) => true,
            Selection::ExactMany(_) => false,
        }
    }

    /// The selection as shown to the user: the `--json` `target` field and the
    /// text of any message naming it. Not re-parsed anywhere.
    pub(super) fn display(&self) -> String {
        match self {
            Selection::Ref(r) => (*r).to_string(),
            Selection::Exact(t) => t.display(),
            Selection::ExactMany(ts) => ts
                .iter()
                .map(LearnTarget::display)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }
}

/// The catalog index an exact selection resolves to: an identity match on
/// (source identity, effective key), with no parsing of either half.
///
/// spec: CLI-236 -- factored out of [`resolve_learn`] so the round trip a
/// `--learn` match makes (catalog -> [`LearnTarget`] -> catalog) is testable in
/// one place: it is exactly this step that used to re-parse a `<source>#<key>`
/// string and re-read a glob-metacharacter name as a pattern.
pub(super) fn exact_index(items: &[CatalogItem], target: &LearnTarget) -> Option<usize> {
    items
        .iter()
        .position(|c| c.source == target.source && c.key().as_str() == target.key)
}

#[cfg(test)]
mod tests;
