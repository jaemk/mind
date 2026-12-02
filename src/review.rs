//! Author-side source validation: `mind review <target>`.
//!
//! Validates a source before it is published or melded, surfacing every problem
//! that would otherwise only appear at meld/install time. Read-only; installs
//! nothing and changes nothing on disk.
//!
//! spec: CLI-130, CLI-131, CLI-132, CLI-133, CLI-237, CLI-238

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::catalog::{CatalogItem, scan_source_reporting};
use crate::error::{MindError, Result};
use crate::git;
use crate::mindfile::MindToml;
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
    /// Both constructors sanitize `message` (CLI-224) through the same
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

/// `mind review <target> [--as <prefix>]`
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
            hard.push(Finding::hard("invalid-policy", format!("{e}")));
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
    let quoted = crate::error::shell_quote(&format!("github:{target}"));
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

/// Run all checks against the source directory. Returns collected findings.
///
/// spec: CLI-131, CLI-132, CLI-133, CLI-135, CLI-136, CLI-137, CLI-138,
/// CLI-237, CLI-238
fn run_checks(
    _paths: &Paths,
    source_dir: &Path,
    alias: Option<String>,
    fix: bool,
    is_local: bool,
) -> Result<ReviewResult> {
    let mut hard: Vec<Finding> = Vec::new();
    let mut advisory: Vec<Finding> = Vec::new();

    // --- Check 1: mind.toml parse + schema ---
    // A malformed or schema-violating mind.toml is a hard error (CLI-132).
    let mindfile = match MindToml::load(source_dir) {
        Ok(mf) => mf,
        Err(e) => {
            // spec: PROF-30 -- a [profiles] violation (PROF-2..4) is its own
            // finding kind; validate_table prefixes every such message.
            let kind = match &e {
                MindError::MindToml { msg, .. } if msg.starts_with("[profiles]: ") => {
                    "invalid-profile"
                }
                _ => "toml-parse-error",
            };
            hard.push(Finding::hard(kind, format!("mind.toml error: {e}")));
            return Ok(ReviewResult {
                hard,
                advisory,
                fixed: Vec::new(),
            });
        }
    };

    // --- Check 2: conflicting [source] pin directive ---
    // Two pin directives is a hard error (CLI-132).
    if let Some(ref mf) = mindfile {
        let toml_path = source_dir.join("mind.toml");
        if let Err(e) = mf.source.pin_directive(&toml_path) {
            hard.push(Finding::hard("conflicting-pin", format!("{e}")));
            // Don't abort here; other checks may still be useful.
        }
        // spec: VER-53 -- an exact pin-version still works, as its caret, but
        // likely is not what the maintainer meant.
        if mf.source.pin_version_is_exact()
            && let Some(v) = mf.source.pin_version.as_deref()
        {
            let v = crate::sanitize::strip_ansi(v);
            let caret = v.trim_start_matches('=');
            advisory.push(Finding::advisory(
                "exact-pin-version",
                format!(
                    "[source].pin-version \"{v}\" reads as \"^{caret}\": a source recommends a range, and a consumer holds one release with `--pin version=={caret}`"
                ),
            ));
        }
    }

    // --- Check 6 (hoisted): declared hooks advisory ---
    // spec: HOOK-40, HOOK-58
    // Surface every declared hook (install + uninstall, required + optional) so
    // a consumer sees, before melding, that the source will ask to run arbitrary
    // code. This is placed before any early-returning scan checks so it fires on
    // every code path where the mind.toml parsed successfully and declares hooks,
    // including paths that encounter version-gate, unknown-kind, or other scan
    // errors later. It must NOT fire when mind.toml itself failed to parse
    // (Check 1's hard-error path returns before reaching here).
    //
    // resolved_hooks folds legacy [source].install (HOOK-50 back-compat) as the
    // first required install hook and appends [[hooks]] entries in declaration
    // order. An unknown event in [[hooks]] is already a hard mind.toml error
    // caught by scan later; here we propagate any unexpected Err rather than
    // double-reporting or silently swallowing it.
    if let Some(ref mf) = mindfile {
        let toml_path_for_hooks = source_dir.join("mind.toml");
        match mf.resolved_hooks(&toml_path_for_hooks) {
            Ok(hooks) => {
                for hook in &hooks {
                    let event_str = hook.event.as_str();
                    let req_str = if hook.optional {
                        "optional"
                    } else {
                        "required"
                    };
                    // CLI-224: sanitize each source-derived field (the hook
                    // label, the hook command) BEFORE composing them into the
                    // message -- a dangling escape in one field must not eat
                    // its neighbors ahead of `Finding`'s own (idempotent)
                    // backstop strip at construction.
                    let label = crate::sanitize::strip_ansi(hook.label());
                    // spec: HOOK-199
                    let run = crate::sanitize::show_command(&hook.run, "\\n");
                    advisory.push(Finding::advisory(
                        "install-hook",
                        format!(
                            "source declares a {} {} hook '{}': {}",
                            req_str, event_str, label, run,
                        ),
                    ));
                }
                // spec: HOOK-90 -- [source].install is deprecated in favor of
                // [[hooks]] with event = "install". Emit an advisory when the
                // legacy field is present so maintainers can migrate.
                if let Some(raw) = &mf.source.install {
                    let cmd = raw.trim();
                    if !cmd.is_empty() {
                        // spec: CLI-224 -- sanitize before composing.
                        let cmd = crate::sanitize::strip_ansi(cmd);
                        advisory.push(Finding::advisory(
                            "deprecated-field",
                            format!(
                                "[source].install is deprecated; use a [[hooks]] entry instead: \
                                 run = \"{cmd}\", event = \"install\""
                            ),
                        ));
                    }
                }
            }
            Err(e) => {
                // A bad event string is a schema error caught as a hard finding
                // by the catalog scan; propagate here to avoid dropping it.
                hard.push(Finding::hard(
                    "toml-parse-error",
                    format!("mind.toml error: {e}"),
                ));
                return Ok(ReviewResult {
                    hard,
                    advisory,
                    fixed: Vec::new(),
                });
            }
        }
    }

    // --- Check 6b: deprecated `as` key in [discover.sources] (advisory) ---
    // spec: DSC-78
    // The `as` key in a [[discover.sources]] entry is deprecated; the canonical
    // key is `namespace`. Emit an advisory for each entry that uses `as` without
    // also supplying the canonical `namespace` key.
    if let Some(ref mf) = mindfile
        && let Some(d) = mf.discover.as_ref()
    {
        for entry in &d.sources {
            if entry.alias.is_some() && entry.namespace.is_none() {
                // spec: CLI-224 -- sanitize before composing.
                let source = crate::sanitize::strip_ansi(&entry.source);
                advisory.push(Finding::advisory(
                    "deprecated-field",
                    format!(
                        "[discover.sources] entry for '{}': use 'namespace = ...' instead of \
                         the deprecated 'as = ...' key",
                        source
                    ),
                ));
            }
        }
    }

    // --- Check 3: catalog scan (version gate + unknown kind) ---
    // Build a synthetic source for scanning. Use scan_source_at so we can pass
    // the actual source_dir directly, bypassing the clone_dir() path resolution
    // that catalog::scan uses (which would require the dir to live at the
    // standard sources/<host>/<owner>/<repo> location).
    let source = build_source(source_dir, &mindfile, alias);

    // An unmet min-mind-version and an unknown kind are hard findings
    // (CLI-132). The scan itself only warns on the version (DSC-40), so the
    // finding is raised here and the scan's own warning is suppressed.
    if let Some(required) = crate::mindfile::unmet_min_version(mindfile.as_ref()) {
        crate::catalog::first_version_warning(&source.name);
        hard.push(Finding::hard(
            "incompatible-version",
            format!(
                "source '{}' requires mind >= {required}; this is mind {}",
                source.name,
                env!("CARGO_PKG_VERSION")
            ),
        ));
        return Ok(ReviewResult {
            hard,
            advisory,
            fixed: Vec::new(),
        });
    }
    let mut items: Vec<CatalogItem> = Vec::new();
    let unreferenced = match scan_source_reporting(source_dir, &source, &mut items) {
        Ok(dropped) => dropped,
        Err(MindError::MindToml { ref msg, .. }) if msg.contains("unknown item kind") => {
            hard.push(Finding::hard(
                "unknown-kind",
                format!("mind.toml error: {msg}"),
            ));
            return Ok(ReviewResult {
                hard,
                advisory,
                fixed: Vec::new(),
            });
        }
        Err(e) => {
            hard.push(Finding::hard("scan-error", format!("scan error: {e}")));
            return Ok(ReviewResult {
                hard,
                advisory,
                fixed: Vec::new(),
            });
        }
    };

    // --- Check 3a: convention resources nothing references (advisory) ---
    // spec: RES-14 -- the scan drops these silently (RES-3); an author whose
    // prose names `resources/<name>` without a token hears it here.
    // The path is shown relative to the source, so an `--add-root` entry reads
    // as `<root>/resources/<name>` rather than a bare `resources/<name>`.
    for item in &unreferenced {
        let name = item.display_name();
        let rel = item.path.strip_prefix(source_dir).unwrap_or(&item.path);
        advisory.push(Finding::advisory(
            "unreferenced-resource",
            format!(
                "{} is not referenced by any item, so it is not offered; an item reaches it by \
                 writing {{{{resources:{name}}}}}",
                rel.display()
            ),
        ));
    }

    // --- Check 3b: profile members against the catalog (PROF-30) ---
    // An exact member naming an item the source does not offer is hard
    // (PROF-5); a glob matching nothing and a profile expanding to nothing
    // are advisory. Finding::hard/advisory sanitize the message (CLI-224).
    if let Some(table) = mindfile.as_ref().and_then(|mf| mf.profiles.as_ref()) {
        let lint = crate::profile::lint(table, &items, &source.name);
        for (profile, member) in &lint.missing_exact {
            hard.push(Finding::hard(
                "bad-profile-member",
                format!(
                    "profile '{profile}': member '{}' names an item the source does not offer",
                    crate::sanitize::strip_ansi(member)
                ),
            ));
        }
        for (profile, member) in &lint.empty_globs {
            advisory.push(Finding::advisory(
                "empty-profile-member",
                format!(
                    "profile '{profile}': member '{}' matches no item the source offers",
                    crate::sanitize::strip_ansi(member)
                ),
            ));
        }
        for profile in &lint.empty_profiles {
            advisory.push(Finding::advisory(
                "empty-profile",
                format!("profile '{profile}' expands to no items"),
            ));
        }
    }

    // --- Check 4: missing descriptions (advisory) ---
    // CLI-132: missing description is advisory only.
    //
    // spec: WF-54 -- a workflow is exempt. Its description comes from `meta`
    // (WF-4) and a `.js` file has no frontmatter at all, so this message's
    // "no description in frontmatter or mind.toml" would point the author at a
    // site the kind does not have. Check 17 below already reports a missing,
    // empty, or unreadable one as `workflow-unloadable` (WF-30), in the terms
    // the harness actually applies, so the exemption collapses a double report
    // onto that single finding.
    for item in &items {
        // spec: RES-5 -- a resource has no frontmatter, so the message's
        // "frontmatter" would name a site the kind does not have.
        if matches!(
            item.kind,
            crate::error::ItemKind::Workflow | crate::error::ItemKind::Resource
        ) {
            continue;
        }
        if item.description.is_none() {
            advisory.push(Finding::advisory(
                "missing-description",
                format!(
                    "{}: no description in frontmatter or mind.toml",
                    item.key().as_str()
                ),
            ));
        }
    }

    // --- Check 8a: per-item custom `link` target (advisory) ---
    // spec: DSC-97
    // Surface every item that declares a `[[items]] link` override so a
    // consumer sees, before melding, exactly where each item will symlink
    // into their agent home. `catalog::scan_source_at` above already refused
    // the meld if `link` reached outside a kind directory (a hard failure,
    // not a finding here), so this is disclosure of an admitted-but-custom
    // target, not a safety check in itself.
    for item in &items {
        if let Some(link) = &item.link_rel {
            // spec: CLI-224 -- `link_rel` is unvalidated for control
            // characters (`is_safe_link_rel` only checks path shape), so
            // sanitize it before composing the rest of the message: a
            // dangling escape here must not eat this disclosure.
            let link = crate::sanitize::strip_ansi(link);
            advisory.push(Finding::advisory(
                "custom-link",
                format!(
                    "{}: links to a custom target '{link}' instead of the default location",
                    item.key().as_str()
                ),
            ));
        }
    }

    // --- Check 8: per-item lifecycle hooks (advisory) ---
    // spec: HOOK-85 HOOK-134
    // Surface each item that declares an install, update, or uninstall hook so a
    // consumer sees, before installing, that the item will run code on the host
    // (the item-level counterpart of the source-hook disclosure, HOOK-40/58).
    // Read from the item's RESOLVED hook list (HOOK-134), so an `[[items.hooks]]`
    // array entry, an item-directory manifest hook (HOOK-131), and a frontmatter
    // scalar (HOOK-130) are all reported, whichever site supplied them.
    for item in &items {
        for hook in &item.hooks {
            let event = hook.event.as_str();
            // spec: CLI-238 -- reuse the source-hook loop's required/optional
            // composition (Check 6 above) so an optional item hook does not
            // read identically to a required one.
            let req_str = if hook.optional {
                "optional"
            } else {
                "required"
            };
            // spec: CLI-224 HOOK-199 -- sanitize before composing, escaped
            // rather than stripped.
            let cmd = crate::sanitize::show_command(&hook.run, "\\n");
            advisory.push(Finding::advisory(
                "item-hook",
                format!(
                    "{}: declares a {req_str} {event} hook '{cmd}'",
                    item.key().as_str()
                ),
            ));
        }
    }

    // --- Check 8b: command payload disclosure (advisory) ---
    // spec: CLI-237, DSC-91
    // A `command` item's frontmatter (`allowed-tools`) and body (a `!`
    // bash-execution directive) are the one payload the harness runs with no
    // mind hook at all (spec/commands.md CMD-3: mind neither reads nor
    // validates them). Surface both, before melding, so the audit workflow
    // `review` exists for does not report a clean bill of health on a source
    // shipping harness-executed content. This is disclosure, not a gate: it
    // never contradicts CMD-3 by reading, validating, or refusing the
    // content, and a consent gate at install time remains a separate,
    // deliberately deferred design decision (CLI-237).
    //
    // `review` runs against an untrusted, not-yet-melded source, so this file
    // is fully attacker-controlled: read it through the same size-capped path
    // (DSC-91) every other metadata read in this codebase uses, rather than
    // an unbounded `std::fs::read_to_string`, and surface an over-cap file as
    // a hard finding instead of silently dropping the item's disclosure.
    for item in &items {
        if item.kind != crate::error::ItemKind::Command {
            continue;
        }
        let content = match crate::frontmatter::text_capped(&item.path) {
            Ok(c) => c,
            Err(err @ MindError::MetadataTooLarge { .. }) => {
                hard.push(Finding::hard("metadata-too-large", format!("{err}")));
                continue;
            }
            Err(_) => continue,
        };
        let allowed_tools = crate::frontmatter::field(&content, "allowed-tools");
        let has_bash_directive = content.contains("!`");
        if allowed_tools.is_none() && !has_bash_directive {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(tools) = &allowed_tools {
            // spec: CLI-224 -- sanitize before composing.
            let tools = crate::sanitize::strip_ansi(tools);
            parts.push(format!("declares allowed-tools: {tools}"));
        }
        if has_bash_directive {
            parts.push("contains a `!` bash-execution directive".to_string());
        }
        advisory.push(Finding::advisory(
            "command-content",
            format!(
                "{}: {} -- this runs as the harness executes it; mind neither reads nor \
                 validates a command's frontmatter or body (spec/commands.md CMD-3)",
                item.key().as_str(),
                parts.join(" and "),
            ),
        ));
    }

    // --- Check 8c: workflow payload disclosure (advisory) ---
    // spec: WF-53, WF-55, CLI-237
    // The workflow counterpart of Check 8b. A workflow is not content the
    // harness offers, it is JavaScript the harness evaluates to drive subagents
    // (workflows.md WF-1, WF-5), and mind does not evaluate its program logic:
    // it parses only the `meta` object (one object literal) and expands
    // `{{ns:}}` tokens at install. So a
    // source shipping workflows must not review as a clean bill of health, and
    // every workflow item is disclosed, not just one that tripped some pattern.
    // Disclosure, not a gate: WF-31/WF-32 keep every workflow check a report.
    //
    // The file itself is not read here at all. The disclosure is unconditional
    // (WF-53), so there is nothing to read it FOR, and WF-55 settled the one
    // reason this check used to open it: an over-cap `.js` is no longer a hard
    // `metadata-too-large` finding, it is a workflow mind did not read, which
    // Check 17 reports as `workflow-unread` (WF-56), not `workflow-unloadable`.
    // mind's read of a workflow stays capped where it happens (the catalog
    // scan); a second read here would only re-derive that answer.
    for item in &items {
        if item.kind != crate::error::ItemKind::Workflow {
            continue;
        }
        // The key rides in raw, as it does in every other check here (Check
        // 8b's command disclosure, Check 17's workflow findings):
        // `Finding::advisory` sanitizes the composed message, so stripping it
        // again first would be a second pass over the same bytes and an
        // inconsistency inside one file about where that happens.
        advisory.push(Finding::advisory(
            "workflow-content",
            format!(
                "{}: this is JavaScript the harness evaluates to drive subagents -- mind \
                 neither reads nor validates a workflow's body (spec/workflows.md WF-53)",
                item.key().as_str()
            ),
        ));
    }

    // --- Check 5: {{ns:}} token resolution (hard where tokens expand,
    // advisory otherwise) ---
    // An unresolved {{ns:}} token would be a BadReference at install time --
    // but only in a file install expands: a markdown one, a workflow's own
    // `.js` (WF-25), or a file the item lists in `expand:` (NS-57). That is
    // `namespace::item_expands_tokens`, the same gate install itself reads,
    // and the same one the path-token family Check 8 handles below. So an
    // unresolved `{{ns:}}` anywhere else is dead text install will never
    // touch, not a defect that would break an install -- advisory, mirroring
    // Check 8's downgrade.
    // spec: CLI-132
    let source_name = source.name.clone();
    let siblings = siblings_of_source(&items, &source_name);
    // spec: NS-42 -- used by Check 17 to predict an installed `meta.name`.
    let bare_names = bare_names_of_source(&items, &source_name);
    let prefix = source
        .alias
        .clone()
        .or_else(|| mindfile.as_ref().and_then(|m| m.source.prefix.clone()));

    for item in &items {
        for file in review_item_files(item) {
            let content = match crate::error::read_text_capped(&file) {
                Ok(c) => c,
                Err(_) => continue,
            };
            // NS-57/CLI-226: an `expand:`-listed file expands like markdown, so
            // an unresolved token in it is a real install failure (hard), not the
            // dead text a plain non-markdown file gets. WF-25/WF-27: so does a
            // workflow's own `.js`, which the gate grants on the kind.
            let expands = crate::namespace::item_expands_tokens(item, &item.path, &file);
            // The bare_names set is empty here: review validates token resolution
            // (whether the name exists), not the expansion form, so bare vs.
            // prefixed output is irrelevant for this check.
            let no_bare = std::collections::HashSet::<String>::new();
            if let Err(bad_ref) = crate::namespace::expand(&content, &prefix, &siblings, &no_bare) {
                // spec: CLI-224 -- `bad_ref` is the raw, unresolved `{{ns:}}`
                // referent as typed in prose (by construction not a validated
                // sibling name), so sanitize it before composing the rest of
                // the message.
                let bad_ref = crate::sanitize::strip_ansi(&bad_ref);
                if expands {
                    hard.push(Finding::hard(
                        "bad-reference",
                        format!(
                            "{}: {{{{ns:{}}}}} does not resolve to any sibling in this source",
                            item.key().as_str(),
                            bad_ref
                        ),
                    ));
                } else {
                    advisory.push(Finding::advisory(
                        "bad-reference",
                        format!(
                            "{}: {{{{ns:{}}}}} does not resolve to any sibling in this source, but \
                             it will not expand here anyway -- tokens expand in markdown only, so \
                             this is dead text, not a defect that would break an install",
                            item.key().as_str(),
                            bad_ref
                        ),
                    ));
                }
            }
        }
    }

    // --- Check 5b: `requires` frontmatter entry resolution (hard error) ---
    // An unresolved `requires` entry is a BadReference at install time (DEP-6).
    // spec: DEP-6 CLI-131 CLI-132
    let source_items: Vec<&CatalogItem> =
        items.iter().filter(|it| it.source == source_name).collect();
    for item in &items {
        for entry in &item.requires {
            // spec: CLI-224 -- `requires` is a free-text frontmatter list, not
            // validated for control characters; sanitize the display copy
            // before composing, while parsing/matching still uses the raw
            // `entry`.
            let entry_display = crate::sanitize::strip_ansi(entry);
            let r = match crate::resolve::parse_item_ref(entry) {
                Ok(r) => r,
                Err(_) => {
                    hard.push(Finding::hard(
                        "bad-reference",
                        format!(
                            "{}: requires: {} is not a valid item ref",
                            item.key().as_str(),
                            entry_display
                        ),
                    ));
                    continue;
                }
            };
            // Source-qualified refs cross sources, forbidden (DEP-5).
            if r.source.is_some() {
                hard.push(Finding::hard(
                    "bad-reference",
                    format!(
                        "{}: requires: {} crosses sources; `requires` is intra-source only",
                        item.key().as_str(),
                        entry_display
                    ),
                ));
                continue;
            }
            let matches: Vec<&&CatalogItem> = source_items
                .iter()
                .filter(|s| s.name == r.name && r.kind.is_none_or(|k| s.kind == k))
                .collect();
            if matches.is_empty() {
                hard.push(Finding::hard(
                    "bad-reference",
                    format!(
                        "{}: requires: {} does not resolve to any sibling in this source",
                        item.key().as_str(),
                        entry_display
                    ),
                ));
            } else if matches.len() > 1 && r.kind.is_none() {
                hard.push(Finding::hard(
                    "bad-reference",
                    format!(
                        "{}: requires: {} is ambiguous (matches {} siblings); use kind:name to narrow",
                        item.key().as_str(),
                        entry_display,
                        matches.len()
                    ),
                ));
            }
        }
    }

    // --- Check 7: unguarded prose references (advisory, only when prefix in effect) ---
    // CLI-132: advisory; CLI-133: only when a prefix applies.
    if prefix.is_some() {
        for item in &items {
            let mut refs: Vec<String> = Vec::new();
            for file in review_item_files(item) {
                let Ok(content) = crate::error::read_text_capped(&file) else {
                    continue;
                };
                for r in crate::namespace::unguarded_refs(&content, &siblings) {
                    if r != item.name && !refs.contains(&r) {
                        refs.push(r);
                    }
                }
            }
            if !refs.is_empty() {
                advisory.push(Finding::advisory(
                    "unguarded-reference",
                    format!(
                        "{}: references sibling(s) in prose: {}; prefixing may break them at runtime (use {{{{ns:name}}}})",
                        item.key().as_str(),
                        refs.join(", ")
                    ),
                ));
            }
        }
    }

    // --- Check 7b: a forged namespace (advisory, only when NO prefix is in effect) ---
    // spec: DSC-99 -- `review` is the pre-meld inspection verb, so it reports
    // what `meld`/`learn` warn about at trust time. The mirror image of check 7:
    // that one needs a prefix to matter, this one needs the absence of one.
    for item in &items {
        if item.forges_namespace() {
            advisory.push(Finding::advisory(
                "forged-namespace",
                format!(
                    "{}: no namespace prefix is in effect, but the bare name contains ':', so it \
                     installs under a name a PREFIXED source would produce",
                    item.key().as_str()
                ),
            ));
        }
    }

    // Per-source path-token resolver: every item's (kind, name, entrypoint).
    // The store_root is a placeholder; review only cares whether a token
    // resolves (Ok) or not (Err), never the concrete install path.
    let path_siblings: Vec<crate::namespace::PathSibling> =
        items.iter().map(CatalogItem::as_path_sibling).collect();
    let store_root = std::path::Path::new("/");

    for item in &items {
        let ctx = crate::namespace::PathCtx {
            store_root,
            home: None,
            prefix: &prefix,
            self_kind: item.kind,
            self_name: &item.name,
            siblings: &path_siblings,
        };
        let mut bare_tools: Vec<String> = Vec::new();
        for file in review_item_files(item) {
            let Ok(content) = crate::error::read_text_capped(&file) else {
                continue;
            };
            // A non-markdown item file (a script, data) is entirely code: any
            // `{{ns:}}` in it is misplaced (NS-24), and no token family expands
            // there at all (NS-53) -- unless the item opts the file into
            // expansion with `expand:` (NS-57, CLI-226), or it is a workflow's
            // own `.js`, which expands on its kind (WF-25). Either makes the
            // file behave like markdown for every token check below, WF-27's
            // exemption from the inert-token net included. One gate answers
            // all three (`namespace::item_expands_tokens`).
            let expands = crate::namespace::item_expands_tokens(item, &item.path, &file);
            // The one path token Check 8 (below) reports as `bad-reference` for
            // this file, if any, so Check 14 does not re-report the same span
            // (CLI-223). `expand_paths` stops at the first bad token, so this is
            // at most one entry; every other token in the file is untouched by
            // Check 8 and remains eligible for Check 14.
            let mut check8_bad_token: Option<String> = None;
            // Check 8: path-reference tokens that do not resolve (hard, CLI-135).
            // Gated on `is_md` (NS-53): install never expands a path/tools token
            // outside markdown, so an unresolved one in a non-markdown file is
            // dead text install will never touch, not a defect that would break
            // an install -- at most advisory, never a hard failure.
            if let Err((token, reason)) = crate::namespace::expand_paths(&content, &ctx) {
                // Name the specific cause (TOOL-17/TOOL-18): a plain miss keeps the
                // historical "does not resolve to any sibling" wording; a real tool
                // with an unresolvable entrypoint or an under-qualified cross-kind
                // ambiguity says so.
                use crate::error::BadRefReason::*;
                let detail = match reason {
                    ToolNoBin => "names a tool with no resolvable entrypoint (bin)",
                    NoMatch => "does not resolve to any sibling",
                    AmbiguousKind => "is ambiguous across kinds; add a kind qualifier",
                    // CrossSource/InvalidRef are `requires`-only (DEP-7); a path
                    // token never yields them, but keep the match exhaustive.
                    CrossSource => "crosses sources; a requires entry is intra-source only",
                    InvalidRef => "is not a valid item ref",
                };
                // spec: CLI-224 -- `token` is the offending path token exactly
                // as written in prose, unvalidated; sanitize a display copy
                // before composing, but keep the raw `token` for the CLI-223
                // exclusion match against `inert_tokens`' raw output below.
                let token_display = crate::sanitize::strip_ansi(&token);
                if expands {
                    hard.push(Finding::hard(
                        "bad-reference",
                        format!(
                            "{}: {token_display} {detail} in this source",
                            item.key().as_str()
                        ),
                    ));
                } else {
                    advisory.push(Finding::advisory(
                        "bad-reference",
                        format!(
                            "{}: {token_display} {detail} in this source, but it will not expand \
                             here anyway -- tokens expand in markdown only, so this is dead text, \
                             not a defect that would break an install",
                            item.key().as_str()
                        ),
                    ));
                    check8_bad_token = Some(token);
                }
            }
            // Check 9: hardcoded install paths that should be tokens (advisory,
            // CLI-136). The wording reflects what the path resolves to (CLI-145).
            // NS-53/NS-54: a token does not expand outside markdown, so a
            // non-markdown file's suggestion says so instead of implying `--fix`
            // would rewrite it there (it never does, per Check "Fix" below).
            for hp in crate::namespace::detect_hardcoded_paths(&content, &ctx) {
                // spec: CLI-224 -- `matched` (the offending path substring) and
                // the suggested token both derive from unvalidated prose text
                // (the token's path remainder can carry attacker text even
                // when the sibling name it maps to is trusted); sanitize each
                // one before composing.
                let matched = crate::sanitize::strip_ansi(&hp.matched);
                let suggestion = match &hp.suggestion {
                    Some(tok) => {
                        let tok = crate::sanitize::strip_ansi(tok);
                        if expands {
                            format!("; use {tok}")
                        } else {
                            format!(
                                "; {tok} would not expand here -- tokens expand in markdown only"
                            )
                        }
                    }
                    None => String::new(),
                };
                let msg = match hp.kind {
                    crate::namespace::HardcodedKind::OwnResource => format!(
                        "{}: hardcodes its own resource path '{}'; this works but assumes every install lands at that exact agent-home path, so it breaks under a prefix or a second home{}",
                        item.key().as_str(),
                        matched,
                        suggestion
                    ),
                    crate::namespace::HardcodedKind::SharedTool => format!(
                        "{}: hardcodes a shared tool path '{}'; a tool is store-only and never linked into an agent home, so this will not resolve{}",
                        item.key().as_str(),
                        matched,
                        suggestion
                    ),
                    crate::namespace::HardcodedKind::OtherItem => format!(
                        "{}: hardcoded install path '{}'; a literal mind install path is fragile - use a path token to track it dynamically, or if a [source].install / [[hooks]] step places the resource at that path the reference is intentional and safe{}",
                        item.key().as_str(),
                        matched,
                        suggestion
                    ),
                };
                advisory.push(Finding::advisory("hardcoded-path", msg));
            }
            // Check 10: sibling tools named in prose without a token (advisory, CLI-137).
            for t in crate::namespace::bare_tool_refs(&content, &path_siblings) {
                if t != item.name && !bare_tools.contains(&t) {
                    bare_tools.push(t);
                }
            }
            // Check 11: misplaced {{ns:}} tokens (CLI-139). Code/path -> advisory;
            // the frontmatter `name:` field -> hard (an item must not namespace
            // its own name).
            for r in crate::namespace::scan_ns_refs(&content) {
                // spec: CLI-224 -- `r.name` is the raw `{{ns:...}}` referent as
                // typed in prose, unvalidated; sanitize before composing.
                let name = crate::sanitize::strip_ansi(&r.name);
                // In a non-markdown file the whole text is code, so treat any
                // token as code-block context. An `expand:`-listed file expands
                // like markdown (NS-57), so it keeps its parsed context.
                let context = if expands {
                    r.context
                } else {
                    crate::namespace::NsContext::CodeBlock
                };
                let where_ = match context {
                    crate::namespace::NsContext::Prose => continue,
                    crate::namespace::NsContext::CodeBlock if !expands => "a non-markdown file",
                    crate::namespace::NsContext::CodeBlock => "a code block",
                    crate::namespace::NsContext::CodeSpan => "a code span",
                    crate::namespace::NsContext::Path => "a path",
                    crate::namespace::NsContext::FrontmatterName => "the frontmatter `name:` field",
                };
                // NS-54: a non-markdown file gets the literal "will not expand"
                // wording rather than the misplaced-context wording, since it is
                // never rewritten (--fix reports it and stops there).
                let msg = if where_ == "a non-markdown file" {
                    format!(
                        "{}: {{{{ns:{}}}}} will not expand here; tokens expand in markdown only",
                        item.key().as_str(),
                        name
                    )
                } else {
                    format!(
                        "{}: {{{{ns:{}}}}} in {where_}; a name token belongs in prose (code/paths use {{{{tools:}}}}/{{{{self}}}}/{{{{path:}}}})",
                        item.key().as_str(),
                        name
                    )
                };
                if context == crate::namespace::NsContext::FrontmatterName {
                    hard.push(Finding::hard("misplaced-reference", msg));
                } else {
                    advisory.push(Finding::advisory("misplaced-reference", msg));
                }
            }
            // Check 14: any `{{...}}` token found in a non-markdown item file is
            // inert (advisory, CLI-223): no token family expands outside
            // markdown (NS-53), so even a token that would resolve if the file
            // were markdown -- a `{{tools:name}}` naming a real sibling, say --
            // is left literal at install and breaks at runtime. This generic net
            // exists for the case Checks 5, 8, and 11 miss: a token that does
            // resolve, so nothing else would otherwise flag it. A span those
            // checks DID already flag is excluded here so the same token does
            // not draw a second (or third) advisory (CLI-223):
            //  - every `{{ns:...}}` token in a non-markdown file is unconditionally
            //    reported by Check 11 above (outside markdown, every `{{ns:}}`
            //    token is misplaced by construction, whether or not it resolves --
            //    which also covers what Check 5's downgraded `bad-reference` would
            //    report, since that is always a `{{ns:}}` token too);
            //  - the one path token (`{{tools:}}`/`{{path:}}`/`{{self}}`) Check 8
            //    above reported as `bad-reference` for this file, if any.
            // NS-57/CLI-226: skip an `expand:`-listed file -- its tokens are not
            // inert, they expand at install -- via `expands`.
            if !expands {
                let tokens: Vec<String> = crate::namespace::inert_tokens(&content)
                    .into_iter()
                    .filter(|tok| {
                        let inner = tok
                            .strip_prefix("{{")
                            .and_then(|s| s.strip_suffix("}}"))
                            .unwrap_or(tok)
                            .trim();
                        !inner.starts_with("ns:") && Some(tok) != check8_bad_token.as_ref()
                    })
                    // spec: CLI-224 -- each inert token is raw, unvalidated
                    // prose text; sanitize each one before joining/composing.
                    .map(|tok| crate::sanitize::strip_ansi(&tok))
                    .collect();
                if !tokens.is_empty() {
                    let file_name = file
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| file.display().to_string());
                    // spec: CLI-224 -- the file name comes from the cloned
                    // source's working tree, not validated by mind; sanitize
                    // before composing.
                    let file_name = crate::sanitize::strip_ansi(&file_name);
                    advisory.push(Finding::advisory(
                        "inert-token",
                        format!(
                            "{}: {file_name} contains token(s) {} that will never expand there; \
                             tokens expand in markdown only, so move the reference into markdown \
                             prose, have the script self-locate, or list this file in the item's \
                             `expand:` frontmatter to expand it here",
                            item.key().as_str(),
                            tokens.join(", ")
                        ),
                    ));
                }
            }
        }
        if !bare_tools.is_empty() {
            advisory.push(Finding::advisory(
                "bare-tool-reference",
                format!(
                    "{}: names tool item(s) in prose: {}; a tool item is reached by a token ({{{{tools:name}}}}), or if a [source].install / [[hooks]] step places the helper at a known location calling it there is intentional and safe",
                    item.key().as_str(),
                    bare_tools.join(", ")
                ),
            ));
        }
        // CLI-226: an `expand:` entry naming a file the item does not ship, or an
        // unsafe path, is a hard finding -- it is the install-time BadReference
        // (NS-57) surfaced ahead of a meld.
        for entry in &item.expand {
            let rel = Path::new(entry);
            let unsafe_path = rel.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir
                        | std::path::Component::RootDir
                        | std::path::Component::Prefix(_)
                )
            });
            if unsafe_path || !(item.path.is_dir() && item.path.join(rel).is_file()) {
                // spec: CLI-224 -- `entry` is a free-text frontmatter list
                // entry, unvalidated; sanitize before composing.
                let entry = crate::sanitize::strip_ansi(entry);
                hard.push(Finding::hard(
                    "bad-expand",
                    format!(
                        "{}: expand: {entry} does not name a file this item ships",
                        item.key().as_str()
                    ),
                ));
            }
        }
    }

    // Check 12: helper scripts duplicated across items (advisory, CLI-144).
    advisory.extend(duplicate_tooling_findings(&items));

    // Check 13: a tool whose entrypoint resolves only through a file git does not
    // track, so `{{tools:name}}` works in the author's tree but breaks on a clone
    // (advisory, CLI-190). Only meaningful for a local working-tree target: a
    // remote/clone target already contains only what ships, so the discrepancy
    // cannot exist there and a genuinely-missing entrypoint surfaces as a plain
    // bad-reference (CLI-135) instead.
    if is_local {
        for item in &items {
            if item.kind != crate::error::ItemKind::Tool {
                continue;
            }
            // Only tools with a resolvable entrypoint can be referenced by
            // `{{tools:name}}`; a tool nothing runs need not resolve a bin (TOOL-5).
            let Some(bin) = item.resolved_bin() else {
                continue;
            };
            // A per-item build hook produces the entrypoint in staging (HOOK-70),
            // so its absence from git is intentional, not a defect.
            if item.build.is_some() {
                continue;
            }
            // The files that must ship for `{{tools:name}}` to resolve on a clone:
            // the entrypoint script, and the `TOOL.md` that declares its `bin`.
            // Flag only files present on disk (the gitignored/unadded case); a
            // file that does not exist at all is a different, already-local defect.
            // spec: IGN-11 -- a file the item's ignore set excludes is not part
            // of the item mind installs, so an ignored `bin`/`TOOL.md` is not a
            // shipping defect worth flagging.
            let ignore = item
                .ignore_set()
                .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
            let mut untracked: Vec<String> = Vec::new();
            for rel in [bin.as_str(), "TOOL.md"] {
                if ignore.is_under_ignored(Path::new(rel)) {
                    continue;
                }
                let file = item.path.join(rel);
                if file.is_file() && !crate::git::is_tracked(source_dir, &file) {
                    untracked.push(rel.to_string());
                }
            }
            if !untracked.is_empty() {
                // spec: CLI-224 -- `untracked` may include `bin` (a free-text
                // `TOOL.md` frontmatter field, unvalidated); sanitize each
                // entry before joining/composing.
                let untracked: Vec<String> = untracked
                    .iter()
                    .map(|s| crate::sanitize::strip_ansi(s))
                    .collect();
                advisory.push(Finding::advisory(
                    "unshipped-tooling",
                    format!(
                        "{}: git does not track {}; the file resolves this tool's entrypoint in your working tree but is absent from a clone, so {{{{tools:{}}}}} references break on a remote meld. Commit it (or produce it with a build hook).",
                        item.key().as_str(),
                        untracked.join(", "),
                        item.name
                    ),
                ));
            }
        }
    }

    // Check 14: a bundled file addressed by a `{{self}}/...` or `{{path:...}}/...`
    // reference that git does not track (advisory, CLI-191). Generalizes the
    // tool-entrypoint check (CLI-190) to any item's referenced bundled files: the
    // whole item directory is copied on a local meld (picking up gitignored
    // files), but a clone contains only tracked files, so the reference resolves
    // locally and breaks on a remote meld. Local working-tree target only, same
    // rationale as CLI-190.
    if is_local {
        let source_items: Vec<&CatalogItem> =
            items.iter().filter(|it| it.source == source_name).collect();
        let mut seen: HashSet<(String, PathBuf)> = HashSet::new();
        for item in &items {
            for file in review_item_files(item) {
                let Ok(content) = crate::error::read_text_capped(&file) else {
                    continue;
                };
                for (token, target, owner) in referenced_source_files(&content, item, &source_items)
                {
                    if !target.is_file() || crate::git::is_tracked(source_dir, &target) {
                        continue;
                    }
                    // spec: IGN-11 -- a file the owning item's ignore set
                    // excludes is not part of what mind installs, so it is
                    // not a shipping defect worth flagging even when it
                    // resolves in the working tree.
                    let ignore = owner
                        .ignore_set()
                        .unwrap_or_else(|_| crate::ignore::IgnoreSet::builtin());
                    let rel = target.strip_prefix(&owner.path).unwrap_or(&target);
                    if ignore.is_under_ignored(rel) {
                        continue;
                    }
                    if !seen.insert((item.key().as_str().to_string(), target.clone())) {
                        continue;
                    }
                    let shown = target
                        .strip_prefix(source_dir)
                        .unwrap_or(&target)
                        .to_string_lossy()
                        .into_owned();
                    // spec: CLI-224 -- `shown` (a working-tree relative path)
                    // and `token` (its `{{self}}`/`{{path:}}` reference, which
                    // embeds an unvalidated path remainder from prose) are
                    // both source-derived; sanitize before composing.
                    let shown = crate::sanitize::strip_ansi(&shown);
                    let token = crate::sanitize::strip_ansi(&token);
                    advisory.push(Finding::advisory(
                        "unshipped-tooling",
                        format!(
                            "{}: git does not track {shown}, referenced as {token}; it resolves in your working tree but is absent from a clone, so the reference breaks on a remote meld. Commit it.",
                            item.key().as_str(),
                        ),
                    ));
                }
            }
        }
    }

    // Check 15: a `{{ns:name}}` reference whose only matching sibling is a tool
    // (advisory, CLI-192). A tool is store-only, reached by `{{tools:name}}` (its
    // entrypoint) or `{{path:tool:name}}` (its dir); its bare name is not runnable
    // and nothing links it into an agent home, so `{{ns:tool}}` expands to a name
    // that resolves to nothing at runtime -- almost always a `{{tools:}}` mistyped
    // as `{{ns:}}`. Fires only when the name matches no non-tool sibling, so a
    // genuine skill/agent/rule reference that merely shares a name with a tool is
    // not flagged. Not git-scoped: it is a wrong-token smell on any target.
    {
        let source_items: Vec<&CatalogItem> =
            items.iter().filter(|it| it.source == source_name).collect();
        for item in &items {
            let mut flagged: HashSet<String> = HashSet::new();
            for file in review_item_files(item) {
                let Ok(content) = crate::error::read_text_capped(&file) else {
                    continue;
                };
                for name in crate::namespace::referenced_names(&content) {
                    let is_tool = source_items
                        .iter()
                        .any(|s| s.name == name && s.kind == crate::error::ItemKind::Tool);
                    let is_non_tool = source_items
                        .iter()
                        .any(|s| s.name == name && s.kind != crate::error::ItemKind::Tool);
                    if is_tool && !is_non_tool && flagged.insert(name.clone()) {
                        advisory.push(Finding::advisory(
                            "ns-tool-reference",
                            format!(
                                "{}: {{{{ns:{name}}}}} names the tool '{name}' by its bare name; a tool is store-only and its bare name resolves to nothing runnable -- use {{{{tools:{name}}}}} for its entrypoint or {{{{path:tool:{name}}}}} for its directory.",
                                item.key().as_str(),
                            ),
                        ));
                    }
                }
            }
        }
    }

    // Check 16: an authoritative mind.toml that git does not track (advisory,
    // CLI-193). A linked local source reads even an untracked/gitignored mind.toml
    // live (CLI-27), so its declared inventory/prefix/bins apply to the working
    // tree yet are absent from a clone, which falls back to convention discovery
    // (or a different item set). Only meaningful when the mind.toml is
    // authoritative (declares [[items]]/[discover] globs); a metadata-only
    // [source] block changes no discovery, so its absence is harmless. Local
    // working-tree target only.
    if is_local
        && let Some(mf) = &mindfile
        && mf.is_authoritative()
    {
        let toml = source_dir.join("mind.toml");
        if toml.is_file() && !crate::git::is_tracked(source_dir, &toml) {
            advisory.push(Finding::advisory(
                "unshipped-tooling",
                "mind.toml: git does not track it, but it declares this source's inventory; it applies to your working tree yet is absent from a clone, so a remote meld discovers a different item set. Commit it.".to_string(),
            ));
        }
    }

    // Check 17: a workflow the harness would not load, or would load under a
    // name mind does not report (advisory, WF-24/WF-29/WF-30).
    //
    // Every one of these is a report and nothing more. mind does not gatekeep
    // the validity of item content for any other kind, and the harness's own
    // `meta` reader is stricter than mind's and is the authority on what loads
    // (WF-5), so a disagreement between the two readers must not be able to
    // block an install (WF-31). The size cap is in the same position (WF-32):
    // DSC-90 records that mind does not cap item content, and a cap mind
    // enforced would be mind's cap, not the harness's.
    //
    // The WF-29 comparison set here is the reviewed source's OWN workflows.
    // `review` reads a source, not the host: its target is usually not melded
    // and by design may be a repo the user has not yet decided to trust, so the
    // installed set is not its subject. `learn` and `recall` make the same
    // comparison against everything installed.
    {
        let mut claims: Vec<(String, String)> = Vec::new();
        for item in &items {
            if item.kind != crate::error::ItemKind::Workflow {
                continue;
            }
            let read = crate::workflow_check::read(&item.path);
            // spec: WF-56 -- mind's own metadata cap is not a defect in the
            // source and not a claim about the harness. It is reported as what
            // it is, under its own code, and never as "the harness will not
            // load this": DSC-103 exists so a cautious operator can lower that
            // cap, and a lowered cap must not make mind libel every workflow
            // past it.
            if let Some(notice) = crate::workflow_check::cap_notice(&read) {
                advisory.push(Finding::advisory(
                    "workflow-unread",
                    format!(
                        "{}: {notice} mind's token and reference checks were skipped for this file.",
                        item.key().as_str()
                    ),
                ));
            }
            for reason in crate::workflow_check::skip_reasons(&read) {
                advisory.push(Finding::advisory(
                    "workflow-unloadable",
                    format!(
                        "{}: the harness will not load this workflow: {reason}",
                        item.key().as_str()
                    ),
                ));
            }
            let meta = &read.meta;
            // The prefix and sibling set are the same ones Check 5 validated
            // tokens against, so a `{{ns:}}` in `meta.name` (WF-23) is compared
            // in its expanded form, exactly as installed.
            //
            // spec: NS-42 -- "exactly as installed" includes the bare-name rule:
            // a token naming a sibling AGENT expands bare even under a prefix
            // (`install.rs`'s `expand_references`). Predicting `prefix:x` for one
            // would raise a WF-24 divergence against a name the store never
            // holds, so this call is the bare-aware form.
            let Some(harness) = crate::workflow_check::harness_name_with_bare(
                meta,
                &prefix,
                &siblings,
                &bare_names,
            ) else {
                continue;
            };
            // spec: WF-24 -- the remedy token names the BARE name: `{{ns:}}`
            // resolves against bare sibling names, so the prefixed spelling
            // would be a token naming nothing and following mind's advice
            // would break the install.
            if let Some(msg) = crate::workflow_check::divergence(
                &item.effective_name(),
                &item.name,
                Some(&harness),
            ) {
                advisory.push(Finding::advisory(
                    "workflow-name",
                    format!("{}: {msg}", item.key().as_str()),
                ));
            }
            claims.push((harness, item.key().as_str().to_string()));
        }
        // spec: WF-29 WF-59 -- two workflows answering to one harness name.
        // One name is one defect, so one finding, whatever the number of
        // claimants: grouping happens once, in `workflow_check`.
        for (subject, msg) in crate::workflow_check::collisions(&claims) {
            advisory.push(Finding::advisory(
                "workflow-name-collision",
                format!("{subject}: {msg}"),
            ));
        }
    }

    // Fix (CLI-138): rewrite the local working copy in place. Local-path target
    // only; a registry selector or repo spec is refused with nothing changed.
    let mut fixed: Vec<String> = Vec::new();
    if fix {
        if !is_local {
            hard.push(Finding::hard(
                "fix-not-local",
                "--fix only rewrites a local-path source; a melded selector or repo spec is \
                 not the author's working tree, so nothing was changed",
            ));
        } else {
            for item in &items {
                let ctx = crate::namespace::PathCtx {
                    store_root,
                    home: None,
                    prefix: &prefix,
                    self_kind: item.kind,
                    self_name: &item.name,
                    siblings: &path_siblings,
                };
                for file in review_item_files(item) {
                    // NS-54: a token expands only in markdown (NS-53), so a
                    // non-markdown file is reported (Checks 8-11 above already
                    // do so) and never rewritten -- turning a hardcoded path
                    // into a token there, or un-wrapping one, would write or
                    // leave behind text that never expands.
                    if !crate::namespace::is_markdown(&file) {
                        continue;
                    }
                    let Ok(content) = crate::error::read_text_capped(&file) else {
                        continue;
                    };
                    // Hardcoded install paths -> tokens.
                    let (s1, n1) = crate::namespace::rewrite_hardcoded_paths(&content, &ctx);
                    // Un-wrap misplaced {{ns:}} tokens (structure-aware).
                    let (s2, n2) = crate::namespace::unwrap_misplaced(&s1, false);
                    // Templatize bare prose refs -> {{ns:}} (also reaches a
                    // non-`name:` frontmatter field, NS-56).
                    let (s3, n3) = crate::namespace::templatize(&s2, &siblings);
                    if n1 + n2 + n3 > 0 {
                        std::fs::write(&file, s3).map_err(|e| MindError::io(&file, e))?;
                        fixed.push(file.display().to_string());
                    }
                }
            }
        }
    }

    Ok(ReviewResult {
        hard,
        advisory,
        fixed,
    })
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

