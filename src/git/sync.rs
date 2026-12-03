//! History deepening and syncing to a pin.

use super::*;

/// Whether the tree checked out at `dir` declares `[source] history = "full"`
/// (DSC-120). An unreadable or invalid `mind.toml` reads as not declaring it:
/// the scan that follows reports the file's error.
pub(super) fn declares_full_history(dir: &Path) -> bool {
    matches!(
        crate::discovery::mindfile::MindToml::load(dir),
        Ok(Some(t)) if t.source.history == Some(crate::discovery::mindfile::History::Full)
    )
}

/// Deepen the clone at `dir` to its complete history when its checked-out
/// `mind.toml` declares `history = "full"` and the clone is still shallow
/// (DSC-120). Once deepened, later fetches keep it complete (DSC-119).
// spec: DSC-120
pub(super) fn deepen_if_declared(url: &str, dir: &Path) -> Result<()> {
    if declares_full_history(dir) {
        deepen(url, dir)?;
    }
    Ok(())
}

/// Deepen the clone at `dir` to its complete history (`fetch --unshallow`); a
/// no-op on a clone that is already complete. Used for the source's own
/// declaration (DSC-120) and the consumer's `meld --full-history` (DSC-121).
// spec: DSC-120 DSC-121
pub fn deepen(url: &str, dir: &Path) -> Result<()> {
    if is_shallow(url, dir) {
        run(url, Some(dir), &["fetch", "--unshallow", "origin"])?;
    }
    Ok(())
}

/// Resolve an existing clone against `pin` (CLI-55):
///
/// - `DefaultBranch` — fetch origin's default branch, reset to it.
/// - `FollowBranch(b)` — fetch that branch, reset to it.
/// - `Tag(t)` — force-fetch tags so a re-pointed tag is picked up, then reset
///   to the tag.
/// - `Ref(sha)` — fetch the pinned sha only when the clone does not already
///   hold it (DSC-119), then reset to the sha.  The recorded commit stays at
///   `sha` unless the caller changes the pin.
///
/// Fetches are depth 1 while the clone is shallow and full once it is
/// complete (DSC-119); afterwards a `history = "full"` declaration in the
/// checked-out tree deepens a shallow clone (DSC-120).
pub fn sync_to_pin(url: &str, dir: &Path, pin: &Pin) -> Result<()> {
    sync_to_pin_shallow(url, dir, pin)?;
    deepen_if_declared(url, dir)
}

pub(super) fn sync_to_pin_shallow(url: &str, dir: &Path, pin: &Pin) -> Result<()> {
    reject_pin_refspec(pin)?;
    match pin {
        Pin::DefaultBranch => {
            fetch(url, dir, &["origin"])?;
            // Reset to whatever origin's HEAD points at.
            let head = run(url, Some(dir), &["rev-parse", "origin/HEAD"]).or_else(|_| {
                // Some remotes don't advertise origin/HEAD after a shallow fetch.
                run(url, Some(dir), &["rev-parse", "FETCH_HEAD"])
            })?;
            // `head` is the output of rev-parse (a full SHA), not user input.
            // `git reset --hard` does not accept `--` before the commit argument
            // (that form switches to path mode); injection safety here relies on
            // the value being a raw hex SHA from rev-parse, not user-supplied.
            run(url, Some(dir), &["reset", "--hard", &head])?;
        }
        Pin::FollowBranch(branch) => {
            // Insert `--` after `origin` so the branch name is always treated as
            // a refspec operand, never as an option (DSC-66). This is the correct
            // end-of-options form for `git fetch`. The branch is fetched by
            // its qualified name so it cannot match another namespace (DSC-122).
            let remote_ref = pin_refs(branch, true)?.remove(0);
            fetch(url, dir, &["origin", "--", &remote_ref])?;
            // FETCH_HEAD is an internal git ref, not user-supplied.
            run(url, Some(dir), &["reset", "--hard", "FETCH_HEAD"])?;
        }
        Pin::Tag(tag) => {
            // Force-fetch tags so a re-pointed tag moves the local ref.
            // The refspec `+refs/tags/{tag}:refs/tags/{tag}` already encodes the
            // tag name inside a fixed-prefix string; the `--` before the refspec
            // guards the positional argument position (DSC-66). Depth 1 while
            // the clone is shallow (DSC-119). `reject_pin_refspec` above has
            // refused a `*` (a pattern) or `:` (a second destination).
            fetch(
                url,
                dir,
                &[
                    "--force",
                    "origin",
                    "--",
                    &format!("+refs/tags/{tag}:refs/tags/{tag}"),
                ],
            )?;
            // `git reset --hard <tree-ish>`: the commit argument is positional
            // and NOT preceded by `--` because that form means "paths follow",
            // not "end of options". Injection safety is from `validate_ref_value`
            // at parse time (DSC-66), which rejects any value starting with `-`.
            // spec: DSC-122 -- the qualified name, so git's name lookup cannot
            // pick another ref spelled the same.
            run(
                url,
                Some(dir),
                &["reset", "--hard", &format!("refs/tags/{tag}^{{commit}}")],
            )?;
        }
        Pin::Ref(sha) => {
            // spec: DSC-119 -- a sha is immutable, so a clone that already
            // holds it needs no fetch; otherwise fetch just that commit.
            let target = ensure_commit(url, dir, sha)?;
            // Same as Tag: no `--` before the commit; injection safety comes
            // from `validate_ref_value` at parse time (DSC-66).
            run(url, Some(dir), &["reset", "--hard", &target])?;
        }
        Pin::Version(v) => {
            // The caller has already resolved the range and decided whether a
            // moved tag may be followed (VER-44); this only moves to the tag.
            let tag = resolved_tag(url, v)?;
            fetch(
                url,
                dir,
                &[
                    "--force",
                    "origin",
                    "--",
                    &format!("+refs/tags/{tag}:refs/tags/{tag}"),
                ],
            )?;
            // spec: DSC-122
            run(
                url,
                Some(dir),
                &["reset", "--hard", &format!("refs/tags/{tag}^{{commit}}")],
            )?;
        }
    }
    Ok(())
}
