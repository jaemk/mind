//! `mind absorb`: claim an unmanaged lobe item into a managed source.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::resolve::{is_glob, parse_item_ref};
use crate::sanitize::{display_path, strip_ansi};
use crate::source::{Registry, parse_spec};
use crate::unmanaged::UnmanagedItem;

use super::learn::{
    Clobber, InstallFlow, LearnTarget, Selection, learn_collecting, learn_selected,
};
use super::meld::{check_policy, is_melded, meld};
use super::shared::{
    MutationResult, confirm, json_confirmation_action, out_ctx, print_json, refuse_not_allowed,
};
use super::unmeld::unmeld_one;

/// The catalog item matching an installed item by stable identity (source, kind,
/// bare name), used to read its live uninstall hooks (HOOK-82/86; nothing is
/// recorded for them, HOOK-84). `None` when the item is gone from the catalog.
pub(super) fn item_catalog_match<'a>(
    catalog: &'a [CatalogItem],
    item: &crate::manifest::InstalledItem,
) -> Option<&'a CatalogItem> {
    catalog
        .iter()
        .find(|c| c.kind == item.kind && c.name == item.bare_name && c.source == item.source)
}

/// Derive the convention path for a `(kind, name)` pair within a source root,
/// relative to that root. Used by `absorb` to know where to move an item.
///
/// - skill   -> `skills/<name>/`  (returns a directory path)
/// - agent   -> `agents/<name>.md`
/// - rule    -> `rules/<name>.md`
/// - command -> `commands/<name>.md` (CMD-8)
/// - workflow -> `workflows/<name>.js` (WF-50)
///
/// A tool or resource is never unmanaged (each is store-only, so it is never
/// linked into a lobe for `absorb` to find), and panics.
fn convention_path_in_root(root: &Path, kind: ItemKind, name: &str) -> PathBuf {
    match kind {
        ItemKind::Skill => root.join("skills").join(name),
        ItemKind::Agent => root.join("agents").join(format!("{name}.md")),
        ItemKind::Rule => root.join("rules").join(format!("{name}.md")),
        // spec: CMD-8
        ItemKind::Command => root.join("commands").join(format!("{name}.md")),
        // spec: WF-50
        ItemKind::Workflow => root.join("workflows").join(format!("{name}.js")),
        ItemKind::Tool => panic!("tools are never unmanaged; absorb should not reach this"),
        // spec: RES-8
        ItemKind::Resource => {
            panic!("resources are never unmanaged; absorb should not reach this")
        }
    }
}

/// Resolve the FIRST effective scan root for a source at `dest_path`.
/// Mirrors catalog/ (DSC-50): `[source].roots` in `mind.toml`, or the
/// repo root if unset. Consumer `--root` overrides are not relevant here since
/// the destination may not be melded yet; we use the repo's own declaration.
///
/// The resolved root is checked for containment within `dest_path`. A roots entry
/// like `../../x` that escapes the repo is rejected with [`MindError::InvalidRoot`].
/// The check uses `canonicalize` when both paths exist, and a `..`-folding
/// normalizer otherwise (so the check catches escapes even for a not-yet-created
/// scan root directory).
fn first_scan_root(dest_path: &Path) -> Result<PathBuf> {
    let mindfile = crate::discovery::mindfile::MindToml::load(dest_path)?;
    let root_rel = mindfile
        .as_ref()
        .and_then(|m| m.source.roots.as_ref())
        .and_then(|r| r.first())
        .map(String::as_str)
        .unwrap_or(".");
    let candidate = dest_path.join(root_rel);

    // Use canonicalize when both paths exist (resolves symlinks + `..`). When the
    // candidate does not yet exist on disk, fold `..` components logically via
    // `normalize_path` so we still catch escaping roots.
    let canon_dest = std::fs::canonicalize(dest_path).unwrap_or_else(|_| dest_path.to_path_buf());
    let canon_root =
        std::fs::canonicalize(&candidate).unwrap_or_else(|_| normalize_path(&candidate));

    if !canon_root.starts_with(&canon_dest) {
        return Err(MindError::InvalidRoot {
            source_name: dest_path.to_string_lossy().into_owned(),
            root: root_rel.to_string(),
        });
    }
    Ok(candidate)
}

