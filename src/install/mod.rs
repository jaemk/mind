//! Installing items into the store and linking them into `~/.claude`.
//!
//! Installs are transactional and preserve the previous version until the new
//! one is fully built and validated:
//!
//! 1. Build the new copy in a staging dir and expand its `{{ns:}}`/path-token
//!    references there, in every markdown file (NS-53). The likeliest failure
//!    (a bad reference) happens here, while the live install is untouched.
//! 2. Move any existing store copy (and, under force, a foreign link target)
//!    aside into the transaction's trash, then move staging into place and
//!    create the symlink. Each step is journaled first (`transaction.rs`).
//! 3. On any failure during the swap, undo the item's journaled steps. On
//!    success, the trash is emptied when the transaction commits; a crash in
//!    between is recovered by the next command (LIFE-59..63).
//!
//! Uninstall is driven by the per-item file registry recorded in the manifest
//! (`store` + `links`), so it removes exactly what was installed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::discovery::catalog::CatalogItem;
use crate::error::BadRefReason::NoMatch;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::InstalledItem;
use crate::namespace;
use crate::paths::{Paths, mkdir_p};

mod hooks;
mod links;
mod tree;

pub use hooks::*;
pub use links::*;
pub(crate) use tree::*;

/// Install (or upgrade in place) one catalog item, returning its manifest record.
///
/// `commit` is the source's current commit; `siblings` is every catalog item in
/// the same source (including `item` itself), used to validate `{{ns:}}` name
/// tokens and to resolve the `{{self}}` / `{{tools:}}` / `{{path:}}` path tokens
/// to store paths. The recorded hash is of the *source* content so drift
/// detection compares like with like. `accept_build` runs a build hook
/// non-interactively without prompting (HOOK-74); without it a non-TTY context
/// skips the build hook (HOOK-72). `hook_env` is the profile environment the
/// build hook runs with (HOOK-140).
pub fn install(
    paths: &Paths,
    item: &CatalogItem,
    commit: &str,
    siblings: &[CatalogItem],
    force: bool,
    accept_build: bool,
    hook_env: &crate::hook::HookEnv,
) -> Result<InstalledItem> {
    let kind = item.kind;
    let name = item.effective_name();
    ensure_safe_name(&name)?;

    // spec: HOME-6 HOME-7 -- the store copy, staging, and backup all live in
    // the item's source's mind home, so the swap is a rename within one tree.
    let store = paths.store_item_of(&item.source, kind, &name);
    let staging = paths.staging_path_of(&item.source, kind, &name);
    // spec: HOME-6 -- a link into any allowed home's store is mind's own, so
    // an item whose source moved homes replaces its old link.
    let store_roots = paths.store_roots();

    // 0. Resolve where this item will link, and refuse up front to overwrite any
    //    target that is not mind's own symlink (a user's file/dir/foreign link).
    //    This runs before staging, so a clobber aborts touching nothing. With
    //    `force`, the guard is skipped and step 3 overwrites the conflicting
    //    target (LIFE-41).
    let plan = plan_links(paths, item, &name)?;
    if !force {
        for (link, _) in &plan.targets {
            // spec: LOBE-6 -- a lobe that cannot even be read is skipped at
            // the link step below, not refused here.
            match ensure_unoccupied(&store_roots, link) {
                Err(e) if !e.is_unwritable() => return Err(e),
                _ => {}
            }
        }
    }

    // 1. Stage and validate the new copy. Live install is untouched until step 2.
    let hash = stage(paths, item, siblings, &staging)?;

    // 1b. Per-item build hook: build the item's tooling inside staging, before
    //     the swap, so a failed build is rolled back with staging and never
    //     touches the live install (HOOK-70..74). It is arbitrary code, so it is
    //     disclosed and prompted on a TTY; a non-TTY context skips it (the item
    //     installs unbuilt, HOOK-72); `accept_build` runs it unattended
    //     (HOOK-74).
    if let Some(build) = &item.build
        && let Err(e) = run_build_hook(item, build, &staging, commit, accept_build, hook_env)
    {
        let _ = remove_path(&staging);
        return Err(e);
    }

    // 2. Swap staging into the store. Every step from here is recorded in the
    //    transaction (LIFE-59): the prior store copy moves to the trash rather
    //    than being deleted, so any failure (or an interruption, on the next
    //    run) moves it back. Dropping `scope` unfinished rolls back exactly
    //    this install's steps (LIFE-4, LIFE-43).
    // spec: LIFE-61 -- record an extra-home source's lobe in the default
    // home's config before any link into it is journaled, so that recovery
    // trusts the lobe without reading the extra home's own files.
    if let Some(lobe) = &plan.source_lobe
        && plan.targets.iter().any(|(_, l)| l == lobe)
    {
        paths.record_known_lobe(&item.source, lobe)?;
    }
    let scope = crate::transaction::scope();
    let home = paths.home_of(&item.source);
    if let Some(parent) = store.parent() {
        mkdir_p(parent)?;
    }
    if std::fs::symlink_metadata(&store).is_ok() {
        crate::transaction::move_aside(&store, &home)?;
    }
    crate::transaction::move_path(&staging, &store)?;

    // 3. Link the store copy into every agent home (targets were checked free in
    //    step 0, or force was given). Dropping `scope` on a failure undoes the
    //    links made so far, restores any stashed target, and puts the prior
    //    store copy back.
    let links = link_store(&store, &home, &store_roots, plan.targets)?;

    // 4. Success. Inside a command transaction the trash (the prior store
    //    copy, stashed targets) is emptied when the manifest commits; with no
    //    command transaction, now.
    scope.done()?;

    Ok(InstalledItem {
        kind,
        name,
        bare_name: item.name.clone(),
        source: item.source.clone(),
        // spec: MKT-23
        plugin: item.plugin.clone(),
        commit: commit.to_string(),
        hash,
        store: paths.store_rel_of(&item.source, kind, &item.effective_name()),
        links: links
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        description: item.description.clone(),
        // spec: HOOK-110 -- filled in by the caller (`install_item` in
        // commands/) once the item's install hooks have actually run; this
        // function runs no hooks itself.
        install_hooks: Vec::new(),
        // spec: LNK-19 -- likewise filled in by the caller, which is where the
        // LNK-18 reconciliation decided what to drop; this function only ever
        // sees the already-reconciled item.
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        // spec: VER-60 -- stamped by the caller, which knows the source's pin.
        version: None,
        // spec: LOBE-5 -- the lobe the item belongs in, for `upgrade`.
        lobe: paths
            .effective_source_lobe(&item.source)?
            .map(|r| r.to_string_lossy().into_owned()),
    })
}