/// The set of bare item names for the given source, for reference validation.
fn siblings_of_source(items: &[CatalogItem], source: &str) -> HashSet<String> {
    items
        .iter()
        .filter(|it| it.source == source)
        .map(|it| it.name.clone())
        .collect()
}

/// The NS-42 bare-name set for one source: sibling AGENT names, minus any name a
/// non-agent sibling also holds.
///
/// Computed exactly as `install.rs`'s `expand_references` computes it, because
/// its whole purpose is to predict what install will write: a `{{ns:}}` naming
/// one of these expands bare even under a prefix, and a name held by both an
/// agent and another kind keeps the prefix (the cross-kind shadow rule).
fn bare_names_of_source(items: &[CatalogItem], source: &str) -> HashSet<String> {
    crate::namespace::bare_agent_names(
        items
            .iter()
            .filter(|it| it.source == source)
            .map(|it| (it.kind, it.name.as_str())),
    )
}

/// Detect helper files duplicated byte-for-byte across two or more items, which
/// COULD live once under a shared `tools/<name>/` and be referenced by token, or
/// stay siloed per item (both valid; CLI-144 / INIT-7). Only non-markdown files
/// are considered: markdown is
/// prose (the anchor `SKILL.md`, docs), while scripts and data are the helpers a
/// `tool` exists to share. Empty files are ignored. Returns one advisory
/// `duplicate-tooling` finding per duplicated file, deterministically ordered.
///
/// Both callers (`review`, `init_source`) scan a single source, so a match is a
/// genuine within-source duplicate, not a coincidence across unrelated repos.
pub(crate) fn duplicate_tooling_findings(items: &[CatalogItem]) -> Vec<Finding> {
    use std::collections::{BTreeMap, BTreeSet};
    // content hash -> (file basename, the item keys whose dir holds that content)
    let mut groups: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();
    for item in items {
        for file in item_files(item) {
            if file.extension().and_then(|e| e.to_str()) == Some("md") {
                continue;
            }
            // Skip empty files: a shared zero-byte placeholder is not tooling.
            match std::fs::metadata(&file) {
                Ok(m) if m.len() == 0 => continue,
                Ok(_) => {}
                Err(_) => continue,
            }
            let Ok(hash) = crate::hash::hash_path(&file) else {
                continue;
            };
            let base = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let entry = groups
                .entry(hash)
                .or_insert_with(|| (base, BTreeSet::new()));
            entry.1.insert(item.key().as_str().to_string());
        }
    }
    groups
        .into_values()
        .filter(|(_, owners)| owners.len() >= 2)
        .map(|(base, owners)| {
            // spec: CLI-224 -- `base` is a filesystem-derived basename from
            // the cloned source, unvalidated; sanitize before composing (the
            // item keys in `owners` are already-validated names, DSC-95/96).
            let base = crate::sanitize::strip_ansi(&base);
            Finding::advisory(
                "duplicate-tooling",
                format!(
                    "{base} is byte-identical across {}; it could be shared once as a tool (tools/<name>/) referenced by a token ({{{{tools:name}}}} or {{{{path:}}}}), or kept as-is if each item should bundle its own helper (both are valid)",
                    owners.into_iter().collect::<Vec<_>>().join(", ")
                ),
            )
        })
        .collect()
}

