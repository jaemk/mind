//! Cloning and fetching at a pin.

use super::*;

/// Clone `url` into `dest` at the point specified by `pin` (CLI-18), shallow
/// (DSC-118), then deepen it when the checked-out `mind.toml` declares
/// `[source] history = "full"` (DSC-120). For a clone that persists as a
/// melded source; a throwaway clone uses [`clone_shallow_at`].
pub fn clone_at(url: &str, dest: &Path, pin: &Pin) -> Result<()> {
    clone_shallow_at(url, dest, pin)?;
    deepen_if_declared(url, dest)
}

/// Clone `url` into `dest` at `pin` at depth 1 (DSC-118), ignoring any
/// `[source] history` declaration. For throwaway clones (`review`, the TUI
/// preview) that only read the checked-out tree.
///
/// - `DefaultBranch` — shallow clone of the remote default branch.
/// - `FollowBranch(b)` — shallow clone with `--branch <b>`.
/// - `Tag(t)` — shallow clone with `--branch <t>` (git accepts tag names here).
/// - `Ref(sha)` — shallow clone of the default branch, then a depth-1 fetch of
///   the commit itself (falling back to the full history when the remote
///   refuses a fetch by sha), then check it out.
pub fn clone_shallow_at(url: &str, dest: &Path, pin: &Pin) -> Result<()> {
    reject_pin_refspec(pin)?;
    let dest_str = dest.to_string_lossy().into_owned();
    match pin {
        Pin::DefaultBranch => {
            clone_default(url, dest)?;
            // spec: CLI-285
            if !has_commits(url, dest) {
                let _ = crate::paths::remove_tree(dest);
                return Err(MindError::NoCommits {
                    url: url.to_string(),
                });
            }
        }
        Pin::FollowBranch(branch) => {
            // --branch consumes its next argument as a value, not a positional,
            // so it is already safe.  Validate anyway (DSC-66) so a bad value
            // is caught at parse time before reaching any subprocess.
            // `--` before the URL guards the URL positional (DSC-66).
            // spec: DSC-122 -- `--branch` takes a short name, so a value
            // spelled `refs/heads/<name>` is passed as `<name>`.
            let remote_ref = pin_refs(branch, true)?.remove(0);
            let short = remote_ref
                .strip_prefix("refs/heads/")
                .unwrap_or(&remote_ref);
            run(
                url,
                None,
                &[
                    "clone", "--depth", "1", "--branch", short, "--", url, &dest_str,
                ],
            )
            .map_err(|e| missing_ref(e, branch, "branch"))?;
            // `--branch` also takes a tag, which a sync would then not find
            // under `refs/heads/` (DSC-122).
            let tracked = format!("refs/remotes/origin/{short}");
            if run(url, Some(dest), &["rev-parse", "--verify", "-q", &tracked]).is_err() {
                return Err(no_such_ref(branch, "branch"));
            }
        }
        Pin::Tag(tag) => {
            // git clone accepts a tag name as the --branch argument (value, not
            // positional).  Validate (DSC-66) for the same reason as above.
            // `--` before the URL guards the URL positional (DSC-66).
            run(
                url,
                None,
                &[
                    "clone", "--depth", "1", "--branch", tag, "--", url, &dest_str,
                ],
            )
            .map_err(|e| missing_ref(e, tag, "tag"))?;
            settle_on_tag(url, dest, tag)?;
        }
        Pin::Ref(sha) => {
            // spec: DSC-118 -- clone the default branch's tip at depth 1, then
            // fetch the pinned commit by itself (`ensure_commit`), rather than
            // the whole history.
            //
            // `git checkout <commit>` does not accept `--` before the commit
            // argument (that form means "path operands follow"). Injection
            // safety is provided by `validate_ref_value` at parse time (DSC-66),
            // which rejects any value starting with `-` before it reaches here.
            // `--` before the URL guards the URL positional (DSC-66).
            run(url, None, &["clone", "--depth", "1", "--", url, &dest_str])?;
            let target = ensure_commit(url, dest, sha)?;
            run(url, Some(dest), &["checkout", &target])?;
        }
        Pin::Version(v) => {
            // The caller resolves the range to a release tag first (VER-40);
            // the checkout is then a tag clone.
            let tag = resolved_tag(url, v)?;
            run(
                url,
                None,
                &[
                    "clone", "--depth", "1", "--branch", tag, "--", url, &dest_str,
                ],
            )?;
            settle_on_tag(url, dest, tag)?;
        }
    }
    Ok(())
}

