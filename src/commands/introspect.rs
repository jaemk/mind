//! `mind introspect`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::install::LinkState;
use crate::kind::ItemKind;
use crate::manifest::{InstalledItem, Manifest};
use crate::paths::Paths;
use crate::sanitize::{strip_ansi, strip_ansi_lines};
use crate::source::Registry;
use crate::{git, install};

use super::missing_deps::missing_dependencies;
use super::profiles::expand_enabled;
use super::shared::print_json;

/// One diagnostic finding from `introspect`. `kind` is a stable machine tag;
/// `message` is the human line.
#[derive(Serialize)]
struct Issue {
    pub(super) kind: &'static str,
    pub(super) target: String,
    pub(super) message: String,
}

/// What the checks have found, and under `--fix` what they repaired.
#[derive(Default)]
struct Findings {
    issues: Vec<Issue>,
    repaired: Vec<String>,
    /// HARN-8: `--fix` may change links; the manifest is saved once afterwards.
    manifest_dirty: bool,
}

impl Findings {
    fn issue(&mut self, kind: &'static str, target: impl Into<String>, message: String) {
        self.issues.push(Issue {
            kind,
            target: target.into(),
            message,
        });
    }
}

/// `mind introspect [--fix] [--json]` — report drift and breakage. With `--fix`,
/// repair what can be fixed without changing versions: recreate missing symlinks
/// from each item's file registry. Drifted or renamed items are left to
/// `upgrade`. `--json` emits the findings as JSON on stdout.
pub fn introspect(paths: &Paths, fix: bool, json: bool) -> Result<()> {
    let registry = Registry::load(paths)?;
    let mut manifest = Manifest::load(paths)?;
    let mut found = Findings::default();
    let checked = check(paths, &registry, &mut manifest, fix, &mut found);
    // spec: CLI-300 -- also when a check failed: the links made and the lobes
    // pruned before it are on disk.
    if fix && found.manifest_dirty {
        manifest.save(paths)?;
    }
    report(found, checked?, &registry, &manifest, json)
}

/// Run every check, repairing what `fix` can. Returns the notes, which are not
/// issues.
fn check(
    paths: &Paths,
    registry: &Registry,
    manifest: &mut Manifest,
    fix: bool,
    found: &mut Findings,
) -> Result<Vec<Issue>> {
    let offered = Offered::scan(paths, registry, found);
    // Before the per-item checks, so --fix prunes vanished lobes from config and
    // the relink pass sees only live ones.
    check_vanished_lobes(paths, manifest, fix, found)?;
    let mut notes = legacy_windsurf_notes(paths);
    check_clones(paths, registry, found);

    let lobes_locked = paths.settings().policy()?.is_some_and(|p| p.lobes_lock());
    let configured = configured_lobes(paths, lobes_locked)?;
    let mut current: HashSet<String> = HashSet::new();
    for it in manifest.items.values_mut() {
        check_store_copy(paths, it, &offered, found);
        drop_deleted_links(paths, &configured, it, fix, found)?;
        check_missing_links(paths, it, fix, found)?;
        // spec: LOBE-2 -- a refused lobe is reported, once per source, and
        // leaves the source's items unchecked against the lobes rather than
        // failing the whole report.
        let live_lobes = match live_lobes_for(paths, registry, it, lobes_locked) {
            Ok(lobes) => lobes,
            Err(e @ MindError::LobeNotAllowed { .. }) => {
                if !found
                    .issues
                    .iter()
                    .any(|i| i.kind == "lobe-not-allowed" && i.target == it.source)
                {
                    found.issue("lobe-not-allowed", &it.source, strip_ansi(&e.to_string()));
                }
                Vec::new()
            }
            Err(e) => return Err(e),
        };
        check_lobe_links(paths, it, &live_lobes, fix, found);
        if check_upstream(it, &offered, registry, found) {
            current.insert(it.key().into());
        }
    }
    check_leftover_links(paths, manifest, fix, found)?;
    // spec: DEP-65 -- only for an item at the version its source offers: the
    // references of another version are not the installed ones.
    for m in missing_dependencies(&offered.catalog, manifest, |it| {
        current.contains(it.key().as_str())
    }) {
        found.issue("missing-dependency", m.item.key(), m.to_string());
    }
    // Reported after the structural checks so it never displaces a broken link
    // or a missing store.
    check_dropped_requires(manifest, found);
    check_profiles(paths, registry, &offered, found);
    notes.extend(unconfigured_lobe_notes(
        paths,
        manifest,
        &configured,
        lobes_locked,
    )?);
    notes.extend(unread_default_note(paths, lobes_locked)?);
    Ok(notes)
}

