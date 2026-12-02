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

    // Defense-in-depth: verify the effective name is safe before using it to
    // build any filesystem paths (NS-28 / UnsafeName). The prefix validator
    // (`validate_prefix`) and catalog name check (`is_safe_item_name`) already
    // guard the inputs individually, but this belt-and-suspenders check ensures
    // that even an unexpected combination cannot yield a traversal name.
    {
        use std::path::Component;
        let effective_safe = !name.is_empty()
            && !name.contains('\0')
            && std::path::Path::new(&name).components().all(|c| {
                !matches!(
                    c,
                    Component::RootDir | Component::ParentDir | Component::Prefix(..)
                )
            });
        if !effective_safe {
            return Err(MindError::UnsafeName { name: name.clone() });
        }
    }

    // spec: HOME-6 HOME-7 -- the store copy, staging, and backup all live in
    // the item's source's mind home, so the swap is a rename within one tree.
    let store = paths.store_item_of(&item.source, kind, &name);
    let staging = paths.staging_path_of(&item.source, kind, &name);

    // 0. Resolve where this item will link, and refuse up front to overwrite any
    //    target that is not mind's own symlink (a user's file/dir/foreign link).
    //    This runs before staging, so a clobber aborts touching nothing. With
    //    `force`, the guard is skipped and step 3 overwrites the conflicting
    //    target (LIFE-41).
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
        name.clone()
    };
    let link_rel = item
        .link_rel
        .clone()
        .or_else(|| paths.default_link_rel(kind, &link_name));
    let store_root = paths.store_dir_of(&item.source);
    // spec: HOME-6 -- a link into any allowed home's store is mind's own, so
    // an item whose source moved homes replaces its old link.
    let store_roots = paths.store_roots();
    // Only link into lobes whose `kinds` admit this item's kind (HARN-2/HARN-3)
    // and whose parent directory exists (STO-56: the reachability gate). A lobe
    // that excludes the kind or whose parent is absent contributes no link and is
    // not an error, so the recorded manifest `links` reflect exactly the lobes
    // that were active at install time. A skipped unreachable lobe prints a
    // one-time note (HARN-16) naming both remedies, deduplicated per process so a
    // multi-item `learn`/`meld` does not repeat it for every item.
    // spec: STO-56
    // spec: HARN-16
    // spec: LOBE-3 -- a source's own `lobe` takes the default lobe's place. It
    // is created on demand like the default lobe, so no reachability gate.
    let source_lobe = paths.source_lobe(&item.source)?;
    let mut planned_lobes: Vec<std::path::PathBuf> = Vec::new();
    let planned_links: Vec<std::path::PathBuf> = match &link_rel {
        Some(rel) => {
            let mut planned = Vec::new();
            for home in paths
                .agent_homes_for(&item.source)?
                .iter()
                .filter(|home| home.admits(kind))
            {
                if home.reachable() || source_lobe.as_ref() == Some(&home.path) {
                    planned.push(home.path.join(rel));
                    planned_lobes.push(home.path.clone());
                } else {
                    note_unreachable_lobe_once(&home.path);
                }
            }
            planned
        }
        None => Vec::new(),
    };
    if !force {
        for link in &planned_links {
            // spec: LOBE-6 -- a lobe that cannot even be read is skipped at
            // the link step below, not refused here.
            match ensure_unoccupied(&store_roots, link) {
                Err(e) if !e.is_unwritable() => return Err(e),
                _ => {}
            }
        }
    }

    // 1. Stage and validate the new copy. Live install is untouched until step 2.
    // spec: PRG-4 -- the copy, hash, and expansion print nothing; the step
    // ends before the build hook, which writes to the terminal.
    let staging_step = crate::progress::step(format!("installing {}", item.display_key()));
    remove_path(&staging)?;
    if let Some(parent) = staging.parent() {
        mkdir_p(parent)?;
    }
    // spec: IGN-10 -- the copy and the hash below take the SAME ignore set, so
    // the store holds exactly what the recorded hash measures. Computed once
    // and shared rather than derived twice, so the two cannot fall out of step.
    let ignore = item.ignore_set()?;
    copy_recursive_ignoring(&item.path, &staging, &ignore)?;
    // Record the source hash now, while the tree just copied is still what is
    // on disk and any failure still aborts before the step-2 swap. Hashing it
    // after step 4 (as the InstalledItem literal used to) left a window where a
    // source read error surfaced with the backup already dropped: the new copy
    // swapped in and linked but never recorded in the manifest.
    let hash = crate::hash::hash_path_ignoring(&item.path, &ignore)?;
    if let Err(e) = expand_references(&staging, item, siblings, &store_root) {
        let _ = remove_path(&staging);
        return Err(e);
    }
    drop(staging_step);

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
    if let Some(lobe) = &source_lobe
        && planned_lobes.contains(lobe)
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
    //    step 0, or force was given). mind's own old link is removed (recorded
    //    with its target, so rollback recreates it); under force a pre-existing
    //    foreign target moves to the trash, so rollback restores it (LIFE-43).
    // `links` is every link the item records. A link that already pointed at
    // the store copy is recorded but never touched, so a rollback leaves it,
    // valid again once the store is restored.
    let mut links: Vec<std::path::PathBuf> = Vec::new();
    for (i, link) in planned_links.into_iter().enumerate() {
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
                Ok(meta) if meta.file_type().is_symlink() && links_into(&link, &store_roots) => {
                    crate::transaction::remove_link(&link)?;
                }
                Ok(_) => {
                    crate::transaction::move_aside(&link, &home)?;
                    stashed = true;
                }
            }
            crate::transaction::create_link(&store, &link)
        })();
        match replaced {
            Ok(()) => links.push(link),
            // spec: LOBE-6 -- a lobe that cannot be written (a sandbox denying
            // it) is skipped with a note; the item installs without that link.
            Err(e) if e.is_unwritable() && !stashed => {
                note_unwritable_lobe_once(&planned_lobes[i]);
            }
            // Dropping `scope` undoes the links made so far, restores any
            // stashed target, and puts the prior store copy back.
            Err(e) => return Err(e),
        }
    }

    // 4. Success. Inside a command transaction the trash (the prior store
    //    copy, stashed targets) is emptied when the manifest commits; with no
    //    command transaction, now.
    scope.done()?;

    Ok(InstalledItem {
        kind,
        name,
        bare_name: item.name.clone(),
        source: item.source.clone(),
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

/// Remove an installed item using its recorded file registry (absolute link
/// paths across every agent home, then the store copy).
///
/// Before removing any path, each one is verified to be lexically under the
/// expected root (store root for the store copy; a configured lobe for links).
/// Paths that contain `..` components or fail the `starts_with` check are
/// skipped with a warning rather than removed (LIFE-44).
pub fn uninstall(paths: &Paths, item: &InstalledItem) -> Result<()> {
    // spec: HOME-7 -- the store root of the allowed home the copy was
    // installed in.
    let store_root = paths.store_root_of_item(&item.store);
    let roots = link_roots(paths, item)?;

    // spec: LIFE-59 -- each removal is recorded in the transaction: a link is
    // removed with its target noted, a store copy (or a non-link entry) moves
    // to the trash, so an interruption or a later failure in the same command
    // puts the item back whole.
    let scope = crate::transaction::scope();
    let home = paths.home_of_item_store(&item.store);
    for link in &item.links {
        let p = Path::new(link);
        if !link_removable(paths, p, &roots) {
            continue;
        }
        // spec: LOBE-6 -- a link in a lobe that cannot be written is left in
        // place with a note rather than failing the removal.
        match remove_recorded(paths, p, &home) {
            Err(e) if e.is_unwritable() => {
                note_unwritable_lobe_once(p.parent().unwrap_or(p));
            }
            other => other?,
        }
    }
    let store_path = paths.mind_home.join(&item.store);
    if !is_confined_under(&store_path, &store_root) {
        // spec: DSC-95
        eprintln!(
            "mind: warning: skipping removal of '{}' -- path is outside the mind store root",
            crate::sanitize::display_path(&store_path)
        );
        return scope.done();
    }
    remove_recorded(paths, &store_path, &home)?;
    scope.done()
}

/// Remove `path` inside the transaction (LIFE-59): mind's own symlink into a
/// store is removed with its target recorded; anything else (a file, a
/// directory, a symlink pointing elsewhere) moves to the trash in `home`. A
/// missing path is already gone. An entry on another filesystem than `home`
/// cannot move to its trash, so it is removed outright, as before
/// transactions.
fn remove_recorded(paths: &Paths, path: &Path, home: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(MindError::io(path, e)),
        Ok(_) if is_store_link(paths, path) => crate::transaction::remove_link(path),
        Ok(_) => match crate::transaction::move_aside(path, home) {
            Err(MindError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::CrossesDevices =>
            {
                remove_path(path)
            }
            other => other,
        },
    }
}

/// The canonicalized lobe roots `item`'s recorded links are confined to
/// (LIFE-44): every configured lobe, the source's own lobe (LOBE-3), and the
/// lobe the item recorded. Lobe paths may be stored relative to the cwd at
/// config-load time while the manifest records absolute link paths;
/// canonicalizing aligns the two.
fn link_roots(paths: &Paths, item: &InstalledItem) -> Result<Vec<PathBuf>> {
    let mut agent_homes = paths.agent_homes()?;
    if let Ok(Some(root)) = paths.source_lobe(&item.source) {
        agent_homes.push(crate::paths::Lobe::all_kinds(root));
    }
    if let Some(recorded) = &item.lobe {
        agent_homes.push(crate::paths::Lobe::all_kinds(PathBuf::from(recorded)));
    }
    Ok(agent_homes
        .iter()
        .map(|h| h.path.canonicalize().unwrap_or_else(|_| h.path.clone()))
        .collect())
}

/// Whether the recorded link `p` may be removed (LIFE-44); warns when not.
/// Under one of `roots`, it may. Outside them (a lobe removed from config
/// after install leaves mind's own links behind), only an absolute path with
/// no `..` that is absent or still a symlink into a store: anything else there
/// is not mind's to delete, whatever the manifest records.
fn link_removable(paths: &Paths, p: &Path, roots: &[PathBuf]) -> bool {
    let root_refs: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
    if is_confined_under_any(&canonicalize_link_parent(p), &root_refs)
        || (p.is_absolute()
            && !p.components().any(|c| c == std::path::Component::ParentDir)
            && (!path_present(p) || is_store_link(paths, p)))
    {
        return true;
    }
    // spec: DSC-95 -- `p` is built from the manifest-recorded link path, which
    // for an item installed by a pre-DSC-96 binary can carry an unsanitized
    // name; route it through `display_path` like every other source-derived
    // path print site.
    eprintln!(
        "mind: warning: skipping removal of '{}' -- path is outside all configured agent homes",
        crate::sanitize::display_path(p)
    );
    false
}

/// Remove `item`'s recorded link `link` as one journaled step, confined like
/// [`uninstall`]'s (LIFE-44). A path that fails the check is left in place
/// with a warning, and is not an error.
pub fn remove_recorded_link(paths: &Paths, item: &InstalledItem, link: &Path) -> Result<()> {
    if !link_removable(paths, link, &link_roots(paths, item)?) {
        return Ok(());
    }
    remove_journaled(paths, link, &paths.home_of_item_store(&item.store))
}

/// Whether `path` is a symlink whose target is under some allowed home's store.
fn is_store_link(paths: &Paths, path: &Path) -> bool {
    std::fs::read_link(path).is_ok_and(|t| {
        let t = crate::paths::normalize_home(&t);
        paths.all_homes().iter().any(|h| {
            crate::transaction::lexically_contained(
                &t,
                &crate::paths::normalize_home(h).join("store"),
            )
        })
    })
}

/// Whether anything (a dangling symlink included) is at `path`.
fn path_present(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Remove `path` as one journaled step ([`remove_recorded`], LIFE-59), so a
/// failure or an interruption before the manifest commits puts it back.
pub fn remove_journaled(paths: &Paths, path: &Path, home: &Path) -> Result<()> {
    let scope = crate::transaction::scope();
    remove_recorded(paths, path, home)?;
    scope.done()
}

/// After a re-install of `old` as `new` (same item), remove the old store copy
/// when the new one went elsewhere: the item's source moved to another mind
/// home (HOME-8). A path outside the old copy's store root is left alone
/// (LIFE-44). The removal is journaled (LIFE-59).
// spec: HOME-8 LIFE-59
pub fn remove_moved_store(paths: &Paths, old: &InstalledItem, new: &InstalledItem) -> Result<()> {
    let old_path = paths.mind_home.join(&old.store);
    if old_path == paths.mind_home.join(&new.store) {
        return Ok(());
    }
    if !is_confined_under(&old_path, &paths.store_root_of_item(&old.store)) {
        return Ok(());
    }
    remove_journaled(paths, &old_path, &paths.home_of_item_store(&old.store))
}

/// Canonicalize `link`'s PARENT directory and rejoin the file name, rather
/// than canonicalizing `link` itself, for the LIFE-44 confinement check.
///
/// `link` names a symlink into the store; canonicalizing straight through it
/// (a plain `link.canonicalize()`) follows the symlink to its target (the
/// store), which is never under an agent home, so `is_confined_under_any`
/// would be permanently unreachable for any link that still existed on disk.
/// Canonicalizing the parent resolves any indirection in the directory prefix
/// (e.g. a lobe path recorded relative to another cwd) while leaving the
/// final, possibly-symlinked component untouched, so the comparison lands on
/// the lobe location instead of the store target. If the link no longer
/// exists (or has no parent/file-name component), falls back to the raw path
/// unchanged.
fn canonicalize_link_parent(link: &Path) -> PathBuf {
    link.parent()
        .zip(link.file_name())
        .map(|(parent, name)| {
            parent
                .canonicalize()
                .unwrap_or_else(|_| parent.to_path_buf())
                .join(name)
        })
        .unwrap_or_else(|| link.to_path_buf())
}

/// True when `path` is lexically under `root`: `Path::starts_with(root)` is
/// true AND the path contains no `..` components (which could defeat the
/// component-by-component check on some edge cases where canonicalization has
/// not been performed). (LIFE-44)
pub(crate) fn is_confined_under(path: &Path, root: &Path) -> bool {
    use std::path::Component;
    if path.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    path.starts_with(root)
}

/// True when `path` is confined under at least one of `roots`. (LIFE-44)
fn is_confined_under_any(path: &Path, roots: &[&Path]) -> bool {
    roots.iter().any(|root| is_confined_under(path, root))
}

/// Recreate any missing links for an installed item, pointing at its existing
/// store copy. Returns the number of links repaired. Used by `introspect --fix`.
/// If the store copy itself is gone there is nothing to link to, so it repairs
/// nothing (that is drift for `upgrade`/`learn` to resolve, not a re-link).
///
/// Links belonging to an unreachable lobe (STO-56: the lobe's parent directory
/// no longer exists) are skipped: a vanished project should not be recreated.
pub fn relink(paths: &Paths, item: &InstalledItem) -> Result<usize> {
    let store = paths.mind_home.join(&item.store);
    if !store.exists() {
        return Ok(0);
    }
    // spec: STO-56 -- skip links whose lobe parent is gone.
    let agent_homes = paths.agent_homes()?;
    let mut fixed = 0;
    for link_str in &item.links {
        let link = Path::new(link_str);
        // Determine if this link belongs to a reachable lobe. If it is not under
        // any configured lobe path, assume reachable (fallback preserves behavior).
        let reachable = agent_homes
            .iter()
            .find(|lobe| link.starts_with(&lobe.path))
            .is_none_or(|lobe| lobe.reachable());
        if !reachable {
            continue;
        }
        if std::fs::symlink_metadata(link).is_err() {
            match ensure_link(&store, link) {
                Ok(()) => fixed += 1,
                // spec: LOBE-6 -- left missing (and reported so) with a note.
                Err(e) if e.is_unwritable() => {
                    note_unwritable_lobe_once(link.parent().unwrap_or(link));
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(fixed)
}

/// Link an already-installed item into one or more new lobes (HARN-7/HARN-8).
/// Recovers `link_rel` from the item's existing links by stripping known lobe
/// prefixes; falls back to `paths.default_link_rel`. Returns the paths
/// successfully created and (path, error) pairs for failures.
/// Does NOT update the manifest — the caller records created paths into item.links.
///
/// spec: HARN-17 -- unless `force` is set, each target is guarded by the same
/// `ensure_unoccupied` check the install path uses (LIFE-41): a pre-existing
/// foreign file or directory is never clobbered. A blocked target is reported
/// via the ordinary `LinkOccupied` failure (naming the `--force` remedy) in the
/// returned `failed` list, exactly like any other link failure.
pub fn link_into_new_lobes(
    paths: &Paths,
    item: &InstalledItem,
    new_lobes: &[crate::paths::Lobe],
    force: bool,
) -> (
    Vec<std::path::PathBuf>,
    Vec<(std::path::PathBuf, MindError)>,
) {
    let mut created = Vec::new();
    let mut failed = Vec::new();

    // spec: LOBE-3 -- strip the source's own lobe as well as the configured ones.
    let agent_homes = paths.agent_homes_for(&item.source).unwrap_or_default();
    let link_rel = item.links.iter().find_map(|link_str| {
        let link = Path::new(link_str);
        agent_homes
            .iter()
            .find_map(|lobe| link.strip_prefix(&lobe.path).ok())
            .map(|rel| rel.to_string_lossy().into_owned())
    });
    let link_rel = match link_rel.or_else(|| paths.default_link_rel(item.kind, &item.name)) {
        Some(rel) => rel,
        None => return (created, failed),
    };

    let store = paths.mind_home.join(&item.store);
    let store_roots = paths.store_roots();
    for lobe in new_lobes {
        if !lobe.admits(item.kind) {
            continue;
        }
        let expected = lobe.path.join(&link_rel);
        let expected_str = expected.to_string_lossy().into_owned();
        if item.links.iter().any(|l| l == &expected_str) {
            continue;
        }
        if !force && let Err(e) = ensure_unoccupied(&store_roots, &expected) {
            failed.push((expected, e));
            continue;
        }
        match ensure_link(&store, &expected) {
            Ok(()) => created.push(expected),
            Err(e) => failed.push((expected, e)),
        }
    }
    (created, failed)
}

/// Lobe paths already reported unreachable this process (HARN-16), so the note
/// is printed once per lobe rather than once per skipped item.
static WARNED_UNREACHABLE_LOBES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// Print a one-time (per-process) note when a configured lobe is skipped at
/// install time because its parent directory does not exist (STO-56/HARN-16).
/// Names both remedies: create the missing directory (making the lobe
/// reachable), or drop the lobe from config with `mind config lobes remove
/// <path>`. Deduplicated by lobe path so a multi-item `learn`/`meld` prints it
/// once, not once per affected item.
fn note_unreachable_lobe_once(path: &Path) {
    let seen = WARNED_UNREACHABLE_LOBES.get_or_init(|| Mutex::new(HashSet::new()));
    let mut seen = seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if seen.insert(path.to_path_buf()) {
        // spec: CLI-217 -- this runs on the ordinary `learn`/`meld` install path,
        // ahead of the verb's `print_json`, so it must not be a bare `println!`.
        // spec: CLI-225 -- the lobe path comes from user config (`~/.mind/config.toml`),
        // not restricted against shell metacharacters, and lands in a pasteable
        // `mind config lobes remove <path>` remedy, so it is shell-quoted first.
        let quoted_path = crate::sanitize::shell_quote(&path.display().to_string());
        crate::render::note(format!(
            "note: lobe '{}' is unreachable (its parent directory does not exist); \
             create the missing directory, or run `mind config lobes remove {quoted_path}` to drop it",
            path.display()
        ));
    }
}

/// Lobe paths already reported unwritable this process (LOBE-6).
static WARNED_UNWRITABLE_LOBES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// Print a one-time (per-process) note when a lobe is skipped because it
/// cannot be written (LOBE-6), e.g. a sandbox denying writes to `~/.claude`.
pub(crate) fn note_unwritable_lobe_once(path: &Path) {
    let seen = WARNED_UNWRITABLE_LOBES.get_or_init(|| Mutex::new(HashSet::new()));
    let mut seen = seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if seen.insert(path.to_path_buf()) {
        // spec: CLI-217 -- a note, not a bare `println!`, ahead of `--json`.
        crate::render::note(format!(
            "note: '{}' cannot be written; skipped its links there. Run the command again where it can be written to update them",
            crate::sanitize::display_path(path)
        ));
    }
}

/// True when the symlink at `link` points into one of `store_roots`.
fn links_into(link: &Path, store_roots: &[PathBuf]) -> bool {
    std::fs::read_link(link).is_ok_and(|t| store_roots.iter().any(|r| t.starts_with(r)))
}

/// Refuse to install over a link target that mind does not own. A target is
/// "ours" only if it is a symlink pointing into a store root; a regular file,
/// a directory, or a symlink elsewhere is the user's and is left untouched
/// (`LinkOccupied`). A missing target is free.
fn ensure_unoccupied(store_roots: &[PathBuf], link: &Path) -> Result<()> {
    match std::fs::symlink_metadata(link) {
        Ok(meta) => {
            let ours = meta.file_type().is_symlink() && links_into(link, store_roots);
            if ours {
                Ok(())
            } else {
                Err(MindError::LinkOccupied {
                    path: link.display().to_string(),
                })
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(MindError::io(link, e)),
    }
}

/// Create (or refresh) a symlink at `link` pointing to `store`.
pub(crate) fn ensure_link(store: &Path, link: &Path) -> Result<()> {
    if let Some(parent) = link.parent() {
        mkdir_p(parent)?;
    }
    remove_path(link)?;
    symlink(store, link)
}

/// Rewrite reference tokens in every file under the staged copy that expands
/// them (`namespace::item_expands_tokens`, NS-53/NS-57/WF-25: a markdown file,
/// a workflow's own `.js`, or a file the item lists in `expand:`; a token
/// anywhere else is left literal): the `{{ns:name}}` name tokens, then the
/// `{{self}}` / `{{tools:name}}` / `{{path:ref}}` path tokens. Both resolve
/// against `siblings` (every item in the same source) and a bad reference in
/// either pass aborts the staged install.
/// An `expand:`-listed file renders path tokens absolute rather than in the
/// TOOL-16 `~` form (TOOL-20); the other two keep `~`.
/// Also validates the `requires` frontmatter entries (DEP-6): each must resolve
/// to exactly one sibling (not source-qualified, not ambiguous, not missing);
/// and each `expand:` entry must be a safe relative path naming a shipped file.
fn expand_references(
    root: &Path,
    item: &CatalogItem,
    siblings: &[CatalogItem],
    store_root: &Path,
) -> Result<()> {
    let names: std::collections::HashSet<String> =
        siblings.iter().map(|s| s.name.clone()).collect();
    // spec: NS-42 -- agent referents expand bare even under a prefix. Compute the
    // set of agent bare names that are NOT also a non-agent sibling name (the
    // cross-kind shadow rule: if a name is both an agent and a skill/rule/tool, it
    // is NOT bare -- it keeps the prefix).
    let bare_names =
        namespace::bare_agent_names(siblings.iter().map(|s| (s.kind, s.name.as_str())));
    let path_siblings: Vec<namespace::PathSibling> =
        siblings.iter().map(CatalogItem::as_path_sibling).collect();
    // TOOL-16: render store paths with a leading `~` when the store is under
    // home, so a token expands to a value a Claude permission glob can match.
    let home = crate::settings::Env.home_dir();
    let ctx = namespace::PathCtx {
        store_root,
        home: home.as_deref(),
        prefix: &item.prefix,
        self_kind: item.kind,
        self_name: &item.name,
        siblings: &path_siblings,
    };
    // NS-57/TOOL-20: an `expand:`-listed non-markdown file renders path tokens
    // as an absolute store path (home = None), since it is program input read by
    // something that does not expand a leading `~` the way TOOL-16's markdown
    // form assumes.
    let ctx_abs = namespace::PathCtx { home: None, ..ctx };

    // DEP-6: validate every `requires` entry before touching any file. A bad
    // entry here aborts the staged install (the live copy is still untouched).
    // spec: DSC-95 -- `MindError::BadReference`'s `#[error(...)]` Display
    // interpolates `item`, `referent`, and `in_source` verbatim, with no
    // sanitizing step of its own, so every field handed to it here is
    // sanitized at construction. `item.key()` was already validated by
    // `is_safe_item_name` (DSC-96), so `.display()` there is defense-in-depth
    // only; `referent` and `in_source` are NOT pre-validated (an `{{ns:}}`
    // token's inner text, or a `requires`/`expand` entry, or a source name
    // read from an arbitrary directory), so each is run through
    // `sanitize::strip_ansi` at its call site, BEFORE it is composed into a
    // larger wrapper string (sanitize.rs's doc: compose-then-sanitize lets one
    // field's dangling escape eat its neighbors).
    let bad_ref = |referent: String, reason: crate::error::BadRefReason| MindError::BadReference {
        item: item.key().display(),
        referent,
        reason,
        in_source: crate::sanitize::strip_ansi(&item.source),
    };
    // A `requires` entry that fails to resolve names the specific cause (DEP-7),
    // mirroring what `review` reports, so the install-time error is not the blunt
    // "does not match any item" for a ref that in fact crosses sources, is
    // malformed, or is merely ambiguous.
    let bad_requires = |entry: &str, reason| {
        // spec: DSC-95 -- sanitize the raw mind.toml `requires` entry before
        // composing it into the `"requires: {entry}"` wrapper.
        let entry = crate::sanitize::strip_ansi(entry);
        bad_ref(format!("requires: {entry}"), reason)
    };
    for entry in &item.requires {
        // spec: DEP-6 DEP-7
        use crate::error::BadRefReason::{AmbiguousKind, CrossSource, InvalidRef};
        let r =
            crate::resolve::parse_item_ref(entry).map_err(|_| bad_requires(entry, InvalidRef))?;
        // Source-qualified entries cross sources, which is forbidden (DEP-5).
        if r.source.is_some() {
            return Err(bad_requires(entry, CrossSource));
        }
        // Resolve against siblings by bare name, narrowing by kind (DEP-5).
        let matches: Vec<&CatalogItem> = siblings
            .iter()
            .filter(|s| s.name == r.name && r.kind.is_none_or(|k| s.kind == k))
            .collect();
        if matches.is_empty() {
            // A genuine typo/unknown item (DEP-6).
            return Err(bad_requires(entry, NoMatch));
        }
        if matches.len() > 1 && r.kind.is_none() {
            // A bare name matching several kinds without a qualifier (DEP-6).
            return Err(bad_requires(entry, AmbiguousKind));
        }
    }

    // NS-57: validate every `expand:` entry before staging touches a file. Each
    // must be a safe relative path (no absolute, no `..`) naming a file the item
    // ships; a bad entry aborts the staged install as a BadReference, the same
    // transactional pre-swap failure a bad `requires` or `{{ns:}}` raises, so a
    // typo is caught loudly rather than left as an un-expanded literal.
    // spec: DSC-95 -- sanitize the raw mind.toml `expand` entry before
    // composing it into the `"expand: {entry}"` wrapper (same rationale as
    // `bad_requires` above).
    let bad_expand = |entry: &str, reason| {
        let entry = crate::sanitize::strip_ansi(entry);
        bad_ref(format!("expand: {entry}"), reason)
    };
    for entry in &item.expand {
        // spec: NS-57
        use crate::error::BadRefReason::InvalidRef;
        let rel = Path::new(entry);
        let unsafe_path = rel.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        });
        if unsafe_path {
            return Err(bad_expand(entry, InvalidRef));
        }
        // Must name a real file within the staged item. A single-file item
        // (agent/rule) has no bundled files, so any entry is a miss.
        if !(root.is_dir() && root.join(rel).is_file()) {
            return Err(bad_expand(entry, NoMatch));
        }
    }

    let mut files = Vec::new();
    if root.is_dir() {
        collect_files(root, &mut files)?;
    } else {
        files.push(root.to_path_buf());
    }
    for file in files {
        // NS-53: all four token families expand only in a file the gate admits
        // -- a markdown one, a workflow's own `.js` (WF-25), or one the item
        // lists in `expand:` (NS-57). A token in any other file (a script,
        // data) is left exactly as written -- including one that would not
        // resolve, which retires the BadReference this loop used to raise for
        // it (NS-11/NS-12 are scoped accordingly).
        //
        // `namespace::item_expands_tokens` is that gate, and it is the same
        // one `review` and the dependency scan ask, so what install expands
        // and what they predict install expands cannot drift apart.
        //
        // A directory item (skill/tool) stages every file under its original
        // name, so `file` itself carries the right extension to check. A
        // single-file item (agent/rule/command/workflow) stages as a bare name
        // with no extension at all (matching its store form), so its
        // markdown-ness is read from the source path instead -- which the gate
        // does, given the staging `root`.
        //
        // spec: WF-25 -- and a workflow's own `.js` expands whatever its
        // extension, which is what makes the `{{ns:}}` in its `meta.name`
        // (WF-23) render as the name mind installed it under.
        let source_like: &Path = if root.is_dir() { &file } else { &item.path };
        let expands = namespace::expands_tokens(source_like, item.kind);
        // NS-57: a file listed in `expand:` is expanded like markdown even
        // though its extension is not, so a bundled script can reference a
        // sibling tool. Its relative path (under the staged dir) is what the
        // item's validated `expand:` list holds. Asked separately from
        // `expands` because the TOOL-20 path rendering below turns on the
        // difference between the two, not on the combined answer.
        let is_listed = namespace::item_lists_file(item, root, &file);
        if !namespace::item_expands_tokens(item, root, &file) {
            continue;
        }
        // Skip anything that is not valid UTF-8 text.
        let Ok(content) = crate::limits::read_text_capped(&file) else {
            continue;
        };
        if !content.contains("{{") {
            continue;
        }
        // TOOL-20: a listed non-markdown file renders path tokens absolute; a
        // markdown file keeps the TOOL-16 `~` form, and so does a workflow's
        // own `.js` (WF-26) -- it reaches here on its kind rather than on the
        // `expand:` list, so `expands` is true for it and the `~` branch is
        // the one it takes. A workflow never executes a path; its strings are
        // prompts, which is the reader the `~` form is for.
        let path_ctx = if is_listed && !expands {
            &ctx_abs
        } else {
            &ctx
        };
        let expanded =
            namespace::expand(&content, &item.prefix, &names, &bare_names).map_err(|name| {
                // spec: DSC-95 -- `name` is the raw `{{ns:name}}` inner text
                // (`namespace::expand` enforces no character class on it), so
                // sanitize it BEFORE composing the `{{ns:...}}` wrapper below.
                let name = crate::sanitize::strip_ansi(&name);
                bad_ref(format!("{{{{ns:{name}}}}}"), NoMatch)
            })?;
        let expanded =
            namespace::expand_paths(&expanded, path_ctx).map_err(|(referent, reason)| {
                // spec: DSC-95 -- `referent` arrives already composed by
                // `namespace::expand_paths`; sanitize the whole (single, final)
                // value here since nothing further is appended to it afterward.
                bad_ref(crate::sanitize::strip_ansi(&referent), reason)
            })?;
        std::fs::write(&file, expanded).map_err(|e| MindError::io(&file, e))?;
    }
    Ok(())
}

/// Run an item's build hook in its staging directory. Disclosed and prompted on
/// a TTY (two-way: run, or skip and install unbuilt); a non-TTY context skips it
/// (HOOK-72); `accepted` runs it unattended (HOOK-74). A non-zero exit
/// is a hard stop (HOOK-71) the caller rolls back.
fn run_build_hook(
    item: &CatalogItem,
    build: &str,
    staging: &Path,
    commit: &str,
    accepted: bool,
    hook_env: &crate::hook::HookEnv,
) -> Result<()> {
    // spec: HOOK-72 HOOK-74
    let key = item.key();
    let site = crate::hook::log::Site {
        item: Some(key.as_str()),
        commit: Some(commit),
        replaced: &[],
    };
    // spec: HOOK-181 HOOK-185 -- the unified plan's answer, when it listed
    // this build hook.
    let planned = crate::hook::consent::answer_for(&crate::hook::consent::HookKey::item_hook(
        &item.source,
        &item.display_key(),
        "build",
        build,
    ));
    let run = if accepted {
        true
    } else if !crate::hook::is_tty() {
        // spec: CLI-217
        crate::render::note(format!(
            "note: skipped build hook for {} in a non-interactive context; its tooling is not built",
            item.display_key()
        ));
        false
    } else if let Some(
        answer @ (crate::hook::consent::Answer::RunAll | crate::hook::consent::Answer::SkipAll),
    ) = planned
    {
        answer == crate::hook::consent::Answer::RunAll
    } else {
        let disclosure = crate::hook::disclosure_text(
            &item.source,
            "(per-item build)",
            commit,
            &staging.to_string_lossy(),
            build,
            None,
            None, // no browse URL for per-item build hooks (HOOK-24: local path only)
        );
        matches!(
            crate::hook::prompt_choice_optional(&disclosure)?,
            crate::hook::OptionalChoice::Run
        )
    };
    if run {
        // A progress line, not an aside: it belongs on stdout in text mode, and
        // under `--json` the whole run's fd 1 already points at stderr
        // (main.rs's `json_stdout`), so it cannot reach the result document.
        // spec: CLI-217
        println!("running build hook for {}", item.display_key());
        crate::hook::run_hook(
            build,
            staging,
            &item.source,
            "build",
            "build",
            hook_env,
            site,
        )?;
    } else {
        if crate::hook::is_tty() && !accepted {
            // spec: CLI-217
            crate::render::note(format!(
                "note: skipped build hook for {}; its tooling is not built",
                item.display_key()
            ));
        }
        // spec: HOOK-160
        crate::hook::log::not_run(&item.source, site, "build", "build", build);
    }
    Ok(())
}

/// The working directory for an item lifecycle hook: the item's store path when
/// it is a directory (a skill or tool), else its parent (an agent/rule store is a
/// single file, so the kind directory is the working dir).
fn hook_cwd(store: &Path) -> std::path::PathBuf {
    if store.is_dir() {
        store.to_path_buf()
    } else {
        store
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| store.to_path_buf())
    }
}

/// Run a per-item lifecycle hook (`event` is "install", HOOK-81, "update",
/// HOOK-120/125, or "uninstall", HOOK-82) in the item's store directory: the
/// final step of an install/update, or the step before a removal. Disclosed and
/// prompted two-way (run / skip) on a TTY; a non-TTY context skips it;
/// `accepted` runs it unattended (HOOK-83). A non-zero exit is a
/// `HookFailed` hard stop the caller acts on (install/update rolls back;
/// uninstall leaves the item installed).
///
/// Returns whether the hook actually RAN (`true`) or was skipped (`false`),
/// so an install-hook caller can record the outcome (HOOK-110).
///
/// `display_key` is display-only (DSC-95): it lands straight in a
/// `println!`/[`crate::render::note`] below, never in an identity comparison
/// or a filesystem path, so a caller MUST pass an already-sanitized value
/// (e.g. [`CatalogItem::display_key`]/[`InstalledItem::display_key`]), never a
/// raw item key.
///
/// `label` and `optional` are the hook's own [`crate::discovery::mindfile::ResolvedHook`]
/// fields (its declared `name`/`run`, HOOK-51, and its `optional` flag), routed
/// through `hook::hook_disclosure_text` so the disclosure names the hook and
/// its lifecycle event on dedicated `Hook:`/`Event:` lines (HOOK-51, HOOK-120)
/// instead of smuggling the event into the `Pin:` field.
#[allow(clippy::too_many_arguments)]
fn run_item_hook(
    event: &'static str,
    label: &str,
    optional: bool,
    display_key: &str,
    source: &str,
    cmd: &str,
    store: &Path,
    commit: &str,
    accepted: bool,
    hook_env: &crate::hook::HookEnv,
) -> Result<bool> {
    // The noun for the side effect the hook applies, per event: install and
    // update both apply a side effect; uninstall runs cleanup.
    let effect = match event {
        "install" | "update" => "its side effect is not applied",
        _ => "its cleanup is not run",
    };
    let cwd = hook_cwd(store);
    // spec: HOOK-181 HOOK-185 -- the unified plan's answer, when it listed
    // this hook.
    let planned = crate::hook::consent::answer_for(&crate::hook::consent::HookKey::item_hook(
        source,
        display_key,
        event,
        cmd,
    ));
    let run = if accepted {
        true
    } else if !crate::hook::is_tty() {
        // spec: CLI-217
        crate::render::note(format!(
            "note: skipped {event} hook for {display_key} in a non-interactive context; {effect}"
        ));
        false
    } else if let Some(
        answer @ (crate::hook::consent::Answer::RunAll | crate::hook::consent::Answer::SkipAll),
    ) = planned
    {
        answer == crate::hook::consent::Answer::RunAll
    } else {
        // spec: HOOK-120, HOOK-51 -- name the hook and its own lifecycle event
        // on dedicated lines, mirroring the source-hook disclosure, rather than
        // folding the event into the `Pin:` field (which is documented as the
        // resolved branch/tag/ref, HOOK-20) or dropping the hook's `name`.
        let disclosure = crate::hook::hook_disclosure_text(
            label,
            event,
            optional,
            source,
            "(per-item)",
            commit,
            &cwd.to_string_lossy(),
            cmd,
            None,
            None, // no browse URL for per-item lifecycle hooks (HOOK-24: local path only)
        );
        matches!(
            crate::hook::prompt_choice_optional(&disclosure)?,
            crate::hook::OptionalChoice::Run
        )
    };
    // The frame and the record are headed with the event, as the frame always
    // was for an item hook (`HookFailed.label`).
    let site = crate::hook::log::Site {
        item: Some(display_key),
        commit: Some(commit),
        replaced: &[],
    };
    if run {
        // Same as the build-hook line above: a progress line on stdout in text
        // mode, unreachable from `--json` stdout by the process-wide redirect.
        // spec: CLI-217
        println!("running {event} hook for {display_key}");
        crate::hook::run_hook(cmd, &cwd, source, event, event, hook_env, site)?;
    } else {
        if crate::hook::is_tty() && !accepted {
            // spec: CLI-217
            crate::render::note(format!(
                "note: skipped {event} hook for {display_key}; {effect}"
            ));
        }
        // spec: HOOK-160
        crate::hook::log::not_run(source, site, event, event, cmd);
    }
    Ok(run)
}

/// Run one batch of an item's lifecycle hooks (HOOK-81, HOOK-86) as the final
/// step of installing it, in declaration order. Despite the name, `hooks` need
/// not all be install-event hooks: the callers in `commands/`
/// (`install_item`) and `commands/hooks_run.rs` (`hooks run`) also pass an item's
/// update-event batch here on `upgrade` (HOOK-120/125), since an update batch
/// is disclosed, prompted, and recorded exactly like an install one, just
/// under its own `Event:` line (HOOK-51, HOOK-120). Each entry is disclosed,
/// prompted, and fails exactly as the scalar shorthand does (HOOK-86): a
/// non-zero exit aborts the loop and the caller rolls the install back. An
/// empty list is a no-op.
///
/// Returns one [`crate::source::RecordedHook`] per hook offered, in the same
/// order, so the caller can persist the outcome on the item's manifest record
/// (HOOK-110): `ran_at = Some(commit)` for a hook that ran, `ran_at = None` for
/// one that was offered but skipped (mirrors the source-level mechanism,
/// HOOK-55). A hook whose failure aborts the loop is not represented in the
/// returned vec (its error propagates instead and the caller rolls the whole
/// install back, so there is nothing to record).
///
/// This is the entry point used by the `learn`/`upgrade` install path
/// (`commands::install_item`), where a hook failure rolls the whole
/// just-installed item back (HOOK-86): there is no manifest entry left to
/// attach a partial record to, so discarding the partial vec on error is
/// correct here. A caller that instead runs hooks against an item that stays
/// installed regardless of the outcome (`hooks run`, HOOK-102) needs the
/// hooks recorded before the failure too; see
/// [`run_item_install_hooks_partial`] for that shape.
pub fn run_item_install_hooks(
    item: &CatalogItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
) -> Result<Vec<crate::source::RecordedHook>> {
    let mut recorded = Vec::with_capacity(hooks.len());
    run_item_install_hooks_recording(item, hooks, store, commit, accept, hook_env, &mut recorded)?;
    Ok(recorded)
}

/// Same hook batch as [`run_item_install_hooks`] (install- or update-event,
/// per that function's doc), but for a caller whose item is already installed
/// and stays installed regardless of the batch's outcome (`hooks run`,
/// HOOK-102). Returns the hooks recorded before an abort
/// alongside the error, mirroring `run_source_hooks`'s "save whatever was
/// recorded so far before propagating the error" (HOOK-53): the caller can
/// persist the partial vec to the manifest before returning the error, so a
/// hook that already ran its side effect is not offered again on retry
/// (HOOK-110).
pub fn run_item_install_hooks_partial(
    item: &CatalogItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
) -> (Vec<crate::source::RecordedHook>, Result<()>) {
    let mut recorded = Vec::with_capacity(hooks.len());
    let result = run_item_install_hooks_recording(
        item,
        hooks,
        store,
        commit,
        accept,
        hook_env,
        &mut recorded,
    );
    (recorded, result)
}

/// Shared loop backing [`run_item_install_hooks`] and
/// [`run_item_install_hooks_partial`] (install- or update-event batch, per
/// their docs): runs each hook in order, pushing its outcome onto `recorded`
/// as it goes (not only on overall success), so a caller holding a `&mut`
/// into `recorded` sees every hook that ran or was offered before an abort
/// even though this function returns early via `?`.
fn run_item_install_hooks_recording(
    item: &CatalogItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
    recorded: &mut Vec<crate::source::RecordedHook>,
) -> Result<()> {
    for hook in hooks {
        // spec: HOOK-120, HOOK-51 -- the disclosure and every note name the
        // hook's own event and label, so an update hook is never announced as
        // an install one, and a named hook is never shown anonymously.
        let ran = run_item_hook(
            hook.event.as_str(),
            hook.label(),
            hook.optional,
            &item.display_key(),
            &item.source,
            &hook.run,
            store,
            commit,
            accept.event(hook.event),
            hook_env,
        )?;
        recorded.push(crate::source::RecordedHook {
            command: hook.run.clone(),
            ran_at: if ran { Some(commit.to_string()) } else { None },
        });
    }
    Ok(())
}

/// Run an item's uninstall hooks (HOOK-82, HOOK-86) before its store copy and
/// links go, in declaration order. A non-zero exit aborts the loop and the caller
/// leaves the item installed. An empty list is a no-op.
pub fn run_item_uninstall_hooks(
    item: &InstalledItem,
    hooks: &[&crate::discovery::mindfile::ResolvedHook],
    store: &Path,
    commit: &str,
    accept: crate::hook::Accept,
    hook_env: &crate::hook::HookEnv,
) -> Result<()> {
    for hook in hooks {
        run_item_hook(
            "uninstall",
            hook.label(),
            hook.optional,
            &item.display_key(),
            &item.source,
            &hook.run,
            store,
            commit,
            accept.uninstall,
            hook_env,
        )?;
    }
    Ok(())
}

/// Maximum directory nesting inside a single item tree (LIFE-52), far above
/// any real layout. Converts a pathological or crafted deeply-nested source
/// into a structured error instead of a stack overflow. Shared with the
/// `hash_path` walk in `hash.rs`.
pub(crate) const MAX_ITEM_TREE_DEPTH: usize = 128;

/// The LIFE-52 depth-cap error, naming the path where the cap was hit.
pub(crate) fn depth_exceeded(path: &Path) -> MindError {
    MindError::io(
        path,
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("item tree exceeds {MAX_ITEM_TREE_DEPTH} nested directories"),
        ),
    )
}

/// The LIFE-65 error for an item-tree entry that is neither a regular file, a
/// directory, nor a symlink (a FIFO, socket, or device node). Raised from the
/// file type alone, before the entry is opened: opening a FIFO for reading
/// blocks until a writer appears, which would hang the verb under the lock.
pub(crate) fn not_regular_file(path: &Path) -> MindError {
    MindError::io(
        path,
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "item tree entry is not a regular file, directory, or symlink",
        ),
    )
}

/// Open `path` for reading as a regular file, refusing anything else from the
/// opened handle's own type (LIFE-65). Callers have already checked the type,
/// but the entry can be swapped between that check and this open; on unix the
/// open is `O_NONBLOCK`, so a FIFO swapped in fails the check here rather than
/// blocking the open. `O_NONBLOCK` has no effect on reading a regular file.
pub(crate) fn open_regular(path: &Path) -> Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    let file = opts.open(path).map_err(|e| MindError::io(path, e))?;
    let meta = file.metadata().map_err(|e| MindError::io(path, e))?;
    if !meta.is_file() {
        return Err(not_regular_file(path));
    }
    Ok(file)
}

/// Copy the regular file `src` to `dst` with its permission bits, as
/// `fs::copy` does, but from a handle [`open_regular`] checked: `fs::copy`
/// opens `src` by path, so an entry swapped for a FIFO after the caller's type
/// check would block it (LIFE-65, HOME-18).
fn copy_regular_file(src: &Path, dst: &Path) -> Result<()> {
    let mut from = open_regular(src)?;
    let perms = from
        .metadata()
        .map_err(|e| MindError::io(src, e))?
        .permissions();
    let mut to = std::fs::File::create(dst).map_err(|e| MindError::io(dst, e))?;
    std::io::copy(&mut from, &mut to).map_err(|e| MindError::io(dst, e))?;
    to.set_permissions(perms).map_err(|e| MindError::io(dst, e))
}

/// Every file under `dir`, recursively, depth-capped (LIFE-52).
///
/// `pub(crate)` so the LNK-18 pre-install reference scan in `commands/` walks
/// an item tree exactly the way the install path does: one capped walker that
/// surfaces a structured error, rather than a second, uncapped one whose
/// failures are silent.
pub(crate) fn collect_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) -> Result<()> {
    collect_files_at(dir, out, 0)
}

// spec: LIFE-52
fn collect_files_at(dir: &Path, out: &mut Vec<std::path::PathBuf>, depth: usize) -> Result<()> {
    if depth > MAX_ITEM_TREE_DEPTH {
        return Err(depth_exceeded(dir));
    }
    let rd = std::fs::read_dir(dir).map_err(|e| MindError::io(dir, e))?;
    for entry in rd {
        let entry = entry.map_err(|e| MindError::io(dir, e))?;
        let path = entry.path();
        let ft = entry.file_type().map_err(|e| MindError::io(&path, e))?;
        // spec: DSC-124 -- a link is not followed: two self-links would
        // otherwise branch the walk exponentially well inside the depth cap.
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            collect_files_at(&path, out, depth + 1)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Best-effort removal of a file, dir, or symlink; "not found" is success.
pub(crate) fn remove_path(path: &Path) -> Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(MindError::io(path, e)),
    };
    let res = if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    res.map_err(|e| MindError::io(path, e))
}

/// Copy a source item tree into `dst`, refusing any symlink entry (LIFE-42).
///
/// Uses `symlink_metadata` (no-follow) to determine whether each entry is a
/// directory, a regular file, or a symlink. A symlink anywhere in the tree is
/// rejected with an `Io` error carrying the offending path, so a crafted source
/// cannot exfiltrate secrets or cause unbounded recursion via a directory cycle.
///
/// Exported as `pub(crate)` so the surface shard's `--snapshot` frozen-copy can
/// reuse this implementation without duplicating the symlink-rejection logic.
pub(crate) fn copy_recursive(src: &Path, dst: &Path) -> Result<()> {
    copy_recursive_at(src, dst, 0, src, &crate::ignore::IgnoreSet::default())
}

/// Copy an item tree, skipping what its ignore set excludes (IGN-10).
///
/// `root` stays the item root across the recursion so a pattern is matched
/// against the ITEM-relative path, which is how they are written in
/// `mind.toml`. An ignored directory is not descended into, so its subtree
/// costs nothing to skip and cannot contribute a file by another route.
pub(crate) fn copy_recursive_ignoring(
    src: &Path,
    dst: &Path,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<()> {
    copy_recursive_at(src, dst, 0, src, ignore)
}

// spec: LIFE-52 -- depth-capped; LIFE-42's symlink rejection already blocks
// cycle-driven recursion, the cap covers plain deep nesting.
fn copy_recursive_at(
    src: &Path,
    dst: &Path,
    depth: usize,
    root: &Path,
    ignore: &crate::ignore::IgnoreSet,
) -> Result<()> {
    if depth > MAX_ITEM_TREE_DEPTH {
        return Err(depth_exceeded(src));
    }
    let meta = std::fs::symlink_metadata(src).map_err(|e| MindError::io(src, e))?;
    if meta.file_type().is_symlink() {
        return Err(MindError::io(
            src,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "source item trees must not contain symlinks",
            ),
        ));
    }
    if meta.is_dir() {
        mkdir_p(dst)?;
        let rd = std::fs::read_dir(src).map_err(|e| MindError::io(src, e))?;
        for entry in rd {
            let entry = entry.map_err(|e| MindError::io(src, e))?;
            let from = entry.path();
            // spec: IGN-10 -- excluded here, and by the identical test in the
            // hash walk, so what is not installed is not hashed. Classified with
            // `symlink_metadata` (no-follow), same as the hash walk, so a
            // symlink pointing at a directory is never a directory to either: a
            // directory-only rule (all four built-ins, and any `name/` entry)
            // does not match it, so it hard-fails LIFE-42's symlink rejection
            // instead of being silently skipped; a no-slash rule matches it in
            // both walks and it is skipped by both.
            let rel = from.strip_prefix(root).unwrap_or(&from);
            let from_meta =
                std::fs::symlink_metadata(&from).map_err(|e| MindError::io(&from, e))?;
            let is_dir = from_meta.is_dir();
            if ignore.is_ignored(rel, is_dir) {
                continue;
            }
            let to = dst.join(entry.file_name());
            copy_recursive_at(&from, &to, depth + 1, root, ignore)?;
        }
    } else {
        // spec: LIFE-65 -- checked from the type alone before anything opens
        // the source, since opening a FIFO for reading blocks.
        if !meta.is_file() {
            return Err(not_regular_file(src));
        }
        if let Some(parent) = dst.parent() {
            mkdir_p(parent)?;
        }
        copy_regular_file(src, dst)?;
    }
    Ok(())
}

/// Maximum directory nesting in a whole source clone copied by
/// [`copy_tree_keeping_links`] (HOME-18).
///
/// Far deeper than [`MAX_ITEM_TREE_DEPTH`], because a clone is a whole
/// repository rather than one item: vendored dependency trees
/// (`node_modules`, `vendor/`, generated code) nest well past what an item
/// layout does, and real repositories stay under a hundred levels or so. At
/// 1024 levels a path is past Linux's 4096-byte `PATH_MAX` for any components
/// longer than three bytes, so the cap only fires on a tree that is
/// pathological on purpose (on macOS, whose `PATH_MAX` is 1024 bytes, the
/// path limit fails such a walk first). The walk is iterative, so the cap
/// bounds the work, not the stack.
pub(crate) const MAX_CLONE_TREE_DEPTH: usize = 1024;

/// Copy a whole tree (a source clone) to `dst`, recreating each symlink as a
/// symlink rather than following it. For moving a clone between mind homes
/// on different filesystems (HOME-8), where a rename fails.
///
/// spec: HOME-18 -- an entry that is not a regular file, directory, or symlink
/// is never opened: opening a FIFO for reading blocks until a writer appears.
/// A FIFO is recreated at the destination with its permission bits; a socket
/// or device node cannot be (a socket is dead once its listener is gone, a
/// device node needs root) and is skipped. Git stores none of these, so each
/// was made locally (a hook, a tool) and a fresh clone would not have it
/// either. The skipped paths are returned for the caller to report. The walk is
/// depth-capped at [`MAX_CLONE_TREE_DEPTH`].
pub(crate) fn copy_tree_keeping_links(src: &Path, dst: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut skipped = Vec::new();
    let mut pending = vec![(src.to_path_buf(), dst.to_path_buf(), 0usize)];
    while let Some((from, to, depth)) = pending.pop() {
        let meta = std::fs::symlink_metadata(&from).map_err(|e| MindError::io(&from, e))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            let target = std::fs::read_link(&from).map_err(|e| MindError::io(&from, e))?;
            symlink(&target, &to)?;
        } else if ft.is_dir() {
            if depth > MAX_CLONE_TREE_DEPTH {
                return Err(MindError::io(
                    &from,
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("source clone exceeds {MAX_CLONE_TREE_DEPTH} nested directories"),
                    ),
                ));
            }
            mkdir_p(&to)?;
            for entry in std::fs::read_dir(&from).map_err(|e| MindError::io(&from, e))? {
                let entry = entry.map_err(|e| MindError::io(&from, e))?;
                pending.push((entry.path(), to.join(entry.file_name()), depth + 1));
            }
        } else if ft.is_file() {
            copy_regular_file(&from, &to)?;
        } else if is_fifo(&ft) {
            make_fifo(&to, &meta)?;
        } else {
            skipped.push(from);
        }
    }
    Ok(skipped)
}