/// Make sure a fresh `clone --branch <tag>` at `dir` sits on the tag (CLI-18,
/// DSC-122). `--branch` prefers a branch of the same name, so when the remote
/// has both, the clone holds the branch: fetch the tag by its qualified name
/// and detach onto its commit. The usual case, where the clone already sits on
/// the tag, fetches nothing.
// spec: DSC-122
pub(super) fn settle_on_tag(url: &str, dir: &Path, tag: &str) -> Result<()> {
    let object = format!("refs/tags/{tag}^{{commit}}");
    let head = run(url, Some(dir), &["rev-parse", "HEAD"])?;
    if run(url, Some(dir), &["rev-parse", "--verify", "-q", &object]).is_ok_and(|s| s == head) {
        return Ok(());
    }
    fetch_tag(url, dir, tag)?;
    let sha = run(url, Some(dir), &["rev-parse", "--verify", &object])?;
    run(url, Some(dir), &["checkout", "-q", "--detach", &sha]).map(|_| ())
}

/// Force-fetch one tag, so a re-pointed one moves the local ref. The refspec
/// holds the tag inside a fixed prefix, and the `--` before it guards the
/// positional argument (DSC-66).
pub(super) fn fetch_tag(url: &str, dir: &Path, tag: &str) -> Result<()> {
    let refspec = format!("+refs/tags/{tag}:refs/tags/{tag}");
    fetch(url, dir, &["--force", "origin", "--", &refspec])
        .map(|_| ())
        .map_err(|e| missing_ref(e, tag, "tag"))
}

/// The error for a pin whose `what` (`branch`, `tag`) the remote does not have
/// (CLI-18).
// spec: CLI-18
pub(super) fn no_such_ref(name: &str, what: &str) -> MindError {
    MindError::InvalidRef {
        value: name.to_string(),
        reason: format!("the remote has no {what} with this name"),
    }
}

/// `err` as [`no_such_ref`] when git failed because the remote lacks the ref
/// (`clone --branch` and `fetch` word it differently), else `err` unchanged.
/// Git's messages are requested in English (CLI-272).
pub(super) fn missing_ref(err: MindError, name: &str, what: &str) -> MindError {
    match &err {
        MindError::Git { stderr, .. }
            if stderr.contains("not found in upstream")
                || stderr.contains("couldn't find remote ref") =>
        {
            no_such_ref(name, what)
        }
        _ => err,
    }
}

/// The release tag a version pin resolved to. Unresolved is a caller bug, but
/// it surfaces as an error rather than a panic.
///
/// The tag name came from the remote's own ref list (or a saved registry), so it
/// gets the checks a typed pin gets (DSC-66, DSC-122) before it is formatted
/// into a refspec: no leading `-`, no control or whitespace character, no `:`
/// or `*`.
// spec: DSC-66 DSC-122
pub(super) fn resolved_tag<'a>(url: &str, v: &'a crate::source::VersionPin) -> Result<&'a str> {
    let tag = v
        .tag
        .as_deref()
        .ok_or_else(|| MindError::NoMatchingRelease {
            source_name: url.to_string(),
            range: v.range.clone(),
            highest: v.highest.clone(),
        })?;
    validate_ref_value(tag)?;
    reject_refspec_syntax(tag)?;
    Ok(tag)
}

/// [`clone`], leaving in place the clone of a remote with no commits on its
/// default branch. Returns whether there are any.
// spec: CLI-285
pub fn clone_tip(url: &str, dest: &Path) -> Result<bool> {
    clone_default(url, dest)?;
    if !has_commits(url, dest) {
        return Ok(false);
    }
    deepen_if_declared(url, dest)?;
    Ok(true)
}

fn clone_default(url: &str, dest: &Path) -> Result<()> {
    // spec: DSC-66 - insert `--` before the URL so a URL beginning
    // with `-` is not parsed as a git option.
    let dest = dest.to_string_lossy();
    run(url, None, &["clone", "--depth", "1", "--", url, &dest]).map(|_| ())
}

/// Whether `HEAD` names a commit: git clones an empty repository with a warning.
fn has_commits(url: &str, dir: &Path) -> bool {
    run(url, Some(dir), &["rev-parse", "--verify", "-q", "HEAD"]).is_ok()
}