/// Normalize an absolute path by folding `..` components without requiring the
/// path to exist on disk. Used as a fallback when `canonicalize` fails (e.g.
/// the target does not yet exist). Only handles absolute paths; relative paths
/// are returned unchanged.
fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut components: Vec<&std::ffi::OsStr> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                // Pop the last non-root component, if any.
                if components
                    .last()
                    .is_some_and(|c| *c != std::ffi::OsStr::new("/"))
                {
                    components.pop();
                }
            }
            Component::CurDir => {
                // Skip `.` components.
            }
            _ => {
                components.push(comp.as_os_str());
            }
        }
    }
    components.iter().collect()
}

/// Resolve the destination prefix from the source's `mind.toml [source].namespace`
/// (alias/--namespace is not relevant for absorb since we are looking at the destination
/// source's declared prefix, which determines the effective name after learn).
fn dest_source_prefix(dest_path: &Path, registry: &Registry) -> Option<String> {
    // If the destination is already melded, use its recorded alias (consumer override)
    // first, then the toml prefix.
    if let Ok(spec) = parse_spec(&dest_path.to_string_lossy())
        && let Some(src) = registry.find(&spec.name)
        && let Some(alias) = src.alias.as_deref().filter(|a| !a.is_empty())
    {
        return Some(alias.to_string());
    }
    let mindfile = crate::discovery::mindfile::MindToml::load(dest_path).unwrap_or_default();
    mindfile
        .as_ref()
        .and_then(|m| m.source.prefix.clone())
        .filter(|p| !p.is_empty())
}

/// Build `absorb`'s reported `kind:name` key (the human "absorbed ... -> managed
/// as {key}" line and the `--json` `result.key` field) from the item's kind and
/// its destination-prefixed effective name.
///
/// spec: DSC-95 -- M7: `effective_name` is derived (via `crate::namespace::apply`)
/// from the unmanaged item's on-disk NAME, which comes off the lobe filesystem
/// and is NOT DSC-96-gated (that gate only runs at catalog-scan time for a
/// managed source's items, not for an unmanaged lobe entry `absorb` claims).
/// This used to compose the raw name straight into the printed/JSON key, right
/// alongside the ALREADY-sanitized `item.key().display()` used two lines away
/// in the same message -- one field sanitized, the other not, in the same
/// line. Sanitize here, at the one composition site, mirroring `item.key()
/// .display()`.
fn absorb_effective_key(kind: ItemKind, effective_name: &str) -> String {
    format!("{}:{}", kind.as_str(), strip_ansi(effective_name))
}