/// What the melded sources offer, which the items are checked against.
struct Offered {
    catalog: Vec<CatalogItem>,
    /// The sources that could not be scanned: an item of one of these is not
    /// known to be dropped.
    unscanned: HashSet<String>,
}

impl Offered {
    // spec: CLI-210 -- a source whose clone is missing or otherwise unscannable
    // (e.g. an item-link instance whose linked path vanished) must not abort the
    // whole run: scan each source independently, report the failure as a
    // "source-scan-failed" issue, and keep going with a partial catalog built
    // from the sources that DID scan successfully.
    fn scan(paths: &Paths, registry: &Registry, found: &mut Findings) -> Self {
        let mut catalog: Vec<CatalogItem> = Vec::new();
        let mut unscanned = HashSet::new();
        for s in &registry.sources {
            if let Err(e) = catalog::scan_source(paths, s, &mut catalog) {
                // `check_clones` reports a missing clone.
                if !matches!(e, MindError::NoClone { .. }) {
                    found.issue(
                        "source-scan-failed",
                        &s.name,
                        format!("source '{}' could not be scanned: {e}", s.name),
                    );
                }
                unscanned.insert(s.name.clone());
            }
        }
        Self { catalog, unscanned }
    }

    /// The catalog entry an item was installed from.
    fn upstream(&self, it: &InstalledItem) -> Option<&CatalogItem> {
        it.in_catalog(&self.catalog)
    }
}

/// Report each configured lobe whose parent dir is gone; with `--fix`, prune it
/// from config and drop the manifest links under it.
// spec: HARN-13
// spec: HARN-18 -- a vanished-lobe finding that this same `--fix` run repairs
// must not also be counted as an outstanding issue: the targets actually pruned
// are tracked and their findings dropped, so the exit summary counts only what
// remains.
fn check_vanished_lobes(
    paths: &Paths,
    manifest: &mut Manifest,
    fix: bool,
    found: &mut Findings,
) -> Result<()> {
    let Ok(mut cfg) = paths.settings().config() else {
        return Ok(());
    };
    // The directory an entry names, when it is gone.
    // spec: HARN-27 -- a relative entry names a different directory from each
    // working directory, so none is known to be gone.
    let vanished = |entry: &crate::config::LobeEntry| {
        let path = paths.settings().env().expand_tilde(entry.path());
        let gone = path.is_absolute() && !crate::paths::Lobe::all_kinds(path.clone()).reachable();
        gone.then_some(path)
    };
    let mut pruned: HashSet<String> = HashSet::new();
    for entry in &cfg.lobes {
        let Some(lobe) = vanished(entry) else {
            continue;
        };
        found.issue(
            "vanished-lobe",
            entry.path(),
            format!(
                "lobe '{}' parent dir is gone; run `mind introspect --fix` to prune it",
                entry.path()
            ),
        );
        // The links under it went with it: they are not findings of their own,
        // and under `--fix` their records go.
        for item in manifest.items.values_mut() {
            let before = item.links.len();
            item.links
                .retain(|l| !std::path::Path::new(l).starts_with(&lobe));
            if fix && item.links.len() != before {
                found.manifest_dirty = true;
            }
        }
        if fix {
            pruned.insert(entry.path().to_string());
        }
    }
    if pruned.is_empty() {
        return Ok(());
    }
    cfg.lobes.retain(|e| vanished(e).is_none());
    paths.settings().save_config(&cfg)?;
    found
        .repaired
        .push("pruned vanished lobe(s) from config".to_string());
    found
        .issues
        .retain(|i| !(i.kind == "vanished-lobe" && pruned.contains(&i.target)));
    Ok(())
}

