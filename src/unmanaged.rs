//! Unmanaged lobe items: skills/agents/rules/commands/workflows present in a
//! configured agent home that `mind` did not install (spec/unmanaged.md). They
//! are surfaced read-only by `recall` and `probe`, and removable via `forget`
//! with a distinct warning.

use std::cell::LazyCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::resolve::ItemRef;
use crate::sanitize::ItemKey;

/// A skill/agent/rule/command/workflow present in an agent home that `mind`
/// did not install.
#[derive(Debug, Clone)]
pub struct UnmanagedItem {
    pub kind: ItemKind,
    /// The on-disk entry name: a skill directory name, an agent/rule/command
    /// file stem (the `.md` suffix stripped), or a workflow file stem (the
    /// `.js` suffix stripped).
    pub name: String,
    /// The lobe path(s) occupying this item, sorted, one per agent home.
    pub paths: Vec<PathBuf>,
}

impl UnmanagedItem {
    /// `kind:name`, matching the manifest key form so refs resolve uniformly.
    ///
    /// Returns an [`ItemKey`] (DSC-95): the name is a lobe filesystem
    /// component and can carry ANSI/control/bidi code points, so the raw and
    /// display readings are distinct types. `.as_str()` for identity (ref
    /// resolution); `.display()` at every human/`--json` print site --
    /// `ItemKey` has no `Display`, so passing it straight to
    /// `println!`/`format!` is a compile error.
    pub fn key(&self) -> ItemKey {
        ItemKey::new(format!("{}:{}", self.kind.as_str(), self.name))
    }

    /// Convenience for [`ItemKey::display`] on `self.key()` (DSC-95).
    pub fn display_key(&self) -> String {
        self.key().display()
    }

    /// Remove the entries selected by the scan without following symlinks.
    pub fn remove(&self) -> Result<()> {
        for path in &self.paths {
            if self.kind == ItemKind::Skill {
                crate::install::remove_path(path)?;
            } else {
                match std::fs::remove_file(path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(MindError::io(path, e)),
                }
            }
        }
        Ok(())
    }
}

/// Scan every configured agent home for unmanaged items (UNM-1): kind-dir entries
/// whose path is not a managed link recorded in the manifest. Deduplicated by
/// `(kind, name)` across lobes, each recording the lobe paths it occupies, sorted
/// by `(kind, name)`. An entry whose derived name fails the safety check is
/// skipped with a warning (UNM-9), not a hard failure of the whole scan: this
/// is a passively discovered on-disk entry, the exact analog of the catalog
/// scan's own hostile-name handling (DSC-96/DSC-102), so the same single-entry
/// severity applies here.
pub fn scan(paths: &Paths, manifest: &Manifest) -> Result<Vec<UnmanagedItem>> {
    // Every managed link path, for the "is this mind's own link?" test. Install
    // records links via the same `agent_homes` paths we walk here (STO-21), so a
    // direct path comparison matches unless a lobe was respelled since.
    let links = || manifest.items.values().flat_map(|it| it.links.iter());
    let managed: HashSet<PathBuf> = links().map(PathBuf::from).collect();
    // spec: HARN-32
    let resolved: LazyCell<HashSet<PathBuf>, _> = LazyCell::new(|| {
        links()
            .map(|l| crate::install::canonicalize_link_parent(Path::new(l)))
            .collect()
    });

    let mut found: BTreeMap<(ItemKind, String), Vec<PathBuf>> = BTreeMap::new();
    for lobe in paths.agent_homes()? {
        // Unmanaged detection is kind-agnostic: scan every lobe path regardless
        // of its `kinds` filter (a filtered lobe can still hold a hand-placed
        // item of an excluded kind).
        let home = &lobe.path;
        // Tools are never linked into an agent home (tooling.md TOOL-3), so only
        // the linkable kinds are scanned.
        for kind in ItemKind::LINKABLE {
            // A missing kind dir simply has no items.
            let dir = home.join(kind.dir());
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            let real_dir = LazyCell::new(|| crate::install::canonical_or_same(&dir));
            for entry in rd.flatten() {
                let path = entry.path();
                if managed.contains(&path) || resolved.contains(&real_dir.join(entry.file_name())) {
                    continue; // mind's own link
                }
                match item_name(kind, &entry) {
                    Ok(Some(name)) => {
                        found.entry((kind, name)).or_default().push(path);
                    }
                    Ok(None) => {}
                    // spec: UNM-9 -- skip this one entry and keep scanning, the
                    // same severity the catalog scan gives a hostile
                    // source-declared name (DSC-96/DSC-102): a single hostile
                    // lobe file must not take the rest of the listing with it.
                    Err(MindError::UnsafeName { name }) => {
                        crate::render::scan_warn(format!(
                            "warning: skipping unmanaged {} '{}': unsafe item name (a control \
                             character, a path separator, or a bidi/zero-width Unicode code \
                             point)",
                            kind.as_str(),
                            crate::sanitize::strip_ansi(&name),
                        ));
                    }
                    Err(e) => return Err(e),
                }
            }
        }
    }

    Ok(found
        .into_iter()
        .map(|((kind, name), mut paths)| {
            paths.sort();
            UnmanagedItem { kind, name, paths }
        })
        .collect())
}

