//! Removing and re-creating an item's links: uninstall, relink, and the lobe call-outs.

use super::*;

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
    let roots = LinkRoots::of(paths)?;

    // spec: LIFE-59 -- each removal is recorded in the transaction: a link is
    // removed with its target noted, a store copy (or a non-link entry) moves
    // to the trash, so an interruption or a later failure in the same command
    // puts the item back whole.
    let scope = crate::transaction::scope();
    let home = paths.home_of_item_store(&item.store);
    for link in &item.links {
        let p = Path::new(link);
        if !link_removable(paths, item, p, &roots) {
            continue;
        }
        // spec: LOBE-6 -- a link in a lobe that cannot be written is left in
        // place with a note rather than failing the removal.
        match remove_recorded(paths, p, &home) {
            Err(e) if e.is_unwritable() => {
                note_link_left_once(p.parent().unwrap_or(p));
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
pub(super) fn remove_recorded(paths: &Paths, path: &Path, home: &Path) -> Result<()> {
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

/// The canonicalized lobe roots an item's recorded links are confined to
/// (LIFE-44): the lobes recovery trusts (LIFE-61), which are every configured
/// lobe, a default-home source's own lobe (LOBE-3), a lobe recorded in the
/// default home's manifest, and `known-lobes`. A lobe read only from an extra
/// home's files is not one: whoever writes that home could otherwise name any
/// directory as a lobe and have `forget` remove a file in it. Lobe paths may
/// be stored relative to the cwd at config-load time while the manifest
/// records absolute link paths; canonicalizing aligns the two.
pub(super) struct LinkRoots<'a> {
    paths: &'a Paths,
    configured: Vec<PathBuf>,
    /// The others. Finding them reads the registry and the manifest, so only a
    /// link outside every configured lobe asks.
    trusted: std::cell::OnceCell<Vec<PathBuf>>,
}

impl<'a> LinkRoots<'a> {
    pub(super) fn of(paths: &'a Paths) -> Result<Self> {
        let lobes = paths.agent_homes()?;
        Ok(LinkRoots {
            paths,
            configured: lobes.iter().map(|h| canonical_or_same(&h.path)).collect(),
            trusted: std::cell::OnceCell::new(),
        })
    }

    fn hold(&self, link: &Path) -> bool {
        let link = canonicalize_link_parent(link);
        is_confined_under_any(&link, &self.configured)
            || is_confined_under_any(
                &link,
                self.trusted.get_or_init(|| {
                    let lobes = crate::transaction::TrustedLobes::of(self.paths);
                    lobes.paths().iter().map(|p| canonical_or_same(p)).collect()
                }),
            )
    }
}

/// Whether `item`'s recorded link `p` may be removed (LIFE-44); warns when not.
/// Under one of `roots`, it may unless something of the user's took its place
/// (LIFE-69). Outside them (a lobe removed from config after install leaves
/// mind's own links behind), only an absolute path with no `..` that is absent
/// or still a symlink into a store: anything else there is not mind's to
/// delete, whatever the manifest records.
pub(super) fn link_removable(
    paths: &Paths,
    item: &InstalledItem,
    p: &Path,
    roots: &LinkRoots,
) -> bool {
    let state = link_state(paths, item, p);
    if roots.hold(p) {
        // spec: LIFE-69
        if state != LinkState::Replaced {
            return true;
        }
        eprintln!(
            "mind: warning: left '{}' in place -- it is not the link mind made there",
            crate::sanitize::display_path(p)
        );
        return false;
    }
    if p.is_absolute()
        && !p.components().any(|c| c == std::path::Component::ParentDir)
        && matches!(state, LinkState::Missing | LinkState::Linked)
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
    if !link_removable(paths, item, link, &LinkRoots::of(paths)?) {
        return Ok(());
    }
    remove_journaled(paths, link, &paths.home_of_item_store(&item.store))
}

/// The lobes an upgrade of one item manages links in: every lobe in effect,
/// and the ones its source's own lobe replaces or replaced (LOBE-5). A link
/// anywhere else is in a directory that is no longer a lobe (HARN-28).
pub struct ManagedLobes {
    roots: Vec<PathBuf>,
    /// A managed policy fixes the lobes (POL-40), so it owns them all.
    locked: bool,
}

impl ManagedLobes {
    pub fn of(paths: &Paths, old: &InstalledItem) -> Result<Self> {
        let mut roots: Vec<PathBuf> = paths.agent_homes()?.into_iter().map(|h| h.path).collect();
        roots.extend(old.lobe.as_ref().map(PathBuf::from));
        if let Some(own) = paths.effective_source_lobe(&old.source)? {
            roots.push(own);
            roots.push(paths.default_lobe_path()?);
        }
        Ok(Self {
            roots: roots.iter().map(|p| canonical_or_same(p)).collect(),
            locked: paths.settings().policy()?.is_some_and(|p| p.lobes_lock()),
        })
    }

    pub fn holds(&self, link: &Path) -> bool {
        let link = canonicalize_link_parent(link);
        self.locked || self.roots.iter().any(|r| link.starts_with(r))
    }
}

/// `path` with symlinks resolved, or as given when it cannot be resolved.
pub(crate) fn canonical_or_same(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Whether one of `links` is the directory entry `link` names, however either
/// is spelled.
// spec: HARN-32
pub fn names_one_of(link: &Path, links: &[String]) -> bool {
    if links.iter().any(|l| Path::new(l) == link) {
        return true;
    }
    let link = canonicalize_link_parent(link);
    links
        .iter()
        .any(|l| canonicalize_link_parent(Path::new(l)) == link)
}

/// Where an item links inside a lobe, from the first of its recorded `links`
/// that is in one of `lobes`: as spelled, else by the directory it names. A
/// link spelled with `..` (a doctored manifest) would land outside another
/// lobe, so only plain components count.
// spec: HARN-32
pub fn link_rel_in(links: &[String], lobes: &[crate::paths::Lobe]) -> Option<String> {
    let find = |link: &Path, roots: &[PathBuf]| {
        roots
            .iter()
            .find_map(|r| link.strip_prefix(r).ok())
            .filter(|rel| is_plain_rel(rel))
            .map(|rel| rel.to_string_lossy().into_owned())
    };
    let roots: Vec<PathBuf> = lobes.iter().map(|l| l.path.clone()).collect();
    let mut spelled = links.iter().map(Path::new);
    if let Some(rel) = spelled.find_map(|l| find(l, &roots)) {
        return Some(rel);
    }
    let roots: Vec<PathBuf> = roots.iter().map(|r| canonical_or_same(r)).collect();
    let mut resolved = links.iter().map(|l| canonicalize_link_parent(Path::new(l)));
    resolved.find_map(|l| find(&l, &roots))
}

/// Whether an in-place upgrade to `new` leaves the old link `link` as it is:
/// it is outside every managed lobe, and is still right for the new copy (it
/// points at its store path, under the same file name).
// spec: HARN-28
pub fn keeps_old_link(
    paths: &Paths,
    managed: &ManagedLobes,
    link: &Path,
    new: &InstalledItem,
) -> bool {
    !managed.holds(link)
        && std::fs::read_link(link).is_ok_and(|t| t == paths.mind_home.join(&new.store))
        && (new.links.is_empty()
            || new
                .links
                .iter()
                .any(|l| Path::new(l).file_name() == link.file_name()))
}

/// Whether `path` is a symlink whose target is under some allowed home's store.
pub(crate) fn is_store_link(paths: &Paths, path: &Path) -> bool {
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

/// What is at the path of a link `mind` recorded for an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Missing,
    /// A symlink into a store, whether or not the store copy is there.
    Linked,
    /// A symlink to the item's copy in a store that is gone: the mind home has
    /// moved.
    Dangling,
    /// A file, a directory, or any other symlink. One whose target is gone may
    /// be into a volume that is not mounted.
    Replaced,
}

impl LinkState {
    /// Whether it is a link `mind` made.
    pub fn is_minds(self) -> bool {
        matches!(self, Self::Linked | Self::Dangling)
    }
}

/// Whether the symlink `link` names `item`'s copy in the store of some home:
/// `.../store/<kind>/<name>`.
fn names_store_copy(item: &InstalledItem, link: &Path) -> bool {
    let store = Path::new(&item.store);
    let home = store.ancestors().nth(3);
    let copy = home.and_then(|h| store.strip_prefix(h).ok());
    copy.is_some_and(|copy| std::fs::read_link(link).is_ok_and(|t| t.ends_with(copy)))
}

// spec: LIFE-69 LIFE-70
pub fn link_state(paths: &Paths, item: &InstalledItem, link: &Path) -> LinkState {
    let Ok(meta) = std::fs::symlink_metadata(link) else {
        return LinkState::Missing;
    };
    if !meta.file_type().is_symlink() {
        return LinkState::Replaced;
    }
    if is_store_link(paths, link) {
        return LinkState::Linked;
    }
    match link.canonicalize() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && names_store_copy(item, link) => {
            LinkState::Dangling
        }
        // The home may be spelled another way now than when the link was made.
        Ok(target)
            if paths
                .store_roots()
                .iter()
                .any(|r| target.starts_with(canonical_or_same(r))) =>
        {
            LinkState::Linked
        }
        _ => LinkState::Replaced,
    }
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
/// the lobe location instead of the store target. Where the parent is gone,
/// the part of it that exists is resolved; with none (or no parent/file-name
/// component), falls back to the raw path unchanged.
pub(crate) fn canonicalize_link_parent(link: &Path) -> PathBuf {
    let resolved = link.parent().zip(link.file_name()).and_then(|(_, name)| {
        link.ancestors().skip(1).find_map(|dir| {
            let real = dir.canonicalize().ok()?;
            let gone = link.parent()?.strip_prefix(dir).ok()?;
            Some(real.join(gone).join(name))
        })
    });
    resolved.unwrap_or_else(|| link.to_path_buf())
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
pub(super) fn is_confined_under_any(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| is_confined_under(path, root))
}

/// Recreate any missing or dangling links for an installed item, pointing at its existing
/// store copy. Returns the number of links repaired, and each link that could
/// not be made with the reason. Used by `introspect --fix`. If the store copy
/// itself is gone there is nothing to link to, so it repairs nothing (that is
/// drift for `upgrade`/`learn` to resolve, not a re-link).
///
/// Links belonging to an unreachable lobe (STO-56: the lobe's parent directory
/// no longer exists) are skipped: a vanished project should not be recreated.
pub fn relink(paths: &Paths, item: &InstalledItem) -> Result<(usize, Vec<(PathBuf, MindError)>)> {
    let mut failed = Vec::new();
    let store = paths.mind_home.join(&item.store);
    if !store.exists() {
        return Ok((0, failed));
    }
    // spec: STO-56 -- skip links whose lobe parent is gone.
    let agent_homes = paths.agent_homes()?;
    // spec: CLI-91 -- a recorded link is recreated only inside a lobe recovery
    // trusts (LIFE-61), so a doctored manifest cannot plant a link elsewhere.
    let trusted = crate::transaction::TrustedLobes::of(paths);
    let mut fixed = 0;
    for link_str in &item.links {
        let link = Path::new(link_str);
        let lost = matches!(
            link_state(paths, item, link),
            LinkState::Missing | LinkState::Dangling
        );
        if lost && !trusted.contains(link) {
            eprintln!(
                "mind: warning: not recreating '{}' -- path is outside every known lobe",
                crate::sanitize::display_path(link)
            );
            continue;
        }
        // Determine if this link belongs to a reachable lobe. If it is not under
        // any configured lobe path, assume reachable (fallback preserves behavior).
        let reachable = agent_homes
            .iter()
            .find(|lobe| link.starts_with(&lobe.path))
            .is_none_or(|lobe| lobe.reachable());
        if !reachable {
            continue;
        }
        if lost {
            match ensure_link(&store, link) {
                Ok(()) => fixed += 1,
                // spec: LOBE-6 -- left missing (and reported so) with a note.
                Err(e) if e.is_unwritable() => {
                    note_unwritable_lobe_once(link.parent().unwrap_or(link));
                }
                // spec: CLI-300
                Err(e) => failed.push((link.to_path_buf(), e)),
            }
        }
    }
    Ok((fixed, failed))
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
    let link_rel = link_rel_in(&item.links, &agent_homes);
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
        if names_one_of(&expected, &item.links) {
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

/// Whether `rel` is made only of plain path components: no `..`, `.`, or root,
/// so joining it under a lobe stays in that lobe.
pub(crate) fn is_plain_rel(rel: &Path) -> bool {
    rel.components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Lobe paths already reported unreachable this process (HARN-16), so the note
/// is printed once per lobe rather than once per skipped item.
pub(super) static WARNED_UNREACHABLE_LOBES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// Print a one-time (per-process) note when a configured lobe is skipped at
/// install time because its parent directory does not exist (STO-56/HARN-16).
/// Names both remedies: create the missing directory (making the lobe
/// reachable), or drop the lobe from config with `mind config lobes remove
/// <path>`. A lobe that command would not remove (the environment or the
/// managed policy names it) has only the first. Deduplicated by lobe path so a
/// multi-item `learn`/`meld` prints it once, not once per affected item.
pub(super) fn note_unreachable_lobe_once(paths: &Paths, path: &Path) {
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
        // The path may also come from a source's `[source] lobe` (LOBE-1), so a
        // control byte in it is shown as a visible escape, not printed raw.
        let drop_it = if config_decides_lobe(paths, path) {
            let quoted_path = crate::sanitize::show_command(
                &crate::sanitize::shell_quote(&path.display().to_string()),
                "\\n",
            );
            format!(", or run `mind config lobes remove {quoted_path}` to drop it")
        } else {
            String::new()
        };
        crate::render::note(format!(
            "note: lobe '{}' is unreachable (its parent directory does not exist); \
             create the missing directory{drop_it}",
            crate::sanitize::show_command(&path.display().to_string(), "\\n")
        ));
    }
}

/// Whether `config lobes remove` would take `path` out of the lobes: the config
/// names it, and neither `$MIND_AGENT_HOMES` nor the managed policy does.
// spec: HARN-16 POL-40 POL-41
fn config_decides_lobe(paths: &Paths, path: &Path) -> bool {
    let by_policy = matches!(
        paths.policy_lobes(),
        Ok(Some(policy)) if policy.locked || policy.homes.iter().any(|lobe| lobe.path == path)
    );
    !by_policy
        && paths.settings().env().agent_homes().is_none()
        && paths.settings().config().is_ok_and(|config| {
            config
                .lobes
                .iter()
                .any(|e| crate::paths::absolute_home(e.path()).is_ok_and(|p| p == path))
        })
}

/// Lobe paths already reported unwritable this process (LOBE-6).
pub(super) static WARNED_UNWRITABLE_LOBES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// Print a one-time (per-process) note when a lobe is skipped because it
/// cannot be written (LOBE-6), e.g. a sandbox denying writes to `~/.claude`.
pub(crate) fn note_unwritable_lobe_once(path: &Path) {
    note_unwritable_once(
        path,
        "skipped the links there. Run `mind introspect --fix` where it can be written to make them",
    );
}

/// The same for a link that stays recorded, so the same command removes it on a
/// later run.
pub(crate) fn note_recorded_link_left_once(path: &Path) {
    note_unwritable_once(
        path,
        "left links there. Run the command again where it can be written to remove them",
    );
}

/// The same for a link of a removed item, which is no longer recorded: running
/// the command again would not find the item (LIFE-71).
pub(crate) fn note_link_left_once(path: &Path) {
    note_unwritable_once(
        path,
        "left the links there. Run `mind introspect --fix` where it can be written to remove them",
    );
}

fn note_unwritable_once(path: &Path, what: &str) {
    let seen = WARNED_UNWRITABLE_LOBES.get_or_init(|| Mutex::new(HashSet::new()));
    let mut seen = seen
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if seen.insert(path.to_path_buf()) {
        // spec: CLI-217 -- a note, not a bare `println!`, ahead of `--json`.
        crate::render::note(format!(
            "note: '{}' cannot be written; {what}",
            crate::sanitize::display_path(path)
        ));
    }
}

/// True when the symlink at `link` points into one of `store_roots`.
pub(super) fn links_into(link: &Path, store_roots: &[PathBuf]) -> bool {
    std::fs::read_link(link).is_ok_and(|t| {
        let t = crate::paths::normalize_home(&t);
        // The link may spell the home another way.
        let real = canonicalize_link_parent(&t);
        store_roots
            .iter()
            .any(|r| t.starts_with(r) || real.starts_with(canonical_or_same(r)))
    })
}

/// Refuse to install over a link target that mind does not own. A target is
/// "ours" only if it is a symlink pointing into a store root; a regular file,
/// a directory, or a symlink elsewhere is the user's and is left untouched
/// (`LinkOccupied`). A missing target is free.
pub(super) fn ensure_unoccupied(store_roots: &[PathBuf], link: &Path) -> Result<()> {
    match std::fs::symlink_metadata(link) {
        Ok(meta) => {
            let ours = meta.file_type().is_symlink() && links_into(link, store_roots);
            if ours {
                Ok(())
            } else {
                Err(MindError::LinkOccupied {
                    path: link.display().to_string(),
                    forceable: true,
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