/// Clone `url` into `dest` at the default branch, the same as `clone_at` with
/// `Pin::DefaultBranch` (so a `history = "full"` declaration is honored).
pub fn clone(url: &str, dest: &Path) -> Result<()> {
    clone_at(url, dest, &Pin::DefaultBranch)
}

/// Whether the clone at `dir` is shallow (`rev-parse
/// --is-shallow-repository`). A failed check reads as shallow, which keeps
/// the fetch at depth 1 (the default) rather than pulling the full history.
pub(super) fn is_shallow(url: &str, dir: &Path) -> bool {
    run(url, Some(dir), &["rev-parse", "--is-shallow-repository"]).map_or(true, |s| s != "false")
}

/// The depth arguments for a fetch into the clone at `dir` (DSC-119):
/// `--depth 1` while the clone is shallow, none once it holds the complete
/// history, so a fetch never truncates history the clone already has.
// spec: DSC-119
pub(super) fn fetch_depth(url: &str, dir: &Path) -> &'static [&'static str] {
    if is_shallow(url, dir) {
        &["--depth", "1"]
    } else {
        &[]
    }
}

/// `git fetch <depth> <rest>` in `dir`, with the depth from [`fetch_depth`].
pub(super) fn fetch(url: &str, dir: &Path, rest: &[&str]) -> Result<String> {
    let mut args: Vec<&str> = vec!["fetch"];
    args.extend_from_slice(fetch_depth(url, dir));
    args.extend_from_slice(rest);
    run(url, Some(dir), &args)
}

/// Make sure the commit `rev` names is in the clone at `dir` (DSC-118,
/// DSC-119), returning the revision to check out. `rev` is usually a sha, but
/// a `--pin <ref>` freeze (CLI-200) resolves a branch or tag name through the
/// same path. A commit already present is not fetched (a sha is immutable).
/// Otherwise it is fetched by itself; a remote that refuses that fetch gets a
/// full-history fetch of every branch and tag instead ([`fetch_all_history`]).
///
/// A name is fetched only as `refs/tags/<name>` or `refs/heads/<name>`
/// ([`pin_refs`]), never through git's own name lookup, and a hex prefix
/// resolves only to a commit, never to a ref spelled the same (DSC-122). The
/// result is always a full sha.
// spec: DSC-118 DSC-119 DSC-122
pub(super) fn ensure_commit(url: &str, dir: &Path, rev: &str) -> Result<String> {
    if is_sha_prefix(rev) {
        if let Some(sha) = commit_with_prefix(url, dir, rev)? {
            return Ok(sha);
        }
        fetch_all_history(url, dir)?;
        return commit_with_prefix(url, dir, rev)?.ok_or_else(|| MindError::InvalidRef {
            value: rev.to_string(),
            reason: format!(
                "no commit on the remote's branches or tags starts with it (to pin a \
                 branch or tag with this name, use refs/heads/{rev} or refs/tags/{rev})"
            ),
        });
    }
    let object = format!("{rev}^{{commit}}");
    if is_full_sha(rev) {
        if run(url, Some(dir), &["cat-file", "-e", &object]).is_err() {
            if fetch(url, dir, &["origin", "--", rev]).is_err() {
                fetch_all_history(url, dir)?;
            }
            run(url, Some(dir), &["cat-file", "-e", &object]).map_err(|_| {
                MindError::InvalidRef {
                    value: rev.to_string(),
                    reason: "no branch or tag on the remote reaches this commit".to_string(),
                }
            })?;
        }
        return Ok(rev.to_string());
    }
    let refs = pin_refs(rev, false)?;
    if run(url, Some(dir), &["cat-file", "-e", &object]).is_ok() {
        return run(url, Some(dir), &["rev-parse", "--verify", &object]);
    }
    for remote_ref in &refs {
        if fetch(url, dir, &["origin", "--", remote_ref]).is_ok() {
            return run(url, Some(dir), &["rev-parse", "FETCH_HEAD^{commit}"]);
        }
    }
    // Not a plain branch or tag (e.g. `main~1`): resolve it against the
    // remote's branches and tags, the only refs the fallback fetches.
    fetch_all_history(url, dir)?;
    run(url, Some(dir), &["rev-parse", "--verify", &object])
        .map_err(|_| no_such_ref(rev, "branch or tag"))
}

