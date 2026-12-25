//! Filesystem walks for the scan: confined `[discover]` globs, no-follow directory reads, and an item's file listing.

use super::*;

/// Expand a glob pattern rooted at `root`, returning sorted matches.
pub(super) fn glob_paths(root: &Path, pattern: &str, kind: ItemKind) -> Result<Vec<PathBuf>> {
    // spec: DSC-81 -- confinement of [discover] globs to the clone root.
    // Reject absolute patterns and patterns with `..` components up front,
    // before the glob expands and before any filesystem access.
    {
        let pp = Path::new(pattern);
        // DSC-95: the glob is source-controlled and is echoed back in the
        // rejection message, so sanitize it before it reaches stderr -- an
        // absolute/`..` glob is exactly the hostile-source case, and its raw
        // text must not carry a terminal-injection payload.
        if pp.is_absolute() || pattern.starts_with('~') {
            return Err(MindError::MindToml {
                path: root.join("mind.toml"),
                msg: format!(
                    "discover glob '{}' is absolute; globs must be relative to the repo root",
                    crate::sanitize::strip_ansi(pattern)
                ),
            });
        }
        use std::path::Component;
        if pp.components().any(|c| c == Component::ParentDir) {
            return Err(MindError::MindToml {
                path: root.join("mind.toml"),
                msg: format!(
                    "discover glob '{}' contains '..'; globs must not escape the repo root",
                    crate::sanitize::strip_ansi(pattern)
                ),
            });
        }
    }

    // Canonicalize the root FIRST and glob from that (rather than globbing from
    // `root` and canonicalizing each match) so a match that is a dangling
    // symlink -- whose own canonicalize() fails and falls back to the matched
    // path verbatim -- still falls back to a path under `canonical_root`: on a
    // host where the temp root itself is behind a symlink (e.g. macOS's `/tmp`
    // -> `/private/tmp`), the fallback path failed `starts_with` against the
    // resolved root below and misreported a merely-dangling link as an
    // escaping one, before DSC-108's symlink filter ever got a look at it.
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let paths = glob_nofollow(&canonical_root, pattern).map_err(|e| MindError::MindToml {
        path: root.join("mind.toml"),
        msg: format!(
            "bad discover glob '{}': {e}",
            crate::sanitize::strip_ansi(pattern)
        ),
    })?;
    let mut out = Vec::new();
    for p in paths {
        // spec: DSC-81 -- canonicalize each match and verify it stays
        // within the clone root. A symlink that points outside the root
        // would pass a lexical `starts_with` but fail after canonicalization.
        let canonical = p.canonicalize().unwrap_or_else(|_| p.clone());
        if !canonical.starts_with(&canonical_root) {
            return Err(MindError::MindToml {
                path: root.join("mind.toml"),
                msg: format!(
                    "discover glob '{}' matched '{}' which is outside the repo root",
                    crate::sanitize::strip_ansi(pattern),
                    crate::sanitize::strip_ansi(&p.display().to_string())
                ),
            });
        }
        // spec: DSC-108 DSC-114 DSC-128 -- a match that cannot be an item of
        // this kind (a directory for an agent, a link) is dropped silently, as
        // the convention scan drops such an entry. Placed after the DSC-81
        // escape check, so a link out of the root stays that hard error.
        if !matches_kind_shape(&p, kind) {
            continue;
        }
        // Derive the item name from the matched path and verify it is safe.
        // spec: DSC-83 -- for skill globs the pattern points at SKILL.md;
        // the bare skill name is the parent directory name. For all other
        // kinds the matched path's stem is the bare name.
        let item_name = if kind == ItemKind::Skill {
            p.parent()
                .and_then(|d| d.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        } else if kind == ItemKind::Resource {
            // spec: RES-2 RES-4 -- the full file name, extension kept.
            file_name(&p)
        } else {
            p.file_stem()
                .or_else(|| p.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        if !is_safe_item_name(&item_name) {
            return Err(MindError::MindToml {
                path: root.join("mind.toml"),
                msg: format!(
                    "discover glob '{}' matched '{}' whose derived name '{}' is unsafe",
                    crate::sanitize::strip_ansi(pattern),
                    crate::sanitize::strip_ansi(&p.display().to_string()),
                    crate::sanitize::strip_ansi(&item_name)
                ),
            });
        }
        // The glob ran under the canonical root; hand back the match
        // under the root the caller named, so the item's path keeps the
        // non-canonical form every other scan path carries (DSC-81).
        out.push(root.join(p.strip_prefix(&canonical_root).unwrap_or(&p)));
    }
    out.sort();
    Ok(out)
}

/// Whether the entry a `[discover]` glob matched has the shape of an item of
/// `kind`, classified no-follow: a glob matches by name alone, so a directory
/// can match an agent glob and a link any of them.
///
/// For a skill the match is the anchor and the item is its parent directory,
/// so both must be the repo's own entries.
// spec: DSC-108 DSC-114 DSC-128 RES-4
fn matches_kind_shape(path: &Path, kind: ItemKind) -> bool {
    match kind {
        ItemKind::Skill => {
            file_name(path) == "SKILL.md"
                && is_regular_file_nofollow(path)
                && !path.parent().is_some_and(is_symlink)
        }
        ItemKind::Agent | ItemKind::Rule | ItemKind::Command => is_regular_file_nofollow(path),
        ItemKind::Workflow => {
            is_regular_file_nofollow(path) && path.extension().is_some_and(|e| e == "js")
        }
        ItemKind::Tool => is_dir_nofollow(path) && tool_anchor_ok(path),
        ItemKind::Resource => is_regular_file_nofollow(path) || is_dir_nofollow(path),
    }
}

/// The `include` patterns of `discover` that match no item, with their kind.
/// A pattern the scan refuses is not one.
// spec: CLI-295
pub(crate) fn empty_globs(root: &Path, discover: &Discover) -> Vec<(ItemKind, String)> {
    discover
        .kinds()
        .into_iter()
        .flat_map(|(kind, globs)| globs.include.iter().map(move |p| (kind, p)))
        .filter(|(kind, p)| glob_paths(root, p, *kind).is_ok_and(|m| m.is_empty()))
        .map(|(kind, p)| (kind, p.clone()))
        .collect()
}

/// Every path under `root` that `pattern` matches, found by a walk that does
/// not descend a symlinked directory and stops at the item depth cap.
///
/// `glob::glob` follows directory links while expanding `**` (and while
/// resolving each literal component), so a source shipping two `x -> .` links
/// branches the expansion exponentially before any per-match check runs. Here
/// a symlink is still yielded as a candidate (DSC-81 and DSC-108 judge it
/// below) but never entered. `*`, `?`, and `[..]` do not cross `/`; `**`
/// spans directories, as with `glob::glob`.
// spec: DSC-124
pub(super) fn glob_nofollow(
    root: &Path,
    pattern: &str,
) -> std::result::Result<Vec<PathBuf>, glob::PatternError> {
    // `./` and empty components are no-ops to `glob::glob`; drop them so the
    // pattern matches the root-relative paths the walk produces.
    let comps: Vec<&str> = pattern
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    let compiled = glob::Pattern::new(&comps.join("/"))?;
    let opts = glob::MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    // Start the walk at the pattern's literal leading components, so a
    // narrow pattern (`agents/*.md`) does not walk the whole repo. Each of
    // those components must be a real directory, not a link.
    let mut start = root.to_path_buf();
    let mut literal = 0;
    for c in &comps[..comps.len().saturating_sub(1)] {
        if c.contains(['*', '?', '[']) {
            break;
        }
        start.push(c);
        literal += 1;
    }
    if literal > 0 {
        let mut probe = root.to_path_buf();
        for c in &comps[..literal] {
            probe.push(c);
            if !std::fs::symlink_metadata(&probe).is_ok_and(|m| m.file_type().is_dir()) {
                return Ok(Vec::new());
            }
        }
    }
    let mut out = Vec::new();
    glob_walk(root, &start, &compiled, &opts, 0, &mut out);
    out.sort();
    Ok(out)
}

pub(super) fn glob_walk(
    root: &Path,
    dir: &Path,
    pattern: &glob::Pattern,
    opts: &glob::MatchOptions,
    depth: usize,
    out: &mut Vec<PathBuf>,
) {
    if depth > crate::install::MAX_ITEM_TREE_DEPTH {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if let Ok(rel) = path.strip_prefix(root)
            && pattern.matches_path_with(rel, *opts)
        {
            out.push(path.clone());
        }
        if ft.is_dir() {
            glob_walk(root, &path, pattern, opts, depth + 1, out);
        }
    }
}

/// True when `path` is a REGULAR file, classified WITHOUT following a symlink.
///
/// The scan runs over a tree the source controls entirely, so `Path::is_file`
/// (which follows) would answer about whatever a symlink points
/// at: a repo full of `workflows/<probe>.js` symlinks aimed at absolute paths on
/// the machine running the scan turns the item listing into a file-existence
/// oracle, and `review`'s size report would print a linked-to file's byte count.
/// Classifying by symlink metadata keeps every answer about the repo's own
/// entries. It also matches the install copy walk, which rejects a symlink
/// inside an item tree outright (LIFE-42, `install::copy_recursive_at`), so a
/// symlink that is not discovered here was never installable anyway.
///
/// spec: DSC-108
pub(super) fn is_regular_file_nofollow(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

/// True when a tool directory's optional `TOOL.md` anchor is acceptable: absent
/// (a tool needs no anchor), or a regular non-symlink file. A symlinked or
/// non-file `TOOL.md` would have its target's `description`/`bin`/`build` read
/// into the catalog, so the tool is not offered.
///
/// spec: DSC-115
pub(super) fn tool_anchor_ok(dir: &Path) -> bool {
    match std::fs::symlink_metadata(dir.join("TOOL.md")) {
        Ok(m) => m.file_type().is_file(),
        Err(_) => true,
    }
}

/// True when `path` is a directory, classified WITHOUT following a symlink.
///
/// The companion to [`is_regular_file_nofollow`] for the directory-shaped kinds.
/// A skill is a directory plus a `SKILL.md` anchor and a tool is a bare
/// directory, so without this the oracle the flat kinds close stays open one
/// kind over -- and for a skill it is worse than an existence bit, since the
/// anchor's frontmatter `description:` is read into the catalog and shown by
/// `recall`/`probe`. An item found through a link could not be installed anyway
/// (LIFE-42 refuses a symlinked item root in `install::copy_recursive_at`), so
/// discovering one only ever produces an offer `mind` cannot honor.
///
/// spec: DSC-108
pub(super) fn is_dir_nofollow(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

/// True when `path` is itself a symlink (its LAST component; an intermediate
/// link is resolved, as everywhere else in the scan).
///
/// spec: DSC-108
pub(super) fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// `path` with every symlink in it resolved, or as given when it does not
/// resolve.
pub(super) fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Whether `path`, relative to `clone_root`, is a directory of the clone. One
/// that a symlink takes out of it is not.
// spec: MKT-9
pub(crate) fn has_directory(clone_root: &Path, path: &str) -> bool {
    clone_root
        .join(path)
        .canonicalize()
        .is_ok_and(|p| p.is_dir() && p.starts_with(canonical(clone_root)))
}

/// [`read_dir_opt`] for a kind container (`skills/`, `agents/`, `workflows/`,
/// ...): a container that is itself a symlink yields nothing, since listing it
/// would walk a directory outside the source before the per-entry no-follow
/// checks ever ran.
///
/// spec: DSC-108
pub(super) fn read_container_opt(dir: &Path) -> Result<Vec<PathBuf>> {
    if is_symlink(dir) {
        return Ok(Vec::new());
    }
    read_dir_opt(dir)
}

/// Read a directory's entries, treating an absent directory, or a file where
/// one would be, as empty: a repo may well have a file named `tools`.
// spec: DSC-13
pub(super) fn read_dir_opt(dir: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::read_dir(dir) {
        Ok(rd) => {
            let mut paths = Vec::new();
            for entry in rd {
                let entry = entry.map_err(|e| MindError::io(dir, e))?;
                paths.push(entry.path());
            }
            paths.sort();
            Ok(paths)
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(Vec::new())
        }
        Err(e) => Err(MindError::io(dir, e)),
    }
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// All text files for an item: every file under a skill dir, or the single
/// agent/rule/command/workflow file. The full list for every kind, including an
/// over-cap workflow; `review`'s own content checks drop that one (WF-55).
pub(crate) fn item_files(item: &CatalogItem) -> Vec<PathBuf> {
    if item.path.is_dir() {
        let mut files = Vec::new();
        collect_files(&item.path, &mut files);
        files.sort();
        // spec: IGN-11 -- a file the ignore set excludes is not part of the
        // item, so it is invisible to every pass that reads an item's tree:
        // token expansion and its NS-57 `expand:` list, the reference scans,
        // `review`'s findings, and the duplicate-tooling advisory. mind will
        // not install it, so it cannot be a source of references mind resolves,
        // and a finding against a file the user never receives is noise.
        //
        // A set that fails to compile cannot happen after a scan (`catalog`
        // validates every pattern there, IGN-4), but falling back to the
        // built-ins rather than to nothing keeps `.git/` out of the listing on
        // any path that reached here another way.
        let ignore = item
            .ignore_set()
            .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
        files.retain(|f| {
            let rel = f.strip_prefix(&item.path).unwrap_or(f);
            !ignore.is_under_ignored(rel)
        });
        files
    } else {
        vec![item.path.clone()]
    }
}

/// Recursively collect every file under `dir`.
pub(crate) fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    collect_files_at(dir, out, 0);
}

// spec: DSC-124 -- classified no-follow and depth-capped: the tree is the
// source's, so a link must not loop the walk or reach outside the item.
pub(super) fn collect_files_at(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > crate::install::MAX_ITEM_TREE_DEPTH {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            collect_files_at(&path, out, depth + 1);
        } else {
            out.push(path);
        }
    }
}