/// The item name for a kind-dir entry, `Ok(None)` when the entry is not a
/// well-formed item of that kind, or `Err(UnsafeName)` when a name derives but
/// fails the safety check (UNM-9). A dot-entry is never an item (UNM-1). A
/// skill is the directory `skills/<name>`; an
/// agent/rule/command is the file `<name>.md`; a workflow the file `<name>.js`
/// (WF-50). Only the immediate children of
/// the kind directory are scanned (CMD-8): a nested `commands/<group>/<name>.md`
/// (the grouped layout mirrored on the source side) is not walked into and so
/// is neither surfaced by `recall`/`probe` nor reachable by `absorb`.
///
/// A naive `strip_suffix` on the filename, with no validation of what it
/// leaves behind, would let a lobe file literally named `...js` (or `...md`)
/// derive the name `..` -- a valid path component that later gets joined onto
/// a kind directory to build a destination path (e.g. in `absorb`), a store
/// path (`Paths::store_rel`), and a staging/backup path, escaping every one of
/// them. So every derived name, regardless of kind, goes through the very same
/// predicate the catalog scan applies to a source-declared name,
/// [`crate::discovery::catalog::is_safe_item_name`] (empty, `.`, `..`, a path separator,
/// NUL, or a blocked Unicode code point -- DSC-96). One definition, not a
/// mirrored copy: a name that fails it is returned as `Err(UnsafeName)` rather
/// than surfaced as a resolvable, absorbable item; the caller (`scan`) turns
/// that into a skip-with-warning for this one entry rather than failing the
/// whole scan (UNM-9).
fn item_name(kind: ItemKind, entry: &std::fs::DirEntry) -> Result<Option<String>> {
    let raw = entry.file_name();
    let Some(name) = raw.to_str() else {
        return Ok(None);
    };
    let derived = match kind {
        // spec: UNM-1 -- a skill is a directory (or a link resolving to one);
        // a plain file under `skills/` is not one the harness loads.
        ItemKind::Skill => entry.path().is_dir().then(|| name.to_string()),
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command => name
            .strip_suffix(".md")
            .filter(|_| entry.path().is_file())
            .map(str::to_string),
        // spec: WF-50 -- a workflow is the file `<name>.js`, and only the
        // immediate children of `workflows/` are scanned, matching the flat
        // convention scan (WF-2).
        // A directory named `deploy.js` is not a workflow the harness loads, so
        // only a file (or a symlink resolving to one) derives a name.
        ItemKind::Workflow => name
            .strip_suffix(".js")
            .filter(|_| entry.path().is_file())
            .map(str::to_string),
        // spec: RES-8 -- store-only kinds never sit in a lobe.
        ItemKind::Tool | ItemKind::Resource => None,
    };
    let Some(derived) = derived else {
        return Ok(None);
    };
    if !crate::discovery::catalog::is_safe_item_name(&derived) {
        // spec: UNM-9
        return Err(MindError::UnsafeName { name: derived });
    }
    // spec: UNM-1 -- a dot-entry (`.git`, `.DS_Store`, `.draft.md`) is not an
    // item, as in the catalog scan. Checked after UNM-9 so `...md` still warns.
    if name.starts_with('.') {
        return Ok(None);
    }
    Ok(Some(derived))
}

/// Select every unmanaged item matching the optional ref `r` (UNM-7).
///
/// - `None`  -> all items (the no-ref "remove everything" form).
/// - `Some(r)` with a source qualifier -> empty (unmanaged items have no source).
/// - `Some(r)` with a glob name -> every item whose name matches the pattern,
///   filtered by `r.kind` when given.
/// - `Some(r)` with an exact name -> items whose name equals `r.name`, filtered
///   by `r.kind`.
///
/// Managed items can never appear here because `scan` already excludes them.
// spec: UNM-7
pub fn select<'a>(items: &'a [UnmanagedItem], r: Option<&ItemRef>) -> Vec<&'a UnmanagedItem> {
    let Some(r) = r else {
        return items.iter().collect();
    };
    if r.source.is_some() {
        return vec![];
    }
    if crate::resolve::is_glob(&r.name) {
        let pattern = match glob::Pattern::new(&r.name) {
            Ok(p) => p,
            Err(_) => return vec![],
        };
        items
            .iter()
            .filter(|it| r.kind.is_none_or(|k| it.kind == k) && pattern.matches(&it.name))
            .collect()
    } else {
        items
            .iter()
            .filter(|it| r.kind.is_none_or(|k| it.kind == k) && it.name == r.name)
            .collect()
    }
}

/// Find the single unmanaged item matching `r` (UNM-4). A source-qualified ref
/// never matches (unmanaged items have no source). Errors `NotInstalled` on no
/// match and `AmbiguousItem` on more than one (a bare name shared across kinds).
pub fn resolve<'a>(items: &'a [UnmanagedItem], r: &ItemRef) -> Result<&'a UnmanagedItem> {
    if r.source.is_some() {
        return Err(MindError::NotInstalled {
            name: r.to_string(),
        });
    }
    let matches: Vec<&UnmanagedItem> = items
        .iter()
        .filter(|it| it.name == r.name && r.kind.is_none_or(|k| it.kind == k))
        .collect();
    match matches.as_slice() {
        [] => Err(MindError::NotInstalled {
            name: r.to_string(),
        }),
        [only] => Ok(only),
        many => Err(MindError::AmbiguousItem {
            query: r.name.clone(),
            // spec: DSC-95 -- `MindError::AmbiguousItem`'s `#[error(...)]`
            // Display joins `candidates` verbatim, with no sanitizing step of
            // its own; a lobe filesystem entry name is not restricted against
            // ANSI/control/bidi code points the way a catalog item name is.
            candidates: many.iter().map(|it| it.key().display()).collect(),
        }),
    }
}

#[cfg(test)]
mod tests;