/// Advice for each lobe on the legacy Windsurf skills dir.
// spec: HARN-26 -- a legacy `<project>/.windsurf` lobe still works (Devin reads
// it as a fallback), so it is advice, not an issue: it never counts toward the
// summary and `--fix` leaves it alone.
fn legacy_windsurf_notes(paths: &Paths) -> Vec<Issue> {
    let mut notes: Vec<Issue> = Vec::new();
    let Ok(cfg) = paths.settings().config() else {
        return notes;
    };
    for entry in &cfg.lobes {
        let path = std::path::Path::new(entry.path());
        if path.file_name().is_some_and(|n| n == ".windsurf")
            && let Some(project) = path.parent()
        {
            notes.push(Issue {
                kind: "legacy-windsurf-lobe",
                target: entry.path().to_string(),
                // The two commands are meant to be pasted, so each path is
                // shell-quoted (a project path may hold spaces).
                message: format!(
                    "lobe '{}' uses the legacy Windsurf skills dir; Devin reads \
                     '.devin/skills' first. To move: `mind config lobes remove {}` \
                     then `mind link-project {}`",
                    entry.path(),
                    crate::sanitize::shell_quote(entry.path()),
                    crate::sanitize::shell_quote(&project.to_string_lossy())
                ),
            });
        }
    }
    notes
}

/// The lobes the config names, or the default one when it names none: a lobe is
/// configured whether or not `$MIND_AGENT_HOMES` leaves it out of this run.
/// None under a policy lobe lock, which ignores the config (POL-40).
fn configured_lobes(paths: &Paths, lobes_locked: bool) -> Result<Vec<PathBuf>> {
    if lobes_locked {
        return Ok(Vec::new());
    }
    let mut lobes = Vec::new();
    for entry in paths.settings().config()?.lobes {
        lobes.push(crate::paths::absolute_home(entry.path())?);
    }
    if lobes.is_empty() {
        lobes.push(paths.default_lobe_path()?);
    }
    Ok(lobes)
}

/// Every directory that is a lobe for one item, symlinks resolved.
struct ItemLobes(Vec<PathBuf>);

impl ItemLobes {
    /// `None` when the item's source names a lobe that is refused, which is
    /// reported as `lobe-not-allowed`.
    fn of(paths: &Paths, configured: &[PathBuf], it: &InstalledItem) -> Result<Option<Self>> {
        let Ok(homes) = paths.agent_homes_for(&it.source) else {
            return Ok(None);
        };
        let mut lobes = configured.to_vec();
        lobes.extend(it.lobe.as_ref().map(PathBuf::from));
        lobes.extend(homes.into_iter().map(|l| l.path));
        // `upgrade` moves what a source's lobe left in the default one (LOBE-5).
        if it.lobe.is_some() {
            lobes.push(paths.default_lobe_path()?);
        }
        let roots = lobes.iter().map(|l| install::canonical_or_same(l));
        Ok(Some(Self(roots.collect())))
    }

    /// `link`'s path in the lobe that holds it, `None` when none does.
    fn rel(&self, link: &Path) -> Option<PathBuf> {
        let link = install::canonicalize_link_parent(link);
        let mut rels = self.0.iter().filter_map(|r| link.strip_prefix(r).ok());
        rels.next().map(Path::to_path_buf)
    }
}

/// Forget, under `--fix`, a recorded link that is gone from a directory that is
/// no lobe: the user deleted it after the lobe was removed, so nothing is
/// broken and nothing would put it back. Without `--fix` it is passed over.
// spec: HARN-31
fn drop_deleted_links(
    paths: &Paths,
    configured: &[PathBuf],
    it: &mut InstalledItem,
    fix: bool,
    found: &mut Findings,
) -> Result<()> {
    if it
        .links
        .iter()
        .all(|l| Path::new(l).symlink_metadata().is_ok())
    {
        return Ok(());
    }
    let Some(lobes) = ItemLobes::of(paths, configured, it)? else {
        return Ok(());
    };
    let before = it.links.len();
    it.links.retain(|l| {
        let link = Path::new(l);
        link.symlink_metadata().is_ok() || lobes.rel(link).is_some()
    });
    if fix && it.links.len() != before {
        found.manifest_dirty = true;
    }
    Ok(())
}

