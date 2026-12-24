//! Author-side source validation: `mind review <target>`.
//!
//! Validates a source before it is published or melded, surfacing every problem
//! that would otherwise only appear at meld/install time. Read-only; installs
//! nothing and changes nothing on disk.
//!
//! spec: CLI-130, CLI-131, CLI-132, CLI-133, CLI-237, CLI-238

mod checks;

use std::path::{Path, PathBuf};

pub(crate) use checks::duplicate_tooling_findings;
use checks::run_checks;
#[cfg(test)]
use checks::{referenced_source_files, review_item_files};

use crate::discovery::catalog::{CatalogItem, scan_source_reporting};
use crate::discovery::mindfile::MindToml;
use crate::error::{MindError, Result};
use crate::git;
use crate::paths::{self, Paths};
use crate::resolve::source_matches;
use crate::source::{Registry, Source, parse_spec};

/// A single finding from a review run.
#[derive(Debug)]
pub struct Finding {
    /// Machine-stable tag.
    pub kind: &'static str,
    /// Human-readable message.
    pub message: String,
}

impl Finding {
    /// Both constructors sanitize `message` to one line (CLI-224) through the same
    /// `strip_ansi` boundary CLI-186 applies to git stderr: a finding message
    /// is built from source-controlled text (a token, an `item.key()`), and it
    /// reaches both stderr (`print_findings`) and `--json`'s `details` member
    /// (CLI-219/CLI-221) verbatim from `Finding::message`. Sanitizing here,
    /// once, at construction, means both output paths inherit the stripped
    /// string rather than each needing its own call that could drift out of
    /// sync.
    pub(crate) fn hard(kind: &'static str, message: impl Into<String>) -> Self {
        Finding {
            kind,
            message: crate::sanitize::strip_ansi(&message.into()),
        }
    }

    pub(crate) fn advisory(kind: &'static str, message: impl Into<String>) -> Self {
        Finding {
            kind,
            message: crate::sanitize::strip_ansi(&message.into()),
        }
    }
}

/// Print findings in the shared format: `error [kind]: message` for hard
/// findings (to stderr) and `advisory [kind]: message` for advisory findings (to
/// stdout). `review`, `review --policy`, and `init-source` all print through this
/// so their findings read identically.
pub(crate) fn print_findings(hard: &[Finding], advisory: &[Finding]) {
    for f in hard {
        eprintln!("error [{}]: {}", f.kind, f.message);
    }
    for f in advisory {
        println!("advisory [{}]: {}", f.kind, f.message);
    }
}

/// The result of a review run.
pub struct ReviewResult {
    pub hard: Vec<Finding>,
    pub advisory: Vec<Finding>,
    /// Files rewritten by `--fix` (CLI-138), relative-or-absolute as displayed.
    /// Always empty unless `--fix` ran against a local target.
    pub fixed: Vec<String>,
}

/// `mind review <target> [--namespace <prefix>]`
///
/// Returns Ok(ReviewResult) where the hard and advisory findings are collected.
/// The caller decides whether to exit non-zero (any hard findings => non-zero).
///
/// `fix` enables the in-place token rewrite (CLI-138); it is honored only for a
/// local-path target and otherwise produces a hard refusal that changes nothing.
///
/// spec: CLI-130, CLI-131, CLI-132, CLI-133, CLI-135, CLI-136, CLI-137, CLI-138
pub fn review(
    paths: &Paths,
    target: &str,
    alias: Option<String>,
    fix: bool,
) -> Result<ReviewResult> {
    let (source_dir, _temp_guard, is_local, tags_url) = resolve_target(paths, target, &alias)?;
    let mut result = run_checks(paths, &source_dir, alias.clone(), fix, is_local)?;
    // spec: VER-130 -- only a tree whose mind.toml parsed reaches this; a
    // parse error is already the run's hard finding.
    if !result.hard.iter().any(|f| f.kind == "toml-parse-error") {
        release_tag_checks(paths, &source_dir, &tags_url, alias, &mut result)?;
    }
    Ok(result)
}

