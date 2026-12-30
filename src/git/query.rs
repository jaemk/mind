//! Remote queries and local repo helpers.

use std::path::PathBuf;

use super::*;

/// List the remote's tags as `(tag, commit)` pairs (VER-40). The shallow
/// clones `mind` makes carry no tag list, so this asks the remote directly. An
/// annotated tag is reported at the commit it peels to (`<tag>^{}`).
// spec: VER-40
pub fn ls_remote_tags(url: &str) -> Result<Vec<(String, String)>> {
    let out = run(url, None, &["ls-remote", "--tags", "--", url])?;
    let mut tags: Vec<(String, String)> = Vec::new();
    for line in out.lines() {
        let Some((sha, name)) = line.split_once('\t') else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/tags/") else {
            continue;
        };
        match name.strip_suffix("^{}") {
            // The peeled line follows its tag object's line; it wins.
            Some(tag) => match tags.iter_mut().find(|(t, _)| t == tag) {
                Some(entry) => entry.1 = sha.to_string(),
                None => tags.push((tag.to_string(), sha.to_string())),
            },
            None => tags.push((name.to_string(), sha.to_string())),
        }
    }
    Ok(tags)
}

/// The pin a bare ref name means on the remote: its branch when it has one,
/// else its tag.
// spec: LNK-3
pub fn branch_or_tag(url: &str, name: &str) -> Result<Pin> {
    validate_ref_value(name)?;
    let branch = format!("refs/heads/{name}");
    let tag = format!("refs/tags/{name}");
    let out = run(url, None, &["ls-remote", "--", url, &branch, &tag])?;
    // A pattern also matches the tail of a longer ref, so compare whole names.
    let has = |want: &str| {
        out.lines()
            .filter_map(|l| l.split_once('\t'))
            .any(|(_, r)| r == want)
    };
    if has(&branch) {
        Ok(Pin::FollowBranch(name.to_string()))
    } else if has(&tag) {
        Ok(Pin::Tag(name.to_string()))
    } else {
        Err(no_such_ref(name, "branch or tag"))
    }
}

/// The branch checked out at `dir`, or `None` on a detached HEAD.
pub fn current_branch(url: &str, dir: &Path) -> Option<String> {
    run(url, Some(dir), &["symbolic-ref", "--short", "-q", "HEAD"]).ok()
}

/// The text of `mind.toml` at the remote default branch's tip, fetched into
/// the clone at `dir` without moving its checkout (VER-3). `None` when the tip
/// has no `mind.toml`. Size-capped like every other metadata read (DSC-91).
// spec: VER-3
pub fn default_branch_mind_toml(url: &str, dir: &Path) -> Result<Option<String>> {
    fetch(url, dir, &["origin", "HEAD"])?;
    let Ok(size) = run(url, Some(dir), &["cat-file", "-s", "FETCH_HEAD:mind.toml"]) else {
        return Ok(None);
    };
    let limit = crate::limits::metadata_size_limit();
    if size.parse::<u64>().map_or(true, |n| n > limit) {
        return Err(MindError::MetadataTooLarge {
            path: Path::new(url).join("mind.toml"),
            limit,
        });
    }
    run(
        url,
        Some(dir),
        &["cat-file", "blob", "FETCH_HEAD:mind.toml"],
    )
    .map(Some)
}

/// The message of release tag `tag`, fetched into the clone at `dir` without
/// moving its checkout (VER-64). `None` for a lightweight tag. The signature
/// block of a signed tag is left out, and the message is size-capped like
/// other metadata reads (DSC-91). The caller sanitizes it before printing.
// spec: VER-64
pub fn tag_annotation(url: &str, dir: &Path, tag: &str) -> Result<Option<String>> {
    validate_ref_value(tag)?;
    let tag_ref = format!("refs/tags/{tag}");
    fetch(
        url,
        dir,
        &["--force", "origin", "--", &format!("+{tag_ref}:{tag_ref}")],
    )?;
    if run(url, Some(dir), &["cat-file", "-t", &tag_ref])? != "tag" {
        return Ok(None);
    }
    let limit = crate::limits::metadata_size_limit();
    let size = run(url, Some(dir), &["cat-file", "-s", &tag_ref])?;
    if size.parse::<u64>().map_or(true, |n| n > limit) {
        return Err(MindError::MetadataTooLarge {
            path: Path::new(url).join(&tag_ref),
            limit,
        });
    }
    let text = run(
        url,
        Some(dir),
        &[
            "for-each-ref",
            "--format=%(contents:subject)%0a%0a%(contents:body)",
            &tag_ref,
        ],
    )?;
    Ok((!text.is_empty()).then_some(text))
}