/// One note per directory that holds links `mind` made and is not a lobe now:
/// taken out of the config, or left out of a hand edit.
// spec: HARN-29 -- the links work, so this is advice, not an issue; but nothing
// new is linked there, which is otherwise only noticed as missing items.
fn unconfigured_lobe_notes(
    paths: &Paths,
    manifest: &Manifest,
    configured: &[PathBuf],
    lobes_locked: bool,
) -> Result<Vec<Issue>> {
    let mut linked: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for it in manifest.items.values() {
        let Some(lobes) = ItemLobes::of(paths, configured, it)? else {
            continue;
        };
        let links = it.links.iter().map(Path::new);
        let rel = links.clone().find_map(|l| lobes.rel(l));
        let dirs: BTreeSet<PathBuf> = links
            .filter(|l| l.symlink_metadata().is_ok() && lobes.rel(l).is_none())
            .map(|l| lobe_root(l, rel.as_deref(), it.kind))
            .collect();
        for dir in dirs {
            *linked.entry(dir).or_default() += 1;
        }
    }
    Ok(linked
        .into_iter()
        .map(|(dir, n)| {
            let dir = dir.to_string_lossy().into_owned();
            let items = if n == 1 {
                "1 installed item is"
            } else {
                &format!("{n} installed items are")
            };
            let remedy = if lobes_locked {
                String::new()
            } else {
                let quoted = crate::sanitize::shell_quote(&dir);
                format!(
                    ". To link there again: `mind config lobes add {quoted}`; to remove the \
                     links: `mind config lobes remove {quoted} --unlink`"
                )
            };
            Issue {
                kind: "unconfigured-lobe",
                message: format!(
                    "{items} linked in '{dir}', which is not a configured lobe, so items \
                     installed from now on are not linked there{remedy}"
                ),
                target: dir,
            }
        })
        .collect())
}

/// A note when items link into the default lobe and `$CLAUDE_CONFIG_DIR` has
/// Claude Code read a directory that is no lobe instead.
// spec: HARN-35 -- other sessions may still read the default one, so this is
// advice, not an issue.
fn unread_default_note(paths: &Paths, lobes_locked: bool) -> Result<Option<Issue>> {
    if lobes_locked || paths.settings().env().agent_homes().is_some() {
        return Ok(None);
    }
    let Some(dir) = Paths::claude_config_dir()? else {
        return Ok(None);
    };
    // A directory whose `skills` is a link to a lobe's shows the same items.
    let same = |a: &Path, b: &Path| {
        install::canonical_or_same(a) == install::canonical_or_same(b)
            || install::canonical_or_same(&a.join("skills"))
                == install::canonical_or_same(&b.join("skills"))
    };
    let default = paths.default_lobe_path()?;
    let lobes = paths.agent_homes()?;
    if !lobes.iter().any(|l| same(&l.path, &default)) || lobes.iter().any(|l| same(&l.path, &dir)) {
        return Ok(None);
    }
    let dir = dir.to_string_lossy().into_owned();
    Ok(Some(Issue {
        kind: "claude-config-dir-not-a-lobe",
        message: format!(
            "CLAUDE_CONFIG_DIR has Claude Code read '{dir}', which is not a configured lobe, and \
             not '{}', where items are linked. To link them there too: `mind config lobes add {}`",
            default.display(),
            crate::sanitize::shell_quote(&dir)
        ),
        target: dir,
    }))
}

/// The lobe directory `link` was made in: what is left without the item's path
/// in a lobe (`rel`, known from another link), else without the kind's
/// directory, else the link's own directory.
fn lobe_root(link: &Path, rel: Option<&Path>, kind: ItemKind) -> PathBuf {
    if let Some(rel) = rel
        && link.ends_with(rel)
        && let Some(root) = link.ancestors().nth(rel.components().count())
    {
        return root.to_path_buf();
    }
    let dir = link.parent().unwrap_or(link);
    match dir.parent() {
        Some(root) if dir.file_name().is_some_and(|n| n == kind.dir()) => root.to_path_buf(),
        _ => dir.to_path_buf(),
    }
}