/// `mind absorb <ref> [--to <path>] [--force]` — claim a single unmanaged lobe
/// item into a version-controlled source and install it as a managed item.
///
/// This is the constructive inverse of `forget --unmanaged` (UNM-7).
// spec: ABS-1 ABS-2 ABS-3 ABS-4 ABS-5 ABS-6 ABS-7 ABS-8 ABS-9 ABS-10
pub fn absorb(
    paths: &Paths,
    item_ref_str: &str,
    to: Option<String>,
    force: bool,
    yes: bool,
) -> Result<()> {
    let out = crate::render::ctx();

    // ABS-1: reject glob refs before calling resolve (a glob treats the * literally
    // and would fall through to NotInstalled; we want the exact InvalidItemRef error).
    let parsed = parse_item_ref(item_ref_str)?;
    if is_glob(&parsed.name) {
        return Err(MindError::InvalidItemRef {
            name: item_ref_str.to_string(),
        });
    }

    // ABS-1: resolve to a single unmanaged item.
    let manifest = Manifest::load(paths)?;
    let unmanaged_items = crate::unmanaged::scan(paths, &manifest)?;
    let item = crate::unmanaged::resolve(&unmanaged_items, &parsed).map_err(|e| {
        match crate::resolve::resolve_installed(&manifest.items, &parsed) {
            Ok(it) if matches!(e, MindError::NotInstalled { .. }) => MindError::AbsorbManaged {
                item: it.key().display(),
                in_source: crate::sanitize::strip_ansi(&it.source),
            },
            _ => e,
        }
    })?;

    // ABS-1: tools are never unmanaged, but guard anyway.
    if item.kind == ItemKind::Tool {
        return Err(MindError::InvalidItemRef {
            name: item_ref_str.to_string(),
        });
    }

    // ABS-2: resolve destination: --to > MIND_ABSORB_TO > config.absorb_to.
    // ABS-3: if none set, prompt on TTY; non-TTY => ConfirmationRequired.
    let (dest_path, interactive_dest) = resolve_absorb_dest(paths, to, yes)?;

    // ABS-5: destination must be a git repo (or built-in personal that was just
    // created). After resolve_absorb_dest, the personal dir is already git-init'd.
    if !crate::git::is_repo(&dest_path) {
        return Err(MindError::DestinationNotRepo {
            path: display_path(&dest_path),
        });
    }

    // ABS-10: validate the destination manifest and scan root before writing
    // files or offering to save the destination.
    let scan_root = first_scan_root(&dest_path)?;
    let dest_item_path = convention_path_in_root(&scan_root, item.kind, &item.name);

    // spec: ABS-17 -- everything that would keep `learn` from installing the
    // item is refused before anything changes.
    let dest = Dest {
        spec: dest_path.to_string_lossy().into_owned(),
        path: dest_path,
    };
    let dest_source_name = parse_spec(&dest.spec)?.name;
    check_dest_policy(paths, &dest.spec)?;
    check_not_installed(paths, &dest, item)?;

    // ABS-4: offer to save absorb_to when the destination was resolved interactively.
    if interactive_dest {
        offer_save_absorb_to(paths, &dest.path, yes)?;
    }

    // ABS-6: check for a collision at the destination convention path.
    if dest_item_path.symlink_metadata().is_ok() && !force {
        return Err(MindError::AbsorbCollision {
            kind: item.kind.as_str().to_string(),
            name: strip_ansi(&item.name),
            dest_path: display_path(&dest_item_path),
        });
    }

    // --- ABS-7 prompt (BEFORE moving/deleting anything) ---
    // One item may occupy multiple lobes. We absorb from the FIRST recorded path.
    // The remaining paths are "stray copies" that `learn` replaces with the
    // managed link (Clobber::Force).
    let source_lobe_path = item
        .paths
        .first()
        .ok_or_else(|| MindError::NotInstalled {
            name: item.key().into(),
        })?
        .clone();
    let stray_paths: Vec<&PathBuf> = item.paths.iter().skip(1).collect();

    if !yes && !confirm_absorb(item, &source_lobe_path, &stray_paths, &dest_item_path)? {
        return Ok(());
    }

    // --- ABS-10: transactional destructive operations begin here ---
    //
    // The invariant: if anything fails before learn completes, the original
    // lobe entry is as it was and the manifest unchanged.
    //
    //  1. Copy the lobe item into the destination convention path (the original
    //     is still in the lobe) and commit it there. On failure the
    //     destination is put back as it was.
    //  2. Meld the destination if it is not registered yet, move the lobe entry
    //     aside to make room for learn's symlink, and learn the item. On failure
    //     the lobe entry is put back and the registration undone; the commit
    //     stays, named in a warning (ABS-12).

    // The user's files are kept aside under the destination source's mind home
    // (HOME-14), where its install writes anyway, so they survive an in-repo
    // rename.
    let aside_dir = paths
        .home_of(&dest_source_name)
        .join(".tmp")
        .join("absorb-backup");
    let commit_msg = format!("absorb {}:{}", item.kind.as_str(), item.name);
    let committed = put_in_dest(
        &source_lobe_path,
        &dest.path,
        &dest_item_path,
        &aside_dir.join("replaced"),
        &commit_msg,
    )?;

    // Remember whether THIS call registers the destination, so a later failure
    // can unwind the registration (ABS-12) without touching a pre-existing
    // source.
    let freshly_melded = !is_melded(paths, &dest.spec, None)?;
    let installed = install_from_dest(
        paths,
        &dest,
        &dest_source_name,
        item,
        &source_lobe_path,
        aside_dir.join(item.kind.as_str()).join(&item.name),
    );
    let effective_key = match installed {
        Ok(key) => key,
        Err(e) => {
            // spec: ABS-12 -- unwind a registration this call made (best-effort;
            // nothing was installed from it) and name the dest commit, which is
            // left in place because the dest repo is the user's.
            if freshly_melded && is_melded(paths, &dest.spec, None).unwrap_or(false) {
                let _ = unmeld_one(
                    paths,
                    &dest_source_name,
                    false,
                    true,
                    crate::hook::Accept::default(),
                    None,
                );
            }
            if committed {
                crate::render::warn(format!(
                    "absorb left commit '{}' in {}; remove it with git if unwanted",
                    strip_ansi(&commit_msg),
                    display_path(&dest.path)
                ));
            }
            return Err(e);
        }
    };

    if out.json {
        // ABS-11: emit exactly one structured result on stdout.
        let mut result = MutationResult::new("absorb", item_ref_str, "absorbed");
        result.key = Some(effective_key);
        return print_json(&result);
    }
    println!(
        "{} absorbed {} -> managed as {effective_key}",
        out.ok(),
        item.key().display()
    );
    Ok(())
}