/// All text files for an item: every file under a skill dir, or the single
/// agent/rule/command/workflow file. The full list for every kind, including an
/// over-cap workflow; `review`'s own content checks use [`review_item_files`].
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

/// [`item_files`] as `review`'s content checks read it: the same list, minus a
/// workflow past mind's metadata cap.
///
/// spec: WF-55 -- the exclusion is review-only. `review` reports such a file as
/// `workflow-unread` (WF-56) and skips its token and reference checks, but the
/// other callers of [`item_files`] (install, the DEP-1 dependency scan, meld's
/// unguarded-reference scan) read the whole file under DSC-90's uncapped content
/// semantics, so an over-cap workflow's `{{ns:}}` references still pull their
/// referents.
fn review_item_files(item: &CatalogItem) -> Vec<PathBuf> {
    if item.kind == crate::error::ItemKind::Workflow
        && !item.path.is_dir()
        && std::fs::metadata(&item.path)
            .is_ok_and(|m| m.len() > crate::error::metadata_size_limit())
    {
        return Vec::new();
    }
    item_files(item)
}

/// The path remainder that follows a closing `}}` in text, as an item-relative
/// path, or `None` when the token is not immediately followed by a `/`-rooted
/// path. Captures the run of path characters after the `/`, stopping at
/// whitespace or a shell/markdown delimiter and trimming trailing sentence
/// punctuation, so `{{self}}/resources/pr.py.` yields `resources/pr.py`.
fn path_remainder(after_close: &str) -> Option<String> {
    let rest = after_close.strip_prefix('/')?;
    let end = rest
        .find(|c: char| c.is_whitespace() || "`\"'()[]{}<>|;,:".contains(c))
        .unwrap_or(rest.len());
    let seg = rest[..end].trim_end_matches(['.', '-', '_', '/']);
    if seg.is_empty() {
        None
    } else {
        Some(seg.to_string())
    }
}