/// Defense-in-depth: verify the effective name is safe before using it to build
/// any filesystem paths (NS-28 / UnsafeName). The prefix validator
/// (`validate_prefix`) and catalog name check (`is_safe_item_name`) already
/// guard the inputs individually, but this belt-and-suspenders check ensures
/// that even an unexpected combination cannot yield a traversal name.
fn ensure_safe_name(name: &str) -> Result<()> {
    use std::path::Component;
    let safe = !name.is_empty()
        && !name.contains('\0')
        && Path::new(name).components().all(|c| {
            // `.` would make the store path the kind directory itself.
            !matches!(
                c,
                Component::RootDir
                    | Component::CurDir
                    | Component::ParentDir
                    | Component::Prefix(..)
            )
        });
    if safe {
        Ok(())
    } else {
        Err(MindError::UnsafeName {
            name: name.to_string(),
        })
    }
}

/// Where an item is going to link.
struct LinkPlan {
    /// Each link path with the lobe that holds it.
    targets: Vec<(PathBuf, PathBuf)>,
    /// The source's own `lobe`, if it has one.
    source_lobe: Option<PathBuf>,
}

fn plan_links(paths: &Paths, item: &CatalogItem, name: &str) -> Result<LinkPlan> {
    let kind = item.kind;
    // A tool with no explicit `link` is store-only: no link target, so no agent
    // home symlink (the harness does not discover it; items reach it by token).
    //
    // spec: NS-40 -- an agent's default link uses the bare harness name (the
    // frontmatter `name:` field, which is what the Claude harness resolves), NOT
    // the effective (possibly prefixed) name. The store path and manifest `name`
    // still use the effective name. An explicit `link_rel` from mind.toml wins.
    let link_name = if kind == ItemKind::Agent {
        item.agent_harness_name()
            .unwrap_or_else(|| item.name.clone())
    } else {
        name.to_string()
    };
    let link_rel = item
        .link_rel
        .clone()
        .or_else(|| paths.default_link_rel(kind, &link_name));
    // spec: LOBE-3 -- a source's own `lobe` takes the default lobe's place. It
    // is created on demand like the default lobe, so no reachability gate.
    let source_lobe = paths.source_lobe(&item.source)?;
    let mut targets = Vec::new();
    // Only link into lobes whose `kinds` admit this item's kind (HARN-2/HARN-3)
    // and whose parent directory exists (STO-56: the reachability gate). A lobe
    // that excludes the kind or whose parent is absent contributes no link and is
    // not an error, so the recorded manifest `links` reflect exactly the lobes
    // that were active at install time. A skipped unreachable lobe prints a
    // one-time note (HARN-16) naming both remedies, deduplicated per process so a
    // multi-item `learn`/`meld` does not repeat it for every item.
    // spec: STO-56
    // spec: HARN-16
    if let Some(rel) = &link_rel {
        for home in paths
            .agent_homes_for(&item.source)?
            .iter()
            .filter(|home| home.admits(kind))
        {
            if home.reachable() || source_lobe.as_ref() == Some(&home.path) {
                targets.push((home.path.join(rel), home.path.clone()));
            } else {
                note_unreachable_lobe_once(paths, &home.path);
            }
        }
    }
    Ok(LinkPlan {
        targets,
        source_lobe,
    })
}