/// The destination repo of an absorb.
struct Dest {
    path: PathBuf,
    /// `path` as the repo spec `meld` takes.
    spec: String,
}

/// Refuse a destination the managed policy would not let the item install from:
/// one `meld` refuses, or a registered one `learn` skips.
// spec: ABS-17 POL-11 POL-12
fn check_dest_policy(paths: &Paths, dest_spec: &str) -> Result<()> {
    let settings = paths.settings();
    let Some(policy) = settings.policy()?.filter(|p| p.lock()) else {
        return Ok(());
    };
    let source = parse_spec(dest_spec)?;
    if Registry::load(paths)?.find(&source.name).is_none() {
        return check_policy(paths, &policy, &source);
    }
    if policy.admits(&source.base_identity()) {
        return Ok(());
    }
    Err(refuse_not_allowed(paths, source.base_identity()))
}

/// The name `item` installs under from the destination, and its key.
fn dest_key(paths: &Paths, dest: &Dest, item: &UnmanagedItem) -> Result<(String, String)> {
    let prefix = dest_source_prefix(&dest.path, &Registry::load(paths)?);
    let name = crate::namespace::apply(&item.name, &prefix);
    let key = format!("{}:{name}", item.kind.as_str());
    Ok((name, key))
}

/// Refuse an item whose name from the destination is installed already: `learn`
/// leaves an installed item alone (CLI-275, DEP-23), so nothing would take the
/// place of the lobe entry.
// spec: ABS-17
fn check_not_installed(paths: &Paths, dest: &Dest, item: &UnmanagedItem) -> Result<()> {
    let (_, key) = dest_key(paths, dest, item)?;
    match Manifest::load(paths)?.items.get(&key) {
        Some(held) => Err(MindError::AbsorbNameTaken {
            item: item.key().display(),
            key: held.display_key(),
            in_source: strip_ansi(&held.source),
        }),
        None => Ok(()),
    }
}

