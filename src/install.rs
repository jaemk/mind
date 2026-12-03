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
mod tests;
