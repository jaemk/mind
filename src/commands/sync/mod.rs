//! `mind sync`.

use std::collections::HashSet;
use std::io::Write;

use crate::discovery::mindfile::{AuthFailureAction, MindToml};
use crate::discovery::plugin_manifest;
use crate::error::{MindError, Result};
use crate::git;
use crate::kind::ItemKind;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::resolve::parse_item_ref;
use crate::sanitize::{strip_ansi, strip_ansi_lines};
use crate::source::{Registry, parse_spec_quiet};

use super::learn::install_provisioned_items;
use super::meld::{
    CuratedConfig, MeldRequest, MeldState, auth_failure_lines, clone_failure_lines,
    curated_config_for, label_plugin, marketplace_entry_spec, meld_recursive, nested_skip_reason,
    plugin_config, plugin_roots,
};
use super::pin::{
    BreakingMoveJson, PinRequest, pin_description, same_declared_pin, source_versions,
};
use super::profiles::MeldProfiles;
use super::refresh::refresh_sources;
use super::shared::{
    MutationResult, NOT_ALLOWED, SkippedEntry, SourceMeta, policy_admits, print_json, short,
};
use super::tracking::record_whole_sources;
use super::upgrade::{NewItems, SourceScope, UpgradeOpts, upgrade_pass};

mod fetch;
mod provision;
mod rewalk;
#[cfg(test)]
mod tests;

use fetch::*;
use provision::*;
use rewalk::*;

/// The settings every sync phase reads.
#[derive(Clone, Copy)]
struct SyncEnv<'a> {
    paths: &'a Paths,
    /// POL-3: the managed policy, loaded once (`None` = inert).
    policy: Option<&'a crate::policy::Policy>,
    /// CLI-19: auto-meld honors the user's SSH preference too.
    prefer_ssh: bool,
}

/// What the phases collect for the final report.
#[derive(Default)]
struct Tally {
    skipped: Vec<SkippedEntry>,
    /// spec: POL-34 -- provisioning failures are soft; collected so the
    /// per-source sync still runs and they are reported at the end.
    provision_failures: Vec<String>,
    /// spec: CLI-217 POL-58 -- keys installed by the auto_meld provisioning
    /// pass, reported in sync's own result object rather than by a `learn`
    /// document per item.
    provisioned_keys: Vec<String>,
}

/// `mind sync [--upgrade] [--accept-hooks[=EVENTS]]` — fetch every source and
/// refresh its recorded commit. With `--upgrade`, an `upgrade` pass runs after
/// the refresh (reporting pending upgrades and prompting before applying,
/// exactly like `mind upgrade`), so one command both fetches upstream and
/// applies pending upgrades. `accept` is forwarded to the `upgrade` pass so
/// hooks can run unattended in CI; it is unused when `--upgrade` is absent.
///
/// spec: LIFE-49 -- M1: `yes` is the same global `--yes` the CLI already
/// threads into `mind upgrade`/`mind forget`; it is forwarded to the
/// `--upgrade` pass's `upgrade_pass` call below instead of being hardcoded to
/// `false`, so `sync --upgrade --yes` (and, since B1/LIFE-45, `sync --upgrade
/// --json --yes`) actually skips the confirmation instead of silently
/// cancelling or refusing.
/// `mind sync` over ALL sources: the historical entry point, kept for callers
/// that never scope the sync (e.g. the TUI's sync action). Delegates to
/// [`sync_with_selector`] with no selector.
pub fn sync(
    paths: &Paths,
    then_upgrade: Option<NewItems>,
    yes: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    sync_with_selector(paths, None, then_upgrade, yes, accept)
}

/// Resolve a `[source]` filter (CLI-231) to the names of every melded source it
/// matches: exactly, by trailing suffix, or by glob. A filter that matches
/// nothing is a `SourceNotFound`, so a typo is reported rather than silently
/// selecting nothing. Shared by `sync <source>` and `upgrade --source` (CLI-244).
pub(super) fn select_sources(registry: &Registry, sel: &str) -> Result<Vec<String>> {
    let names: Vec<String> = registry
        .sources
        .iter()
        .filter(|s| crate::resolve::source_matches_glob(&s.name, sel))
        .map(|s| s.name.clone())
        .collect();
    if names.is_empty() {
        return Err(registry.not_found(sel));
    }
    Ok(names)
}