/// Copy the lobe entry to its place in the destination repo and commit it there.
/// Returns whether there was anything to commit. On failure the destination is
/// as it was, including what `--force` was to overwrite.
// spec: ABS-5 ABS-10 ABS-13
fn put_in_dest(
    source_lobe_path: &Path,
    dest_path: &Path,
    dest_item_path: &Path,
    replaced: &Path,
    commit_msg: &str,
) -> Result<bool> {
    // --force: what is there now, back in place if this fails.
    let replaced = Aside::keep(dest_item_path, replaced)?;
    let done = copy_into_dest(source_lobe_path, dest_item_path)
        .and_then(|()| commit_dest_item(dest_path, dest_item_path, commit_msg));
    match done {
        Ok(committed) => {
            replaced.discard();
            Ok(committed)
        }
        Err(e) => {
            replaced.restore();
            Err(e)
        }
    }
}

/// Meld the destination if needed and install the item from it in place of its
/// lobe entry. Returns the key it is managed under. On failure the lobe entry is
/// as it was.
fn install_from_dest(
    paths: &Paths,
    dest: &Dest,
    dest_source_name: &str,
    item: &UnmanagedItem,
    source_lobe_path: &Path,
    aside: PathBuf,
) -> Result<String> {
    // ABS-1: meld the destination if not yet registered.
    if is_melded(paths, &dest.spec, None)? {
        record_dest_commit(paths, &dest.spec)?;
    } else {
        // absorb melds a directory, never an item link. Its summary is dropped:
        // absorb reports its own result (ABS-11).
        meld(paths, &dest.spec, crate::commands::MeldOptions::default())?;
    }
    // Again: `meld` may have asked for a namespace.
    check_not_installed(paths, dest, item)?;
    let (effective_name, _) = dest_key(paths, dest, item)?;

    // spec: ABS-12 -- a symlinked lobe entry is kept (and restored) as that
    // symlink, not as a copy of its target.
    let original = Aside::keep(source_lobe_path, &aside)?;

    // ABS-1 / ABS-8: learn the item under the destination source.
    // When `--json` is in effect use `learn_collecting` (no JSON emitted by
    // learn itself) so that absorb can emit its own single result (ABS-11).
    // In human mode the regular `learn` prints the "learned ..." line.
    let target = LearnTarget {
        source: dest_source_name.to_string(),
        key: format!("{}:{effective_name}", item.kind.as_str()),
    };
    let flow = InstallFlow {
        yes: true,               // already confirmed above
        clobber: Clobber::Force, // stray lobe copies handled by Force
        accept: crate::hook::Accept::default(),
    };
    let learned = crate::install::remove_path(source_lobe_path).and_then(|()| {
        if crate::render::ctx().json {
            learn_collecting(paths, Selection::Exact(&target), flow).map(|_| ())
        } else {
            learn_selected(paths, Selection::Exact(&target), false, flow)
        }
    });
    match learned {
        Ok(()) => {
            original.discard();
            Ok(absorb_effective_key(item.kind, &effective_name))
        }
        Err(e) => {
            original.restore();
            Err(e)
        }
    }
}

/// A copy of a file or directory of the user's (or that there was none), put
/// back when an absorb fails.
struct Aside {
    original: PathBuf,
    /// `None` when there was nothing at `original`.
    copy: Option<PathBuf>,
}

impl Aside {
    /// Copy what is at `original` to `copy`, leaving it in place.
    fn keep(original: &Path, copy: &Path) -> Result<Aside> {
        let mut aside = Aside {
            original: original.to_path_buf(),
            copy: None,
        };
        if original.symlink_metadata().is_err() {
            return Ok(aside);
        }
        crate::install::remove_path(copy)?;
        if let Some(parent) = copy.parent() {
            crate::paths::mkdir_p(parent)?;
        }
        if let Err(e) = crate::install::copy_tree_keeping_links(original, copy) {
            let _ = crate::install::remove_path(copy);
            return Err(e);
        }
        aside.copy = Some(copy.to_path_buf());
        Ok(aside)
    }