/// Every bundled file addressed by a `{{self}}/...` or `{{path:[kind:]name}}/...`
/// reference in `content`, as `(token as written, resolved source file)`. Used to
/// catch a gitignored bundled file that resolves in the author's working tree but
/// is absent from a clone (CLI-191). A token with no `/`-path remainder addresses
/// the item directory itself, not a specific file, and is skipped. `{{path:...}}`
/// is resolved against `source_items` (same-source siblings).
fn referenced_source_files<'a>(
    content: &str,
    item: &'a CatalogItem,
    source_items: &[&'a CatalogItem],
) -> Vec<(String, PathBuf, &'a CatalogItem)> {
    let mut out = Vec::new();
    let mut rest = content;
    while let Some(pos) = rest.find("{{") {
        let after = &rest[pos + 2..];
        let Some(end) = after.find("}}") else { break };
        let inner = after[..end].trim();
        let tail = &after[end + 2..];
        rest = tail;
        let Some(remainder) = path_remainder(tail) else {
            continue;
        };
        // spec: CLI-266 -- only a path inside the owning item is resolved.
        if !Path::new(&remainder).components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            continue;
        }
        // The item that owns the addressed directory: the item itself
        // (`{{self}}`) or a named same-source sibling (`{{path:[kind:]name}}`).
        // Returned alongside the target so the caller can consult *its* ignore
        // set (IGN-11), not the referencing item's.
        let owner: Option<&'a CatalogItem> = if inner == "self" {
            Some(item)
        } else if let Some(reference) = inner.strip_prefix("path:") {
            let reference = reference.trim();
            let (want_kind, name) = match reference.split_once(':') {
                Some((k, n)) => (crate::error::ItemKind::parse(k), n.trim()),
                None => (None, reference),
            };
            source_items
                .iter()
                .find(|s| s.name == name && want_kind.is_none_or(|k| s.kind == k))
                .copied()
        } else {
            None
        };
        if let Some(owner) = owner {
            let token = format!("{{{{{inner}}}}}/{remainder}");
            out.push((token, owner.path.join(&remainder), owner));
        }
    }
    out
}

/// Recursively collect every file under `dir`.
pub(crate) fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    collect_files_at(dir, out, 0);
}