/// `mind sync [source]` — refresh melded source clones and catalogs. With a
/// `[source]` selector, only matching sources are fetched (CLI-231); with none,
/// every source is (CLI-50). `then_upgrade` is `--upgrade`, carrying its
/// `--skip-new` / `--ignore-new` mode (LIFE-55).
pub fn sync_with_selector(
    paths: &Paths,
    source_selector: Option<&str>,
    then_upgrade: Option<NewItems>,
    yes: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    let out = crate::render::ctx();
    // spec: CLI-231 -- a `[source]` selector narrows the sync to matching
    // sources; validate a glob selector up front so a malformed pattern reports
    // cleanly rather than silently matching nothing.
    if let Some(sel) = source_selector {
        crate::resolve::validate_source_selector(sel)?;
    }
    // POL-3: load the managed policy once (fail closed on Err; None = inert).
    let policy = paths.settings().policy()?;
    // CLI-19: auto-meld honors the user's SSH preference too.
    let prefer_ssh = paths.settings().config()?.ssh;
    // spec: LIFE-53 -- before the fetch, as `upgrade` does.
    record_whole_sources(paths, None)?;
    let mut registry = Registry::load(paths)?;
    let env = SyncEnv {
        paths,
        policy: policy.as_ref(),
        prefer_ssh,
    };
    let mut tally = Tally::default();

    // POL-32: provision the policy's auto-meld base set before syncing. Each entry
    // not already in the registry is melded at its declared pin; an entry already
    // present is left unchanged (idempotent). Reuses the meld path, so auto-meld
    // entries discover nested sources just like a user meld. Entries satisfy
    // allow/pinned by policy validation (POL-21/POL-31), so they pass the meld
    // enforcement above.
    //
    // spec: CLI-231 -- a targeted `sync <source>` fetches only the named
    // source(s); the whole-set operations (policy auto-meld provisioning here, and
    // the DSC-57 nested re-walk below) are skipped so a scoped sync stays scoped.
    if let Some(policy) = policy.as_ref().filter(|_| source_selector.is_none()) {
        provision_auto_meld(&env, policy, &mut registry, &mut tally)?;
    }

    // spec: POL-34 -- only treat an empty registry as a no-op when there are also
    // no provisioning failures to report; otherwise fall through so the failures
    // are collected and the command exits non-zero.
    if registry.sources.is_empty() && tally.provision_failures.is_empty() {
        if out.json {
            return print_json(&MutationResult::new("sync", "", "no-op"));
        }
        // spec: CLI-187
        println!("no sources melded; run `mind meld <owner/repo>` to add one");
        return Ok(());
    }
    // spec: CLI-231 -- resolve a `[source]` selector to the set of matching
    // source names. A selector that matches nothing (against a non-empty
    // registry) is a SourceNotFound, so a typo is reported rather than silently
    // syncing nothing. With no selector, every source is in scope (CLI-50).
    let selected: Option<Vec<String>> = source_selector
        .map(|sel| select_sources(&registry, sel))
        .transpose()?;
    let in_scope = |name: &str| {
        selected
            .as_ref()
            .is_none_or(|ns| ns.iter().any(|n| n == name))
    };

    let total = selected.as_ref().map_or(registry.sources.len(), Vec::len);
    let fetched = fetch_sources(&env, &mut registry, &in_scope)?;
    tally.skipped.extend(fetched.skipped);
    // spec: VER-91
    let version_rows = source_versions(&registry, &in_scope);

    // DSC-57: re-walk each registered source's refreshed `[discover].sources` and
    // meld any newly-listed nested source not already registered. Register-only
    // (the DSC-54 default; nested items are not installed) and cycle-safe by the
    // DSC-38 guards. Only adds; a nested source dropped upstream stays registered.
    //
    // spec: CLI-231 -- skipped for a targeted `sync <source>`: discovering and
    // melding new nested sources is a whole-set operation, not part of fetching
    // one named source.
    if source_selector.is_none() {
        rewalk_nested(&env, &mut registry, &mut tally.skipped)?;
    }

    // spec: POL-34 -- combine per-source and provisioning failures so either
    // kind causes a non-zero exit. total includes the failed provisioning entries
    // (they are not in registry.sources because they never landed).
    let total_failed = fetched.failures.len() + tally.provision_failures.len();
    if total_failed > 0 {
        return Err(MindError::SyncFailed {
            failed: total_failed,
            total: total + tally.provision_failures.len(),
        });
    }
    let mut upgraded: Vec<String> = Vec::new();
    let mut pruned: Vec<String> = Vec::new();
    let mut version_rows = version_rows;
    let mut breaking_moves: Vec<BreakingMoveJson> = Vec::new();
    if let Some(new_items) = then_upgrade {
        // spec: HOOK-11, HOOK-23 - sync already done above; run the pass with
        // no_sync to avoid a redundant fetch.
        // spec: CLI-217 -- `upgrade_pass` (not the `upgrade` verb) so the
        // pass does not emit its own document: the caller
        // invoked `sync`, and what the pass applied is folded into sync's one
        // object below.
        // spec: CLI-232 -- H2 fix: thread `selected` (the `[source]` selector
        // already resolved above) through as the upgrade pass's source scope,
        // so `sync <source> --upgrade` upgrades (and re-runs install hooks
        // for, HOOK-11) only the named source(s), not every installed item
        // from every melded source.
        // spec: CLI-235 -- also thread the raw `source_selector` TEXT (not
        // just the names it resolved to) so the multi-source disclosure can
        // echo the filter that did the matching (M19).
        let pass = upgrade_pass(
            paths,
            UpgradeOpts {
                no_sync: true,
                sources: selected.as_deref().map_or(SourceScope::All, |names| {
                    SourceScope::Names(names, source_selector)
                }),
                // spec: LIFE-55
                new_items,
                ..UpgradeOpts::new(yes, accept)
            },
        )?;
        if let Some(result) = pass {
            upgraded = result.installed;
            // spec: LIFE-58
            pruned = result.removed;
            // spec: VER-91 -- the pass may have settled a breaking release, so
            // its release state is the current one, and its breaking moves are
            // this run's.
            version_rows = result.sources;
            breaking_moves = result.breaking;
            for entry in result.skipped {
                if !tally.skipped.contains(&entry) {
                    tally.skipped.push(entry);
                }
            }
        }
    }
    // spec: CLI-217 -- emitted AFTER the `--upgrade` pass, not before it. The
    // invoked verb is `sync`, so sync's object is the one the caller is
    // answered with; printed first, the pass's own object came last on stdout
    // (two documents, which no single-value JSON parse accepts), and a failing
    // pass left sync's result on stdout ahead of the CLI-181 error envelope.
    if out.json {
        let mut result = MutationResult::new("sync", "", "synced");
        result.count = Some(fetched.synced);
        result.skipped = tally.skipped;
        // Everything this run installed or re-installed: the POL-58 auto_meld
        // provisioning pass, then the `--upgrade` pass.
        //
        // spec: DSC-95 -- `provisioned_keys` rides off `learn_collecting`'s
        // raw (unsanitized) keys (via `install_provisioned_items`); sanitize
        // before assigning to the `--json` field. `upgraded` is already
        // sanitized (`upgrade_pass` pushes `display_key()`).
        result.installed = tally
            .provisioned_keys
            .iter()
            .map(|k| strip_ansi(k))
            .collect();
        result.installed.extend(upgraded);
        result.removed = pruned;
        result.sources = version_rows;
        result.breaking = breaking_moves;
        print_json(&result)?;
    }
    Ok(())
}