/// VER-130: check a source's `release-tags` against its tags. A template that
/// does not parse (VER-2) is Check 1's hard finding; a template matching no tag, and a tag fitting the
/// template's prefix and suffix whose remainder is not semver (VER-10), are
/// advisories. The VER-65 checks then run from the highest release to the
/// reviewed tree, so an apparent break shows before a compatible tag. Tags are
/// listed from `tags_url`: the local repo for a local target, the remote for a
/// remote or melded one.
fn release_tag_checks(
    paths: &Paths,
    source_dir: &Path,
    tags_url: &str,
    alias: Option<String>,
    result: &mut ReviewResult,
) -> Result<()> {
    let Ok(Some(mindfile)) = MindToml::load(source_dir) else {
        return Ok(());
    };
    // A template that does not parse fails `MindToml::load`, which Check 1
    // already reports as `toml-parse-error`.
    let Ok(Some(template)) = mindfile
        .source
        .release_template(&source_dir.join("mind.toml"))
    else {
        return Ok(());
    };
    let tags = match git::ls_remote_tags(tags_url) {
        Ok(t) => t,
        Err(e) => {
            result.advisory.push(Finding::advisory(
                "release-tags-unchecked",
                format!("could not list tags to check release-tags {template}: {e}"),
            ));
            return Ok(());
        }
    };
    for (tag, _) in &tags {
        if template.is_near_miss(tag) {
            result.advisory.push(Finding::advisory(
                "non-semver-release-tag",
                format!(
                    "tag {tag} fits release-tags \"{template}\" but is not a semver version; \
                     it is never selected"
                ),
            ));
        }
    }
    let (releases, _) = crate::version::releases(&template, &tags);
    // Compare with the release consumers are on: the highest stable,
    // non-yanked one (VER-50), not a newer prerelease or a yanked version.
    let yanked = mindfile
        .source
        .yanked_versions(&source_dir.join("mind.toml"))
        .unwrap_or_default();
    let Some(highest) =
        crate::version::highest_stable(&releases, &yanked).or_else(|| releases.first())
    else {
        result.advisory.push(Finding::advisory(
            "no-release-tags",
            format!(
                "release-tags \"{template}\" matches no tag; a version pin finds nothing until \
                 a release is tagged"
            ),
        ));
        return Ok(());
    };

    // The highest release's catalog, from a throwaway clone at its tag.
    // spec: HOME-14
    let tmp = paths.scratch_dir()?.join(format!(
        "review-release-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    ));
    let _guard = TempDirGuard(tmp.clone());
    if let Err(e) = git::clone_shallow_at(
        tags_url,
        &tmp,
        &crate::source::Pin::Tag(highest.tag.clone()),
    ) {
        result.advisory.push(Finding::advisory(
            "release-tags-unchecked",
            format!(
                "could not check out release {} to compare with: {e}",
                highest.tag
            ),
        ));
        return Ok(());
    }
    let released_mindfile = MindToml::load(&tmp).ok().flatten();
    let mut released: Vec<CatalogItem> = Vec::new();
    let mut current: Vec<CatalogItem> = Vec::new();
    let scanned = scan_source_reporting(
        &tmp,
        &build_source(&tmp, &released_mindfile, alias.clone()),
        &mut released,
    )
    .and_then(|_| {
        scan_source_reporting(
            source_dir,
            &build_source(source_dir, &Some(mindfile), alias),
            &mut current,
        )
    });
    if scanned.is_err() {
        // Either scan failing is reported by the main checks or not
        // comparable; the comparison is advisory, so skip it.
        return Ok(());
    }
    let siblings: Vec<&CatalogItem> = current.iter().collect();
    let cases = crate::commands::apparent_break_cases(
        released
            .iter()
            .map(|c| (c.kind, c.name.as_str(), format!("{}:{}", c.kind, c.name))),
        &siblings,
    );
    for case in cases {
        result.advisory.push(Finding::advisory(
            "apparent-break",
            format!(
                "since release {} ({}), this tree {case}; a compatible release would break \
                 consumers on ^{}",
                highest.version, highest.tag, highest.version
            ),
        ));
    }
    Ok(())
}

/// `mind review --policy <path>` — validate a managed policy file.
///
/// Calls [`crate::policy::load_file`] at the given path. A parse error, unknown
/// key, or invariant violation surfaces as a hard finding and causes a non-zero
/// exit (reusing the same `ReviewResult`/exit machinery as source review so CLI
/// output and exit semantics are identical). On success, prints a clean "valid"
/// message and optionally advisory findings.
///
/// spec: POL-50
pub fn review_policy(path: &Path) -> crate::error::Result<ReviewResult> {
    let mut hard: Vec<Finding> = Vec::new();
    let mut advisory: Vec<Finding> = Vec::new();

    match crate::policy::load_file(path) {
        Err(e) => {
            // A TOML error spans lines, with a caret under the bad key.
            hard.push(Finding {
                kind: "invalid-policy",
                message: crate::sanitize::strip_ansi_lines(e.to_string().trim_end()),
            });
        }
        Ok(policy) => {
            // Advisory: lock=true but allow is empty means everything is blocked.
            if policy.lock() && policy.allow().is_empty() {
                advisory.push(Finding::advisory(
                    "lock-without-allow",
                    "lock=true but [sources].allow is empty; every meld will be blocked",
                ));
            }
            // Advisory: auto_meld entries present without lock or pinned constraints
            // means org-provisioned sources float freely.
            if !policy.auto_meld().is_empty() && !policy.pinned() && !policy.lock() {
                advisory.push(Finding::advisory(
                    "unpinned-auto-meld",
                    "[[sources.auto_meld]] entries are present but pinned=false and lock=false; \
                     org-provisioned sources will track floating branches",
                ));
            }
        }
    }

    Ok(ReviewResult {
        hard,
        advisory,
        fixed: Vec::new(),
    })
}

/// Print the result of a `review --policy` run and exit non-zero on hard errors.
/// Mirrors the output format of `commands::review` so the two modes are consistent.
///
/// spec: POL-50
pub fn dispatch_policy(path: &Path) -> crate::error::Result<()> {
    let result = review_policy(path)?;

    print_findings(&result.hard, &result.advisory);

    if result.hard.is_empty() {
        if result.advisory.is_empty() {
            println!("review --policy: valid (no issues found)");
        } else {
            println!(
                "review --policy: valid ({} advisory finding(s))",
                result.advisory.len()
            );
        }
        Ok(())
    } else {
        println!(
            "\nreview --policy: {} hard error(s), {} advisory finding(s)",
            result.hard.len(),
            result.advisory.len()
        );
        Err(MindError::ReviewFailed {
            hard: result.hard.len(),
        })
    }
}

/// Resolve `target` to a source directory. Returns the path and an optional
/// temp-dir guard that removes the cloned directory when dropped. The guard is
/// `Some` only for remote-spec targets.
///
/// Precedence: exact/suffix registry match > existing local directory > remote
/// spec.
/// spec: CLI-130 CLI-214
///
/// The trailing `bool` is `true` only for a local working-tree path: the one
/// target kind `--fix` (CLI-138) may rewrite. A registry selector resolves to
/// mind's managed clone and a repo spec to a discarded temp clone, so both are
/// `false`.
fn resolve_target(
    paths: &Paths,
    target: &str,
    alias: &Option<String>,
) -> Result<(PathBuf, Option<TempDirGuard>, bool, String)> {
    // Try registry match first (exact or suffix).
    // This covers both the melded-selector case and the "owner/repo" ambiguity.
    if let Some((dir, url)) = try_registry_match(paths, target)? {
        return Ok((dir, None, false, url));
    }

    // spec: CLI-214 -- a target naming an EXISTING directory is reviewed as
    // that local path regardless of what it would otherwise parse as. Without
    // this, a two-segment relative path like `skills/greet` parses as an
    // `owner/repo` remote spec (`parse_spec` only recognizes `/`, `./`, `../`,
    // or `file://` as local) and shallow-clones it from github.com -- a
    // surprise network call for a directory the user meant literally.
    // `review` is read-only, so nothing is persisted by taking this branch.
    // Checked between the registry match and `parse_spec`, not inside it:
    // `parse_spec` itself must NOT globally prefer an existing directory (a
    // `meld` persists an identity and clone path, and preferring cwd there
    // would make a repo whose name matches a local dir change meaning with
    // the caller's cwd).
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(dir) = crate::source::resolve_local_dir(&cwd, target) {
        if let Some(note) = shadow_note(target) {
            eprintln!("{note}");
        }
        let _ = alias; // alias is applied at check time, not here
        let url = dir.to_string_lossy().into_owned();
        return Ok((dir, None, true, url));
    }

    // Parse as a spec (local path or remote).
    let source = parse_spec(target)?;

    // Local path: the URL is the filesystem path; no clone needed.
    if source.host == "local" {
        let dir = PathBuf::from(&source.url);
        if !dir.is_dir() {
            return Err(MindError::Io {
                path: dir,
                source: std::io::Error::new(std::io::ErrorKind::NotFound, "not a directory"),
            });
        }
        let _ = alias; // alias is applied at check time, not here
        return Ok((dir, None, true, source.url));
    }

    // Remote spec: shallow-clone to a temp dir, register a drop guard.
    // spec: HOME-14
    let tmp = paths.scratch_dir()?.join(format!(
        "review-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    ));
    paths::mkdir_p(&tmp)?;
    let guard = TempDirGuard(tmp.clone());

    // spec: DSC-120 -- a throwaway clone stays shallow regardless of history.
    git::clone_shallow_at(&source.url, &tmp, &crate::source::Pin::DefaultBranch)?;
    Ok((tmp, Some(guard), false, source.url))
}

/// The advisory note printed when `target` is read as a local directory
/// (CLI-214) but ALSO parses as a valid remote repo spec, so the ambiguity is
/// visible and the escape to force the remote reading is spelled out.
/// Returns `None` when `target` does not also parse as a remote spec (the
/// common case: no ambiguity to report), including when it is itself a `/`,
/// `./`, `../`, or `file://` local-path spec (those already mean "this local
/// path" unambiguously). Pure: `parse_spec_quiet` touches no disk or network.
///
/// spec: CLI-214 CLI-216 -- the parse is the QUIET one. `parse_spec` itself
/// prints the CLI-215 note ("'x' is also a directory here; ... use './x'") on
/// this exact shape, and this function's own message says `review` already read
/// the target as that local path, so routing through the printing parse emitted
/// two notes telling the user opposite things.
fn shadow_note(target: &str) -> Option<String> {
    let remote = crate::source::parse_spec_quiet(target).ok()?;
    if remote.host == "local" {
        return None;
    }
    // spec: CLI-225 -- `target` is the user's own `review` argument, but it
    // lands in a pasteable `mind review github:<target>` remedy and the
    // identity validators permit shell metacharacters in an owner/repo (only
    // `/`, `\`, control characters, and per-part `@`/`#` are rejected; see
    // `validate_identity_part`). A directory named e.g. `owner/repo;cmd` both
    // resolves as a local dir here AND parses as a non-local remote spec, so it
    // reaches this note; framed in a bare single-quote frame it would break out.
    // Route the whole `github:<target>` argument through `shell_quote` (and use
    // the house `\`mind ...\`` presentation frame) so a verbatim paste is inert.
    let quoted = crate::sanitize::shell_quote(&format!("github:{target}"));
    Some(format!(
        "note: '{target}' is also a valid repo spec, but a directory named '{target}' exists \
         here, so it is reviewed as that local path; to review the remote repo instead, run \
         `mind review {quoted}`"
    ))
}

/// Look up `target` as a registry selector. Returns the clone dir and the
/// source's url if found.
fn try_registry_match(paths: &Paths, target: &str) -> Result<Option<(PathBuf, String)>> {
    let registry = Registry::load(paths)?;
    let matches: Vec<&Source> = registry
        .sources
        .iter()
        .filter(|s| source_matches(&s.name, target))
        .collect();

    match matches.as_slice() {
        [] => Ok(None),
        [only] => {
            let dir = only.clone_dir(paths);
            Ok(Some((dir, only.url.clone())))
        }
        many => Err(MindError::AmbiguousSource {
            query: target.to_string(),
            candidates: many.iter().map(|s| s.name.clone()).collect(),
        }),
    }
}

/// Build a synthetic `Source` for the directory being reviewed.
fn build_source(source_dir: &Path, mindfile: &Option<MindToml>, alias: Option<String>) -> Source {
    // Derive a source-like identity from the path.
    let url = source_dir.to_string_lossy().into_owned();
    let mut comps = url.trim_end_matches('/').rsplit('/');
    let repo = comps
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("repo")
        .to_string();
    let owner = comps
        .next()
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .unwrap_or("local")
        .to_string();

    let description = mindfile.as_ref().and_then(|m| m.source.description.clone());

    Source {
        name: format!("local/{owner}/{repo}"),
        url: url.clone(),
        host: "local".to_string(),
        owner,
        repo,
        commit: None,
        description,
        as_alias: alias.clone(),
        alias,
        pin: crate::source::Pin::default(),
        roots: None,
        flat_skills: false,
        full_history: false,
        add_roots: None,
        item_path: None,
        item_kind: None,
        curated_by: None,
        origin: None,
        plugin_version: None,
        install_hooks: Vec::new(),
        items_hooks: Vec::new(),
        install_hook: None,
        install_hook_commit: None,
        profiles: None,
        profile_snapshot: None,
        whole_snapshot: None,
        auto_update: None,
        lobe: None,
        chosen_home: false,
    }
}

/// A RAII guard that removes a temp directory on drop.
struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests;
