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
    let target = resolve_target(paths, target)?;
    let mut result = run_checks(&target, alias.clone(), fix)?;
    // spec: VER-130 -- only a tree whose mind.toml parsed reaches this; a
    // parse error is already the run's hard finding.
    if !result.hard.iter().any(|f| f.kind == "toml-parse-error") {
        release_tag_checks(paths, &target, alias, &mut result)?;
    }
    Ok(result)
}

/// VER-130: check a source's `release-tags` against its tags. A template that
/// does not parse (VER-2) is Check 1's hard finding; a template matching no tag, and a tag fitting the
/// template's prefix and suffix whose remainder is not semver (VER-10), are
/// advisories. The VER-65 checks then run from the highest release to the
/// reviewed tree, so an apparent break shows before a compatible tag. Tags are
/// listed from the target's `url`: the local repo for a local target, the remote
/// for a remote or melded one.
fn release_tag_checks(
    paths: &Paths,
    target: &Target,
    alias: Option<String>,
    result: &mut ReviewResult,
) -> Result<()> {
    let Target {
        dir: source_dir,
        url: tags_url,
        ..
    } = target;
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
    let tmp = paths.scratch_tree("review-release")?;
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
        &target.source(&tmp, &released_mindfile, alias.clone()),
        &mut released,
    )
    .and_then(|_| {
        scan_source_reporting(
            source_dir,
            &target.source(source_dir, &Some(mindfile), alias),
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
        released.iter().map(|c| crate::commands::OldItem {
            kind: c.kind,
            name: &c.name,
            plugin: c.plugin.as_deref(),
            key: c.display_key(),
        }),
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
/// key, or invariant violation surfaces as a hard finding (reusing the same
/// `ReviewResult`/exit machinery as source review so CLI output and exit
/// semantics are identical). On success, prints a clean "valid" message and
/// optionally advisory findings. A file that cannot be read is an error: there
/// was nothing to validate (CLI-308).
///
/// spec: POL-50
pub fn review_policy(path: &Path) -> crate::error::Result<ReviewResult> {
    let mut hard: Vec<Finding> = Vec::new();
    let mut advisory: Vec<Finding> = Vec::new();

    match crate::policy::load_file(path) {
        Err(e @ MindError::Io { .. }) => return Err(e),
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
            // Advisory: auto-meld entries present without lock or pinned constraints
            // means org-provisioned sources float freely.
            if !policy.auto_meld().is_empty() && !policy.pinned() && !policy.lock() {
                advisory.push(Finding::advisory(
                    "unpinned-auto-meld",
                    "[[sources.auto-meld]] entries are present but pinned=false and lock=false; \
                     org-provisioned sources will track floating branches",
                ));
            }
            // Advisory: an accepted source on a moving branch runs whatever is
            // pushed there, with nobody asked.
            // spec: POL-80
            if !policy.hooks_accept().is_empty() && !policy.pinned() {
                advisory.push(Finding::advisory(
                    "unpinned-accepted-hooks",
                    "[hooks].accept is set but pinned=false; the hooks of an accepted source on a \
                     floating branch run without a prompt as soon as they change",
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

/// Print the result of a `review --policy` run, and fail on hard errors.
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

/// What a review reads.
struct Target {
    /// The source's directory.
    dir: PathBuf,
    /// Where its release tags are listed from.
    url: String,
    /// Whether it is a local working tree: the one kind of target `--fix`
    /// (CLI-138) may rewrite. A registry selector resolves to mind's managed
    /// clone and a repo spec to a discarded temp clone.
    is_local: bool,
    /// The melded source, for a registry selector.
    melded: Option<Source>,
    /// Removes the clone of a repo spec when dropped.
    _clone: Option<paths::ScratchTree>,
}

impl Target {
    /// A target that is not melded.
    fn new(dir: PathBuf, url: String, is_local: bool) -> Target {
        Target {
            dir,
            url,
            is_local,
            melded: None,
            _clone: None,
        }
    }

    /// The source to scan at `dir`, the target's directory or a release of it.
    /// A melded one is what it is registered as: it can be one item or plugin of
    /// its repo, or have scan roots of its own.
    // spec: CLI-130
    fn source(&self, dir: &Path, mindfile: &Option<MindToml>, alias: Option<String>) -> Source {
        match &self.melded {
            Some(melded) => Source {
                as_alias: alias.clone(),
                alias,
                ..melded.clone()
            },
            None => build_source(dir, mindfile, alias),
        }
    }

    /// Whether the source is its whole repo, so that what the `mind.toml` and
    /// the marketplace there say of its items is checked too.
    fn is_whole_repo(&self) -> bool {
        self.melded.as_ref().is_none_or(Source::is_whole_repo)
    }
}

/// Resolve `target` to a source directory.
///
/// Precedence: exact/suffix registry match > existing local directory > remote
/// spec.
/// spec: CLI-130 CLI-214
fn resolve_target(paths: &Paths, target: &str) -> Result<Target> {
    // Try registry match first (exact or suffix).
    // This covers both the melded-selector case and the "owner/repo" ambiguity.
    if let Some(melded) = try_registry_match(paths, target)? {
        return Ok(Target {
            melded: Some(melded.clone()),
            ..Target::new(melded.clone_dir(paths), melded.url, false)
        });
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
        let url = dir.to_string_lossy().into_owned();
        return Ok(Target::new(dir, url, true));
    }

    // Parse as a spec (local path or remote).
    let source = parse_spec(target)?;

    // Local path: the URL is the filesystem path; no clone needed.
    if source.host == "local" {
        let dir = PathBuf::from(&source.url);
        if !dir.is_dir() {
            return Err(MindError::NotADirectory {
                path: crate::sanitize::display_path(&dir),
            });
        }
        return Ok(Target::new(dir, source.url, true));
    }

    // Remote spec: shallow-clone to a temp dir, register a drop guard.
    let tmp = paths.scratch_tree("review")?;

    // spec: DSC-120 -- a throwaway clone stays shallow regardless of history.
    git::clone_shallow_at(&source.url, &tmp, &crate::source::Pin::DefaultBranch)?;
    let mut target = Target::new(tmp.to_path_buf(), source.url, false);
    target._clone = Some(tmp);
    Ok(target)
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

/// Look up `target` as a registry selector.
fn try_registry_match(paths: &Paths, target: &str) -> Result<Option<Source>> {
    let registry = Registry::load(paths)?;
    let matches: Vec<&Source> = registry
        .sources
        .iter()
        .filter(|s| source_matches(&s.name, target))
        .collect();

    match matches.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some((*only).clone())),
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
        plugin_path: None,
        plugin_components: None,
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

#[cfg(test)]
mod tests;