/// Report each source with no clone on disk, or never synced. A linked source
/// (CLI-27) has no clone: its directory need not be a repository, and the scan
/// reports one that is gone.
// spec: CLI-90
fn check_clones(paths: &Paths, registry: &Registry, found: &mut Findings) {
    for s in &registry.sources {
        let dir = s.clone_dir(paths);
        let git_metadata = dir.join(".git");
        if s.is_linked() && !git_metadata.exists() {
            continue;
        }
        // Git worktrees use a .git file pointing to their metadata directory.
        let has_clone = if git_metadata.is_file() {
            git::is_repo(&dir)
        } else {
            git::has_clone(&dir) || (s.is_linked() && git_metadata.is_dir())
        };
        if !has_clone {
            // spec: CLI-293
            let what = if dir.exists() {
                "has a damaged clone"
            } else {
                "has no clone on disk"
            };
            found.issue(
                "no-clone",
                &s.name,
                format!("source '{}' {what}; run `mind sync`", s.name),
            );
        } else if s.commit.is_none() && !s.is_linked() {
            found.issue(
                "never-synced",
                &s.name,
                format!("source '{}' was never synced; run `mind sync`", s.name),
            );
        }
    }
}

/// The lobes an item is checked against: those of its source whose parent dir
/// still exists, so a vanished lobe raises no missing-lobe-link finding (HARN-8,
/// HARN-13).
// spec: LOBE-3 -- per source: one with its own `lobe` is checked against that
// lobe in place of the default one. An item kept after its source was unmelded
// (`--keep-items`) is checked against the lobe it recorded, unless a policy lobe
// lock rules (LOBE-4).
fn live_lobes_for(
    paths: &Paths,
    registry: &Registry,
    it: &InstalledItem,
    lobes_locked: bool,
) -> Result<Vec<crate::paths::Lobe>> {
    let (own, lobes) = match (registry.find(&it.source), &it.lobe) {
        (None, Some(recorded)) if !lobes_locked => {
            let root = std::path::PathBuf::from(recorded);
            let lobes = paths.agent_homes_with_lobe(paths.agent_homes()?, root.clone())?;
            (Some(root), lobes)
        }
        _ => (
            paths.effective_source_lobe(&it.source)?,
            paths.agent_homes_for(&it.source)?,
        ),
    };
    Ok(lobes
        .into_iter()
        .filter(|l| l.reachable() || own.as_ref() == Some(&l.path))
        .collect())
}

/// Report an item whose store copy is gone. Its links still exist, dangling, so
/// no link check sees it. `upgrade` reinstalls it, unless its source no longer
/// offers it.
// spec: CLI-271
fn check_store_copy(paths: &Paths, it: &InstalledItem, offered: &Offered, found: &mut Findings) {
    if !paths.store_copy_missing(it) {
        return;
    }
    // spec: DSC-95 CLI-225 -- sanitized, then quoted: the command is pasteable.
    let key = crate::sanitize::shell_quote(&it.display_key());
    let remedy = if offered.upstream(it).is_some() {
        format!("run `mind upgrade {key}` to restore it")
    } else if offered.unscanned.contains(&it.source) {
        format!("run `mind upgrade {key}` to restore it once its source can be scanned")
    } else {
        format!("run `mind forget {key}` to remove it")
    };
    found.issue(
        "missing-store",
        it.key(),
        format!(
            "{}: its store copy is gone from {}; {remedy}",
            it.display_key(),
            paths.mind_home.join(&it.store).display()
        ),
    );
}