#[cfg(unix)]
fn is_fifo(ft: &std::fs::FileType) -> bool {
    use std::os::unix::fs::FileTypeExt;
    ft.is_fifo()
}

#[cfg(not(unix))]
fn is_fifo(_ft: &std::fs::FileType) -> bool {
    false
}

/// Create a FIFO at `path` with the permission bits of `like`.
#[cfg(unix)]
fn make_fifo(path: &Path, like: &std::fs::Metadata) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        MindError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "path holds a NUL byte"),
        )
    })?;
    let mode = (like.permissions().mode() & 0o7777) as libc::mode_t;
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    if unsafe { libc::mkfifo(c.as_ptr(), mode) } != 0 {
        return Err(MindError::io(path, std::io::Error::last_os_error()));
    }
    // mkfifo applies the umask; set the recorded bits exactly.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode as u32))
        .map_err(|e| MindError::io(path, e))
}

#[cfg(not(unix))]
fn make_fifo(_path: &Path, _like: &std::fs::Metadata) -> Result<()> {
    unreachable!("is_fifo is false off unix")
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> Result<()> {
    std::os::unix::fs::symlink(target, link).map_err(|e| MindError::io(link, e))
}

#[cfg(not(unix))]
fn symlink(target: &Path, link: &Path) -> Result<()> {
    // On non-unix, fall back to a copy so the layout still works. Known
    // limitation: a copied link is not recognized as mind's own by the clobber
    // guard (`ensure_unoccupied` keys on "symlink into the store"), so reinstall
    // / upgrade over it reports `LinkOccupied`. mind is unix-first; see the
    // platform-limitation note in spec/lifecycle.md.
    copy_recursive(target, link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::hash_path_ignoring;
    use crate::ignore::IgnoreSet;
    use crate::kind::ItemKind;
    use crate::paths::Lobe;
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);

    // ---- STO-56: reachability gate -------------------------------------------

    /// `Lobe::reachable()` returns true when the parent dir exists, false when it
    /// does not. This is the primitive the install-time filter and relink use.
    ///
    /// `link_into_new_lobes` (backfill on explicit lobe-add) intentionally does
    /// NOT apply the reachability gate: it is an explicit user action, and
    /// `ensure_link` creates intermediate dirs. The gate applies at install-time
    /// (`planned_links`) and at `relink` (introspect --fix must not recreate links
    /// in vanished projects).
    #[test]
    fn lobe_reachable_gate_covers_planned_links_and_relink() {
        // spec: STO-56
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-reach-gate-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let existing_parent = base.join("existing-project");
        std::fs::create_dir_all(&existing_parent).unwrap();
        let reachable_lobe = Lobe {
            path: existing_parent.join(".windsurf"),
            kinds: Some(vec![ItemKind::Skill]),
        };
        assert!(
            reachable_lobe.reachable(),
            "lobe is reachable when parent exists"
        );

        let gone_parent = base.join("vanished-project");
        // Deliberately do NOT create gone_parent.
        let unreachable_lobe = Lobe {
            path: gone_parent.join(".windsurf"),
            kinds: Some(vec![ItemKind::Skill]),
        };
        assert!(
            !unreachable_lobe.reachable(),
            "lobe is unreachable when parent is missing (STO-56)"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// `relink` must skip a link that belongs to a configured but unreachable lobe
    /// (its parent directory has been deleted). The link stays unrepaired and no
    /// error is returned. The reachable lobe's link IS repaired.
    #[cfg(unix)]
    #[test]
    fn relink_skips_link_in_unreachable_lobe() {
        // spec: STO-56
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("mind-reach-relink-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mind_home = base.join("mind");
        let claude_home = base.join("claude");
        std::fs::create_dir_all(&mind_home).unwrap();
        std::fs::create_dir_all(&claude_home).unwrap();

        // Write a store directory for the item.
        let store_rel = "store/skill/myskill";
        let store_path = mind_home.join(store_rel);
        std::fs::create_dir_all(&store_path).unwrap();
        std::fs::write(store_path.join("SKILL.md"), b"# My Skill\n").unwrap();

        // A project lobe whose parent does NOT exist (vanished project).
        let vanished_project = base.join("vanished");
        let project_lobe = vanished_project.join(".windsurf");
        let project_link = project_lobe.join("skills").join("myskill");

        // Write a config that includes the project lobe (unreachable: its parent
        // vanished_project does not exist).
        let cfg = format!(
            "lobes = [\"{claude}\", \"{project}\"]\n",
            claude = claude_home.display(),
            project = project_lobe.display(),
        );
        std::fs::write(mind_home.join("config.toml"), cfg.as_bytes()).unwrap();

        let paths = crate::paths::Paths::new(mind_home.clone(), claude_home.clone());

        // The installed item has recorded links under both lobes; neither link
        // currently exists (they were broken). relink should repair the one under
        // claude_home (reachable) but skip the one under the project lobe (gone).
        let claude_link = claude_home.join("skills").join("myskill");

        let item = InstalledItem {
            kind: ItemKind::Skill,
            name: "myskill".to_string(),
            bare_name: "myskill".to_string(),
            source: "local/test".to_string(),
            commit: "abc".to_string(),
            hash: "deadbeef".to_string(),
            store: store_rel.to_string(),
            links: vec![
                claude_link.to_string_lossy().into_owned(),
                project_link.to_string_lossy().into_owned(),
            ],
            description: None,
            install_hooks: Vec::new(),
            dropped_requires: Vec::new(),
            profiles: Vec::new(),
            explicit: false,
            version: None,
            lobe: None,
        };

        let fixed = relink(&paths, &item).unwrap();
        // Only the claude_home link should have been repaired; the project link is
        // skipped because the project lobe is unreachable (STO-56).
        assert_eq!(
            fixed, 1,
            "relink must repair exactly 1 link (claude_home); project lobe must be skipped (STO-56)"
        );
        assert!(
            claude_link.exists() || std::fs::symlink_metadata(&claude_link).is_ok(),
            "claude_home link must have been created by relink"
        );
        assert!(
            !project_link.exists(),
            "project lobe link must not be created for an unreachable lobe (STO-56)"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    fn tool_item(build: &str, path: std::path::PathBuf) -> CatalogItem {
        CatalogItem {
            kind: ItemKind::Tool,
            name: "t".to_string(),
            source: "local/test/repo".to_string(),
            prefix: None,
            path,
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: Some(build.to_string()),
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        }
    }

    #[test]
    fn build_hook_is_skipped_without_a_tty() {
        // spec: HOOK-72
        // The test harness has no TTY, so the build hook must be skipped (the item
        // installs unbuilt): the command must not run, and the call still succeeds.
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-build-skip-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        let marker = staging.join("built");
        let item = tool_item(
            &format!("touch {}", marker.display()),
            std::path::PathBuf::from("/src/tools/t"),
        );

        run_build_hook(
            &item,
            item.build.as_deref().unwrap(),
            &staging,
            "abc123",
            false,
            &crate::hook::HookEnv::default(),
        )
        .unwrap();
        assert!(
            !marker.exists(),
            "a non-TTY context must skip the build hook (HOOK-72)"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    // ---- DEP-6: `requires` validation in expand_references -----------------

    /// Build a minimal skill CatalogItem pointing at the given staging dir.
    fn skill_item_at(name: &str, path: std::path::PathBuf, requires: Vec<String>) -> CatalogItem {
        CatalogItem {
            kind: ItemKind::Skill,
            name: name.to_string(),
            source: "local/test/repo".to_string(),
            prefix: None,
            path,
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires,
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        }
    }

    fn agent_item_at(name: &str, path: std::path::PathBuf) -> CatalogItem {
        CatalogItem {
            kind: ItemKind::Agent,
            name: name.to_string(),
            source: "local/test/repo".to_string(),
            prefix: None,
            path,
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        }
    }

    #[test]
    fn requires_valid_entry_passes_validation() {
        // spec: DEP-6
        // A `requires: agent:test` entry that resolves to an existing sibling
        // must pass validation and allow expand_references to proceed.
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging = std::env::temp_dir().join(format!("mind-req-ok-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        // A text file without any {{ so expand_references reaches the requires check
        // but skips file expansion.
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        let item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["agent:test".to_string()],
        );
        let test_agent = agent_item_at("test", std::path::PathBuf::from("/src/agents/test.md"));
        let siblings = vec![item.clone(), test_agent];

        let result = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"));
        assert!(
            result.is_ok(),
            "valid requires entry must not error: {result:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn requires_typo_entry_is_bad_reference() {
        // spec: DEP-6
        // A `requires` entry naming a non-existent sibling is a BadReference.
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-req-typo-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        let item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["agent:nonexistent".to_string()],
        );
        let siblings = vec![item.clone()]; // no "nonexistent" sibling

        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::BadReference { ref referent, .. }
                if referent.contains("agent:nonexistent")),
            "typo requires entry must be BadReference: {err}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn requires_source_qualified_entry_is_bad_reference() {
        // spec: DEP-6
        // A source-qualified `owner/repo#name` entry in `requires` is rejected as
        // a BadReference because `requires` is intra-source only (DEP-5).
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-req-cross-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        let item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["owner/repo#agent:test".to_string()],
        );
        let test_agent = agent_item_at("test", std::path::PathBuf::from("/src/agents/test.md"));
        let siblings = vec![item.clone(), test_agent];

        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::BadReference { .. }),
            "source-qualified requires entry must be BadReference: {err}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn requires_ambiguous_bare_name_is_bad_reference() {
        // spec: DEP-6
        // A bare `name` that matches siblings of two different kinds and no kind
        // qualifier is supplied is ambiguous and must be a BadReference.
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-req-ambig-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        let item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["shared".to_string()], // bare name matches agent:shared AND rule:shared
        );
        let agent = CatalogItem {
            kind: ItemKind::Agent,
            name: "shared".to_string(),
            source: "local/test/repo".to_string(),
            prefix: None,
            path: std::path::PathBuf::from("/src/agents/shared.md"),
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        };
        let rule = CatalogItem {
            kind: ItemKind::Rule,
            name: "shared".to_string(),
            source: "local/test/repo".to_string(),
            prefix: None,
            path: std::path::PathBuf::from("/src/rules/shared.md"),
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        };
        let siblings = vec![item.clone(), agent, rule];

        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::BadReference { ref referent, .. }
                if referent.contains("shared")),
            "ambiguous bare-name requires entry must be BadReference: {err}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn requires_kind_qualified_among_two_same_name_siblings_is_accepted() {
        // spec: DEP-5 DEP-6
        // The other side of the ambiguity boundary: when two siblings share a
        // bare name across kinds, a `kind:name` qualifier resolves to exactly one
        // and MUST pass validation (it is not falsely flagged ambiguous). This
        // pins that the `matches.len() > 1 && r.kind.is_none()` guard does NOT
        // fire once the kind narrows the candidate set to one.
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-req-kindok-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        // `agent:shared` uniquely picks the agent, even though a rule:shared also
        // exists; the bare name alone would be ambiguous.
        let item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["agent:shared".to_string()],
        );
        let agent = CatalogItem {
            kind: ItemKind::Agent,
            name: "shared".to_string(),
            source: "local/test/repo".to_string(),
            prefix: None,
            path: std::path::PathBuf::from("/src/agents/shared.md"),
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        };
        let rule = CatalogItem {
            kind: ItemKind::Rule,
            name: "shared".to_string(),
            source: "local/test/repo".to_string(),
            prefix: None,
            path: std::path::PathBuf::from("/src/rules/shared.md"),
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        };
        let siblings = vec![item.clone(), agent, rule];

        let result = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"));
        assert!(
            result.is_ok(),
            "a kind-qualified ref that uniquely matches one of two same-name \
             siblings must pass validation, not be flagged ambiguous: {result:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn requires_self_reference_resolves_and_is_accepted() {
        // spec: DEP-6
        // An item whose `requires` names its own bare name resolves to itself (it
        // is a sibling of itself in the passed list) and must NOT error: the
        // validation only rejects zero matches or an ambiguous bare name, and a
        // self-reference is a single, unambiguous match. (The pure resolver in
        // deps.rs separately drops the trivial self-edge.)
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-req-self-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        let item = skill_item_at(
            "solo",
            std::path::PathBuf::from("/src/skills/solo"),
            vec!["skill:solo".to_string()],
        );
        let siblings = vec![item.clone()];

        let result = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"));
        assert!(
            result.is_ok(),
            "a self-requires must resolve to the item itself and not error: {result:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    /// NS-42 through `expand_references`: under a prefix an agent-only referent
    /// expands bare, while a name held by an agent AND another kind (the
    /// cross-kind shadow rule) and a plain non-agent both keep the prefix.
    // spec: NS-42
    #[test]
    fn expand_references_applies_the_ns42_shadow_rule_under_a_prefix() {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-expand-ns42-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(
            staging.join("SKILL.md"),
            "{{ns:solo}} {{ns:twin}} {{ns:plain}}\n",
        )
        .unwrap();

        let mut me = skill_item_at("me", std::path::PathBuf::from("/src/skills/me"), Vec::new());
        me.prefix = Some("pre".to_string());
        let siblings = vec![
            me.clone(),
            agent_item_at("solo", std::path::PathBuf::from("/src/agents/solo.md")),
            agent_item_at("twin", std::path::PathBuf::from("/src/agents/twin.md")),
            skill_item_at(
                "twin",
                std::path::PathBuf::from("/src/skills/twin"),
                Vec::new(),
            ),
            skill_item_at(
                "plain",
                std::path::PathBuf::from("/src/skills/plain"),
                Vec::new(),
            ),
        ];
        expand_references(&staging, &me, &siblings, std::path::Path::new("/store")).unwrap();

        let md = std::fs::read_to_string(staging.join("SKILL.md")).unwrap();
        assert_eq!(md, "solo pre:twin pre:plain\n");
        let _ = std::fs::remove_dir_all(&staging);
    }

    // ---- NS-57 / TOOL-20: `expand:` opt-in token expansion -----------------

    /// A skill item at `path` (a fake source path) that opts `expand` files into
    /// token expansion.
    fn skill_item_expand(name: &str, path: std::path::PathBuf, expand: Vec<String>) -> CatalogItem {
        let mut item = skill_item_at(name, path, Vec::new());
        item.expand = expand;
        item
    }

    #[test]
    fn expand_listed_non_markdown_file_expands_with_absolute_path() {
        // spec: NS-57 TOOL-20
        // A file named in `expand:` is expanded like markdown even though it is
        // not markdown, and its path tokens render as an ABSOLUTE store path,
        // while a markdown sibling keeps the TOOL-16 `~` form. Uses a store root
        // under home so the two renderings are distinguishable.
        let home = dirs::home_dir().expect("home dir for the tilde-vs-absolute check");
        let store_root = home.join("mind-expand-store");
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-expand-abs-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(staging.join("resources")).unwrap();
        std::fs::write(staging.join("SKILL.md"), "see {{self}}/x\n").unwrap();
        std::fs::write(staging.join("resources/pr.py"), "p = \"{{self}}/x\"\n").unwrap();

        let item = skill_item_expand(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["resources/pr.py".to_string()],
        );
        let siblings = vec![item.clone()];
        expand_references(&staging, &item, &siblings, &store_root).unwrap();

        let md = std::fs::read_to_string(staging.join("SKILL.md")).unwrap();
        let py = std::fs::read_to_string(staging.join("resources/pr.py")).unwrap();
        assert!(
            md.contains("~/mind-expand-store/skill/review/x"),
            "a markdown file keeps the ~ form (TOOL-16): {md:?}"
        );
        let abs = store_root.join("skill/review/x");
        assert!(
            py.contains(&abs.to_string_lossy().into_owned()),
            "an expand-listed file renders the absolute store path (TOOL-20): {py:?}"
        );
        assert!(
            !py.contains("~/mind-expand-store"),
            "an expand-listed file must not carry the ~ form: {py:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn unlisted_non_markdown_file_is_left_literal() {
        // spec: NS-57 NS-53
        // Without an `expand:` entry, a token in a non-markdown file is left
        // exactly as written (the NS-53 default).
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-expand-literal-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(staging.join("resources")).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();
        std::fs::write(staging.join("resources/other.py"), "p = \"{{self}}/x\"\n").unwrap();

        let item = skill_item_expand(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            Vec::new(),
        );
        let siblings = vec![item.clone()];
        expand_references(&staging, &item, &siblings, std::path::Path::new("/store")).unwrap();

        let py = std::fs::read_to_string(staging.join("resources/other.py")).unwrap();
        assert_eq!(
            py, "p = \"{{self}}/x\"\n",
            "an unlisted non-markdown file must be left literal (NS-53)"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn expand_entry_naming_a_missing_file_is_bad_reference() {
        // spec: NS-57
        // An `expand:` entry that names no shipped file aborts the staged install
        // as a BadReference, so a typo is caught loudly.
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-expand-miss-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();

        let item = skill_item_expand(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["resources/nope.py".to_string()],
        );
        let siblings = vec![item.clone()];
        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::BadReference { .. }),
            "a missing expand target must be BadReference: {err}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn expand_entry_escaping_the_item_is_bad_reference() {
        // spec: NS-57
        // A `..`-bearing (or absolute) `expand:` entry is refused before any file
        // is touched.
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-expand-esc-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();

        let item = skill_item_expand(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["../escape.py".to_string()],
        );
        let siblings = vec![item.clone()];
        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::BadReference { .. }),
            "an escaping expand entry must be BadReference: {err}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    #[test]
    fn unresolved_token_in_listed_file_is_a_hard_failure() {
        // spec: NS-57
        // A token that does not resolve is inert (left literal) in an unlisted
        // non-markdown file, but a HARD install failure once the file is listed,
        // exactly as in markdown (NS-12).
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-expand-bad-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(staging.join("resources")).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();
        std::fs::write(staging.join("resources/pr.py"), "p = \"{{tools:nope}}\"\n").unwrap();

        let item = skill_item_expand(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["resources/pr.py".to_string()],
        );
        let siblings = vec![item.clone()];
        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        assert!(
            matches!(err, crate::error::MindError::BadReference { .. }),
            "an unresolved token in a listed file must be a hard BadReference: {err}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    // ---- DSC-95: BadReference field sanitization -----------------------------
    //
    // `MindError::BadReference`'s Display interpolates `item`, `referent`, and
    // `in_source` verbatim (error.rs owns that -- it does no sanitizing of its
    // own by design). `item` is always safe (it comes from `CatalogItem::key()`,
    // already validated by `is_safe_item_name`, DSC-96), but `referent` and
    // `in_source` are NOT pre-validated: `referent` is built from a `{{ns:}}`
    // token's raw inner text or a raw `requires`/`expand` mind.toml entry, and
    // `in_source` is the raw source name. These tests pin that `install.rs`
    // sanitizes each at its construction site, before composing a wrapper
    // string, so a hostile source cannot smuggle an ANSI/OSC payload into the
    // error text `main.rs` prints with a bare `eprintln!`.

    /// A `{{ns:name}}` token whose inner text carries an OSC-52 (clipboard
    /// write) payload, naming a sibling that does not exist. The unresolved
    /// name comes straight from `namespace::expand`'s raw `after[..end].trim()`
    /// (namespace/ enforces no character class on it), so this is the exact
    /// vector M3 describes: an ordinary `mind learn` of a hostile repo could
    /// otherwise write the terminal's clipboard or repaint the screen through
    /// the resulting error message.
    #[test]
    fn hostile_ns_token_referent_is_sanitized_in_bad_reference() {
        // spec: DSC-95
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-ns-hostile-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        // OSC 52 clipboard-write sequence (ESC ] 52 ; c ; <base64> BEL), naming a
        // sibling ("evil") that does not exist in this source.
        let payload = "\x1b]52;c;UEFZTE9BRA==\x07evil";
        std::fs::write(
            staging.join("SKILL.md"),
            format!("# hello\n{{{{ns:{payload}}}}}\n"),
        )
        .unwrap();

        let item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            Vec::new(),
        );
        let siblings = vec![item.clone()]; // no "evil..." sibling

        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        let crate::error::MindError::BadReference { referent, .. } = &err else {
            panic!("expected a BadReference, got {err:?}");
        };
        assert!(
            !referent.contains('\x1b') && !referent.contains('\u{07}'),
            "the referent must not carry the raw ESC/BEL bytes of the OSC \
             payload: {referent:?}"
        );
        // Still actionable: the sibling name that failed to resolve survives
        // sanitizing (it sits in a run of plain letters).
        assert!(
            referent.contains("evil"),
            "the referent must still name enough of the token to be \
             actionable: {referent:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    /// A `requires:` entry carrying a raw ANSI escape (not merely a typo'd
    /// name) must not reach `BadReference.referent` unsanitized either -- the
    /// same construction-site discipline as the `{{ns:}}` case above, but for
    /// the `bad_requires` closure.
    #[test]
    fn hostile_requires_entry_referent_is_sanitized_in_bad_reference() {
        // spec: DSC-95
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-requires-hostile-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        let hostile_entry = "agent:nonexistent\x1b[31mRED\x1b[0m";
        let item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec![hostile_entry.to_string()],
        );
        let siblings = vec![item.clone()]; // no matching sibling

        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        let crate::error::MindError::BadReference { referent, .. } = &err else {
            panic!("expected a BadReference, got {err:?}");
        };
        assert!(
            !referent.contains('\x1b'),
            "a hostile requires entry must not leak a raw ESC byte into the \
             referent: {referent:?}"
        );
        assert!(
            referent.contains("agent:nonexistent") && referent.contains("RED"),
            "the referent must still name the entry: {referent:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    /// Same discipline for `expand:` entries (the `bad_expand` closure), on
    /// both the unsafe-path and the missing-file branches.
    #[test]
    fn hostile_expand_entry_referent_is_sanitized_in_bad_reference() {
        // spec: DSC-95
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-expand-hostile-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hi\n").unwrap();

        let hostile_entry = "resources/missing\x1b[31mRED\x1b[0m.py";
        let item = skill_item_expand(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec![hostile_entry.to_string()],
        );
        let siblings = vec![item.clone()];
        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        let crate::error::MindError::BadReference { referent, .. } = &err else {
            panic!("expected a BadReference, got {err:?}");
        };
        assert!(
            !referent.contains('\x1b'),
            "a hostile expand entry must not leak a raw ESC byte into the \
             referent: {referent:?}"
        );
        assert!(
            referent.contains("resources/missing") && referent.contains("RED"),
            "the referent must still name the entry: {referent:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    /// `in_source` is the raw source name (for a local-path meld, a directory
    /// name), which is just as unvalidated as `referent`. This pins it is
    /// sanitized at the same `bad_ref` construction site.
    #[test]
    fn hostile_source_name_is_sanitized_as_in_source_in_bad_reference() {
        // spec: DSC-95
        let n = N.fetch_add(1, Ordering::SeqCst);
        let staging =
            std::env::temp_dir().join(format!("mind-in-source-hostile-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("SKILL.md"), "# hello\n").unwrap();

        let mut item = skill_item_at(
            "review",
            std::path::PathBuf::from("/src/skills/review"),
            vec!["agent:nonexistent".to_string()],
        );
        item.source = "local\x1b[31m/test/repo\x1b[0m".to_string();
        let siblings = vec![item.clone()];

        let err = expand_references(&staging, &item, &siblings, std::path::Path::new("/store"))
            .unwrap_err();
        let crate::error::MindError::BadReference { in_source, .. } = &err else {
            panic!("expected a BadReference, got {err:?}");
        };
        assert!(
            !in_source.contains('\x1b'),
            "in_source must not leak a raw ESC byte from the source name: \
             {in_source:?}"
        );
        assert!(
            in_source.contains("local") && in_source.contains("test/repo"),
            "in_source must still name the source: {in_source:?}"
        );
        let _ = std::fs::remove_dir_all(&staging);
    }

    // ---- LIFE-43: forced-install transactional stash/restore ---------------

    /// A forced install that clobbers a foreign file at the first link target
    /// but fails on a later link must leave the original foreign file restored
    /// and the store copy rolled back (LIFE-43, LIFE-4).
    ///
    /// Two lobes are wired via config.toml: the first is a valid directory
    /// containing a pre-existing foreign file; the second has a regular file as
    /// its parent component, so `mkdir_p` inside `ensure_link` fails with ENOTDIR.
    #[cfg(unix)]
    #[test]
    fn force_install_rollback_restores_stashed_foreign_target() {
        // spec: LIFE-43
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-life43-e2e-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mind_home = base.join("mind");
        let lobe1 = base.join("lobe1");
        // A regular file: using a subdirectory of it as a lobe causes ENOTDIR.
        let blocker = base.join("not-a-dir");

        std::fs::create_dir_all(&mind_home).unwrap();
        std::fs::create_dir_all(&lobe1).unwrap();
        std::fs::write(&blocker, b"i-am-a-regular-file").unwrap();

        let lobe2 = blocker.join("lobe2");

        // Config with two lobes; no env var mutation needed.
        let cfg = format!(
            "lobes = [\"{}\", \"{}\"]\n",
            lobe1.to_str().unwrap(),
            lobe2.to_str().unwrap(),
        );
        std::fs::write(mind_home.join("config.toml"), cfg.as_bytes()).unwrap();

        let paths = Paths::new(mind_home.clone(), lobe1.clone());

        // Place a foreign regular file at lobe1's agent link location.
        let agents_dir = lobe1.join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        let foreign_path = agents_dir.join("myagent.md");
        let foreign_content = b"foreign content - must survive the rollback";
        std::fs::write(&foreign_path, foreign_content).unwrap();

        // Source file for the catalog item.
        let src_file = base.join("myagent.md");
        std::fs::write(&src_file, b"# My Agent\n").unwrap();

        let item = CatalogItem {
            kind: ItemKind::Agent,
            name: "myagent".to_string(),
            source: "local/test".to_string(),
            prefix: None,
            path: src_file,
            description: None,
            when_to_use: None,
            link_rel: None, // defaults to agents/myagent.md under each lobe
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        };

        // force=true: lobe1's link is stashed then overwritten with a symlink;
        // lobe2's link fails (mkdir_p into a regular file is ENOTDIR); rollback
        // must restore the stash to lobe1's link path.
        let result = install(
            &paths,
            &item,
            "abc",
            std::slice::from_ref(&item),
            true,
            false,
            &crate::hook::HookEnv::default(),
        );

        assert!(
            result.is_err(),
            "install must fail when a later link cannot be created: {result:?}"
        );

        // Foreign file must be restored at its original path (LIFE-43).
        let meta = std::fs::symlink_metadata(&foreign_path)
            .expect("foreign file must exist at original path after rollback (LIFE-43)");
        assert!(
            !meta.file_type().is_symlink(),
            "restored path must be a regular file, not a symlink (LIFE-43)"
        );
        assert_eq!(
            std::fs::read(&foreign_path).unwrap(),
            foreign_content,
            "restored file must have original content (LIFE-43)"
        );

        // Store copy must be absent (LIFE-4 rollback).
        let store_path = mind_home.join("store").join("agent").join("myagent");
        assert!(
            !store_path.exists(),
            "store copy must be absent after rollback: {store_path:?}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    // ---- NS-28: effective-name safety ------------------------------------------

    /// An effective name that is empty, absolute, traverses upward, or carries a
    /// NUL is refused before any path is built.
    #[test]
    fn install_refuses_unsafe_effective_names() {
        // spec: NS-28
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("mind-unsafe-name-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mind_home = base.join("mind");
        let lobe = base.join("lobe");
        std::fs::create_dir_all(&mind_home).unwrap();
        std::fs::create_dir_all(&lobe).unwrap();
        let src_file = base.join("x.md");
        std::fs::write(&src_file, b"# X\n").unwrap();
        let paths = Paths::new(mind_home.clone(), lobe);

        for bad in ["", "../evil", "/abs", "a/../b", "a\0b"] {
            let item = agent_item_at(bad, src_file.clone());
            let err = install(
                &paths,
                &item,
                "abc",
                std::slice::from_ref(&item),
                false,
                false,
                &crate::hook::HookEnv::default(),
            )
            .unwrap_err();
            assert!(
                matches!(&err, MindError::UnsafeName { name } if name == bad),
                "{bad:?} must be refused as UnsafeName, got {err:?}"
            );
        }
        assert!(
            !mind_home.join("store").exists(),
            "a refused name must not touch the store"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    // ---- LOBE-6: an unreadable lobe is skipped, not fatal ---------------------

    /// A lobe whose `agents` directory denies all access (mode 0), with the
    /// store copy and an `InstalledItem` recording a link inside it.
    #[cfg(unix)]
    struct DeniedLobe {
        base: std::path::PathBuf,
        paths: Paths,
        item: CatalogItem,
        link: std::path::PathBuf,
        agents: std::path::PathBuf,
    }

    #[cfg(unix)]
    impl DeniedLobe {
        fn new(tag: &str) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let n = N.fetch_add(1, Ordering::SeqCst);
            let base = std::env::temp_dir().join(format!("mind-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let mind_home = base.join("mind");
            let lobe = base.join("lobe");
            let agents = lobe.join("agents");
            std::fs::create_dir_all(&mind_home).unwrap();
            std::fs::create_dir_all(&agents).unwrap();
            let src_file = base.join("myagent.md");
            std::fs::write(&src_file, b"# My Agent\n").unwrap();
            let link = agents.join("myagent.md");
            let paths = Paths::new(mind_home, lobe);
            let item = agent_item_at("myagent", src_file);
            let denied = Self {
                base,
                paths,
                item,
                link,
                agents,
            };
            std::fs::set_permissions(&denied.agents, std::fs::Permissions::from_mode(0o000))
                .unwrap();
            denied
        }

        fn allow(&self) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.agents, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[cfg(unix)]
    impl Drop for DeniedLobe {
        fn drop(&mut self) {
            self.allow();
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[cfg(unix)]
    fn running_as_root() -> bool {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() == 0 }
    }

    #[cfg(unix)]
    fn installed_for(d: &DeniedLobe, links: Vec<String>) -> InstalledItem {
        InstalledItem {
            kind: ItemKind::Agent,
            name: "myagent".to_string(),
            bare_name: "myagent".to_string(),
            source: "local/test".to_string(),
            commit: "abc".to_string(),
            hash: "deadbeef".to_string(),
            store: "store/agent/myagent".to_string(),
            links,
            description: None,
            install_hooks: Vec::new(),
            dropped_requires: Vec::new(),
            profiles: Vec::new(),
            explicit: false,
            version: None,
            lobe: Some(d.paths.claude_home.to_string_lossy().into_owned()),
        }
    }

    #[cfg(unix)]
    #[test]
    fn install_skips_a_lobe_it_cannot_read_and_still_installs() {
        // spec: LOBE-6
        if running_as_root() {
            return;
        }
        let d = DeniedLobe::new("denied-install");
        let item = &d.item;
        for force in [false, true] {
            let got = install(
                &d.paths,
                item,
                "abc",
                std::slice::from_ref(item),
                force,
                false,
                &crate::hook::HookEnv::default(),
            )
            .unwrap_or_else(|e| panic!("force={force}: an unreadable lobe must be skipped: {e:?}"));
            assert!(
                got.links.is_empty(),
                "force={force}: no link is recorded for the skipped lobe: {:?}",
                got.links
            );
            assert!(
                d.paths
                    .mind_home
                    .join("store")
                    .join("agent")
                    .join("myagent")
                    .exists(),
                "force={force}: the store copy is still installed"
            );
        }
        d.allow();
        assert!(
            std::fs::symlink_metadata(&d.link).is_err(),
            "no link was created in the skipped lobe"
        );
    }

    #[cfg(unix)]
    #[test]
    fn relink_skips_a_link_it_cannot_check() {
        // spec: LOBE-6
        if running_as_root() {
            return;
        }
        let d = DeniedLobe::new("denied-relink");
        let store = d.paths.mind_home.join("store/agent/myagent");
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::write(&store, b"# My Agent\n").unwrap();
        let item = installed_for(&d, vec![d.link.to_string_lossy().into_owned()]);
        let fixed = relink(&d.paths, &item).expect("an unwritable lobe is skipped, not an error");
        assert_eq!(fixed, 0, "nothing could be repaired in the denied lobe");
    }

    #[cfg(unix)]
    #[test]
    fn uninstall_leaves_a_link_it_cannot_reach_and_removes_the_store() {
        // spec: LOBE-6
        if running_as_root() {
            return;
        }
        let d = DeniedLobe::new("denied-uninstall");
        let store = d.paths.mind_home.join("store/agent/myagent");
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::write(&store, b"# My Agent\n").unwrap();
        let item = installed_for(&d, vec![d.link.to_string_lossy().into_owned()]);
        uninstall(&d.paths, &item).expect("an unwritable lobe is skipped, not an error");
        assert!(
            std::fs::symlink_metadata(&store).is_err(),
            "the store copy is removed even when a link cannot be"
        );
    }

    // ---- LIFE-44: uninstall path confinement checks --------------------------

    /// The bug this fix closes: canonicalizing a recorded link straight
    /// through the symlink it names resolves to the store target, which is
    /// never under an agent home, making `is_confined_under_any` permanently
    /// false for any link that still exists on disk. Canonicalizing only the
    /// link's PARENT directory (this crate's `canonicalize_link_parent`) keeps
    /// the comparison anchored at the lobe location instead.
    #[cfg(unix)]
    #[test]
    fn canonicalize_link_parent_resolves_the_parent_not_the_symlink_target() {
        // spec: LIFE-44
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-life44-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lobe = base.join("lobe");
        let store = base.join("mind/store/skill/x");
        std::fs::create_dir_all(&lobe).unwrap();
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("SKILL.md"), b"x").unwrap();

        let link = lobe.join("x");
        std::os::unix::fs::symlink(&store, &link).unwrap();

        let canon_lobe = lobe.canonicalize().unwrap();

        // The FIX: canonicalizing the link's parent keeps the result under
        // the lobe, with the link's own file name preserved as the last
        // component.
        let canon = canonicalize_link_parent(&link);
        assert!(
            canon.starts_with(&canon_lobe),
            "canonicalize_link_parent must stay under the lobe (the link's \
             parent), not follow the symlink into the store: {canon:?}"
        );
        assert_eq!(canon.file_name(), Some(std::ffi::OsStr::new("x")));

        // Sanity/contrast: the OLD, buggy approach -- canonicalizing the link
        // itself -- resolves through the symlink into the store instead, so it
        // is NOT under the lobe. This pins that the bug this test guards
        // against is real, not a strawman.
        let old_buggy_approach = link.canonicalize().unwrap();
        assert!(
            !old_buggy_approach.starts_with(&canon_lobe),
            "sanity: canonicalizing straight through the symlink must NOT stay \
             under the lobe -- this is the LIFE-44 bug the fix avoids: {old_buggy_approach:?}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn is_confined_under_accepts_child_paths() {
        // spec: LIFE-44
        let root = std::path::Path::new("/home/user/.mind/store");
        assert!(
            is_confined_under(
                std::path::Path::new("/home/user/.mind/store/skill/review"),
                root
            ),
            "a child of the root must be confined"
        );
        assert!(
            is_confined_under(root, root),
            "the root itself must be accepted"
        );
    }

    #[test]
    fn is_confined_under_rejects_parent_dir_components() {
        // spec: LIFE-44 -- a `..` component in the recorded path is a violation
        // regardless of where the path appears to start with the root.
        let root = std::path::Path::new("/home/user/.mind/store");
        // Lexically starts with root but contains `..` -> must be rejected.
        assert!(
            !is_confined_under(
                std::path::Path::new("/home/user/.mind/store/skill/../../../etc/passwd"),
                root
            ),
            "path with .. must be rejected even if it starts with the root"
        );
        // A plain `..` relative path must be rejected too.
        assert!(
            !is_confined_under(std::path::Path::new("../outside"), root),
            "relative path with leading .. must be rejected"
        );
    }

    #[test]
    fn is_confined_under_rejects_sibling_paths() {
        // spec: LIFE-44
        let root = std::path::Path::new("/home/user/.mind/store");
        assert!(
            !is_confined_under(std::path::Path::new("/home/user/.claude/skills/x"), root),
            "a path outside the root must be rejected"
        );
        // A path that is a proper prefix of the root in string terms but not a
        // child in path-component terms must also be rejected.
        assert!(
            !is_confined_under(std::path::Path::new("/home/user/.mind"), root),
            "a parent of the root must be rejected"
        );
    }

    /// A source tree containing a symlink (e.g. pointing to a secret outside
    /// the tree) must be rejected by `copy_recursive` with a clear error that
    /// names the offending path (LIFE-42). The caller (`install`) discards the
    /// staging directory on any error, so the partial copy is cleaned up there.
    #[cfg(unix)]
    #[test]
    fn copy_recursive_rejects_symlink_in_source_tree() {
        // spec: LIFE-42
        let n = N.fetch_add(1, Ordering::SeqCst);
        let src = std::env::temp_dir().join(format!("mind-cplink-src-{}-{n}", std::process::id()));
        let dst = std::env::temp_dir().join(format!("mind-cplink-dst-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("ok.txt"), b"normal").unwrap();
        // A symlink to /etc/passwd simulates a crafted source attempting to
        // exfiltrate a secret file outside the item tree.
        std::os::unix::fs::symlink("/etc/passwd", src.join("evil")).unwrap();

        let result = copy_recursive(&src, &dst);

        assert!(
            result.is_err(),
            "copy_recursive must reject a source tree containing a symlink"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("symlink"),
            "error message must mention 'symlink': {msg}"
        );
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    /// A source tree nested deeper than the LIFE-52 cap fails with a
    /// structured error instead of overflowing the stack.
    #[test]
    fn copy_recursive_depth_caps_a_pathological_tree() {
        // spec: LIFE-52
        let n = N.fetch_add(1, Ordering::SeqCst);
        let src = std::env::temp_dir().join(format!("mind-cpdeep-src-{}-{n}", std::process::id()));
        let dst = std::env::temp_dir().join(format!("mind-cpdeep-dst-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let mut deep = src.clone();
        for _ in 0..(MAX_ITEM_TREE_DEPTH + 2) {
            deep.push("d");
        }
        std::fs::create_dir_all(&deep).unwrap();

        let result = copy_recursive(&src, &dst);

        assert!(
            result.is_err(),
            "copy_recursive must refuse a tree deeper than the cap"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("nested directories"),
            "error message must name the depth cap: {msg}"
        );
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[cfg(unix)]
    #[test]
    fn collect_files_does_not_follow_symlinks() {
        // spec: DSC-124
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-collect-nf-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let item = base.join("item");
        let outside = base.join("outside");
        std::fs::create_dir_all(&item).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(item.join("a.md"), "x").unwrap();
        std::fs::write(outside.join("b.md"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, item.join("out")).unwrap();
        std::os::unix::fs::symlink(".", item.join("loop")).unwrap();

        let mut files = Vec::new();
        collect_files(&item, &mut files).unwrap();
        assert_eq!(files, vec![item.join("a.md")]);
        let _ = std::fs::remove_dir_all(&base);
    }

    // ---- IGN-10: copy/hash agreement on symlink classification ---------------

    /// A symlink pointing at a directory is classified with `symlink_metadata`
    /// (no-follow), same as the hash walk, so it is never a directory to the
    /// ignore matcher. A no-slash pattern matches an entry regardless of
    /// `is_dir`, so it excludes the symlink from both the copy and the hash
    /// identically, and the excluded entry contributes nothing to either.
    #[cfg(unix)]
    #[test]
    fn symlink_to_dir_ignored_by_no_slash_pattern_is_skipped_by_copy_and_hash() {
        // spec: IGN-10 LIFE-42
        let n = N.fetch_add(1, Ordering::SeqCst);
        let src = std::env::temp_dir().join(format!(
            "mind-symdir-noslash-src-{}-{n}",
            std::process::id()
        ));
        let dst = std::env::temp_dir().join(format!(
            "mind-symdir-noslash-dst-{}-{n}",
            std::process::id()
        ));
        let target = std::env::temp_dir().join(format!(
            "mind-symdir-noslash-tgt-{}-{n}",
            std::process::id()
        ));
        let reference = std::env::temp_dir().join(format!(
            "mind-symdir-noslash-ref-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_dir_all(&target);
        let _ = std::fs::remove_dir_all(&reference);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("keep.txt"), b"kept").unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("inner.txt"), b"outside the item").unwrap();
        std::os::unix::fs::symlink(&target, src.join("scratch")).unwrap();

        // Reference tree: what the item looks like with "scratch" absent
        // entirely, i.e. what the hash must equal if "scratch" contributes
        // nothing.
        std::fs::create_dir_all(&reference).unwrap();
        std::fs::write(reference.join("keep.txt"), b"kept").unwrap();

        let ignore = IgnoreSet::new(&["scratch".to_string()], "skill:t").unwrap();

        copy_recursive_ignoring(&src, &dst, &ignore)
            .expect("a no-slash pattern excludes the symlink before LIFE-42's check ever sees it");
        assert!(
            std::fs::symlink_metadata(dst.join("scratch")).is_err(),
            "the ignored symlink must not be copied"
        );
        assert!(dst.join("keep.txt").is_file());

        let hash_with_scratch =
            hash_path_ignoring(&src, &ignore).expect("hash walk must also skip the symlink");
        let hash_without_scratch = hash_path_ignoring(&reference, &IgnoreSet::default())
            .expect("reference tree hashes cleanly");
        assert_eq!(
            hash_with_scratch, hash_without_scratch,
            "an ignored symlink must contribute nothing to the hash (IGN-10)"
        );

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_dir_all(&target);
        let _ = std::fs::remove_dir_all(&reference);
    }

    fn clone_copy_base(label: &str) -> std::path::PathBuf {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("mind-clonecopy-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        base
    }

    /// Run a clone copy under a deadline, so a hang fails the test.
    fn bounded_clone_copy(src: &Path, dst: &Path) -> Result<Vec<std::path::PathBuf>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (s, d) = (src.to_path_buf(), dst.to_path_buf());
        std::thread::spawn(move || {
            let _ = tx.send(copy_tree_keeping_links(&s, &d));
        });
        rx.recv_timeout(std::time::Duration::from_secs(20))
            .expect("the clone copy hung")
    }

    /// A clone copy recreates a FIFO with its permission bits, never opening
    /// it, and skips a socket, returning its path for the caller to report.
    /// Regular files, symlinks, and nested directories copy as before.
    #[cfg(unix)]
    #[test]
    fn clone_copy_recreates_a_fifo_and_skips_a_socket() {
        // spec: HOME-18
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::{FileTypeExt, PermissionsExt};
        let base = clone_copy_base("special");
        let src = base.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub").join("f.txt"), b"data").unwrap();
        std::os::unix::fs::symlink("sub/f.txt", src.join("link")).unwrap();
        let pipe = std::ffi::CString::new(src.join("pipe").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o640) }, 0, "mkfifo");
        std::fs::set_permissions(src.join("pipe"), std::fs::Permissions::from_mode(0o640)).unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(src.join("sock")).unwrap();

        let dst = base.join("dst");
        let skipped = bounded_clone_copy(&src, &dst).expect("the copy succeeds");

        assert_eq!(
            skipped,
            vec![src.join("sock")],
            "only the socket is skipped"
        );
        assert!(std::fs::symlink_metadata(dst.join("sock")).is_err());
        let fifo = std::fs::symlink_metadata(dst.join("pipe")).unwrap();
        assert!(
            fifo.file_type().is_fifo(),
            "the FIFO is recreated as a FIFO"
        );
        assert_eq!(fifo.permissions().mode() & 0o7777, 0o640);
        assert_eq!(
            std::fs::read(dst.join("sub").join("f.txt")).unwrap(),
            b"data"
        );
        assert_eq!(
            std::fs::read_link(dst.join("link")).unwrap(),
            Path::new("sub/f.txt")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The clone copy's depth cap admits nesting far past the item cap, as a
    /// whole repository needs, and refuses a tree past its own cap. Linux only:
    /// the tree is built and walked by full path, and macOS's 1024-byte
    /// `PATH_MAX` refuses a path this deep before the cap can be reached.
    #[cfg(target_os = "linux")]
    #[test]
    fn clone_copy_depth_cap_admits_real_repos_and_stops_pathological_ones() {
        // spec: HOME-18
        let nest = |root: &Path, levels: usize| {
            let mut p = root.to_path_buf();
            for _ in 0..levels {
                p.push("d");
            }
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("leaf.txt"), b"leaf").unwrap();
            p
        };

        let base = clone_copy_base("deep-ok");
        let src = base.join("src");
        let levels = MAX_ITEM_TREE_DEPTH * 4;
        let leaf = nest(&src, levels);
        let dst = base.join("dst");
        bounded_clone_copy(&src, &dst).expect("a tree past the item cap still copies");
        let copied = dst.join(leaf.strip_prefix(&src).unwrap()).join("leaf.txt");
        assert_eq!(std::fs::read(copied).unwrap(), b"leaf");
        let _ = std::fs::remove_dir_all(&base);

        let base = clone_copy_base("deep-bad");
        let src = base.join("src");
        nest(&src, MAX_CLONE_TREE_DEPTH + 2);
        let err = bounded_clone_copy(&src, &base.join("dst"))
            .expect_err("a tree past the clone cap is refused");
        assert!(err.to_string().contains("nested directories"), "{err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The file copy both tree copies use checks the handle it opened, so an
    /// entry swapped for a FIFO after the walk's type check is refused rather
    /// than blocking the open; a regular file keeps its permission bits.
    #[cfg(unix)]
    #[test]
    fn copy_regular_file_refuses_a_swapped_in_fifo_and_keeps_modes() {
        // spec: LIFE-65 HOME-18
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        let base = clone_copy_base("regular");
        let src = base.join("src");
        let pipe = src.join("pipe");
        let c = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0, "mkfifo");

        let (tx, rx) = std::sync::mpsc::channel();
        let (s, d) = (pipe.clone(), base.join("out"));
        std::thread::spawn(move || {
            let _ = tx.send(copy_regular_file(&s, &d));
        });
        let err = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("copying a FIFO hung")
            .expect_err("a FIFO must be refused");
        assert!(err.to_string().contains("not a regular file"), "{err}");

        let exe = src.join("run.sh");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o750)).unwrap();
        let out = base.join("run.sh");
        copy_regular_file(&exe, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), b"#!/bin/sh\n");
        let mode = std::fs::metadata(&out).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o750);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A FIFO in an item tree is refused by the install copy from its file type
    /// alone. `fs::copy` opens its source before checking the type, and opening
    /// a FIFO for reading blocks until a writer appears, so without the check
    /// the copy never returns.
    #[cfg(unix)]
    #[test]
    fn copy_refuses_a_fifo_without_opening_it() {
        // spec: LIFE-65
        use std::os::unix::ffi::OsStrExt;
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-fifo-copy-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("SKILL.md"), b"x").unwrap();
        let pipe = std::ffi::CString::new(src.join("pipe").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o644) }, 0, "mkfifo");

        let (tx, rx) = std::sync::mpsc::channel();
        let (s, d) = (src.clone(), base.join("dst"));
        std::thread::spawn(move || {
            let _ = tx.send(copy_recursive_ignoring(&s, &d, &IgnoreSet::builtin()));
        });
        let res = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("copying a tree holding a FIFO hung");
        let err = res.expect_err("a FIFO must be refused");
        assert!(err.to_string().contains("not a regular file"), "{err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A directory-only ignore rule does NOT match a symlink pointing at a
    /// directory, because `is_dir` comes from `symlink_metadata` (no-follow)
    /// rather than a following `is_dir()`. So the entry is never skipped by a
    /// `name/` rule (nor by any of the four built-ins) and instead reaches
    /// LIFE-42's symlink rejection, hard-failing the install exactly as it
    /// would without any ignore rule in play.
    #[cfg(unix)]
    #[test]
    fn symlink_to_dir_not_matched_by_dir_only_pattern_hard_fails_life42() {
        // spec: IGN-10 LIFE-42
        let n = N.fetch_add(1, Ordering::SeqCst);
        let src =
            std::env::temp_dir().join(format!("mind-symdir-slash-src-{}-{n}", std::process::id()));
        let dst =
            std::env::temp_dir().join(format!("mind-symdir-slash-dst-{}-{n}", std::process::id()));
        let target =
            std::env::temp_dir().join(format!("mind-symdir-slash-tgt-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_dir_all(&target);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("keep.txt"), b"kept").unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, src.join("scratch")).unwrap();

        let ignore = IgnoreSet::new(&["scratch/".to_string()], "skill:t").unwrap();

        let result = copy_recursive_ignoring(&src, &dst, &ignore);
        assert!(
            result.is_err(),
            "a directory-only rule must not exclude a symlink named `scratch`; the \
             install must hard-fail on it via LIFE-42 rather than silently install it"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("symlink"),
            "the failure must be the LIFE-42 symlink rejection: {msg}"
        );

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_dir_all(&target);
    }

    /// For a tree mixing plain files, a nested directory, and a symlink
    /// excluded by an ignore rule, the copy and the hash walk must agree on
    /// exactly which entries survive: hashing the copied output (no further
    /// ignores needed, since the excluded entry was never copied) must equal
    /// hashing the source tree through the real ignore set.
    #[cfg(unix)]
    #[test]
    fn copy_and_hash_agree_on_file_set_for_mixed_tree() {
        // spec: IGN-10
        let n = N.fetch_add(1, Ordering::SeqCst);
        let src = std::env::temp_dir().join(format!("mind-mixed-src-{}-{n}", std::process::id()));
        let dst = std::env::temp_dir().join(format!("mind-mixed-dst-{}-{n}", std::process::id()));
        let target =
            std::env::temp_dir().join(format!("mind-mixed-tgt-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_dir_all(&target);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("top.txt"), b"top level").unwrap();
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/nested.txt"), b"nested content").unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("outside.txt"), b"must never appear").unwrap();
        std::os::unix::fs::symlink(&target, src.join("link")).unwrap();

        // "link" (no trailing slash) matches the symlink whether or not it is
        // classified as a directory, so both walks must skip it identically.
        let ignore = IgnoreSet::new(&["link".to_string()], "skill:t").unwrap();

        copy_recursive_ignoring(&src, &dst, &ignore)
            .expect("the symlink is ignored, so it never reaches the LIFE-42 check");
        assert!(
            std::fs::symlink_metadata(dst.join("link")).is_err(),
            "the ignored symlink must not be copied"
        );
        assert!(dst.join("top.txt").is_file());
        assert!(dst.join("sub").join("nested.txt").is_file());

        let hash_src = hash_path_ignoring(&src, &ignore)
            .expect("source hashes cleanly with the symlink excluded");
        let hash_dst = hash_path_ignoring(&dst, &IgnoreSet::default())
            .expect("copied output has no symlink left to trip over");
        assert_eq!(
            hash_src, hash_dst,
            "the copy and the hash walk must agree on the resulting file set (IGN-10)"
        );

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_dir_all(&target);
    }
}