/// The text of `mind.toml` at release tag `tag` (VER-41), or `None` when that
/// release has none. A clone (`fetch`) gets the tag from origin first, without
/// moving its checkout; a local working tree already holds it and is left
/// untouched. Size-capped like other metadata reads (DSC-91).
// spec: VER-41
pub fn tag_mind_toml(url: &str, dir: &Path, tag: &str, fetch: bool) -> Result<Option<String>> {
    validate_ref_value(tag)?;
    let tag_ref = format!("refs/tags/{tag}");
    if fetch {
        self::fetch(
            url,
            dir,
            &["--force", "origin", "--", &format!("+{tag_ref}:{tag_ref}")],
        )?;
    }
    let spec = format!("{tag_ref}:mind.toml");
    let Ok(size) = run(url, Some(dir), &["cat-file", "-s", &spec]) else {
        return Ok(None);
    };
    let limit = crate::limits::metadata_size_limit();
    if size.parse::<u64>().map_or(true, |n| n > limit) {
        return Err(MindError::MetadataTooLarge {
            path: Path::new(url).join(&spec),
            limit,
        });
    }
    run(url, Some(dir), &["cat-file", "blob", &spec]).map(Some)
}

/// Resolve the current HEAD commit sha of a clone.
pub fn head_commit(url: &str, dir: &Path) -> Result<String> {
    run(url, Some(dir), &["rev-parse", "HEAD"])
}

/// Put a clone back on `sha`, a commit it was on before a move. The object is
/// already local, so nothing is fetched, and a tag moved upstream since cannot
/// redirect it.
pub fn reset_to_commit(url: &str, dir: &Path, sha: &str) -> Result<()> {
    // `reset --hard` takes no `--` before a commit; the value comes from the
    // registry, so reject anything shaped like an option (DSC-66).
    validate_ref_value(sha)?;
    run(url, Some(dir), &["reset", "--hard", sha]).map(|_| ())
}

/// Initialize a new git repository at `dir`, creating the directory if absent.
pub fn git_init(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).map_err(|e| crate::error::MindError::io(dir, e))?;
    run(&dir.to_string_lossy(), Some(dir), &["init", "-q"])?;
    // Set minimal identity so commits work without a global git config.
    run(
        &dir.to_string_lossy(),
        Some(dir),
        &["config", "user.email", "mind@local"],
    )?;
    run(
        &dir.to_string_lossy(),
        Some(dir),
        &["config", "user.name", "mind"],
    )?;
    Ok(())
}

/// Return `true` when `dir` is inside a git repository (i.e. `git rev-parse
/// --git-dir` succeeds). Used to validate absorb destinations (ABS-5).
pub fn is_repo(dir: &Path) -> bool {
    run(
        &dir.to_string_lossy(),
        Some(dir),
        &["rev-parse", "--git-dir"],
    )
    .is_ok()
}

/// Whether `dir` holds a clone git can use: a `.git` directory with what git
/// needs to take it for a repository. Read from the layout, so no `git` runs.
// spec: CLI-293
pub fn has_clone(dir: &Path) -> bool {
    let git = dir.join(".git");
    git.join("HEAD").is_file() && git.join("objects").is_dir() && git.join("refs").is_dir()
}