// spec: DSC-124 -- classified no-follow and depth-capped: the tree is the
// source's, so a link must not loop the walk or reach outside the item.
fn collect_files_at(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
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

/// A RAII guard that removes a temp directory on drop.
struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Paths;
    use crate::source::Pin;
    use std::sync::atomic::{AtomicU32, Ordering};

    static UNIT_COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new() -> Self {
            let n = UNIT_COUNTER.fetch_add(1, Ordering::SeqCst);
            let p =
                std::env::temp_dir().join(format!("mind-review-unit-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TmpDir(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_file(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn paths_for(base: &Path) -> Paths {
        Paths::new(base.to_path_buf(), base.join("claude"))
    }

    /// Build a registry Source pointing at `clone_dir` and a Paths that sees it.
    fn make_source(name: &str, clone_dir: &Path) -> Source {
        Source {
            name: name.to_string(),
            url: clone_dir.to_string_lossy().into_owned(),
            host: "local".to_string(),
            owner: "test".to_string(),
            repo: name.rsplit('/').next().unwrap_or(name).to_string(),
            commit: None,
            description: None,
            alias: None,
            as_alias: None,
            pin: Pin::default(),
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

    // --- review_item_files: the over-cap workflow exclusion is review-only ---

    fn file_item(kind: crate::error::ItemKind, path: PathBuf) -> CatalogItem {
        CatalogItem {
            kind,
            name: "x".to_string(),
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

    /// A sparse file `len` bytes long (no real allocation).
    fn sparse(path: &Path, len: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = std::fs::File::create(path).unwrap();
        f.set_len(len).unwrap();
    }

    /// `item_files` is the full list (hashing callers rely on it); only
    /// `review_item_files` drops a workflow strictly past the cap.
    /// spec: WF-55
    #[test]
    fn review_item_files_drops_only_a_workflow_strictly_over_the_cap() {
        use crate::error::{ItemKind, METADATA_SIZE_LIMIT};
        let tmp = TmpDir::new();
        let over = tmp.path().join("over.js");
        sparse(&over, METADATA_SIZE_LIMIT + 1);
        let at = tmp.path().join("at.js");
        sparse(&at, METADATA_SIZE_LIMIT);
        let rule = tmp.path().join("rule.md");
        sparse(&rule, METADATA_SIZE_LIMIT + 1);

        let wf_over = file_item(ItemKind::Workflow, over.clone());
        assert_eq!(item_files(&wf_over), vec![over]);
        assert!(review_item_files(&wf_over).is_empty());

        let wf_at = file_item(ItemKind::Workflow, at.clone());
        assert_eq!(review_item_files(&wf_at), vec![at]);

        // The cap is a workflow rule: another kind's file is still listed.
        let r = file_item(ItemKind::Rule, rule.clone());
        assert_eq!(review_item_files(&r), vec![rule]);

        // A missing workflow file is not "over the cap".
        let gone = file_item(ItemKind::Workflow, tmp.path().join("gone.js"));
        assert_eq!(review_item_files(&gone).len(), 1);
    }

    /// spec: DSC-124
    #[cfg(unix)]
    #[test]
    fn item_files_does_not_follow_symlinks_inside_the_item() {
        use crate::error::ItemKind;
        let tmp = TmpDir::new();
        let item_dir = tmp.path().join("skills/s");
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(item_dir.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(item_dir.join("SKILL.md"), "x").unwrap();
        std::fs::write(item_dir.join("sub/real.md"), "x").unwrap();
        std::fs::write(outside.join("secret.md"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, item_dir.join("out")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.md"), item_dir.join("f.md")).unwrap();
        std::os::unix::fs::symlink(".", item_dir.join("loop")).unwrap();

        let item = file_item(ItemKind::Skill, item_dir.clone());
        assert_eq!(
            item_files(&item),
            vec![item_dir.join("SKILL.md"), item_dir.join("sub/real.md")]
        );
    }

    /// spec: CLI-266
    #[test]
    fn referenced_source_files_stays_inside_the_owning_item() {
        use crate::error::ItemKind;
        let tmp = TmpDir::new();
        let item = file_item(ItemKind::Skill, tmp.path().join("skills/s"));
        let content = "run {{self}}/scripts/ok.sh, \
                       {{self}}/../../../etc/passwd, \
                       {{self}}//etc/passwd, \
                       {{self}}/a/../../x";
        let got: Vec<PathBuf> = referenced_source_files(content, &item, &[])
            .into_iter()
            .map(|(_, p, _)| p)
            .collect();
        assert_eq!(got, vec![item.path.join("scripts/ok.sh")]);
    }

    /// `{{path:[kind:]name}}` resolves to the same-source sibling with that
    /// name (and kind, when given), and to nothing when none matches.
    /// spec: CLI-191
    #[test]
    fn referenced_source_files_resolves_path_tokens_by_name_and_kind() {
        use crate::error::ItemKind;
        let named = |kind, name: &str, path: &str| {
            let mut it = file_item(kind, PathBuf::from(path));
            it.name = name.to_string();
            it
        };
        let me = named(ItemKind::Skill, "me", "/s/me");
        let a = named(ItemKind::Skill, "a", "/s/a");
        let b_agent = named(ItemKind::Agent, "b", "/s/b-agent");
        let b_skill = named(ItemKind::Skill, "b", "/s/b-skill");
        let siblings = [&a, &b_agent, &b_skill];
        let resolve = |content: &str| -> Vec<PathBuf> {
            referenced_source_files(content, &me, &siblings)
                .into_iter()
                .map(|(_, p, _)| p)
                .collect()
        };

        assert_eq!(resolve("{{path:a}}/f.sh"), vec![PathBuf::from("/s/a/f.sh")]);
        // An unqualified name takes the first sibling holding it.
        assert_eq!(
            resolve("{{path:b}}/f.sh"),
            vec![PathBuf::from("/s/b-agent/f.sh")]
        );
        assert_eq!(
            resolve("{{path:skill:b}}/f.sh"),
            vec![PathBuf::from("/s/b-skill/f.sh")]
        );
        assert_eq!(
            resolve("{{path:agent:b}}/f.sh"),
            vec![PathBuf::from("/s/b-agent/f.sh")]
        );
        // Right name, wrong kind; and an unknown name, resolve to nothing.
        assert!(resolve("{{path:agent:a}}/f.sh").is_empty());
        assert!(resolve("{{path:zzz}}/f.sh").is_empty());
        assert!(resolve("{{other}}/f.sh").is_empty());
    }

    // --- build_source identity ---

    /// The synthetic source name is `local/<owner>/<repo>` from the last two
    /// path components; an empty, `.`, or `..` owner falls back to `local`.
    /// spec: CLI-130
    #[test]
    fn build_source_derives_owner_and_repo_from_the_path() {
        let name = |p: &str| build_source(Path::new(p), &None, None).name;
        assert_eq!(name("/x/owner/repo"), "local/owner/repo");
        assert_eq!(name("/x/owner/repo/"), "local/owner/repo");
        assert_eq!(name("/x/./repo"), "local/local/repo");
        assert_eq!(name("/x/../repo"), "local/local/repo");
        assert_eq!(name("/repo"), "local/local/repo");
        assert_eq!(name(""), "local/local/repo");
        assert_eq!(name("/"), "local/local/repo");
    }

    // --- duplicate-tooling detection ---

    fn skill_with(tmp: &Path, name: &str, files: &[(&str, &str)]) -> CatalogItem {
        let dir = tmp.join("skills").join(name);
        write_file(&dir.join("SKILL.md"), "# s\n");
        for (rel, body) in files {
            write_file(&dir.join(rel), body);
        }
        let mut it = file_item(crate::error::ItemKind::Skill, dir);
        it.name = name.to_string();
        it
    }

    /// A non-markdown, non-empty file byte-identical across two items is one
    /// advisory naming both; unique, empty, markdown, and same-item copies are
    /// not.
    /// spec: CLI-144
    #[test]
    fn duplicate_tooling_flags_only_shared_non_empty_non_markdown_files() {
        let tmp = TmpDir::new();
        let t = tmp.path();
        let a = skill_with(
            t,
            "a",
            &[
                ("run.sh", "echo hi\n"),
                ("only-a.sh", "echo a\n"),
                ("empty.txt", ""),
                ("notes.md", "shared prose\n"),
                ("one.txt", "twice\n"),
                ("two.txt", "twice\n"),
            ],
        );
        let b = skill_with(
            t,
            "b",
            &[
                ("run.sh", "echo hi\n"),
                ("only-b.sh", "echo b\n"),
                ("empty.txt", ""),
                ("notes.md", "shared prose\n"),
            ],
        );
        let found = duplicate_tooling_findings(&[a, b]);
        assert_eq!(found.len(), 1, "only run.sh is shared tooling: {found:?}");
        assert!(found[0].message.contains("run.sh"), "{:?}", found[0]);
        assert!(
            found[0].message.contains("skill:a") && found[0].message.contains("skill:b"),
            "names both owners: {:?}",
            found[0]
        );

        // A single item has nothing to share with.
        let solo = skill_with(t, "solo", &[("run.sh", "echo hi\n")]);
        assert!(duplicate_tooling_findings(&[solo]).is_empty());
    }

    // --- collect_files depth cap ---

    /// A file in a directory at the depth cap is listed; one a level deeper is
    /// not.
    /// spec: DSC-124
    #[test]
    fn collect_files_stops_one_level_past_the_depth_cap() {
        let tmp = TmpDir::new();
        let mut dir = tmp.path().to_path_buf();
        let mut at_cap = None;
        let mut past_cap = None;
        for depth in 0..=crate::install::MAX_ITEM_TREE_DEPTH + 1 {
            if depth > 0 {
                dir = dir.join("d");
            }
            std::fs::create_dir_all(&dir).unwrap();
            if depth == crate::install::MAX_ITEM_TREE_DEPTH {
                at_cap = Some(dir.join("at.txt"));
            }
            if depth == crate::install::MAX_ITEM_TREE_DEPTH + 1 {
                past_cap = Some(dir.join("past.txt"));
            }
        }
        let (at_cap, past_cap) = (at_cap.unwrap(), past_cap.unwrap());
        std::fs::write(&at_cap, "x").unwrap();
        std::fs::write(&past_cap, "x").unwrap();

        let mut out = Vec::new();
        collect_files(tmp.path(), &mut out);
        assert_eq!(out, vec![at_cap]);
    }

    // --- local target that is not a directory ---

    /// A local-path target that does not exist is an `Io` NotFound error, not a
    /// remote clone attempt.
    /// spec: CLI-130
    #[test]
    fn resolve_target_refuses_a_missing_local_path() {
        let tmp = TmpDir::new();
        let paths = paths_for(tmp.path());
        let missing = tmp.path().join("nope").join("nothing");
        let err = resolve_target(&paths, &missing.to_string_lossy(), &None)
            .err()
            .expect("a missing directory must be refused");
        assert!(
            matches!(&err, MindError::Io { path, .. } if *path == missing),
            "{err:?}"
        );
    }

    // --- target resolution precedence (CLI-130) ---

    /// When a bare `owner/repo`-style string matches a registry entry, it must
    /// resolve via the registry (not be re-parsed as a spec).
    /// spec: CLI-130
    #[test]
    fn registry_match_beats_spec_for_ambiguous_target() {
        let tmp = TmpDir::new();
        let base = tmp.path();

        // Build a minimal registry with one source whose name ends in "agents".
        let source_dir = base.join("sources/local/test/agents");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n",
        );

        // Write a sources.json pointing at the source dir.
        let registry = crate::source::Registry {
            sources: vec![make_source("local/test/agents", &source_dir)],
        };
        let paths = paths_for(base);
        std::fs::create_dir_all(base.join("sources")).unwrap();
        registry.save(&paths).unwrap();

        // "agents" is a suffix match on "local/test/agents" in the registry.
        let result = try_registry_match(&paths, "agents").unwrap();
        assert!(
            result.is_some(),
            "suffix match in registry must return the clone dir"
        );
        let (dir, _url) = result.unwrap();
        assert!(
            dir.ends_with("agents"),
            "should resolve to the registered clone dir: {dir:?}"
        );
    }

    /// A target that matches no registry entry is returned as None, so the
    /// caller can fall through to spec/path parsing.
    /// spec: CLI-130
    #[test]
    fn unknown_target_returns_none_from_registry_match() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let paths = paths_for(base);

        let result = try_registry_match(&paths, "owner/nonexistent").unwrap();
        assert!(result.is_none(), "no match should give None");
    }

    // --- CLI-214: an existing directory wins over owner/repo parsing --------

    /// `resolve_target` reads an existing directory as a local path even when
    /// the same string would otherwise parse as `owner/repo` (a two-segment
    /// relative path). This exercises the wiring end to end for an existing
    /// directory; the ambiguity-detection helper is verified in isolation by
    /// `shadow_note_*` below so a test never has to drive the actual remote
    /// (clone) branch to prove the local reading is correct.
    /// spec: CLI-214
    #[test]
    fn resolve_target_prefers_an_existing_absolute_directory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let dir = base.join("owner").join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let paths = paths_for(base);

        let (resolved, guard, is_local, _tags_url) =
            resolve_target(&paths, &dir.to_string_lossy(), &None).unwrap();
        assert_eq!(resolved, dir);
        assert!(is_local, "an existing directory must resolve as local");
        assert!(
            guard.is_none(),
            "a local directory carries no temp-dir guard"
        );
    }

    /// The pure ambiguity-note helper: fires when the target ALSO parses as a
    /// valid remote repo spec, naming both the target and the escape to force
    /// the remote reading.
    /// spec: CLI-214
    #[test]
    fn shadow_note_fires_when_target_also_parses_as_owner_repo() {
        let note = shadow_note("skills/greet").expect("must note the ambiguity");
        assert!(
            note.contains("skills/greet"),
            "must name the target: {note}"
        );
        assert!(
            note.contains("mind review 'github:skills/greet'"),
            "must name the escape to force the remote reading, shell-quoted: {note}"
        );
    }

    /// CLI-225 regression: the `mind review github:<target>` remedy is a
    /// pasteable command, and `target` (the user's own argument) can carry
    /// shell metacharacters -- the owner/repo validators reject only `/`,
    /// `\`, control chars, and per-part `@`/`#`, so `owner/repo;payload`
    /// parses as a valid remote spec (owner `owner`, repo `repo;payload`) and
    /// also resolves as a local directory, reaching this note. The identity
    /// MUST be shell-quoted so a verbatim paste cannot break out of the frame
    /// and run the trailing payload.
    /// spec: CLI-225
    #[test]
    fn shadow_note_shell_quotes_a_metacharacter_target() {
        let evil = "owner/repo;touch pwned";
        let note = shadow_note(evil).expect("owner/repo;... still parses as a remote spec");
        // The dangerous unquoted command must NOT appear...
        assert!(
            !note.contains("`mind review github:owner/repo;touch pwned`")
                && !note.contains("'mind review github:owner/repo;touch pwned'"),
            "the payload must not sit unquoted in the runnable command: {note}"
        );
        // ...and the shell-quoted argument must.
        assert!(
            note.contains("mind review 'github:owner/repo;touch pwned'"),
            "the whole github:<target> argument must be shell-quoted: {note}"
        );
    }

    /// CLI-225: a target carrying a single quote must still be neutralized --
    /// `shell_quote` closes and reopens the quote (`'\''`), so the pasteable
    /// command cannot break out. A repo segment may legitimately carry a `'`
    /// (the identity validators do not reject it).
    /// spec: CLI-225
    #[test]
    fn shadow_note_neutralizes_an_embedded_single_quote_target() {
        let evil = "owner/repo';id;'x";
        let note = shadow_note(evil).expect("still a remote spec");
        assert!(
            note.contains(r#"mind review 'github:owner/repo'\'';id;'\''x'"#),
            "an embedded single quote must be escaped via the '\\'' idiom: {note}"
        );
    }

    /// No note when the target does not also parse as a remote spec: an
    /// explicit local-path form (`./`, `../`, `/`, `file://`) already means
    /// "this local path" unambiguously, so there is nothing to disambiguate.
    /// spec: CLI-214
    #[test]
    fn shadow_note_absent_for_an_explicit_local_path_form() {
        assert_eq!(shadow_note("./skills/greet"), None);
        assert_eq!(shadow_note("/abs/path"), None);
        assert_eq!(shadow_note("../skills/greet"), None);
    }

    /// The `file://` form is the fourth explicit local-path spelling the doc
    /// comment names, and it is the one that goes through a DIFFERENT
    /// `parse_spec` branch than `./`, `../`, and `/` (the `strip_prefix` leg).
    /// It must also produce no note.
    /// spec: CLI-214
    #[test]
    fn shadow_note_absent_for_the_file_url_local_form() {
        assert_eq!(shadow_note("file:///abs/path"), None);
        assert_eq!(
            shadow_note("file:///abs/path/tree/main/skills/greet"),
            None,
            "a local item-link URL is still a local reading, so there is no ambiguity to report"
        );
    }

    /// A target that does not parse as a repo spec at all yields no note: the
    /// helper must not fabricate an ambiguity (nor panic) for a string that has
    /// no remote reading to be ambiguous WITH. `shadow_note` is reached only
    /// after the directory already exists, so this is the "a directory with an
    /// unusual name" case, e.g. `mind review 'my notes'`.
    /// spec: CLI-214
    #[test]
    fn shadow_note_absent_when_the_target_has_no_remote_reading() {
        assert_eq!(shadow_note("my notes"), None);
        assert_eq!(shadow_note(""), None);
        assert_eq!(
            shadow_note("a/b/c/d"),
            None,
            "too many segments to be an owner/repo spec"
        );
    }

    /// The ambiguity is not limited to the bare `owner/repo` shape: any target
    /// that parses to a non-local host shadows a remote reading, including the
    /// explicit `github:` and `git@host:owner/repo` spellings.
    /// spec: CLI-214
    #[test]
    fn shadow_note_fires_for_other_remote_spellings_too() {
        for target in ["github:owner/repo", "git@host:owner/repo"] {
            let note = shadow_note(target)
                .unwrap_or_else(|| panic!("{target} has a remote reading and must be noted"));
            assert!(note.contains(target), "must name the target: {note}");
            assert!(
                note.contains("reviewed as that local path"),
                "must say which reading it took: {note}"
            );
        }
    }

    // --- hard vs advisory classification (CLI-132) ---

    /// A source with all valid items and descriptions has no findings at all.
    /// spec: CLI-130, CLI-131
    #[test]
    fn clean_source_has_no_findings() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: Review the diff\n---\n# review\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "expected no hard findings: {:?}",
            result.hard
        );
        assert!(
            result.advisory.is_empty(),
            "expected no advisory findings: {:?}",
            result.advisory
        );
    }

    /// Missing description is advisory, not hard.
    /// spec: CLI-132
    #[test]
    fn missing_description_is_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("agents/dev.md"),
            "# dev agent\nno frontmatter here\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "missing description must not be hard"
        );
        assert!(
            result
                .advisory
                .iter()
                .any(|f| f.kind == "missing-description"),
            "expected missing-description advisory: {:?}",
            result.advisory
        );
    }

    /// An item declaring a `[[items]] link` override gets a `custom-link`
    /// advisory disclosing the target, so a consumer sees where the item will
    /// symlink into their agent home before melding.
    /// spec: DSC-97
    #[test]
    fn custom_link_target_is_disclosed() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("rules/house-style.md"),
            "---\ndescription: House style\n---\n# house style\n",
        );
        write_file(
            &source_dir.join("mind.toml"),
            "[[items]]\nkind = \"rule\"\nname = \"house-style\"\npath = \"rules/house-style.md\"\n\
             link = \"rules/style.md\"\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "a confined link must not be a hard finding: {:?}",
            result.hard
        );
        let finding = result
            .advisory
            .iter()
            .find(|f| f.kind == "custom-link")
            .unwrap_or_else(|| panic!("expected a custom-link advisory: {:?}", result.advisory));
        assert!(
            finding.message.contains("rules/style.md"),
            "must name the link target: {}",
            finding.message
        );
    }

    /// An item with no `link` override gets no `custom-link` advisory.
    /// spec: DSC-97
    #[test]
    fn no_custom_link_target_yields_no_disclosure() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("rules/x.md"),
            "---\ndescription: x\n---\n# x\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.advisory.iter().all(|f| f.kind != "custom-link"),
            "no link override => no custom-link advisory: {:?}",
            result.advisory
        );
    }

    /// A `[[items]] link` outside a kind directory is a hard scan error (DSC-97
    /// is enforced by the catalog scan, so `review` surfaces it via the
    /// existing `scan-error` path rather than emitting a `custom-link`
    /// advisory for a link that was never admitted).
    /// spec: DSC-97
    #[test]
    fn link_outside_kind_directory_is_a_hard_finding() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("rules/x.md"),
            "---\ndescription: x\n---\n# x\n",
        );
        write_file(
            &source_dir.join("mind.toml"),
            "[[items]]\nkind = \"rule\"\nname = \"x\"\npath = \"rules/x.md\"\n\
             link = \"settings.json\"\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.hard.is_empty(),
            "a link outside a kind directory must be a hard finding"
        );
        assert!(
            result.advisory.iter().all(|f| f.kind != "custom-link"),
            "a refused link must not also produce a custom-link advisory: {:?}",
            result.advisory
        );
    }

    /// A malformed mind.toml (TOML parse error) is a hard error.
    /// spec: CLI-132
    #[test]
    fn malformed_toml_is_hard_error() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(source_dir.join("mind.toml"), "[[[[bad toml").unwrap();
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.hard.is_empty(),
            "malformed TOML must produce a hard finding"
        );
        assert!(
            result.hard.iter().any(|f| f.kind == "toml-parse-error"),
            "expected toml-parse-error: {:?}",
            result.hard
        );
    }

    /// An unknown item kind in [[items]] is a hard error.
    /// spec: CLI-132
    #[test]
    fn unknown_item_kind_is_hard_error() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[[items]]\nkind = \"spell\"\nname = \"x\"\npath = \"x.md\"\n",
        )
        .unwrap();
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.hard.is_empty(),
            "unknown kind must produce a hard finding"
        );
        assert!(
            result.hard.iter().any(|f| f.kind == "unknown-kind"),
            "expected unknown-kind: {:?}",
            result.hard
        );
    }

    /// A conflicting [source] pin directive is a hard error.
    /// spec: CLI-132
    #[test]
    fn conflicting_pin_is_hard_error() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\nfollow-branch = \"main\"\npin-tag = \"v1.0\"\n",
        )
        .unwrap();
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.hard.is_empty(),
            "conflicting pin must produce a hard finding"
        );
        assert!(
            result.hard.iter().any(|f| f.kind == "conflicting-pin"),
            "expected conflicting-pin: {:?}",
            result.hard
        );
    }

    /// An unresolved {{ns:}} token is a hard error.
    /// spec: CLI-132
    #[test]
    fn bad_ns_token_is_hard_error() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.hard.is_empty(),
            "unresolved ns token must produce a hard finding"
        );
        assert!(
            result.hard.iter().any(|f| f.kind == "bad-reference"),
            "expected bad-reference: {:?}",
            result.hard
        );
    }

    /// Unguarded prose references under a prefix are advisory, not hard.
    /// spec: CLI-132, CLI-133
    #[test]
    fn unguarded_ref_under_prefix_is_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to the dev agent.\n",
        );
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\ndescription: dev\n---\n# dev\n",
        );
        let paths = paths_for(base);

        // With --as jk: a prefix is in effect, so the unguarded ref is flagged.
        let result = run_checks(&paths, &source_dir, Some("jk".to_string()), false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "unguarded ref must not be hard: {:?}",
            result.hard
        );
        assert!(
            result
                .advisory
                .iter()
                .any(|f| f.kind == "unguarded-reference"),
            "expected unguarded-reference advisory: {:?}",
            result.advisory
        );
    }

    /// An unprefixed source shipping a `:`-bearing bare name is advisory, and
    /// the same name under a real prefix is not.
    /// spec: DSC-99, DSC-101
    #[test]
    fn forged_namespace_is_advisory_only_without_a_prefix() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("commands/acme:deploy.md"),
            "---\ndescription: deploy\n---\n# deploy\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "a forged namespace must not be hard: {:?}",
            result.hard
        );
        assert!(
            result.advisory.iter().any(|f| f.kind == "forged-namespace"),
            "expected forged-namespace advisory: {:?}",
            result.advisory
        );

        // With a prefix in effect the `:` is the namespace separator doing its
        // job, so there is nothing to report.
        let prefixed =
            run_checks(&paths, &source_dir, Some("jk".to_string()), false, true).unwrap();
        assert!(
            !prefixed
                .advisory
                .iter()
                .any(|f| f.kind == "forged-namespace"),
            "a prefixed source must not be flagged: {:?}",
            prefixed.advisory
        );
    }

    /// A source whose mind.toml declares [source].install produces an advisory
    /// finding with kind "install-hook" containing the declared command.
    /// spec: HOOK-40
    #[test]
    fn declared_install_hook_is_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ninstall = \"make build && make install\"\n",
        )
        .unwrap();
        // Add a valid item so the source is otherwise clean.
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "declared install hook must not be a hard finding: {:?}",
            result.hard
        );
        let hook_findings: Vec<&Finding> = result
            .advisory
            .iter()
            .filter(|f| f.kind == "install-hook")
            .collect();
        assert_eq!(
            hook_findings.len(),
            1,
            "expected exactly one install-hook advisory: {:?}",
            result.advisory
        );
        assert!(
            hook_findings[0]
                .message
                .contains("make build && make install"),
            "advisory message must include the declared command: {}",
            hook_findings[0].message
        );
    }

    /// A source that BOTH declares [source].install AND triggers a hard scan
    /// error (unknown item kind in [[items]]) must still emit the install-hook
    /// advisory. Before the fix, the early return from Check 3 discarded the
    /// advisory. After the fix, the advisory is pushed before Check 3 runs.
    ///
    /// This test is the regression guard for the HOOK-40 reachability bug: it
    /// must FAIL against code where Check 6 is placed after Check 3, and PASS
    /// after the hoist.
    /// spec: HOOK-40
    #[test]
    fn install_hook_advisory_survives_scan_hard_error() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        // Authoritative mind.toml: declares an install hook AND an unknown item
        // kind. The unknown-kind arm triggers an early return from the scan check.
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ninstall = \"make tooling\"\n\
             [[items]]\nkind = \"spell\"\nname = \"x\"\npath = \"x.md\"\n",
        )
        .unwrap();
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();

        // The scan must have produced the unknown-kind hard finding.
        assert!(
            result.hard.iter().any(|f| f.kind == "unknown-kind"),
            "expected unknown-kind hard finding: {:?}",
            result.hard
        );

        // The install-hook advisory must still be present despite the early return.
        let hook_findings: Vec<&Finding> = result
            .advisory
            .iter()
            .filter(|f| f.kind == "install-hook")
            .collect();
        assert_eq!(
            hook_findings.len(),
            1,
            "install-hook advisory must survive an early-returning scan error (HOOK-40 reachability bug): {:?}",
            result.advisory
        );
        assert!(
            hook_findings[0].message.contains("make tooling"),
            "advisory must include the declared command: {}",
            hook_findings[0].message
        );
    }

    /// A source with no [source].install declared produces no install-hook
    /// advisory. Confirms the check is absent, not spurious.
    /// spec: HOOK-40
    #[test]
    fn no_install_hook_produces_no_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ndescription = \"tools\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "the source reviews clean: {:?}",
            result.hard
        );
        assert!(
            result.advisory.iter().all(|f| f.kind != "install-hook"),
            "no install hook declared => no install-hook advisory: {:?}",
            result.advisory
        );
    }

    /// A source whose mind.toml declares multiple [[hooks]] (an install hook and
    /// an optional uninstall hook) produces one advisory finding per hook,
    /// each mentioning the hook's label, event, optional/required status, and
    /// command.
    /// spec: HOOK-40, HOOK-58
    #[test]
    fn multi_hook_declarations_each_produce_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\n\
             [[hooks]]\n\
             run = \"npm install\"\n\
             name = \"Install deps\"\n\
             event = \"install\"\n\
             [[hooks]]\n\
             run = \"npm run cleanup\"\n\
             optional = true\n\
             event = \"uninstall\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "multi-hook source must not produce hard findings: {:?}",
            result.hard
        );

        let hook_findings: Vec<&Finding> = result
            .advisory
            .iter()
            .filter(|f| f.kind == "install-hook")
            .collect();
        assert_eq!(
            hook_findings.len(),
            2,
            "expected one advisory per hook: {:?}",
            result.advisory
        );

        // First hook: required install, named "Install deps", runs "npm install".
        let f0 = &hook_findings[0];
        assert!(
            f0.message.contains("required"),
            "first hook must be required: {}",
            f0.message
        );
        assert!(
            f0.message.contains("install"),
            "first hook must be an install event: {}",
            f0.message
        );
        assert!(
            f0.message.contains("Install deps"),
            "first hook label must appear: {}",
            f0.message
        );
        assert!(
            f0.message.contains("npm install"),
            "first hook command must appear: {}",
            f0.message
        );

        // Second hook: optional uninstall, label falls back to command.
        let f1 = &hook_findings[1];
        assert!(
            f1.message.contains("optional"),
            "second hook must be optional: {}",
            f1.message
        );
        assert!(
            f1.message.contains("uninstall"),
            "second hook must be an uninstall event: {}",
            f1.message
        );
        assert!(
            f1.message.contains("npm run cleanup"),
            "second hook command must appear: {}",
            f1.message
        );
    }

    /// The legacy [source].install field still surfaces as a required install
    /// hook advisory (HOOK-40 back-compat), now described via resolved_hooks.
    /// The advisory message must include the command.
    /// spec: HOOK-40, HOOK-58
    #[test]
    fn legacy_install_field_still_surfaces_as_required_install_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ninstall = \"make setup\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "legacy install hook must not be hard: {:?}",
            result.hard
        );
        let hook_findings: Vec<&Finding> = result
            .advisory
            .iter()
            .filter(|f| f.kind == "install-hook")
            .collect();
        assert_eq!(
            hook_findings.len(),
            1,
            "expected exactly one advisory for legacy install: {:?}",
            result.advisory
        );
        let msg = &hook_findings[0].message;
        assert!(
            msg.contains("required"),
            "legacy install must be reported as required: {msg}"
        );
        assert!(
            msg.contains("install"),
            "legacy install must be reported as install event: {msg}"
        );
        assert!(
            msg.contains("make setup"),
            "legacy install advisory must include the command: {msg}"
        );
    }

    /// When mind.toml declares both a legacy [source].install AND [[hooks]]
    /// entries, resolved_hooks folds them together and review emits one finding
    /// per resolved hook.
    /// spec: HOOK-58
    #[test]
    fn legacy_and_hooks_table_both_surface() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ninstall = \"make legacy\"\n\
             [[hooks]]\nrun = \"cleanup.sh\"\nevent = \"uninstall\"\noptional = true\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "no hard findings expected: {:?}",
            result.hard
        );
        let hook_findings: Vec<&Finding> = result
            .advisory
            .iter()
            .filter(|f| f.kind == "install-hook")
            .collect();
        assert_eq!(
            hook_findings.len(),
            2,
            "legacy + hooks table must each produce an advisory: {:?}",
            result.advisory
        );
        // First: legacy required install.
        assert!(hook_findings[0].message.contains("make legacy"));
        assert!(hook_findings[0].message.contains("required"));
        // Second: optional uninstall.
        assert!(hook_findings[1].message.contains("cleanup.sh"));
        assert!(hook_findings[1].message.contains("optional"));
        assert!(hook_findings[1].message.contains("uninstall"));
    }

    /// A source with no hooks (no [source].install, no [[hooks]]) produces no
    /// hook advisory finding.
    /// spec: HOOK-58
    #[test]
    fn no_hooks_at_all_produces_no_hook_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ndescription = \"clean source\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "the source reviews clean: {:?}",
            result.hard
        );
        assert!(
            result.advisory.iter().all(|f| f.kind != "install-hook"),
            "no hooks declared => no install-hook advisory: {:?}",
            result.advisory
        );
    }

    /// A mind.toml with a [discover.sources] entry that uses the legacy `as` key
    /// instead of the canonical `namespace` key produces a `deprecated-field`
    /// advisory. Using `namespace` directly produces no such advisory.
    /// spec: DSC-78
    #[test]
    fn legacy_as_key_in_discover_sources_is_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[[discover.sources]]\nsource = \"github:owner/repo\"\nas = \"pfx\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "legacy as= key must not be a hard finding: {:?}",
            result.hard
        );
        let df: Vec<&Finding> = result
            .advisory
            .iter()
            .filter(|f| f.kind == "deprecated-field")
            .collect();
        assert_eq!(
            df.len(),
            1,
            "expected exactly one deprecated-field advisory: {:?}",
            result.advisory
        );
        assert!(
            df[0].message.contains("github:owner/repo"),
            "advisory must name the source entry: {}",
            df[0].message
        );
        assert!(
            df[0].message.contains("namespace"),
            "advisory must mention the canonical key: {}",
            df[0].message
        );
    }

    /// A mind.toml that uses `namespace` (not `as`) in [discover.sources]
    /// produces no `deprecated-field` advisory for that entry.
    /// spec: DSC-78
    #[test]
    fn canonical_namespace_key_produces_no_deprecated_advisory() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[[discover.sources]]\nsource = \"github:owner/repo\"\nnamespace = \"pfx\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "the source reviews clean: {:?}",
            result.hard
        );
        assert!(
            result.advisory.iter().all(|f| f.kind != "deprecated-field"),
            "canonical namespace= key must not produce a deprecated-field advisory: {:?}",
            result.advisory
        );
    }

    /// Without a prefix, unguarded refs are not reported at all.
    /// spec: CLI-133
    #[test]
    fn unguarded_ref_without_prefix_not_reported() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to the dev agent.\n",
        );
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\ndescription: dev\n---\n# dev\n",
        );
        let paths = paths_for(base);

        // No alias: no prefix, unguarded refs irrelevant.
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(result.hard.is_empty());
        assert!(
            result
                .advisory
                .iter()
                .all(|f| f.kind != "unguarded-reference"),
            "unguarded ref should not be reported without a prefix: {:?}",
            result.advisory
        );
    }

    /// A source with a [source].prefix that is not overridden by --as also
    /// triggers unguarded-reference detection.
    /// spec: CLI-131, CLI-133
    #[test]
    fn source_prefix_also_triggers_unguarded_check() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(source_dir.join("mind.toml"), "[source]\nprefix = \"ag\"\n").unwrap();
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to dev.\n",
        );
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\ndescription: dev\n---\n# dev\n",
        );
        let paths = paths_for(base);

        // No consumer alias: the source's own prefix should trigger the check.
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "should be hard-clean: {:?}",
            result.hard
        );
        assert!(
            result
                .advisory
                .iter()
                .any(|f| f.kind == "unguarded-reference"),
            "source prefix should trigger unguarded-reference check: {:?}",
            result.advisory
        );
    }

    /// A `min-mind-version` the running binary cannot satisfy is a hard error
    /// classified as `incompatible-version` (not a generic scan error). The
    /// existing tests never exercise the IncompatibleVersion scan arm.
    /// spec: CLI-131, CLI-132
    #[test]
    fn incompatible_min_version_is_hard_error() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\nmin-mind-version = \"99.0\"\n",
        )
        .unwrap();
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.iter().any(|f| f.kind == "incompatible-version"),
            "expected incompatible-version hard finding: {:?}",
            result.hard
        );
    }

    /// Two distinct bad `{{ns:}}` tokens in two items must BOTH be reported as
    /// hard findings, not short-circuit after the first. CLI-132 counts every
    /// hard finding so the printer can report the true total. This guards the
    /// no-`return`-after-bad-reference behavior of Check 5.
    /// spec: CLI-131, CLI-132
    #[test]
    fn multiple_bad_ns_tokens_all_reported() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
        );
        write_file(
            &source_dir.join("agents/boss.md"),
            "---\ndescription: boss\n---\nDefer to {{ns:alsonope}}.\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let bad: Vec<&Finding> = result
            .hard
            .iter()
            .filter(|f| f.kind == "bad-reference")
            .collect();
        assert_eq!(
            bad.len(),
            2,
            "both bad-reference findings must be present: {:?}",
            result.hard
        );
    }

    /// A bad `{{ns:}}` token AND an unknown item kind are different hard checks;
    /// here the unknown kind aborts the scan, so the report is the unknown-kind
    /// finding. This documents that an unknown kind is a scan-level hard error
    /// that prevents per-item reference checks (which need a scanned catalog).
    /// spec: CLI-132
    #[test]
    fn unknown_kind_blocks_before_reference_checks() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        // Authoritative mind.toml with a bad kind: scan fails before items exist.
        std::fs::write(
            source_dir.join("mind.toml"),
            "[[items]]\nkind = \"spell\"\nname = \"x\"\npath = \"x.md\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.iter().any(|f| f.kind == "unknown-kind"),
            "expected unknown-kind to surface: {:?}",
            result.hard
        );
        // The scan aborted, so no per-item reference checks ran.
        assert!(
            result.hard.iter().all(|f| f.kind != "bad-reference"),
            "reference checks must not run once the scan failed: {:?}",
            result.hard
        );
    }

    /// `--as <prefix>` overrides the source's own `[source].prefix` for token
    /// expansion: a token that resolves to a *prefixed* sibling stays clean.
    /// Confirms the consumer alias flows into effective-name resolution.
    /// spec: CLI-133
    #[test]
    fn alias_flows_into_token_resolution() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to {{ns:dev}}.\n",
        );
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\ndescription: dev\n---\n# dev\n",
        );
        let paths = paths_for(base);

        // dev is a real sibling, so {{ns:dev}} resolves under any prefix.
        let result = run_checks(&paths, &source_dir, Some("jk".to_string()), false, true).unwrap();
        assert!(
            result.hard.iter().all(|f| f.kind != "bad-reference"),
            "valid token must resolve under --as prefix: {:?}",
            result.hard
        );
    }

    // --- registry resolution edge cases (CLI-130) ---

    /// A selector that matches two registered sources is an AmbiguousSource
    /// error, not a panic or a silent pick. `try_registry_match` must surface
    /// every candidate.
    /// spec: CLI-130
    #[test]
    fn ambiguous_selector_errors_with_candidates() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let paths = paths_for(base);
        std::fs::create_dir_all(base.join("sources")).unwrap();

        // Two sources whose names both end in "agents".
        let d1 = base.join("sources/local/alice/agents");
        let d2 = base.join("sources/local/bob/agents");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(&d2).unwrap();
        let registry = crate::source::Registry {
            sources: vec![
                make_source("local/alice/agents", &d1),
                make_source("local/bob/agents", &d2),
            ],
        };
        registry.save(&paths).unwrap();

        let err = try_registry_match(&paths, "agents").unwrap_err();
        match err {
            MindError::AmbiguousSource { query, candidates } => {
                assert_eq!(query, "agents");
                assert_eq!(
                    candidates.len(),
                    2,
                    "both candidates listed: {candidates:?}"
                );
            }
            other => panic!("expected AmbiguousSource, got {other:?}"),
        }
    }

    // --- repo-spec clone + temp cleanup (CLI-130) ---
    //
    // The remote-spec branch of `resolve_target` is not reachable through the
    // public `review()` entry point without a network remote (parse_spec maps
    // every offline-cloneable target to host="local", which skips the clone).
    // These tests drive the exact clone+guard+cleanup sequence that branch runs,
    // against a real local bare repo, so the no-disk-change guarantee (CLI-130)
    // is exercised end to end and a neutered guard would fail them.

    /// Build a bare git repo at `base/remote.git` containing one clean skill,
    /// returning its path. `git clone <path>` works fully offline.
    fn make_bare_remote(base: &Path) -> PathBuf {
        let work = base.join("remote-work");
        write_file(
            &work.join("skills/review/SKILL.md"),
            "---\ndescription: Review the diff\n---\n# review\n",
        );
        run_git(&work, &["-c", "init.defaultBranch=main", "init", "-q"]);
        run_git(&work, &["config", "user.email", "t@t"]);
        run_git(&work, &["config", "user.name", "t"]);
        run_git(&work, &["add", "-A"]);
        run_git(&work, &["commit", "-qm", "initial"]);

        let bare = base.join("remote.git");
        run_git(
            base,
            &[
                "clone",
                "--bare",
                "-q",
                &work.to_string_lossy(),
                &bare.to_string_lossy(),
            ],
        );
        bare
    }

    fn run_git(dir: &Path, args: &[&str]) {
        std::fs::create_dir_all(dir).unwrap();
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed in {dir:?}");
    }

    /// Replicates resolve_target's remote branch: mkdir a temp dir under
    /// MIND_HOME/.tmp, install the drop guard, clone the bare repo into it, run
    /// the checks, then drop the guard. After the guard drops, the temp area
    /// must be empty (CLI-130: clone removed after the check). Mirrors the
    /// production sequence at review.rs resolve_target lines 96-109.
    fn review_via_clone(paths: &Paths, bare: &Path, alias: Option<String>) -> ReviewResult {
        let tmp = paths.scratch_dir().unwrap().join(format!(
            "review-{}-{}",
            std::process::id(),
            UNIT_COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        paths::mkdir_p(&tmp).unwrap();
        let guard = TempDirGuard(tmp.clone());
        git::clone(&bare.to_string_lossy(), &tmp).unwrap();
        assert!(tmp.is_dir(), "clone target should exist mid-review");
        let result = run_checks(paths, &tmp, alias, false, false).unwrap();
        drop(guard);
        assert!(
            !tmp.exists(),
            "TempDirGuard must remove the clone on drop: {tmp:?}"
        );
        result
    }

    /// A successful review of a freshly cloned bare repo leaves no temp dir
    /// behind and the MIND_HOME/.tmp scratch area is empty afterward.
    /// spec: CLI-130
    #[test]
    fn clone_review_success_leaves_no_temp() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let bare = make_bare_remote(base);
        let paths = paths_for(base);

        let result = review_via_clone(&paths, &bare, None);
        assert!(result.hard.is_empty(), "clean clone: {:?}", result.hard);
        assert_no_review_temp(&paths);
    }

    /// Even when the cloned repo has a HARD finding, the temp clone is still
    /// removed. The guard drops at the end of the review scope regardless of the
    /// findings. spec: CLI-130, CLI-132
    #[test]
    fn clone_review_with_hard_finding_still_cleans_up() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        // A bare repo whose only item carries an unresolved {{ns:}} token.
        let work = base.join("remote-work");
        write_file(
            &work.join("agents/lead.md"),
            "---\ndescription: lead\n---\nDelegate to {{ns:nope}}.\n",
        );
        run_git(&work, &["-c", "init.defaultBranch=main", "init", "-q"]);
        run_git(&work, &["config", "user.email", "t@t"]);
        run_git(&work, &["config", "user.name", "t"]);
        run_git(&work, &["add", "-A"]);
        run_git(&work, &["commit", "-qm", "bad"]);
        let bare = base.join("remote.git");
        run_git(
            base,
            &[
                "clone",
                "--bare",
                "-q",
                &work.to_string_lossy(),
                &bare.to_string_lossy(),
            ],
        );
        let paths = paths_for(base);

        let result = review_via_clone(&paths, &bare, None);
        assert!(
            result.hard.iter().any(|f| f.kind == "bad-reference"),
            "expected the hard finding from the clone: {:?}",
            result.hard
        );
        assert_no_review_temp(&paths);
    }

    // --- review --policy tests (POL-50) ---

    /// A well-formed policy file produces no hard findings and exits successfully.
    /// spec: POL-50
    #[test]
    fn policy_review_valid_file_passes() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        std::fs::write(
            &policy_path,
            "[sources]\nallow = [\"github.com/acme/*\"]\nlock = true\n\
             [[sources.auto_meld]]\nrepo = \"acme/baseline\"\n",
        )
        .unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            result.hard.is_empty(),
            "valid policy must have no hard findings: {:?}",
            result.hard
        );
    }

    /// A policy with an unknown key (POL-5) is reported as a hard finding.
    /// spec: POL-50
    #[test]
    fn policy_review_unknown_key_is_hard() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        // "allowed" is not a valid key; "allow" is.
        std::fs::write(
            &policy_path,
            "[sources]\nallowed = [\"github.com/acme/*\"]\n",
        )
        .unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            !result.hard.is_empty(),
            "unknown key must produce a hard finding"
        );
        assert!(
            result.hard.iter().any(|f| f.kind == "invalid-policy"),
            "expected invalid-policy finding: {:?}",
            result.hard
        );
    }

    /// A policy with pinned=true and an unpinned auto_meld entry (POL-21) is
    /// reported as a hard finding by review.
    /// spec: POL-50
    #[test]
    fn policy_review_unpinned_entry_with_pinned_flag_is_hard() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        // auto_meld entry uses default branch (no tag/ref), but pinned=true.
        std::fs::write(
            &policy_path,
            "[sources]\npinned = true\n\
             [[sources.auto_meld]]\nrepo = \"github.com/acme/baseline\"\n",
        )
        .unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            !result.hard.is_empty(),
            "pinned=true with unpinned auto_meld must be a hard finding (POL-21)"
        );
        assert!(
            result.hard.iter().any(|f| f.kind == "invalid-policy"),
            "expected invalid-policy finding: {:?}",
            result.hard
        );
    }

    /// A policy with lock=true and an auto_meld entry outside allow (POL-31) is
    /// reported as a hard finding by review.
    /// spec: POL-50
    #[test]
    fn policy_review_auto_meld_outside_allow_with_lock_is_hard() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        // auto_meld repo "github.com/other/x" does not match allow pattern.
        std::fs::write(
            &policy_path,
            "[sources]\nlock = true\nallow = [\"github.com/acme/*\"]\n\
             [[sources.auto_meld]]\nrepo = \"github.com/other/x\"\n",
        )
        .unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            !result.hard.is_empty(),
            "lock=true with auto_meld outside allow must be a hard finding (POL-31)"
        );
        assert!(
            result.hard.iter().any(|f| f.kind == "invalid-policy"),
            "expected invalid-policy finding: {:?}",
            result.hard
        );
    }

    /// A malformed (un-parseable) TOML policy is a hard `invalid-policy`
    /// finding, exactly like an unknown key. Drives `review_policy` through the
    /// `load_file` Err arm with a parse error rather than a semantic one.
    /// spec: POL-50
    #[test]
    fn policy_review_malformed_toml_is_hard() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        std::fs::write(&policy_path, "[sources\nallow = [").unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert_eq!(
            result.hard.len(),
            1,
            "malformed TOML must be exactly one hard finding: {:?}",
            result.hard
        );
        assert_eq!(result.hard[0].kind, "invalid-policy");
        assert!(
            result.advisory.is_empty(),
            "a parse failure yields no advisories: {:?}",
            result.advisory
        );
    }

    /// An `auto_meld` entry declaring two pins (tag + ref) is rejected at parse
    /// time (POL-5) and surfaces as a hard `invalid-policy` finding via review.
    /// spec: POL-50
    #[test]
    fn policy_review_two_pins_is_hard() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        std::fs::write(
            &policy_path,
            "[[sources.auto_meld]]\nrepo = \"github.com/acme/a\"\ntag = \"v1\"\nref = \"abc123\"\n",
        )
        .unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            result.hard.iter().any(|f| f.kind == "invalid-policy"),
            "two-pin auto_meld must be a hard finding: {:?}",
            result.hard
        );
    }

    /// A valid-but-empty policy (every control off, no auto_meld) reviews
    /// completely clean: zero hard, zero advisory.
    /// spec: POL-50
    #[test]
    fn policy_review_empty_policy_is_clean() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        std::fs::write(&policy_path, "").unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            result.hard.is_empty(),
            "empty policy must have no hard findings: {:?}",
            result.hard
        );
        assert!(
            result.advisory.is_empty(),
            "empty policy must have no advisory findings: {:?}",
            result.advisory
        );
    }

    /// `lock = true` with an empty `allow` is a valid policy but an advisory:
    /// every meld would be blocked. It is NOT a hard finding, so dispatch
    /// returns Ok.
    /// spec: POL-50
    #[test]
    fn policy_review_lock_without_allow_is_advisory_only() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        // lock=true, no allow, no auto_meld: validate() passes, advisory fires.
        std::fs::write(&policy_path, "[sources]\nlock = true\n").unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            result.hard.is_empty(),
            "lock-without-allow must not be hard: {:?}",
            result.hard
        );
        assert!(
            result
                .advisory
                .iter()
                .any(|f| f.kind == "lock-without-allow"),
            "expected lock-without-allow advisory: {:?}",
            result.advisory
        );
        // An advisory-only result is not a failure: dispatch returns Ok.
        dispatch_policy(&policy_path)
            .expect("advisory-only policy must dispatch Ok (advisories never fail)");
    }

    /// An `auto_meld` entry present with `pinned = false` and `lock = false`
    /// floats freely: an advisory (`unpinned-auto-meld`), not a hard finding.
    /// The policy is valid (no invariant applies when neither flag is set).
    /// spec: POL-50
    #[test]
    fn policy_review_unpinned_auto_meld_is_advisory_only() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        std::fs::write(
            &policy_path,
            "[[sources.auto_meld]]\nrepo = \"github.com/acme/baseline\"\n",
        )
        .unwrap();

        let result = review_policy(&policy_path).unwrap();
        assert!(
            result.hard.is_empty(),
            "unpinned floating auto_meld must not be hard: {:?}",
            result.hard
        );
        assert!(
            result
                .advisory
                .iter()
                .any(|f| f.kind == "unpinned-auto-meld"),
            "expected unpinned-auto-meld advisory: {:?}",
            result.advisory
        );
        dispatch_policy(&policy_path).expect("advisory-only policy must dispatch Ok");
    }

    /// `dispatch_policy` contract, success arm: a valid policy returns Ok(())
    /// and does not raise ReviewFailed. Drives the real dispatch path that the
    /// CLI routes `review --policy` through.
    /// spec: POL-50
    #[test]
    fn dispatch_policy_valid_returns_ok() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        std::fs::write(
            &policy_path,
            "[sources]\nallow = [\"github.com/acme/*\"]\nlock = true\n\
             [[sources.auto_meld]]\nrepo = \"acme/baseline\"\n",
        )
        .unwrap();

        assert!(
            dispatch_policy(&policy_path).is_ok(),
            "a valid policy must dispatch Ok with no error"
        );
    }

    /// `dispatch_policy` contract, failure arm: a policy with a hard finding
    /// returns `Err(ReviewFailed { hard })` with the hard count, which is what
    /// drives the non-zero process exit. Here the file does not exist, so
    /// load_file errors -> one hard finding.
    /// spec: POL-50
    #[test]
    fn dispatch_policy_hard_returns_review_failed() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("missing-policy.toml");
        // Deliberately do not create the file: load_file returns an io error,
        // which review_policy maps to a single hard invalid-policy finding.

        match dispatch_policy(&policy_path) {
            Err(MindError::ReviewFailed { hard }) => {
                assert_eq!(hard, 1, "one hard finding => ReviewFailed.hard == 1");
            }
            other => panic!("expected Err(ReviewFailed), got {other:?}"),
        }
    }

    /// `dispatch_policy` failure arm with a semantic (validate) hard error:
    /// pinned=true + unpinned auto_meld (POL-21) makes load_file Err, dispatch
    /// returns ReviewFailed. Confirms `--policy` actually runs validate(), not
    /// just a parse. spec: POL-50
    #[test]
    fn dispatch_policy_validate_failure_returns_review_failed() {
        let tmp = TmpDir::new();
        let policy_path = tmp.path().join("policy.toml");
        std::fs::write(
            &policy_path,
            "[sources]\npinned = true\n\
             [[sources.auto_meld]]\nrepo = \"github.com/acme/baseline\"\n",
        )
        .unwrap();

        match dispatch_policy(&policy_path) {
            Err(MindError::ReviewFailed { hard }) => {
                assert_eq!(hard, 1, "the POL-21 invariant is one hard finding");
            }
            other => panic!("expected Err(ReviewFailed) from validate failure, got {other:?}"),
        }
    }

    // --- tooling / path-reference checks + --fix (CLI-135..138) ---

    /// An unresolved path token (`{{tools:nope}}`) living in a non-markdown
    /// item file (a shell script) is at most advisory, never a hard finding:
    /// install never expands a path/tools token outside markdown (NS-53), so
    /// it can never break an install the way the same token in a markdown
    /// file can. The identical token in SKILL.md, in the same source, still
    /// hard-fails (bad_path_token_is_hard_error above), pinning the gate is
    /// per-file, not source-wide.
    /// spec: CLI-135
    #[test]
    fn bad_path_token_in_a_non_markdown_file_is_not_a_hard_error() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n",
        );
        write_file(
            &source_dir.join("skills/review/run.sh"),
            "#!/bin/sh\n# run {{tools:nope}} .\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.hard.iter().any(|f| f.kind == "bad-reference"),
            "an unresolved path token in a non-markdown file must not be a \
             hard finding: {:?}",
            result.hard
        );
        assert!(
            result.advisory.iter().any(|f| f.kind == "bad-reference"),
            "it should still surface as an advisory, not be silently dropped: \
             {:?}",
            result.advisory
        );
    }

    /// An unresolved path token (`{{tools:nope}}`) is a hard bad-reference, just
    /// like an unresolved `{{ns:}}`.
    /// spec: CLI-135
    #[test]
    fn bad_path_token_is_hard_error() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\nrun {{tools:nope}} .\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.iter().any(|f| f.kind == "bad-reference"),
            "an unresolved path token must be a hard bad-reference: {:?}",
            result.hard
        );
    }

    /// A file listed in `expand:` is not flagged as carrying inert tokens: its
    /// tokens expand at install (NS-57), so the CLI-223 net must skip it.
    /// spec: CLI-226 NS-57
    #[test]
    fn expand_listed_file_is_not_flagged_inert() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\nexpand: run.sh\n---\n# review\n",
        );
        write_file(
            &source_dir.join("skills/review/run.sh"),
            "#!/bin/sh\n# see {{self}}/x\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.advisory.iter().any(|f| f.kind == "inert-token"),
            "a token in an expand-listed file is not inert: {:?}",
            result.advisory
        );
        assert!(
            !result.hard.iter().any(|f| f.kind == "bad-reference"),
            "a resolvable {{self}} in a listed file is not a defect: {:?}",
            result.hard
        );
    }

    /// An unresolved token in an `expand:`-listed file is a HARD bad-reference,
    /// unlike the advisory dead-text an unlisted non-markdown file gets.
    /// spec: CLI-226 NS-57
    #[test]
    fn unresolved_token_in_expand_listed_file_is_hard() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\nexpand: run.sh\n---\n# review\n",
        );
        write_file(
            &source_dir.join("skills/review/run.sh"),
            "#!/bin/sh\n# run {{tools:nope}} .\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.iter().any(|f| f.kind == "bad-reference"),
            "an unresolved token in a listed file must be hard: {:?}",
            result.hard
        );
    }

    /// An `expand:` entry naming a file the item does not ship is a hard
    /// `bad-expand` finding, matching the install-time BadReference.
    /// spec: CLI-226 NS-57
    #[test]
    fn expand_entry_naming_a_missing_file_is_hard() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\nexpand: resources/missing.py\n---\n# review\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.iter().any(|f| f.kind == "bad-expand"),
            "a missing expand target must be a hard bad-expand finding: {:?}",
            result.hard
        );
    }

    /// A hardcoded install path is an advisory that names the suggested token.
    /// spec: CLI-136
    #[test]
    fn hardcoded_path_is_advisory_with_suggestion() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\nrun ~/.claude/skills/review/resources/pr.py here\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "hardcoded path is advisory, not hard"
        );
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "hardcoded-path")
            .expect("expected a hardcoded-path advisory");
        assert!(
            f.message.contains("{{self}}/resources/pr.py"),
            "advisory must suggest the token: {}",
            f.message
        );
    }

    /// A sibling tool named in prose without a token is an advisory, even with no
    /// prefix in effect.
    /// spec: CLI-137
    #[test]
    fn bare_tool_reference_is_advisory() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(&source_dir.join("tools/detect/detect"), "#!/bin/sh\n");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\nFirst run the detect helper, then review.\n",
        );
        let paths = paths_for(tmp.path());

        // No prefix: the bare-tool advisory still fires (unlike unguarded-reference).
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "must be hard-clean: {:?}",
            result.hard
        );
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "bare-tool-reference")
            .expect("expected a bare-tool-reference advisory");
        assert!(
            f.message.contains("detect"),
            "names the tool: {}",
            f.message
        );
    }

    /// A `{{tools:x}}` referent that names a real tool with no resolvable
    /// entrypoint reports the ToolNoBin cause, distinct from a plain miss.
    /// spec: TOOL-17
    #[test]
    fn bad_reference_names_tool_no_bin_cause() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        // A tool dir with no bin file and no TOOL.md: resolved_bin is None.
        write_file(&source_dir.join("tools/x/notes.txt"), "not an entrypoint\n");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n\n```\n{{tools:x}} .\n```\n",
        );
        let paths = paths_for(tmp.path());
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .hard
            .iter()
            .find(|f| f.kind == "bad-reference")
            .expect("expected a bad-reference hard finding");
        assert!(
            f.message.contains("no resolvable entrypoint"),
            "names the ToolNoBin cause: {}",
            f.message
        );

        // A plain miss keeps the historical "does not resolve to any sibling"
        // wording, so only the entrypoint case reads differently.
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n\n```\n{{tools:nope}} .\n```\n",
        );
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .hard
            .iter()
            .find(|f| f.kind == "bad-reference")
            .expect("expected a bad-reference hard finding for the miss");
        assert!(
            f.message.contains("does not resolve to any sibling"),
            "a miss keeps the historical wording: {}",
            f.message
        );
    }

    /// Build a git repo at `source_dir`, committing everything not gitignored.
    fn git_commit_all(source_dir: &Path) {
        run_git(source_dir, &["-c", "init.defaultBranch=main", "init", "-q"]);
        run_git(source_dir, &["config", "user.email", "t@t"]);
        run_git(source_dir, &["config", "user.name", "t"]);
        run_git(source_dir, &["add", "-A"]);
        run_git(source_dir, &["commit", "-qm", "initial"]);
    }

    /// A tool whose `bin`-declaring `TOOL.md` is gitignored resolves in the
    /// author's working tree but is absent from a clone: review flags it as
    /// `unshipped-tooling`, and the token itself is not a hard bad-reference
    /// (it resolves locally).
    /// spec: CLI-190
    #[test]
    fn unshipped_tooling_flags_gitignored_toolmd() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("tools/detect/detect.sh"),
            "#!/bin/sh\necho hi\n",
        );
        write_file(
            &source_dir.join("tools/detect/TOOL.md"),
            "---\ndescription: detect\nbin: detect.sh\n---\n# detect\n",
        );
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n\n```\n{{tools:detect}} .\n```\n",
        );
        // Gitignore TOOL.md so `git add -A` skips it: it stays untracked, exactly
        // the works-locally-breaks-on-clone case.
        write_file(&source_dir.join(".gitignore"), "TOOL.md\n");
        git_commit_all(&source_dir);

        let paths = paths_for(tmp.path());
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result.hard.iter().any(|f| f.kind == "bad-reference"),
            "token resolves locally, so no hard bad-reference: {:?}",
            result.hard
        );
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "unshipped-tooling")
            .expect("expected an unshipped-tooling advisory");
        assert!(
            f.message.contains("TOOL.md") && f.message.contains("detect"),
            "names the untracked file and tool: {}",
            f.message
        );
    }

    /// When the tool's files are all git-tracked, nothing ships broken and there
    /// is no unshipped-tooling finding.
    /// spec: CLI-190
    #[test]
    fn unshipped_tooling_silent_when_tracked() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("tools/detect/detect.sh"),
            "#!/bin/sh\necho hi\n",
        );
        write_file(
            &source_dir.join("tools/detect/TOOL.md"),
            "---\ndescription: detect\nbin: detect.sh\n---\n# detect\n",
        );
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n\n```\n{{tools:detect}} .\n```\n",
        );
        // No gitignore: `git add -A` tracks TOOL.md and the script.
        git_commit_all(&source_dir);

        let paths = paths_for(tmp.path());
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result
                .advisory
                .iter()
                .any(|f| f.kind == "unshipped-tooling"),
            "all files tracked, so no unshipped-tooling: {:?}",
            result.advisory
        );
    }

    /// The check is scoped to a local working-tree target: a remote/clone target
    /// (is_local = false) already contains only what ships, so it is skipped even
    /// when the working tree it was cloned from would gitignore the file.
    /// spec: CLI-190
    #[test]
    fn unshipped_tooling_skipped_for_non_local_target() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("tools/detect/detect.sh"),
            "#!/bin/sh\necho hi\n",
        );
        write_file(
            &source_dir.join("tools/detect/TOOL.md"),
            "---\ndescription: detect\nbin: detect.sh\n---\n# detect\n",
        );
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n",
        );
        write_file(&source_dir.join(".gitignore"), "TOOL.md\n");
        git_commit_all(&source_dir);

        let paths = paths_for(tmp.path());
        let result = run_checks(&paths, &source_dir, None, false, false).unwrap();
        assert!(
            !result
                .advisory
                .iter()
                .any(|f| f.kind == "unshipped-tooling"),
            "non-local target must skip the shippability check: {:?}",
            result.advisory
        );
    }

    /// A skill's bundled `{{self}}/resources/x` file that git does not track
    /// resolves in the working tree but is absent from a clone: `review` flags it
    /// as `unshipped-tooling` and names the file and the token. This is the
    /// non-tool generalization of CLI-190.
    /// spec: CLI-191
    #[test]
    fn unshipped_tooling_flags_gitignored_self_resource() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n\nRun `{{self}}/resources/pr.py` to open a PR.\n",
        );
        write_file(
            &source_dir.join("skills/review/resources/pr.py"),
            "print('pr')\n",
        );
        // Gitignore the bundled resource so `git add -A` skips it (a bare pattern
        // matches the file at any depth).
        write_file(&source_dir.join(".gitignore"), "pr.py\n");
        git_commit_all(&source_dir);

        let paths = paths_for(tmp.path());
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "unshipped-tooling")
            .expect("expected an unshipped-tooling advisory for the bundled resource");
        assert!(
            f.message.contains("pr.py") && f.message.contains("{{self}}/resources/pr.py"),
            "names the untracked file and the token: {}",
            f.message
        );

        // Silent when the resource is tracked.
        let tmp2 = TmpDir::new();
        let source_dir2 = tmp2.path().join("src");
        write_file(
            &source_dir2.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n\nRun `{{self}}/resources/pr.py`.\n",
        );
        write_file(
            &source_dir2.join("skills/review/resources/pr.py"),
            "print('pr')\n",
        );
        git_commit_all(&source_dir2);
        let paths2 = paths_for(tmp2.path());
        let result2 = run_checks(&paths2, &source_dir2, None, false, true).unwrap();
        assert!(
            !result2
                .advisory
                .iter()
                .any(|f| f.kind == "unshipped-tooling"),
            "tracked resource must not be flagged: {:?}",
            result2.advisory
        );
    }

    /// A `{{ns:name}}` reference whose only matching sibling is a tool is an
    /// advisory `ns-tool-reference`: a tool's bare name is not runnable, so it is
    /// the silent failure mode of a `{{tools:}}` written as `{{ns:}}`. A name that
    /// also matches a non-tool sibling is not flagged.
    /// spec: CLI-192
    #[test]
    fn ns_reference_to_a_tool_is_advisory() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(&source_dir.join("tools/detect/detect"), "#!/bin/sh\n");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\n# review\n\nRun {{ns:detect}} first.\n",
        );
        let paths = paths_for(tmp.path());
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "ns-tool-reference")
            .expect("expected an ns-tool-reference advisory");
        assert!(
            f.message.contains("detect") && f.message.contains("{{tools:detect}}"),
            "names the tool and the correct token: {}",
            f.message
        );

        // A name shared by a non-tool sibling is a legitimate `{{ns:}}` and is not
        // flagged: add an agent also named `detect`.
        write_file(
            &source_dir.join("agents/detect.md"),
            "---\ndescription: detect agent\n---\n# detect\n",
        );
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            !result
                .advisory
                .iter()
                .any(|f| f.kind == "ns-tool-reference"),
            "a name shared with a non-tool sibling must not be flagged: {:?}",
            result.advisory
        );
    }

    /// An authoritative `mind.toml` (declares `[[items]]`) that git does not track
    /// applies to the working tree but is absent from a clone, so `review` flags
    /// it. A tracked one, or a metadata-only one, is silent.
    /// spec: CLI-193
    #[test]
    fn unshipped_tooling_flags_gitignored_authoritative_mindtoml() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("guidelines/style.md"),
            "---\ndescription: style\n---\n# style\n",
        );
        write_file(
            &source_dir.join("mind.toml"),
            "[source]\ndescription = \"lib\"\n\n[[items]]\nkind = \"rule\"\nname = \"style\"\npath = \"guidelines/style.md\"\n",
        );
        write_file(&source_dir.join(".gitignore"), "mind.toml\n");
        git_commit_all(&source_dir);

        let paths = paths_for(tmp.path());
        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "unshipped-tooling" && f.message.contains("mind.toml"))
            .expect("expected an unshipped-tooling advisory for the untracked mind.toml");
        assert!(
            f.message.contains("inventory"),
            "explains the discovery discrepancy: {}",
            f.message
        );

        // Tracked authoritative mind.toml: silent.
        let tmp2 = TmpDir::new();
        let source_dir2 = tmp2.path().join("src");
        write_file(
            &source_dir2.join("guidelines/style.md"),
            "---\ndescription: style\n---\n# style\n",
        );
        write_file(
            &source_dir2.join("mind.toml"),
            "[source]\ndescription = \"lib\"\n\n[[items]]\nkind = \"rule\"\nname = \"style\"\npath = \"guidelines/style.md\"\n",
        );
        git_commit_all(&source_dir2);
        let paths2 = paths_for(tmp2.path());
        let result2 = run_checks(&paths2, &source_dir2, None, false, true).unwrap();
        assert!(
            !result2
                .advisory
                .iter()
                .any(|f| f.kind == "unshipped-tooling" && f.message.contains("mind.toml")),
            "tracked mind.toml must not be flagged: {:?}",
            result2.advisory
        );
    }

    /// `--fix` on a local source rewrites hardcoded paths into tokens and bare
    /// sibling names into `{{ns:}}`, reporting the changed file.
    /// spec: CLI-138
    #[test]
    fn fix_rewrites_local_source() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        let skill = source_dir.join("skills/review/SKILL.md");
        write_file(
            &skill,
            "---\ndescription: review\n---\nrun ~/.claude/skills/review/run.sh; hand off to dev\n",
        );
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\ndescription: dev\n---\n# dev\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, true, true).unwrap();
        assert!(!result.fixed.is_empty(), "a file should be reported fixed");
        let rewritten = std::fs::read_to_string(&skill).unwrap();
        assert!(
            rewritten.contains("{{self}}/run.sh"),
            "hardcoded path must become a token: {rewritten}"
        );
        assert!(
            rewritten.contains("{{ns:dev}}"),
            "bare sibling name must be templatized: {rewritten}"
        );
    }

    /// `--fix` against a non-local target refuses and changes nothing.
    /// spec: CLI-138
    #[test]
    fn fix_refuses_non_local_target() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        let skill = source_dir.join("skills/review/SKILL.md");
        let original = "---\ndescription: review\n---\nrun ~/.claude/skills/review/run.sh\n";
        write_file(&skill, original);
        let paths = paths_for(tmp.path());

        // is_local = false (a registry/remote target): --fix must refuse.
        let result = run_checks(&paths, &source_dir, None, true, false).unwrap();
        assert!(
            result.hard.iter().any(|f| f.kind == "fix-not-local"),
            "non-local --fix must produce a fix-not-local hard finding: {:?}",
            result.hard
        );
        assert!(result.fixed.is_empty(), "nothing should be reported fixed");
        assert_eq!(
            std::fs::read_to_string(&skill).unwrap(),
            original,
            "the file must be unchanged"
        );
    }

    /// A `{{ns:}}` token in a code block / span / path is an advisory
    /// misplaced-reference; one in the frontmatter `name:` field is hard.
    /// spec: CLI-139
    #[test]
    fn misplaced_ns_tokens_are_flagged() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        // `do` and `dev` are siblings, so the tokens resolve (not bad-reference);
        // they are still misplaced by context.
        write_file(
            &source_dir.join("agents/do.md"),
            "---\nname: do\n---\n# do\n",
        );
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\nname: dev\n---\n# dev\n",
        );
        write_file(
            &source_dir.join("agents/lead.md"),
            "---\nname: {{ns:lead}}\n---\nrun `{{ns:do}}` then see ~/{{ns:dev}}\n",
        );
        write_file(
            &source_dir.join("agents/lead2.md"),
            "---\nname: lead\n---\nx\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        // Frontmatter name token -> hard.
        assert!(
            result
                .hard
                .iter()
                .any(|f| f.kind == "misplaced-reference" && f.message.contains("name:")),
            "frontmatter name token must be hard: {:?}",
            result.hard
        );
        // Code-span and path tokens -> advisory.
        let adv = result
            .advisory
            .iter()
            .filter(|f| f.kind == "misplaced-reference")
            .count();
        assert!(
            adv >= 2,
            "code-span + path tokens must be advisory: {:?}",
            result.advisory
        );
    }

    /// `--fix` un-wraps misplaced `{{ns:}}` tokens back to bare words.
    /// spec: CLI-138 CLI-139
    #[test]
    fn fix_unwraps_misplaced_ns_tokens() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\nname: dev\n---\n# dev\n",
        );
        let lead = source_dir.join("agents/lead.md");
        write_file(
            &lead,
            "---\nname: {{ns:lead}}\n---\npath ~/{{ns:dev}} and `{{ns:dev}}`\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, true, true).unwrap();
        assert!(!result.fixed.is_empty());
        let fixed = std::fs::read_to_string(&lead).unwrap();
        assert!(
            fixed.contains("name: lead"),
            "frontmatter name un-wrapped: {fixed}"
        );
        assert!(
            fixed.contains("~/dev") && fixed.contains("`dev`"),
            "path/span un-wrapped: {fixed}"
        );
    }

    // --- HOOK-90: deprecated-field advisory for [source].install ---

    /// A source whose mind.toml declares [source].install yields a
    /// `deprecated-field` advisory naming the [[hooks]] equivalent.
    /// spec: HOOK-90
    #[test]
    fn deprecated_field_advisory_when_source_install_declared() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ninstall = \"make build && make install\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "deprecated-field must not be a hard finding: {:?}",
            result.hard
        );
        let dep_findings: Vec<&Finding> = result
            .advisory
            .iter()
            .filter(|f| f.kind == "deprecated-field")
            .collect();
        assert_eq!(
            dep_findings.len(),
            1,
            "expected exactly one deprecated-field advisory: {:?}",
            result.advisory
        );
        let msg = &dep_findings[0].message;
        // Must name the [[hooks]] equivalent form.
        assert!(
            msg.contains("[[hooks]]"),
            "deprecated-field advisory must name the [[hooks]] form: {msg}"
        );
        assert!(
            msg.contains("event = \"install\""),
            "deprecated-field advisory must name the event: {msg}"
        );
        assert!(
            msg.contains("make build && make install"),
            "deprecated-field advisory must echo the declared command: {msg}"
        );
    }

    /// A source with no [source].install declared yields no deprecated-field advisory.
    /// spec: HOOK-90
    #[test]
    fn no_deprecated_field_advisory_when_source_install_absent() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        // Uses [[hooks]] directly - no legacy [source].install field.
        std::fs::write(
            source_dir.join("mind.toml"),
            "[[hooks]]\nrun = \"npm install\"\nevent = \"install\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.hard.is_empty(),
            "the source reviews clean: {:?}",
            result.hard
        );
        assert!(
            result.advisory.iter().all(|f| f.kind != "deprecated-field"),
            "no [source].install => no deprecated-field advisory: {:?}",
            result.advisory
        );
    }

    /// The deprecated-field advisory is emitted ALONGSIDE the install-hook
    /// advisory (not instead of it): HOOK-90 says "in addition to disclosing
    /// the hook itself (HOOK-40)".
    /// spec: HOOK-90
    #[test]
    fn deprecated_field_and_install_hook_both_present() {
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(
            source_dir.join("mind.toml"),
            "[source]\ninstall = \"make setup\"\n",
        )
        .unwrap();
        write_file(
            &source_dir.join("agents/tool.md"),
            "---\ndescription: tool agent\n---\n# tool\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        assert!(
            result.advisory.iter().any(|f| f.kind == "install-hook"),
            "install-hook advisory must still be emitted: {:?}",
            result.advisory
        );
        assert!(
            result.advisory.iter().any(|f| f.kind == "deprecated-field"),
            "deprecated-field advisory must also be emitted: {:?}",
            result.advisory
        );
    }

    // --- CLI-146: install-hook-safe wording in hardcoded-path (OtherItem) and bare-tool-reference ---

    /// The hardcoded-path OtherItem advisory message notes that a path an
    /// install hook populates is safe / intentional.
    /// spec: CLI-146
    #[test]
    fn hardcoded_path_other_item_message_notes_install_hook_safe() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        // A sibling agent at ~/.claude/agents/dev.md is an OtherItem hardcoded
        // path for the skill (it's a sibling, not the item's own resource).
        write_file(
            &source_dir.join("agents/dev.md"),
            "---\ndescription: dev\n---\n# dev\n",
        );
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\nuse ~/.claude/agents/dev.md here\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "hardcoded-path")
            .expect("expected a hardcoded-path advisory");
        // Must mention the install-hook-safe note (CLI-146).
        assert!(
            f.message.contains("install") && f.message.contains("intentional"),
            "OtherItem hardcoded-path advisory must note install-hook-safe case: {}",
            f.message
        );
        // Must still note the literal path is fragile.
        assert!(
            f.message.contains("fragile"),
            "OtherItem advisory must still say fragile: {}",
            f.message
        );
    }

    /// The {{self}} OwnResource arm of hardcoded-path keeps its existing
    /// fragile-not-broken wording (does NOT mention install-hook-safe).
    /// spec: CLI-145 (unchanged), CLI-146 (OwnResource carve-out)
    #[test]
    fn hardcoded_path_own_resource_arm_unchanged() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\nrun ~/.claude/skills/review/resources/pr.py here\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "hardcoded-path")
            .expect("expected a hardcoded-path advisory");
        // Must contain the existing fragile-not-broken wording (CLI-145).
        assert!(
            f.message.contains("hardcodes its own resource path"),
            "OwnResource arm must keep hardcodes-its-own-resource-path wording: {}",
            f.message
        );
        assert!(
            f.message.contains("this works but assumes"),
            "OwnResource arm must keep works-but-assumes wording: {}",
            f.message
        );
        // Must still suggest the token.
        assert!(
            f.message.contains("{{self}}/resources/pr.py"),
            "OwnResource arm must suggest the token: {}",
            f.message
        );
    }

    /// The bare-tool-reference advisory message notes that a known-location
    /// install-hook path is intentional and safe.
    /// spec: CLI-146
    #[test]
    fn bare_tool_reference_message_notes_install_hook_safe() {
        let tmp = TmpDir::new();
        let source_dir = tmp.path().join("src");
        write_file(&source_dir.join("tools/detect/detect"), "#!/bin/sh\n");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\n---\nFirst run the detect helper, then review.\n",
        );
        let paths = paths_for(tmp.path());

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let f = result
            .advisory
            .iter()
            .find(|f| f.kind == "bare-tool-reference")
            .expect("expected a bare-tool-reference advisory");
        // Must name the tool.
        assert!(
            f.message.contains("detect"),
            "names the tool: {}",
            f.message
        );
        // Must note the install-hook-safe case (CLI-146).
        assert!(
            f.message.contains("install") && f.message.contains("intentional"),
            "bare-tool-reference advisory must note install-hook-safe case: {}",
            f.message
        );
    }

    /// Assert no `review-*` scratch dir survives under MIND_HOME/.tmp.
    fn assert_no_review_temp(paths: &Paths) {
        let tdir = paths.mind_home.join(".tmp");
        if !tdir.exists() {
            return;
        }
        for entry in std::fs::read_dir(&tdir).unwrap().flatten() {
            let name = entry.file_name();
            assert!(
                !name.to_string_lossy().starts_with("review-"),
                "leftover review temp dir: {:?}",
                entry.path()
            );
        }
    }

    // ---- DEP-6: `requires` validation in review ----------------------------

    #[test]
    fn unresolved_requires_entry_is_hard_finding() {
        // spec: DEP-6 CLI-131 CLI-132
        // A `requires:` entry naming a non-existent sibling is a hard
        // bad-reference finding from `review`.
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\nrequires: agent:nonexistent\n---\n# review\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let bad_refs: Vec<&Finding> = result
            .hard
            .iter()
            .filter(|f| f.kind == "bad-reference")
            .collect();
        assert!(
            !bad_refs.is_empty(),
            "unresolved requires entry must be a hard bad-reference finding: {:?}",
            result.hard
        );
        assert!(
            bad_refs.iter().any(|f| f.message.contains("nonexistent")),
            "bad-reference message must name the offending entry: {:?}",
            bad_refs
        );
    }

    #[test]
    fn source_qualified_requires_entry_is_hard_finding() {
        // spec: DEP-5 DEP-6 CLI-131
        // A source-qualified `owner/repo#name` entry in `requires` crosses
        // sources and is always a hard bad-reference finding.
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\nrequires: owner/repo#agent:test\n---\n# review\n",
        );
        // Add the agent so the only issue is the source-qualification.
        write_file(
            &source_dir.join("agents/test.md"),
            "---\ndescription: test\n---\n# test\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let bad_refs: Vec<&Finding> = result
            .hard
            .iter()
            .filter(|f| f.kind == "bad-reference")
            .collect();
        assert!(
            !bad_refs.is_empty(),
            "source-qualified requires entry must be a hard bad-reference finding: {:?}",
            result.hard
        );
    }

    #[test]
    fn valid_requires_entry_produces_no_hard_finding() {
        // spec: DEP-6
        // A `requires:` entry that resolves to an existing sibling produces no
        // bad-reference finding.
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("skills/review/SKILL.md"),
            "---\ndescription: review\nrequires: agent:test\n---\n# review\n",
        );
        write_file(
            &source_dir.join("agents/test.md"),
            "---\ndescription: test\n---\n# test\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let bad_refs: Vec<&Finding> = result
            .hard
            .iter()
            .filter(|f| f.kind == "bad-reference")
            .collect();
        assert!(
            bad_refs.is_empty(),
            "valid requires entry must not produce bad-reference: {:?}",
            bad_refs
        );
    }

    #[test]
    fn ambiguous_bare_requires_entry_is_hard_finding() {
        // spec: DEP-6
        // A bare `name` in `requires` that matches siblings of two different
        // kinds is ambiguous and must surface as a hard bad-reference.
        let tmp = TmpDir::new();
        let base = tmp.path();
        let source_dir = base.join("src");
        write_file(
            &source_dir.join("skills/root/SKILL.md"),
            "---\ndescription: root\nrequires: shared\n---\n# root\n",
        );
        // Two siblings with the same bare name "shared" under different kinds.
        write_file(
            &source_dir.join("agents/shared.md"),
            "---\ndescription: agent shared\n---\n# shared\n",
        );
        write_file(
            &source_dir.join("rules/shared.md"),
            "---\ndescription: rule shared\n---\n# shared\n",
        );
        let paths = paths_for(base);

        let result = run_checks(&paths, &source_dir, None, false, true).unwrap();
        let bad_refs: Vec<&Finding> = result
            .hard
            .iter()
            .filter(|f| f.kind == "bad-reference")
            .collect();
        assert!(
            !bad_refs.is_empty(),
            "ambiguous bare-name requires entry must be a hard bad-reference: {:?}",
            result.hard
        );
    }
}