/// Copy the item into `staging` and expand its references there. Returns the
/// hash of the source content.
// spec: PRG-4 -- the copy, hash, and expansion print nothing; the step ends
// before the build hook, which writes to the terminal.
fn stage(
    paths: &Paths,
    item: &CatalogItem,
    siblings: &[CatalogItem],
    staging: &Path,
) -> Result<String> {
    let _step = crate::progress::step(format!("installing {}", item.display_key()));
    remove_path(staging)?;
    if let Some(parent) = staging.parent() {
        mkdir_p(parent)?;
    }
    // spec: IGN-10 -- the copy and the hash below take the SAME ignore set, so
    // the store holds exactly what the recorded hash measures. Computed once
    // and shared rather than derived twice, so the two cannot fall out of step.
    let ignore = item.ignore_set()?;
    let staged = (|| {
        copy_recursive_ignoring(&item.path, staging, &ignore)?;
        // Record the source hash now, while the tree just copied is still
        // what is on disk and any failure still aborts before the swap.
        // Hashing it after the links are made left a window where a source
        // read error surfaced with the backup already dropped: the new copy
        // swapped in and linked but never recorded in the manifest.
        let hash = crate::hash::hash_path_ignoring(&item.path, &ignore)?;
        let store_root = paths.store_dir_of(&item.source);
        expand_references(staging, item, siblings, &store_root)?;
        Ok(hash)
    })();
    // A partial copy is not left behind in staging.
    if staged.is_err() {
        let _ = remove_path(staging);
    }
    staged
}

/// Link `store` at each target. mind's own old link is removed (recorded with
/// its target, so rollback recreates it); a pre-existing foreign target, there
/// only under force, moves to the trash, so rollback restores it (LIFE-43).
/// Returns every link the item records: one that already pointed at the store
/// copy is recorded but never touched, so a rollback leaves it, valid again once
/// the store is restored.
fn link_store(
    store: &Path,
    home: &Path,
    store_roots: &[PathBuf],
    targets: Vec<(PathBuf, PathBuf)>,
) -> Result<Vec<PathBuf>> {
    let mut links = Vec::new();
    for (link, lobe) in targets {
        // spec: LOBE-6 -- a link that already points at the store copy is
        // left as it is, so an in-place reinstall writes nothing in the lobe.
        if std::fs::read_link(&link).is_ok_and(|t| t == store) {
            links.push(link);
            continue;
        }
        let mut stashed = false;
        let replaced = (|| -> Result<()> {
            match std::fs::symlink_metadata(&link) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(MindError::io(&link, e)),
                Ok(meta) if meta.file_type().is_symlink() && links_into(&link, store_roots) => {
                    crate::transaction::remove_link(&link)?;
                }
                Ok(_) => {
                    crate::transaction::move_aside(&link, home)?;
                    stashed = true;
                }
            }
            crate::transaction::create_link(store, &link)
        })();
        match replaced {
            Ok(()) => links.push(link),
            // spec: LOBE-6 -- a lobe that cannot be written (a sandbox denying
            // it) is skipped with a note; the item installs without that link.
            Err(e) if e.is_unwritable() && !stashed => {
                note_unwritable_lobe_once(&lobe);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(links)
}

#[cfg(test)]
mod tests;