/// Report the item's recorded symlinks that are gone from disk or lead nowhere.
/// With `--fix`, re-link from the store copy and report only what cannot be
/// repaired (e.g. the store copy itself is gone). A path that now holds
/// something of the user's is reported, and never touched.
// spec: LIFE-70
fn check_missing_links(
    paths: &Paths,
    it: &mut InstalledItem,
    fix: bool,
    found: &mut Findings,
) -> Result<()> {
    let it = &*it;
    let state = |link: &str| install::link_state(paths, it, Path::new(link));
    for link in it.links.iter().filter(|l| state(l) == LinkState::Replaced) {
        found.issue(
            "replaced-link",
            it.key(),
            format!(
                "{}: {link} is not the link mind made there, so the item is not linked; \
                 move it away, then run `mind introspect --fix`",
                it.key().as_str()
            ),
        );
    }
    let missing: Vec<String> = it
        .links
        .iter()
        .filter(|link| matches!(state(link), LinkState::Missing | LinkState::Dangling))
        .cloned()
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let (n, failed) = if fix {
        install::relink(paths, it)?
    } else {
        (0, Vec::new())
    };
    if n > 0 {
        found.repaired.push(format!(
            "{}: relinked {n} missing symlink(s)",
            it.key().as_str()
        ));
    }
    // `--fix` cannot restore a link whose store copy is gone (CLI-271).
    let remedy = if fix || paths.store_copy_missing(it) {
        ""
    } else {
        "; run `mind introspect --fix`"
    };
    for link in &missing {
        let what = match state(link) {
            LinkState::Missing => format!("symlink missing at {link}"),
            LinkState::Dangling => format!("symlink at {link} points to a path that is gone"),
            LinkState::Linked | LinkState::Replaced => continue,
        };
        let why = failed
            .iter()
            .find(|(path, _)| path == Path::new(link))
            .map(|(_, e)| format!(" ({e})"))
            .unwrap_or_default();
        found.issue(
            "missing-link",
            it.key(),
            format!("{}: {what}{why}{remedy}", it.key().as_str()),
        );
    }
    Ok(())
}

/// Check that the item is linked into every live lobe that admits its kind
/// (HARN-8), as one added after the item was installed is not. A recorded link
/// that is gone from disk is `check_missing_links`' finding.
fn check_lobe_links(
    paths: &Paths,
    it: &mut InstalledItem,
    live_lobes: &[crate::paths::Lobe],
    fix: bool,
    found: &mut Findings,
) {
    let link_rel = install::link_rel_in(&it.links, live_lobes)
        .or_else(|| paths.default_link_rel(it.kind, &it.name));
    let Some(rel) = link_rel else {
        return;
    };
    for lobe in live_lobes {
        if !lobe.admits(it.kind) {
            continue;
        }
        let expected = lobe.path.join(&rel);
        if install::names_one_of(&expected, &it.links) {
            continue;
        }
        if !fix {
            found.issue(
                "missing-lobe-link",
                it.key(),
                format!(
                    "{}: not linked into lobe {}; run `mind introspect --fix`",
                    it.key().as_str(),
                    lobe.path.display()
                ),
            );
            continue;
        }
        // HARN-17: `introspect --fix` has no `--force` flag, so a foreign file at
        // the target is reported (below), never clobbered.
        let (created, errs) =
            install::link_into_new_lobes(paths, it, std::slice::from_ref(lobe), false);
        if !created.is_empty() {
            it.links.extend(
                created
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned()),
            );
            found.manifest_dirty = true;
            found.repaired.push(format!(
                "{}: linked into new lobe {}",
                it.key().as_str(),
                lobe.path.display()
            ));
        }
        for (p, e) in errs {
            found.issue(
                "missing-lobe-link",
                it.key(),
                format!("{}: {}", p.display(), e.without_force()),
            );
        }
    }
}