/// Whether `dir` is itself a bare repository: git's own files with no working
/// tree around them. Read from the layout, so no `git` runs.
// spec: CLI-285
pub fn is_bare_repo(dir: &Path) -> bool {
    !dir.join(".git").exists()
        && dir.join("HEAD").is_file()
        && dir.join("objects").is_dir()
        && dir.join("refs").is_dir()
}

/// Refuse a local `dir` that a pin cannot clone: one outside any repository, or
/// a subdirectory of one. Any other git failure is returned as it is.
// spec: CLI-274
pub fn require_repo_root(dir: &Path) -> Result<()> {
    let refused = || MindError::NotARepoRoot {
        path: crate::sanitize::display_path(dir),
    };
    match run(
        &dir.to_string_lossy(),
        Some(dir),
        &["rev-parse", "--show-prefix"],
    ) {
        Ok(prefix) if prefix.is_empty() => Ok(()),
        Ok(_) => Err(refused()),
        Err(MindError::Git { stderr, .. }) if stderr.contains("not a git repository") => {
            Err(refused())
        }
        Err(e) => Err(e),
    }
}

/// Whether git tracks `file` in the repo at `repo`, i.e. whether the file would
/// appear in a fresh clone. Used by `review` to catch tooling that resolves in
/// the author's working tree but is gitignored/unadded and so ships broken
/// (CLI-190). Returns `true` (treat as shippable, do not flag) when `repo` is not
/// a git repository, git is unavailable, or the paths cannot be resolved, so the
/// check only ever fires on a real, assessable repo.
pub fn is_tracked(repo: &Path, file: &Path) -> bool {
    if !is_repo(repo) {
        return true;
    }
    // Resolve both to absolute and take the repo-relative path as the pathspec,
    // so a relative `repo`/`file` (e.g. `mind review ./src`) is not misread
    // relative to git's own working directory. `file` must exist on disk (callers
    // only ask about present files), so canonicalize succeeds.
    let (Ok(repo_abs), Ok(file_abs)) = (repo.canonicalize(), file.canonicalize()) else {
        return true;
    };
    let Ok(rel) = file_abs.strip_prefix(&repo_abs) else {
        return true;
    };
    // `ls-files --error-unmatch` exits 0 iff the path is tracked.
    run(
        &repo_abs.to_string_lossy(),
        Some(&repo_abs),
        &["ls-files", "--error-unmatch", "--", &rel.to_string_lossy()],
    )
    .is_ok()
}

/// The directories of the working tree at `repo` that git holds only a link to:
/// submodules, and nested repositories added as if they were files. Their
/// content is not in a clone. Empty when `repo` is not a git repository.
// spec: CLI-316
pub fn gitlinks(repo: &Path) -> Vec<PathBuf> {
    let listed = run(
        &repo.to_string_lossy(),
        Some(repo),
        &["ls-files", "--stage", "-z"],
    )
    .unwrap_or_default();
    // Each entry is `<mode> <object> <stage>\t<path>`.
    listed
        .split('\0')
        .filter_map(|entry| entry.strip_prefix("160000 ")?.split_once('\t'))
        .map(|(_, path)| repo.join(path))
        .collect()
}

/// Stage and commit only `path` (relative to `dir`) with `message`, leaving any
/// other staged or unstaged change in the repo as it was (ABS-13). Returns
/// whether there was anything to commit.
pub fn commit_path(dir: &Path, path: &Path, message: &str) -> Result<bool> {
    let rel = path.to_string_lossy();
    let label = dir.to_string_lossy();
    run(&label, Some(dir), &["add", "-A", "--", &rel])?;
    if run(&label, Some(dir), &["status", "--porcelain", "--", &rel])?.is_empty() {
        return Ok(false);
    }
    // With a pathspec, `git commit` records only those paths (`--only`), so
    // whatever else the user had staged stays staged and uncommitted.
    let committed = run(
        &label,
        Some(dir),
        &["commit", "-m", message, "--only", "--", &rel],
    );
    if let Err(e) = committed {
        // The files are about to be put back as they were.
        let _ = run(&label, Some(dir), &["reset", "-q", "--", &rel]);
        return Err(e);
    }
    Ok(true)
}