    fn discard(self) {
        if let Some(copy) = &self.copy {
            let _ = crate::install::remove_path(copy);
        }
    }

    /// Put `original` back as it was. If that fails the copy stays, named in a
    /// warning.
    // spec: ABS-10
    fn restore(self) {
        let cleared = crate::install::remove_path(&self.original);
        let Some(copy) = &self.copy else {
            return;
        };
        let put_back = cleared.and_then(|()| {
            if let Some(parent) = self.original.parent() {
                crate::paths::mkdir_p(parent)?;
            }
            crate::install::copy_tree_keeping_links(copy, &self.original).map(|_| ())
        });
        match put_back {
            Ok(()) => self.discard(),
            Err(e) => crate::render::warn(format!(
                "could not put {} back: {}; its content is in {}",
                display_path(&self.original),
                strip_ansi(&e.to_string()),
                display_path(copy)
            )),
        }
    }
}

/// The ABS-7 prompt, shown BEFORE anything is moved or deleted: say what absorb
/// will do and ask. `false` means the user declined (nothing changed).
fn confirm_absorb(
    item: &UnmanagedItem,
    source_lobe_path: &Path,
    stray_paths: &[&PathBuf],
    dest_item_path: &Path,
) -> Result<bool> {
    let out = crate::render::ctx();
    // Print what we will do.
    if !out.json {
        println!("absorb will:");
        // spec: DSC-95
        println!(
            "  move  {} -> {}",
            display_path(source_lobe_path),
            display_path(dest_item_path)
        );
        for stray in stray_paths {
            println!("  delete (stray copy) {}", display_path(stray));
        }
    }
    // C3 / ABS-7: json mode is non-interactive; treat it like non-TTY for
    // the destructive confirmation. A missing --yes refuses with
    // ConfirmationRequired regardless of whether a real TTY is attached.
    if !crate::hook::is_tty() || out.json {
        // spec: CLI-232
        return Err(MindError::ConfirmationRequired {
            action: json_confirmation_action(format!("absorbing {}", item.display_key()), out.json),
        });
    }
    if !confirm("proceed with absorb?")? {
        println!("cancelled; nothing changed");
        return Ok(false);
    }
    Ok(true)
}

/// Copy the lobe item to its destination convention path, leaving the original
/// in place.
fn copy_into_dest(source_lobe_path: &Path, dest_item_path: &Path) -> Result<()> {
    if let Some(parent) = dest_item_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| MindError::io(parent, e))?;
    }
    // --force: remove existing dest content first so copy is clean.
    crate::install::remove_path(dest_item_path)?;
    // spec: ABS-14 -- a symlinked lobe entry (UNM-1) is absorbed by its
    // target's content, but nothing inside the tree is followed: the LIFE-42
    // copier refuses a nested symlink, so a link to `~` or a cycle never
    // reaches the destination repo or its commit.
    let content_root =
        std::fs::canonicalize(source_lobe_path).map_err(|e| MindError::io(source_lobe_path, e))?;
    crate::install::copy_recursive(&content_root, dest_item_path)
}

/// Stage and commit only the item's own path in the destination repo. Returns
/// whether it differed from what is committed there.
fn commit_dest_item(dest_path: &Path, dest_item_path: &Path, commit_msg: &str) -> Result<bool> {
    let canon_dest = std::fs::canonicalize(dest_path).map_err(|e| MindError::io(dest_path, e))?;
    let canon_item =
        std::fs::canonicalize(dest_item_path).map_err(|e| MindError::io(dest_item_path, e))?;
    let rel = canon_item
        .strip_prefix(&canon_dest)
        .map_err(|_| MindError::InvalidRoot {
            source_name: dest_path.to_string_lossy().into_owned(),
            root: dest_item_path.to_string_lossy().into_owned(),
        })?;
    crate::git::commit_path(dest_path, rel, commit_msg)
}