/// Report each link into a store that no installed item records and whose store
/// copy is gone: `forget` left it in a lobe it could not write. With `--fix`,
/// remove it. A mind home without a manifest says nothing about its items (its
/// volume may not be mounted), so links into it are passed over.
// spec: LIFE-71
fn check_leftover_links(
    paths: &Paths,
    manifest: &Manifest,
    fix: bool,
    found: &mut Findings,
) -> Result<()> {
    let homes: Vec<PathBuf> = paths
        .all_homes()
        .into_iter()
        .filter(|h| h.join("manifest.json").is_file())
        .map(|h| crate::paths::normalize_home(&h).join("store"))
        .flat_map(|store| [install::canonical_or_same(&store), store])
        .collect();
    let recorded: HashSet<PathBuf> = manifest
        .items
        .values()
        .flat_map(|it| &it.links)
        .map(|l| install::canonicalize_link_parent(Path::new(l)))
        .collect();
    let trusted = crate::transaction::TrustedLobes::of(paths);
    // Each directory once, as the first lobe that reaches it spells it.
    let mut seen = HashSet::new();
    let lobes = trusted.paths().iter();
    for lobe in lobes.filter(|l| seen.insert(install::canonical_or_same(l))) {
        for kind in ItemKind::LINKABLE {
            let Ok(entries) = std::fs::read_dir(lobe.join(kind.dir())) else {
                continue;
            };
            let mut links: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            links.sort();
            for link in links {
                let Ok(target) = std::fs::read_link(&link) else {
                    continue;
                };
                // The link may spell its home another way.
                let real = install::canonicalize_link_parent(&target);
                let into_store = homes
                    .iter()
                    .any(|h| target.starts_with(h) || real.starts_with(h));
                if !into_store
                    || target.symlink_metadata().is_ok()
                    || recorded.contains(&install::canonicalize_link_parent(&link))
                {
                    continue;
                }
                let shown = crate::sanitize::display_path(&link);
                if fix {
                    match std::fs::remove_file(&link).map_err(|e| MindError::io(&link, e)) {
                        Ok(()) => {
                            found
                                .repaired
                                .push(format!("removed the leftover link {shown}"));
                            continue;
                        }
                        Err(e) if e.is_unwritable() => {
                            install::note_link_left_once(link.parent().unwrap_or(&link));
                        }
                        Err(e) => return Err(e),
                    }
                }
                found.issue(
                    "leftover-link",
                    shown.clone(),
                    format!(
                        "{shown} is left from an item that is not installed; run \
                         `mind introspect --fix` to remove it"
                    ),
                );
            }
        }
    }
    Ok(())
}

/// Compare an item with its catalog entry. Returns whether it is installed at
/// the version its source offers now.
fn check_upstream(
    it: &InstalledItem,
    offered: &Offered,
    registry: &Registry,
    found: &mut Findings,
) -> bool {
    let Some(cat) = offered.upstream(it) else {
        // spec: CLI-277
        if registry.find(&it.source).is_none() {
            found.issue(
                "source-not-melded",
                it.key(),
                format!(
                    "{}: its source '{}' is not melded; run `mind prune` to remove it",
                    it.key().as_str(),
                    it.source
                ),
            );
            return false;
        }
        // The `source-scan-failed` finding covers it.
        if offered.unscanned.contains(&it.source) {
            return false;
        }
        // spec: DSC-123 -- skipped by the scan for an unreadable manifest, so
        // still shipped: not a removal.
        if catalog::dropped_as_unreadable(&it.source, it.kind, &it.bare_name) {
            found.issue(
                "unreadable-upstream",
                it.key(),
                format!(
                    "{}: its own mind.toml in source '{}' does not parse; it stays \
                     installed until the source fixes it",
                    it.key().as_str(),
                    it.source
                ),
            );
        } else {
            found.issue(
                "removed-upstream",
                it.key(),
                format!(
                    "{}: no longer present in source '{}'; run `mind prune` to remove it",
                    it.key().as_str(),
                    it.source
                ),
            );
        }
        return false;
    };
    if cat.effective_name() != it.name {
        found.issue(
            "namespace-changed",
            it.key(),
            format!(
                "{}: its source now names it '{}'; run `mind upgrade`",
                it.key().as_str(),
                cat.key().as_str()
            ),
        );
        return false;
    }
    let h = match cat.content_hash() {
        Ok(h) => h,
        // spec: CLI-301
        Err(e) => {
            found.issue(
                "unreadable-upstream",
                it.key(),
                format!(
                    "{}: its files in source '{}' cannot be read: {e}",
                    it.key().as_str(),
                    it.source
                ),
            );
            return false;
        }
    };
    if h != it.hash {
        found.issue(
            "drifted",
            it.key(),
            format!(
                "{}: upstream changed; run `mind upgrade`",
                it.key().as_str()
            ),
        );
        return false;
    }
    true
}

/// Report each source whose enabled profiles name an item it does not offer.
// spec: PROF-43
fn check_profiles(paths: &Paths, registry: &Registry, offered: &Offered, found: &mut Findings) {
    let tracked = registry
        .sources
        .iter()
        .filter(|s| s.is_profile_tracked() && !offered.unscanned.contains(&s.name));
    for s in tracked {
        if let Err(e) = expand_enabled(paths, s, &offered.catalog) {
            found.issue(
                "profiles-not-expanded",
                &s.name,
                format!(
                    "the enabled profiles of '{}' do not expand, so `mind upgrade` does not apply \
                     their changes: {e}",
                    s.name
                ),
            );
        }
    }
}