/// Sync sources relevant to the upgrade scope. Per-source failures are reported
/// and skipped (CLI-54 resilience); the upgrade pass uses whatever was refreshed.
/// `item_ref` limits the fetch to sources with a matching installed item, and
/// `names` to an explicit set (`upgrade --source`, CLI-244; curate.rs's CUR-2
/// refresh, which scopes the pre-plan fetch to curators and curated sources).
/// Both filters must agree a source is in scope; `None` for either one imposes
/// no restriction from it.
// spec: CLI-169
pub(crate) fn sync_sources_for_upgrade_scoped(
    paths: &Paths,
    registry: &mut Registry,
    item_ref: Option<&str>,
    names: Option<&HashSet<String>>,
    out: &crate::render::OutputCtx,
) -> Result<()> {
    // Determine which source names are in scope. With no filter, all sources sync.
    let in_scope: Option<HashSet<String>> =
        item_ref.and_then(|r| parse_item_ref(r).ok()).map(|f| {
            Manifest::load(paths)
                .map(|m| {
                    m.items
                        .values()
                        .filter(|it| crate::resolve::installed_matches_glob(it, &f))
                        .map(|it| it.source.clone())
                        .collect()
                })
                .unwrap_or_default()
        });

    // POL-12: a source a locked policy no longer allows is not updated.
    let policy = paths.settings().policy()?;
    let should_sync = |source: &crate::source::Source| {
        in_scope.as_ref().is_none_or(|s| s.contains(&source.name))
            && names.is_none_or(|s| s.contains(&source.name))
            && policy_admits(policy.as_ref(), source)
    };

    // spec: CLI-248 -- the fetches run in parallel; results apply in order.
    let to_sync: Vec<&crate::source::Source> =
        registry.sources.iter().filter(|s| should_sync(s)).collect();
    let mut results = refresh_sources(paths, &to_sync).into_iter();
    for source in &mut registry.sources {
        if !should_sync(source) {
            continue;
        }
        let Some(refreshed) = results.next() else {
            break;
        };
        match refreshed {
            Ok((new_commit, pin)) => {
                source.pin = pin;
                source.commit = Some(new_commit);
                // spec: DSC-94 MKT-6 -- as `sync` does. A `mind.toml` that no
                // longer parses fails the upgrade's own scan of the source.
                if let Ok(meta) = SourceMeta::read(source, &source.clone_dir(paths)) {
                    meta.apply(source);
                }
            }
            Err(e) => {
                // spec: CLI-279
                eprintln!(
                    "{} could not sync {}: {}\n  upgrading from the last synced copy",
                    out.warn(),
                    strip_ansi(&source.name),
                    strip_ansi_lines(e.to_string().trim_end())
                );
            }
        }
    }
    // Persist whatever was refreshed before the upgrade pass reads the registry.
    registry.save(paths)?;
    Ok(())
}