/// For a destination that is already a source: record the commit just made
/// there, so the item is installed at the commit that holds it rather
/// than the one last synced.
// spec: ABS-16
fn record_dest_commit(paths: &Paths, dest_spec: &str) -> Result<()> {
    let name = parse_spec(dest_spec)?.name;
    let mut registry = Registry::load(paths)?;
    if let Some(source) = registry
        .sources
        .iter_mut()
        .find(|s| s.name == name && s.is_linked())
    {
        source.commit = Some(crate::git::head_commit(&source.url, Path::new(dest_spec))?);
        registry.save(paths)?;
    }
    Ok(())
}

/// A destination as given (a flag, variable, config key, or answer), made
/// absolute: a bare `lib` is a directory here, but reads as a repo spec to
/// `meld`, and a saved one must not depend on the working directory.
// spec: ABS-15
fn absolute_dest(path: &str) -> PathBuf {
    crate::source::absolutize(path).into()
}

/// Resolve the destination for `absorb` (ABS-2 / ABS-3).
///
/// Returns `(dest_path, interactive_dest)` where `interactive_dest` is true only
/// when the destination was obtained interactively (ABS-3), which triggers the
/// ABS-4 save offer.
fn resolve_absorb_dest(
    paths: &Paths,
    to_flag: Option<String>,
    yes: bool,
) -> Result<(PathBuf, bool)> {
    // ABS-2: --to flag takes precedence.
    if let Some(p) = to_flag {
        return Ok((absolute_dest(&p), false));
    }

    // ABS-2: MIND_ABSORB_TO env var is next.
    if let Some(p) = paths.settings().env().absorb_to() {
        return Ok((absolute_dest(&p.to_string_lossy()), false));
    }

    // ABS-2: absorb_to in config.toml.
    let config = paths.settings().config()?;
    if let Some(p) = config.absorb_to {
        return Ok((absolute_dest(&p), false));
    }

    // ABS-3: none set and nobody to ask, `--yes` or not.
    if !crate::hook::is_tty() || out_ctx().json {
        return Err(MindError::NoAbsorbDestination);
    }

    // Interactive: prompt, offering the built-in personal repo.
    let personal = paths.mind_home.join("personal");
    let personal_str = personal.to_string_lossy();
    let chosen = if yes {
        // With --yes, default to the built-in personal dir without prompting.
        personal.clone()
    } else {
        println!("No absorb destination configured.");
        println!("Enter a path, or press Enter to use the built-in: {personal_str}");
        print!("> ");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| MindError::io("<stdin>", e))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            personal.clone()
        } else {
            absolute_dest(trimmed)
        }
    };

    // ABS-3: create and git-init the built-in personal repo on demand.
    if chosen == personal && !personal.exists() {
        println!(
            "Creating {} and initializing git repository",
            display_path(&personal)
        );
        crate::git::git_init(&personal)?;
    }

    Ok((chosen, true))
}

/// Offer to save the chosen absorb destination as `absorb_to` in config.toml (ABS-4).
/// Only called when the destination was resolved interactively.
fn offer_save_absorb_to(paths: &Paths, dest: &Path, yes: bool) -> Result<()> {
    if yes {
        // --yes skips the prompt; save automatically.
        let mut config = paths.settings().config()?;
        config.absorb_to = Some(dest.to_string_lossy().into_owned());
        paths.ensure_layout()?;
        paths.settings().save_config(&config)?;
        return Ok(());
    }
    if !crate::hook::is_tty() {
        // Non-TTY without --yes: skip (the destination was already used this run).
        return Ok(());
    }
    // spec: CLI-257 CLI-258
    if confirm(&format!(
        "Save '{}' as absorb-to in config.toml?",
        display_path(dest)
    ))? {
        let mut config = paths.settings().config()?;
        config.absorb_to = Some(dest.to_string_lossy().into_owned());
        paths.ensure_layout()?;
        paths.settings().save_config(&config)?;
        println!("Saved absorb-to = '{}'", display_path(dest));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