/// Report each item installed with a dropped requirement.
// spec: LNK-19 -- such an item (LNK-18) is degraded, not broken, so it is an
// issue `--fix` cannot repair: the only fix is to replace the link with the whole
// repo, which is the user's call (it changes which sources are registered).
fn check_dropped_requires(manifest: &Manifest, found: &mut Findings) {
    for it in manifest.items.values() {
        if it.dropped_requires.is_empty() {
            continue;
        }
        // spec: DSC-95 -- sanitize each source-controlled field BEFORE it is
        // composed into the message. The batch sanitize in `report` runs on the
        // already-joined string, which is too late: an identity or a `requires`
        // entry ending in a dangling escape introducer would swallow the text
        // that follows it.
        let source = strip_ansi(&it.source);
        let listed: String = it
            .dropped_requires
            .iter()
            .map(|e| strip_ansi(e))
            .collect::<Vec<_>>()
            .join(", ");
        // No pasteable command carries the source identity: `recall`'s
        // positional resolves an ITEM against the manifest, so `mind recall
        // <source>` is not a command at all (H2), and `mind recall --sources`
        // needs no interpolation to be correct.
        found.issue(
            "dropped-requires",
            it.key(),
            format!(
                "{}: installed from a single-item link (source '{source}'), so its \
                 `requires {listed}` was dropped and the item it names is not installed; \
                 meld the whole repo to get both (`mind recall --sources` lists the melded \
                 sources)",
                it.display_key(),
            ),
        );
    }
}

/// Print the findings, as lines or one `--json` document.
fn report(
    found: Findings,
    mut notes: Vec<Issue>,
    registry: &Registry,
    manifest: &Manifest,
    json: bool,
) -> Result<()> {
    let Findings {
        mut issues,
        mut repaired,
        ..
    } = found;
    // spec: DSC-95 -- every issue's `target`/`message`, and every `repaired`
    // note, can embed a source-controlled name (an item key, a source name, a
    // lobe path): sanitize once here, covering both the `--json` `Report` below
    // and the human `println!` loop further down, rather than at each of the
    // checks' build sites.
    for issue in issues.iter_mut().chain(notes.iter_mut()) {
        issue.target = strip_ansi(&issue.target);
        // spec: CLI-279 -- these end with an error, whose line breaks are kept.
        issue.message = match issue.kind {
            "source-scan-failed" | "profiles-not-expanded" => {
                strip_ansi_lines(issue.message.trim_end())
            }
            _ => strip_ansi(&issue.message),
        };
    }
    for note in &mut repaired {
        *note = strip_ansi(note);
    }

    if json {
        #[derive(Serialize)]
        struct Report<'a> {
            // spec: CLI-189 - schema version; always 1.
            schema: u8,
            issues: &'a [Issue],
            // spec: CLI-300 -- omitted when empty.
            #[serde(skip_serializing_if = "<[String]>::is_empty")]
            repaired: &'a [String],
            // spec: HARN-26 -- advice that is not an issue; omitted when empty.
            #[serde(skip_serializing_if = "<[Issue]>::is_empty")]
            notes: &'a [Issue],
            sources: usize,
            items: usize,
        }
        return print_json(&Report {
            schema: 1,
            issues: &issues,
            repaired: &repaired,
            notes: &notes,
            sources: registry.sources.len(),
            items: manifest.items.len(),
        });
    }

    let out = crate::render::ctx();
    for note in &repaired {
        println!("{} {note}", out.ok());
    }
    for issue in &issues {
        println!("{} {}", out.warn(), issue.message);
    }
    for note in &notes {
        println!("note: {}", note.message);
    }
    if issues.is_empty() {
        println!(
            "{} all good: {} source(s), {} item(s) installed",
            out.ok(),
            registry.sources.len(),
            manifest.items.len()
        );
    } else {
        println!("\n{} {} issue(s) found", out.err(), issues.len());
    }
    Ok(())
}