/// Fetch the complete history of every branch and tag into the clone at `dir`
/// (`--unshallow` when shallow). The explicit refspecs matter: a depth-1 clone
/// is single-branch, so a plain `fetch origin` would miss a commit that only
/// another branch or a tag reaches.
pub(super) fn fetch_all_history(url: &str, dir: &Path) -> Result<()> {
    let mut args: Vec<&str> = vec!["fetch"];
    if is_shallow(url, dir) {
        args.push("--unshallow");
    }
    args.extend_from_slice(&[
        "origin",
        "--",
        "+refs/heads/*:refs/remotes/origin/*",
        "+refs/tags/*:refs/tags/*",
    ]);
    run(url, Some(dir), &args).map(|_| ())
}

/// Whether `rev` is a full commit sha (40 hex digits, or 64 for SHA-256).
pub(super) fn is_full_sha(rev: &str) -> bool {
    matches!(rev.len(), 40 | 64) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `rev` is an abbreviated commit sha: 4 (git's minimum) to 39 hex
/// digits (DSC-122).
pub(super) fn is_sha_prefix(rev: &str) -> bool {
    (4..40).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The one commit in the clone at `dir` whose sha starts with `prefix`,
/// looked up among objects only (`rev-parse --disambiguate`), so a ref named
/// like the prefix never stands in for it (DSC-122). `None` when no commit
/// matches; an error when more than one does.
pub(super) fn commit_with_prefix(url: &str, dir: &Path, prefix: &str) -> Result<Option<String>> {
    let arg = format!("--disambiguate={prefix}");
    let objects = run(url, Some(dir), &["rev-parse", &arg]).unwrap_or_default();
    let commits: Vec<&str> = objects
        .lines()
        .filter(|o| run(url, Some(dir), &["cat-file", "-t", o]).is_ok_and(|t| t == "commit"))
        .collect();
    match commits.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some((*one).to_string())),
        _ => Err(MindError::InvalidRef {
            value: prefix.to_string(),
            reason: "more than one commit starts with it; pin the full sha".to_string(),
        }),
    }
}

/// The remote refs a pin's name may be fetched as (DSC-122): a branch
/// (`refs/heads/<name>`) or a tag (`refs/tags/<name>`), never another
/// namespace such as GitHub's `refs/pull/<n>/head`. A `ref` pin tries the tag
/// first, the order git's own lookup uses; a `follow-branch` pin asks only for
/// the branch. A value already spelled `refs/heads/...` or `refs/tags/...` is
/// used as given. Any other `refs/...` value, or one holding refspec syntax
/// (`:`, `*`), is an `InvalidRef` error.
// spec: DSC-122
pub(super) fn pin_refs(name: &str, branch_only: bool) -> Result<Vec<String>> {
    let invalid = |reason: &str| MindError::InvalidRef {
        value: name.to_string(),
        reason: reason.to_string(),
    };
    reject_refspec_syntax(name)?;
    if branch_only && name.starts_with("refs/tags/") {
        return Err(invalid("a follow-branch pin names a branch, not a tag"));
    }
    if name.starts_with("refs/heads/") || name.starts_with("refs/tags/") {
        return Ok(vec![name.to_string()]);
    }
    if name.starts_with("refs/") {
        return Err(invalid(
            "a pin may name only refs/heads/<branch> or refs/tags/<tag>",
        ));
    }
    Ok(if branch_only {
        vec![format!("refs/heads/{name}")]
    } else {
        vec![format!("refs/tags/{name}"), format!("refs/heads/{name}")]
    })
}

/// [`reject_refspec_syntax`] for the value of a branch, tag, or `ref` pin, run
/// before a clone or sync touches the remote, so a refused value leaves no
/// partial clone behind.
pub(super) fn reject_pin_refspec(pin: &Pin) -> Result<()> {
    match pin {
        Pin::FollowBranch(name) | Pin::Tag(name) | Pin::Ref(name) => reject_refspec_syntax(name),
        Pin::DefaultBranch | Pin::Version(_) => Ok(()),
    }
}

/// Refuse a pin value holding refspec syntax (DSC-122): `:` would turn a
/// fetch into `src:dst` and `*` into a pattern.
// spec: DSC-122
pub(super) fn reject_refspec_syntax(name: &str) -> Result<()> {
    if name.contains([':', '*']) {
        return Err(MindError::InvalidRef {
            value: name.to_string(),
            reason: "a pin names a branch, tag, or commit; ':' and '*' are refspec syntax"
                .to_string(),
        });
    }
    Ok(())
}
