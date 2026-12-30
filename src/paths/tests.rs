#![cfg(test)]

use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A fresh config names the paths' own Claude root, so paths rooted in a temp
/// dir never link into the real `~/.claude`.
#[test]
fn a_fresh_config_names_the_lobe_of_its_own_paths() {
    // spec: STO-15
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-fresh-config-{}-{n}", std::process::id()));
    let paths = Paths::new(base.join("mind"), base.join("claude"));
    paths.ensure_layout().unwrap();
    let lobes = paths.settings().config().unwrap().lobes;
    let named: Vec<&str> = lobes.iter().map(|l| l.path()).collect();
    assert_eq!(named, [base.join("claude").to_str().unwrap()]);
    let _ = std::fs::remove_dir_all(&base);

    let home = dirs::home_dir().expect("home dir");
    let real = Paths::new(home.join(".mind"), home.join(".claude"));
    assert_eq!(real.default_lobe(), "~/.claude");
}

/// A pending `--lobe` applies to the source it names only, and ends with
/// its scope, restoring an outer one.
#[test]
fn pending_lobe_is_scoped_to_its_source() {
    // spec: LOBE-7
    let paths = Paths::new(PathBuf::from("/mind"), PathBuf::from("/claude"));
    let src = "test/pending/lobe-scope";
    assert_eq!(paths.consumer_lobe_decl(src), None);
    {
        let _outer = PendingLobeScope::set(src, "outer");
        {
            let _inner = PendingLobeScope::set(src, "inner");
            assert_eq!(paths.consumer_lobe_decl(src).as_deref(), Some("inner"));
            assert_eq!(paths.consumer_lobe_decl("test/pending/other"), None);
        }
        assert_eq!(paths.consumer_lobe_decl(src).as_deref(), Some("outer"));
    }
    assert_eq!(paths.consumer_lobe_decl(src), None);
}

/// The source index belongs to the paths it was recorded on (and their
/// clones), not to the process: a second set of paths starts empty.
#[test]
fn the_source_index_is_shared_by_clones_only() {
    let paths = Paths::new(PathBuf::from("/mind"), PathBuf::from("/claude"));
    paths.set_source_home("a", Some(Path::new("/extra")));
    paths.set_consumer_lobe("a", Some("/lobe"));
    let clone = paths.clone();
    assert_eq!(clone.source_home("a"), Some(PathBuf::from("/extra")));
    assert_eq!(clone.consumer_lobe_decl("a").as_deref(), Some("/lobe"));
    let other = Paths::new(PathBuf::from("/mind"), PathBuf::from("/claude"));
    assert_eq!(other.source_home("a"), None);
    assert_eq!(other.consumer_lobe_decl("a"), None);
    clone.clear_consumer_lobes();
    assert_eq!(paths.consumer_lobe_decl("a"), None);
}

/// A command links like an agent or rule (one `.md` under the kind
/// directory), under its EFFECTIVE name, so a prefixed command reads as
/// `/<prefix>:<name>` at the harness prompt.
#[test]
fn command_links_under_commands_with_its_effective_name() {
    // spec: CMD-5 CMD-6
    let paths = Paths::new(PathBuf::from("/mind"), PathBuf::from("/claude"));
    assert_eq!(
        paths
            .default_link_rel(ItemKind::Command, "review")
            .as_deref(),
        Some("commands/review.md")
    );
    assert_eq!(
        paths
            .default_link_rel(ItemKind::Command, "jk:review")
            .as_deref(),
        Some("commands/jk:review.md")
    );
    assert_eq!(
        paths.store_rel(ItemKind::Command, "jk:review"),
        "store/command/jk:review"
    );
}

/// A workflow links the same way but with the harness's `.js` extension,
/// which it compares case-sensitively (WF-3).
#[test]
fn workflow_links_under_workflows_with_a_js_extension() {
    // spec: WF-10 WF-22
    let paths = Paths::new(PathBuf::from("/mind"), PathBuf::from("/claude"));
    assert_eq!(
        paths
            .default_link_rel(ItemKind::Workflow, "review-changes")
            .as_deref(),
        Some("workflows/review-changes.js")
    );
    assert_eq!(
        paths
            .default_link_rel(ItemKind::Workflow, "jk:review-changes")
            .as_deref(),
        Some("workflows/jk:review-changes.js")
    );
    // The store copy is the bare effective name, no extension, as for every
    // other single-file kind.
    assert_eq!(
        paths.store_rel(ItemKind::Workflow, "jk:review-changes"),
        "store/workflow/jk:review-changes"
    );
}

#[test]
fn absolute_home_resolves_relative_paths() {
    // spec: STO-16
    let abs = absolute_home("rellobe").unwrap();
    assert!(
        abs.is_absolute(),
        "relative lobe should become absolute: {abs:?}"
    );
    assert!(abs.ends_with("rellobe"));
    // An already-absolute path is unchanged.
    assert_eq!(
        absolute_home("/tmp/lobe").unwrap(),
        PathBuf::from("/tmp/lobe")
    );
}

#[cfg(unix)]
#[test]
fn canonicalize_existing_resolves_a_symlinked_ancestor_with_a_missing_tail() {
    // spec: HARN-21
    // A registered project lobe dir often does not exist yet, and its parent
    // may be reached through a symlink (as on macOS, where the temp dir sits
    // under /var -> /private/var). canonicalize_existing must resolve the
    // existing ancestor and keep the not-yet-created tail, so the containment
    // check in detect_local_lobe compares like-for-like.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("mind-canon-{}-{n}", std::process::id()));
    let real = root.join("real");
    std::fs::create_dir_all(&real).unwrap();
    let link = root.join("link");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&real, &link).unwrap();

    // A path through the symlink whose final component does not exist.
    let resolved = canonicalize_existing(&link.join("locallobe"));
    let expected = real.canonicalize().unwrap().join("locallobe");
    assert_eq!(
        resolved, expected,
        "the symlinked ancestor should resolve and the missing tail be kept"
    );

    std::fs::remove_dir_all(&root).ok();
}

#[cfg(unix)]
#[test]
fn mkdir_p_names_a_dangling_symlink_instead_of_reporting_file_exists() {
    // spec: HARN-22 -- a configured agent home whose path is a broken
    // symlink otherwise fails at link time with a bare `File exists`
    // (os error 17): `create_dir_all` refuses because the LINK exists, which
    // names neither the link nor its missing target. The error must identify
    // the broken component instead.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("mind-brokenlink-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let link = root.join("brokenlobe");
    let missing = root.join("gone");
    std::os::unix::fs::symlink(&missing, &link).unwrap();

    let err = mkdir_p(&link.join("skills")).expect_err("a dangling-symlink parent must fail");
    assert!(
        matches!(err, MindError::BrokenSymlinkPath { .. }),
        "expected BrokenSymlinkPath, got {err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("brokenlobe") && msg.contains("gone"),
        "the message must name both the broken link and its target: {msg}"
    );
    assert!(
        !msg.contains("os error 17"),
        "the raw File-exists errno must not be the reported cause: {msg}"
    );
    assert_eq!(err.kind(), "broken-symlink-path");
    // HARN-23(a): the remedy names a real, runnable command --
    // `ConfigCmd::Lobes` requires a subcommand, so a bare `mind config
    // lobes` exits with a clap usage error.
    assert!(
        msg.contains("mind config lobes list"),
        "the remedy must name the runnable `mind config lobes list`, not a bare \
             `mind config lobes`: {msg}"
    );

    // A healthy path is unaffected: still created, still Ok.
    let good = root.join("real").join("skills");
    assert!(
        mkdir_p(&good).is_ok(),
        "a normal mkdir_p must still succeed"
    );
    assert!(good.is_dir());

    std::fs::remove_dir_all(&root).ok();
}

/// HARN-23(b): a symlink whose target cannot be followed for a reason
/// OTHER than "does not exist" -- here, a self-referential loop (ELOOP) --
/// must not be classified as a dangling/broken link: `broken_symlink_component`
/// must return `Ok(None)`, not `Ok(Some(..))`, since "the target does not
/// exist" is false for a loop (the target chain exists, it just never
/// terminates). Fails against the unfixed `metadata(&prefix).is_err()`
/// check, which treats ELOOP identically to NotFound.
#[cfg(unix)]
#[test]
fn broken_symlink_component_does_not_misclassify_a_symlink_loop_as_dangling() {
    // spec: HARN-23
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root =
        std::env::temp_dir().join(format!("mind-brokenlink-loop-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let loop_link = root.join("loopy");
    std::os::unix::fs::symlink(&loop_link, &loop_link).unwrap();

    // Confirm this test's premise: following the loop must fail, but NOT
    // with `NotFound` -- otherwise this would not distinguish the fix from
    // the unfixed code at all.
    let follow_err =
        std::fs::metadata(&loop_link).expect_err("a self-referential symlink must fail to resolve");
    assert_ne!(
        follow_err.kind(),
        std::io::ErrorKind::NotFound,
        "premise of this test: a symlink loop must not present as NotFound: {follow_err:?}"
    );

    let result = broken_symlink_component(&loop_link).unwrap();
    assert!(
        result.is_none(),
        "a symlink loop (not NotFound) must not be classified as a broken/dangling link: \
             {result:?}"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// HARN-23(c): `classify_mkdir_error` must only substitute the
/// broken-symlink diagnosis when the underlying `create_dir_all` error
/// kind is exactly `AlreadyExists`. Even when a real dangling symlink IS
/// present in `path`'s own ancestry (so `broken_symlink_component` would
/// find it), a DIFFERENT outer error kind (e.g. `PermissionDenied`) must
/// propagate as a plain `Io` error, not be reclassified as
/// `BrokenSymlinkPath`. Fails against the unfixed code, which calls
/// `broken_symlink_component` unconditionally on every `create_dir_all`
/// failure regardless of its kind.
#[cfg(unix)]
#[test]
fn classify_mkdir_error_does_not_reclassify_a_non_already_exists_error() {
    // spec: HARN-23
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let root = std::env::temp_dir().join(format!("mind-mkdirp-guard-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let link = root.join("brokenlobe");
    let missing = root.join("gone");
    std::os::unix::fs::symlink(&missing, &link).unwrap();
    let target = link.join("skills");

    // Sanity: `broken_symlink_component` really does find the dangling
    // link along this exact path (otherwise the guard below is untested).
    assert!(
        broken_symlink_component(&target).unwrap().is_some(),
        "test setup: the dangling symlink must be detected along this path"
    );

    // A synthetic PermissionDenied, standing in for a real deeper I/O
    // failure that happens to share a path prefix with an unrelated
    // dangling symlink -- must NOT be reclassified.
    let synthetic = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
    let classified = classify_mkdir_error(&target, synthetic);
    assert!(
        !matches!(classified, MindError::BrokenSymlinkPath { .. }),
        "a PermissionDenied error must not be reclassified as BrokenSymlinkPath: \
             {classified:?}"
    );
    assert!(
        matches!(classified, MindError::Io { .. }),
        "expected a plain Io error, got {classified:?}"
    );

    // The real AlreadyExists signature IS still reclassified (control:
    // proves the guard is selective, not simply disabled).
    let real_already_exists = std::io::Error::new(std::io::ErrorKind::AlreadyExists, "eexist");
    let classified = classify_mkdir_error(&target, real_already_exists);
    assert!(
        matches!(classified, MindError::BrokenSymlinkPath { .. }),
        "an AlreadyExists error with a genuine dangling-symlink ancestor must still be \
             reclassified: {classified:?}"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// HARN-23(d): when the broken-symlink component's target cannot be read
/// back at all (`read_link` itself fails), that I/O error must propagate
/// rather than the caller substituting an empty target. Fails against the
/// unfixed `unwrap_or_default()`, which would render `pointing at ''`.
#[test]
fn resolve_broken_link_display_propagates_a_read_link_failure() {
    // spec: HARN-23
    let prefix = PathBuf::from("/some/broken/link");
    let synthetic = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
    let err = resolve_broken_link_display(&prefix, Err(synthetic)).unwrap_err();
    assert!(
        matches!(err, MindError::Io { .. }),
        "a read_link failure must propagate as an Io error, not be swallowed: {err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("/some/broken/link"),
        "the Io error must be tagged with the offending path: {msg}"
    );
}

/// HARN-23(e): a relative link target is resolved against the link's own
/// parent directory before being returned, so it displays as an
/// interpretable path rather than a bare relative string with nothing to
/// resolve it against. An absolute target is left unchanged.
#[test]
fn resolve_broken_link_display_resolves_a_relative_target_against_the_links_parent() {
    // spec: HARN-23
    let prefix = PathBuf::from("/home/user/.claude/brokenlobe");
    let (link, target) =
        resolve_broken_link_display(&prefix, Ok(PathBuf::from("../gone"))).unwrap();
    assert_eq!(link, prefix);
    assert_eq!(
        target,
        PathBuf::from("/home/user/.claude/../gone"),
        "a relative target must be joined against the link's own parent directory: {target:?}"
    );

    // An absolute target passes through unchanged.
    let (_, target) =
        resolve_broken_link_display(&prefix, Ok(PathBuf::from("/elsewhere/gone"))).unwrap();
    assert_eq!(target, PathBuf::from("/elsewhere/gone"));
}

#[test]
fn atomic_write_replaces_target_content() {
    // spec: STO-43
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-paths-test-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("data.json");

    // Write initial content.
    std::fs::write(&target, b"old").unwrap();

    // Atomically replace with new content.
    Paths::atomic_write(&target, b"new").unwrap();
    let got = std::fs::read(&target).unwrap();
    assert_eq!(got, b"new", "target should contain the new bytes");

    // No temp file should be left behind.
    let leftover: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .collect();
    assert!(
        leftover.is_empty(),
        "temp file was not cleaned up: {leftover:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn atomic_write_creates_target_if_absent() {
    // spec: STO-43
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-paths-create-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("new.json");

    assert!(!target.exists(), "sanity: target should not exist yet");
    Paths::atomic_write(&target, b"{\"x\":1}").unwrap();
    assert!(target.exists(), "atomic_write should create the target");
    assert_eq!(std::fs::read(&target).unwrap(), b"{\"x\":1}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn atomic_write_errors_and_leaves_no_temp_when_dir_is_missing() {
    // If the target's parent directory does not exist, the temp write fails.
    // atomic_write must return an Io error (not panic) and must not leave a
    // stray temp file behind (there is nowhere to leave it, but the cleanup
    // path must run without error).
    // spec: STO-43
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let missing_dir =
        std::env::temp_dir().join(format!("mind-paths-missing-{}-{n}", std::process::id()));
    // Deliberately do NOT create missing_dir.
    let target = missing_dir.join("data.json");

    let result = Paths::atomic_write(&target, b"data");
    match result {
        Err(MindError::Io { .. }) => {}
        other => panic!("expected Io error for missing parent dir, got {other:?}"),
    }
    assert!(
        !target.exists(),
        "target must not exist after a failed atomic_write"
    );
    assert!(
        !missing_dir.exists(),
        "atomic_write must not create the parent directory"
    );
}

#[test]
fn atomic_write_preserves_existing_target_on_write_failure() {
    // A crash/error mid-write must leave the previous file intact (STO-43:
    // "a crash mid-write leaves the previous file intact"). We force the temp
    // write to fail by making the target a path under a *file* (so the temp's
    // parent is not a directory), and assert the original target is unchanged.
    // spec: STO-43
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-paths-failkeep-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // `blocker` is a regular file; treating it as a directory makes any write
    // under it fail (ENOTDIR), exercising the temp-write error branch.
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, b"i am a file").unwrap();
    let target = blocker.join("data.json");

    let result = Paths::atomic_write(&target, b"new");
    assert!(
        matches!(result, Err(MindError::Io { .. })),
        "expected Io error when temp parent is a file, got {result:?}"
    );
    // The blocker file must be untouched (not clobbered by a temp file name).
    assert_eq!(
        std::fs::read(&blocker).unwrap(),
        b"i am a file",
        "unrelated sibling content must be preserved on failure"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn atomic_write_to_pathless_target_is_an_error() {
    // A target with no parent (the filesystem root) cannot host a sibling
    // temp; atomic_write must surface that as an Io error, not panic.
    // spec: STO-43
    let result = Paths::atomic_write(std::path::Path::new("/"), b"x");
    assert!(
        matches!(result, Err(MindError::Io { .. })),
        "writing to a target with no usable parent must be an Io error, got {result:?}"
    );
}

#[test]
fn atomic_write_uses_same_directory_for_temp() {
    // The temp file must be in the same directory as the target so rename
    // is atomic (same filesystem).
    // spec: STO-43
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-paths-samedir-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("sources.json");

    // Hook: after write the temp file should be in the same directory.
    // We can verify by checking rename succeeded (no EXDEV cross-device error).
    Paths::atomic_write(&target, b"[]").unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"[]");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn atomic_write_goes_through_a_symlink_and_keeps_the_mode() {
    // spec: STO-100
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-paths-link-{}-{n}", std::process::id()));
    std::fs::create_dir_all(dir.join("dotfiles")).unwrap();
    let real = dir.join("dotfiles").join("config.toml");
    std::fs::write(&real, b"old").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.join("config.toml");
    symlink("dotfiles/config.toml", &link).unwrap();

    Paths::atomic_write(&link, b"new").unwrap();
    assert!(link.is_symlink(), "the link survives");
    assert_eq!(std::fs::read(&real).unwrap(), b"new");
    let mode = std::fs::metadata(&real).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the mode is kept");

    // A link to a file that does not exist yet creates it.
    let dangling = dir.join("sources.json");
    symlink("dotfiles/sources.json", &dangling).unwrap();
    Paths::atomic_write(&dangling, b"[]").unwrap();
    assert!(dangling.is_symlink());
    assert_eq!(
        std::fs::read(dir.join("dotfiles/sources.json")).unwrap(),
        b"[]"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// ---- managed-policy lobe tests -----------------------------------------

/// Write a policy.toml, build a Paths pointing at a temp dir, and set
/// MIND_POLICY_FILE. Returns (Paths, managed-dir, policy-file-path, guard).
/// The guard must be held for the duration of the test; drop it last to
/// restore the env var.
fn setup_policy_test(
    policy_toml: &str,
) -> (Paths, PathBuf, PathBuf, std::sync::MutexGuard<'static, ()>) {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-policy-lobe-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();
    let policy_file = base.join("policy.toml");
    std::fs::write(&policy_file, policy_toml).unwrap();
    // Unset MIND_AGENT_HOMES so it doesn't bleed in from the outer env.
    // SAFETY: ENV_LOCK is held, so no concurrent env reads on other threads.
    unsafe {
        std::env::remove_var("MIND_AGENT_HOMES");
        std::env::set_var("MIND_POLICY_FILE", &policy_file);
    }
    let paths = Paths::new(mind_home, claude_home);
    (paths, base, policy_file, guard)
}

// POL-40: with lobes.lock=true and explicit targets, agent_homes returns
// exactly the policy targets, ignoring $MIND_AGENT_HOMES and config lobes.
#[test]
fn pol40_lock_true_uses_exactly_policy_targets() {
    // spec: POL-40
    let managed = {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("mind-managed-lobe-{}-{n}", std::process::id()))
    };
    let policy_toml = format!(
        "[lobes]\nlock = true\ntargets = [\"{managed}\"]\n",
        managed = managed.display()
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    // Write a config with a different lobe - it must be ignored under lock.
    let other_lobe = base.join("other-lobe");
    let config_toml = format!(
        "lobes = [\"{other_lobe}\"]\n",
        other_lobe = other_lobe.display()
    );
    std::fs::write(paths.mind_home.join("config.toml"), &config_toml).unwrap();

    // Also set MIND_AGENT_HOMES to yet another path - also must be ignored.
    let env_lobe = base.join("env-lobe");
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::set_var("MIND_AGENT_HOMES", env_lobe.to_str().unwrap());
    }

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();

    // Restore env before any asserts that might panic.
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_AGENT_HOMES");
    }

    assert_eq!(
        homes,
        vec![managed.clone()],
        "POL-40: locked policy must return exactly the managed target, not config/env homes"
    );
    assert!(
        !homes.contains(&other_lobe),
        "config lobe must be ignored under lock"
    );
    assert!(
        !homes.contains(&env_lobe),
        "MIND_AGENT_HOMES must be ignored under lock"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// POL-40: with lobes.lock=true and empty targets, agent_homes is `~/.claude`:
// not an empty list, and not the `claude_home` a variable may have named.
#[test]
fn pol40_lock_true_empty_targets_pins_the_claude_directory() {
    // spec: POL-40
    let policy_toml = "[lobes]\nlock = true\ntargets = []\n";
    let (paths, base, _policy_file, _guard) = setup_policy_test(policy_toml);

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(
        homes,
        vec![absolute_home("~/.claude").unwrap()],
        "POL-40: empty targets under a lock must pin ~/.claude"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// POL-41: with lobes.lock=false (or absent) and policy targets set, agent_homes
// returns the union of policy targets and user homes, with targets first and
// no duplicates.
#[test]
fn pol41_lock_false_unions_policy_and_user_homes() {
    // spec: POL-41
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir = std::env::temp_dir().join(format!("mind-pol41-{}-{n}", std::process::id()));
    let policy_target = base_dir.join("policy-base");
    let user_lobe = base_dir.join("user-lobe");
    let policy_toml = format!(
        "[lobes]\nlock = false\ntargets = [\"{policy_target}\"]\n",
        policy_target = policy_target.display()
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    // Write a config with a user lobe.
    let config_toml = format!(
        "lobes = [\"{user_lobe}\"]\n",
        user_lobe = user_lobe.display()
    );
    std::fs::write(paths.mind_home.join("config.toml"), &config_toml).unwrap();

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert!(
        homes.contains(&policy_target),
        "POL-41: policy target must be present in union: {homes:?}"
    );
    assert!(
        homes.contains(&user_lobe),
        "POL-41: user lobe must also be present: {homes:?}"
    );
    // Policy target is first.
    assert_eq!(
        homes[0], policy_target,
        "POL-41: policy target must come first in the union"
    );
    // No duplicates.
    let deduped: Vec<_> = {
        let mut seen = std::collections::HashSet::new();
        homes.iter().filter(|h| seen.insert(*h)).cloned().collect()
    };
    assert_eq!(homes, deduped, "POL-41: result must not contain duplicates");

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&base_dir);
}

// POL-41: when a policy target is already in the user's homes, it is not
// duplicated in the result.
#[test]
fn pol41_deduplicates_overlapping_target_and_user_home() {
    // spec: POL-41
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let shared = std::env::temp_dir().join(format!("mind-pol41-shared-{}-{n}", std::process::id()));
    let policy_toml = format!(
        "[lobes]\nlock = false\ntargets = [\"{shared}\"]\n",
        shared = shared.display()
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    // User config also lists the same path.
    let config_toml = format!("lobes = [\"{shared}\"]\n", shared = shared.display());
    std::fs::write(paths.mind_home.join("config.toml"), &config_toml).unwrap();

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(
        homes.len(),
        1,
        "POL-41: identical target + user lobe must be deduped to one entry: {homes:?}"
    );
    assert_eq!(homes[0], shared);

    let _ = std::fs::remove_dir_all(&base);
}

// POL-4 inert: with no MIND_POLICY_FILE set and no system policy file,
// agent_homes behaves exactly as before the policy feature (uses config lobes).
#[test]
fn pol4_inert_no_policy_uses_user_config() {
    // spec: POL-40
    // spec: POL-41
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-pol4-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();

    // Ensure no policy env var is set.
    // SAFETY: ENV_LOCK is held, so no concurrent env reads on other threads.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
        std::env::remove_var("MIND_AGENT_HOMES");
    }

    let user_lobe = base.join("user-lobe");
    let config_toml = format!(
        "lobes = [\"{user_lobe}\"]\n",
        user_lobe = user_lobe.display()
    );
    std::fs::write(mind_home.join("config.toml"), &config_toml).unwrap();

    let paths = Paths::new(mind_home, claude_home);
    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(
        homes,
        vec![user_lobe.clone()],
        "POL-4 inert: without a policy, user config lobes must be used as-is"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- gap-closing managed-policy lobe tests -----------------------------

// POL-41: the unlocked union must draw the user's homes from the
// $MIND_AGENT_HOMES source, not only from config lobes. With an unlocked
// policy target and MIND_AGENT_HOMES set (no config), the env home appears in
// the union, after the policy target, with no duplicates.
#[test]
fn pol41_unions_policy_with_env_agent_homes() {
    // spec: POL-41
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir = std::env::temp_dir().join(format!("mind-pol41-env-{}-{n}", std::process::id()));
    let policy_target = base_dir.join("policy-base");
    let env_lobe = base_dir.join("env-lobe");
    let policy_toml = format!(
        "[lobes]\nlock = false\ntargets = [\"{policy_target}\"]\n",
        policy_target = policy_target.display()
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    // Drive user homes via the env var (no config.toml written), to exercise
    // the $MIND_AGENT_HOMES source of user homes specifically.
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::set_var("MIND_AGENT_HOMES", env_lobe.to_str().unwrap());
    }

    let homes = paths.agent_homes();

    // Restore env before any asserts that might panic.
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_AGENT_HOMES");
    }
    let homes: Vec<PathBuf> = homes.unwrap().into_iter().map(|l| l.path).collect();

    assert_eq!(
        homes,
        vec![policy_target.clone(), env_lobe.clone()],
        "POL-41: unlocked union must be [policy target, env home], targets first, deduped"
    );

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&base_dir);
}

// POL-40: a lock with MULTIPLE targets returns exactly those targets in
// declaration order, even when several user homes are set via env (all
// ignored under the lock).
#[test]
fn pol40_lock_true_multiple_targets_in_order_ignores_user_homes() {
    // spec: POL-40
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir =
        std::env::temp_dir().join(format!("mind-pol40-multi-{}-{n}", std::process::id()));
    let t1 = base_dir.join("target-a");
    let t2 = base_dir.join("target-b");
    let t3 = base_dir.join("target-c");
    let policy_toml = format!(
        "[lobes]\nlock = true\ntargets = [\"{t1}\", \"{t2}\", \"{t3}\"]\n",
        t1 = t1.display(),
        t2 = t2.display(),
        t3 = t3.display(),
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    // Multiple user homes via env - all must be ignored under the lock.
    let e1 = base_dir.join("env-1");
    let e2 = base_dir.join("env-2");
    let env_val = format!("{}:{}", e1.display(), e2.display());
    // Also write a config lobe to confirm config is ignored too.
    let cfg_lobe = base_dir.join("cfg-lobe");
    std::fs::write(
        paths.mind_home.join("config.toml"),
        format!("lobes = [\"{}\"]\n", cfg_lobe.display()),
    )
    .unwrap();
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::set_var("MIND_AGENT_HOMES", &env_val);
    }

    let homes = paths.agent_homes();

    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_AGENT_HOMES");
    }
    let homes: Vec<PathBuf> = homes.unwrap().into_iter().map(|l| l.path).collect();

    assert_eq!(
        homes,
        vec![t1.clone(), t2.clone(), t3.clone()],
        "POL-40: locked policy must return exactly the targets in order"
    );
    assert!(!homes.contains(&e1) && !homes.contains(&e2));
    assert!(!homes.contains(&cfg_lobe));

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&base_dir);
}

// POL-41: unlocked union with MULTIPLE targets and MULTIPLE user homes, where
// one user home duplicates a policy target. Asserts the exact deduped order:
// all targets first (in order), then the user homes not already present (in
// order), with the overlap dropped.
#[test]
fn pol41_multiple_targets_and_homes_exact_deduped_order() {
    // spec: POL-41
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir =
        std::env::temp_dir().join(format!("mind-pol41-multi-{}-{n}", std::process::id()));
    let t1 = base_dir.join("t1");
    let t2 = base_dir.join("t2"); // also a user home (overlap)
    let u_extra = base_dir.join("u-extra");
    let policy_toml = format!(
        "[lobes]\nlock = false\ntargets = [\"{t1}\", \"{t2}\"]\n",
        t1 = t1.display(),
        t2 = t2.display(),
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    // User homes (via env): t2 (overlaps target) then u_extra. Order matters:
    // t2 must be dropped as a dup, u_extra kept and appended last.
    let env_val = format!("{}:{}", t2.display(), u_extra.display());
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::set_var("MIND_AGENT_HOMES", &env_val);
    }

    let homes = paths.agent_homes();

    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_AGENT_HOMES");
    }
    let homes: Vec<PathBuf> = homes.unwrap().into_iter().map(|l| l.path).collect();

    assert_eq!(
        homes,
        vec![t1.clone(), t2.clone(), u_extra.clone()],
        "POL-41: targets first in order, then non-duplicate user homes; overlap dropped"
    );

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&base_dir);
}

// POL-4 inert via the $MIND_AGENT_HOMES source (not config): with no policy
// and MIND_AGENT_HOMES set, agent_homes returns those homes unchanged.
#[test]
fn pol4_inert_no_policy_uses_env_agent_homes_unchanged() {
    // spec: POL-40
    // spec: POL-41
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-pol4-env-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();

    let env1 = base.join("env-home-1");
    let env2 = base.join("env-home-2");
    let env_val = format!("{}:{}", env1.display(), env2.display());
    // No policy file; env drives user homes.
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
        std::env::set_var("MIND_AGENT_HOMES", &env_val);
    }

    let paths = Paths::new(mind_home, claude_home);
    let homes = paths.agent_homes();

    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_AGENT_HOMES");
    }
    let homes: Vec<PathBuf> = homes.unwrap().into_iter().map(|l| l.path).collect();

    assert_eq!(
        homes,
        vec![env1.clone(), env2.clone()],
        "POL-4 inert: without a policy, $MIND_AGENT_HOMES homes must be returned unchanged"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// POL-40: a locked target written with a leading `~` is expanded to the home
// directory and resolved to an absolute path (via absolute_home), so the
// effective home never depends on the working directory.
#[test]
fn pol40_lock_target_tilde_is_expanded_to_absolute() {
    // spec: POL-40
    let policy_toml = "[lobes]\nlock = true\ntargets = [\"~/.claude-managed\"]\n";
    let (paths, base, _policy_file, _guard) = setup_policy_test(policy_toml);

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(homes.len(), 1);
    let got = &homes[0];
    assert!(
        got.is_absolute(),
        "tilde target must resolve absolute: {got:?}"
    );
    assert!(
        got.ends_with(".claude-managed"),
        "tilde target must expand under home: {got:?}"
    );
    let home = dirs::home_dir().expect("home dir for tilde expansion");
    assert_eq!(
        got,
        &home.join(".claude-managed"),
        "POL-40: `~` target must expand to <home>/.claude-managed"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// POL-40: a RELATIVE locked target is resolved to an absolute path against the
// current directory (make_absolute), so a later uninstall sees a stable,
// cwd-independent home rather than the verbatim relative string.
#[test]
fn pol40_lock_relative_target_becomes_absolute() {
    // spec: POL-40
    let policy_toml = "[lobes]\nlock = true\ntargets = [\"managed-rel-lobe\"]\n";
    let (paths, base, _policy_file, _guard) = setup_policy_test(policy_toml);

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(homes.len(), 1);
    let got = &homes[0];
    assert!(
        got.is_absolute(),
        "POL-40: a relative target must be resolved to absolute: {got:?}"
    );
    assert!(
        got.ends_with("managed-rel-lobe"),
        "the relative component must be preserved: {got:?}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// POL-41: an unlocked relative target is likewise resolved to absolute before
// the union, so the targets-first entry is a stable absolute path.
#[test]
fn pol41_unlocked_relative_target_becomes_absolute() {
    // spec: POL-41
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir = std::env::temp_dir().join(format!("mind-pol41-rel-{}-{n}", std::process::id()));
    let user_lobe = base_dir.join("user-lobe");
    let policy_toml = "[lobes]\nlock = false\ntargets = [\"unlocked-rel-lobe\"]\n";
    let (paths, base, _policy_file, _guard) = setup_policy_test(policy_toml);

    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::set_var("MIND_AGENT_HOMES", user_lobe.to_str().unwrap());
    }
    let homes = paths.agent_homes();
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_AGENT_HOMES");
    }
    let homes: Vec<PathBuf> = homes.unwrap().into_iter().map(|l| l.path).collect();

    assert_eq!(homes.len(), 2, "target + one user home: {homes:?}");
    assert!(
        homes[0].is_absolute() && homes[0].ends_with("unlocked-rel-lobe"),
        "POL-41: unlocked relative target must resolve absolute, first: {homes:?}"
    );
    assert_eq!(homes[1], user_lobe, "user home follows the target");

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&base_dir);
}

// POL-41: duplicate entries within `targets` itself (e.g. the policy TOML
// lists the same path twice) collapse to a single entry. A target that
// duplicates the user home is also collapsed. The deduped result preserves
// first-seen order.
#[test]
fn pol41_duplicate_targets_collapse_to_one_entry() {
    // spec: POL-41
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir = std::env::temp_dir().join(format!("mind-pol41-dup-{}-{n}", std::process::id()));
    let dup_target = base_dir.join("dup-target");
    let user_lobe = base_dir.join("user-lobe");

    // targets has dup_target listed twice.
    let policy_toml = format!(
        "[lobes]\nlock = false\ntargets = [\"{dup}\", \"{dup}\"]\n",
        dup = dup_target.display(),
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    // User home is distinct from the duplicated target.
    let config_toml = format!(
        "lobes = [\"{user_lobe}\"]\n",
        user_lobe = user_lobe.display()
    );
    std::fs::write(paths.mind_home.join("config.toml"), &config_toml).unwrap();

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();

    // dup_target appears only once (duplicate within targets collapsed), then user_lobe.
    assert_eq!(
        homes,
        vec![dup_target.clone(), user_lobe.clone()],
        "POL-41: duplicate targets must collapse to one entry, user home follows: {homes:?}"
    );

    // Also verify: duplicate target that also equals the user home collapses to one.
    let shared = base_dir.join("shared");
    let policy_toml2 = format!(
        "[lobes]\nlock = false\ntargets = [\"{shared}\", \"{shared}\"]\n",
        shared = shared.display(),
    );
    std::fs::write(base.join("policy.toml"), &policy_toml2).unwrap();
    let config_toml2 = format!("lobes = [\"{shared}\"]\n", shared = shared.display());
    std::fs::write(paths.mind_home.join("config.toml"), &config_toml2).unwrap();

    let homes2: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();
    assert_eq!(
        homes2,
        vec![shared.clone()],
        "POL-41: duplicates across targets and user home must all collapse to one: {homes2:?}"
    );

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&base_dir);
}

// POL-40: duplicate entries within `targets` in a LOCKED policy collapse to
// a single entry. The dedup must apply in the locked branch too.
#[test]
fn pol40_duplicate_targets_collapse_to_one_entry() {
    // spec: POL-41
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir = std::env::temp_dir().join(format!("mind-pol40-dup-{}-{n}", std::process::id()));
    let dup_target = base_dir.join("dup-locked");

    // targets has the same path twice under a lock.
    let policy_toml = format!(
        "[lobes]\nlock = true\ntargets = [\"{dup}\", \"{dup}\"]\n",
        dup = dup_target.display(),
    );
    let (paths, base, _policy_file, _guard) = setup_policy_test(&policy_toml);

    let homes: Vec<PathBuf> = paths
        .agent_homes()
        .unwrap()
        .into_iter()
        .map(|l| l.path)
        .collect();

    assert_eq!(
        homes,
        vec![dup_target.clone()],
        "POL-40: duplicate locked targets must collapse to one entry: {homes:?}"
    );

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&base_dir);
}

// ---- HARN: kinds filter, presets, and detection ------------------------

// HARN-1: a lobe with no kinds filter admits every kind (no filter), while a
// filtered lobe admits only the listed kinds.
#[test]
fn lobe_admits_respects_kinds_filter() {
    // spec: HARN-1
    let all = Lobe::all_kinds(PathBuf::from("/x"));
    assert!(all.admits(ItemKind::Skill));
    assert!(all.admits(ItemKind::Agent));
    assert!(all.admits(ItemKind::Rule));
    assert!(
        all.admits(ItemKind::Tool),
        "an unfiltered lobe admits all kinds, so a tool with an explicit link surfaces (TOOL-4)"
    );

    let skills_only = Lobe {
        path: PathBuf::from("/y"),
        kinds: Some(vec![ItemKind::Skill]),
    };
    assert!(skills_only.admits(ItemKind::Skill));
    assert!(
        !skills_only.admits(ItemKind::Agent),
        "a skill-only lobe must reject an agent (HARN-1)"
    );
    assert!(
        !skills_only.admits(ItemKind::Rule),
        "a skill-only lobe must reject a rule (HARN-3: rules are Claude-only)"
    );
}

// HARN-4: each named preset resolves to its parent path and kinds; an unknown
// name errors with UnknownPreset. The `kinds` assertions below are also the
// regression test for CMD-7: every preset admits skills only, so a command
// never links into a preset lobe.
#[test]
fn preset_lookup_and_resolution() {
    // spec: HARN-4 CMD-7
    let gemini = lookup_preset("gemini").unwrap();
    assert_eq!(gemini.rel_path, ".gemini/config");
    assert_eq!(gemini.kinds, &[ItemKind::Skill]);
    assert_eq!(gemini.scope, Scope::Global);

    let codex = lookup_preset("codex").unwrap();
    assert_eq!(codex.rel_path, ".agents");
    assert_eq!(codex.kinds, &[ItemKind::Skill]);
    assert_eq!(codex.scope, Scope::Global);

    assert_eq!(lookup_preset("universal").unwrap().rel_path, ".agents");
    assert_eq!(lookup_preset("universal").unwrap().scope, Scope::Global);

    // spec: HARN-24 -- devin is the opt-in project preset at
    // <project>/.devin, never detected.
    let devin = lookup_preset("devin").unwrap();
    assert_eq!(devin.rel_path, ".devin");
    assert_eq!(devin.kinds, &[ItemKind::Skill]);
    assert_eq!(devin.scope, Scope::Project);
    assert!(devin.markers.is_empty());

    // spec: HARN-25 -- devin-cli is the global preset at ~/.config/devin,
    // detected by every Devin marker.
    let devin_cli = lookup_preset("devin-cli").unwrap();
    assert_eq!(devin_cli.rel_path, ".config/devin");
    assert_eq!(devin_cli.kinds, &[ItemKind::Skill]);
    assert_eq!(devin_cli.scope, Scope::Global);
    assert_eq!(
        devin_cli.markers,
        &[".config/devin", ".devin", ".codeium/windsurf"]
    );

    // spec: HARN-5 -- detection never offers a project preset.
    for p in PRESETS.iter().filter(|p| p.scope == Scope::Project) {
        assert!(p.markers.is_empty(), "{} has markers", p.name);
    }

    // spec: HARN-24 -- windsurf is legacy: same project layout under
    // .windsurf, and no marker, so detection never offers it.
    let windsurf = lookup_preset("windsurf").unwrap();
    assert_eq!(windsurf.rel_path, ".windsurf");
    assert_eq!(windsurf.kinds, &[ItemKind::Skill]);
    assert_eq!(windsurf.scope, Scope::Project);
    assert!(windsurf.markers.is_empty());

    // A project preset with no explicit base defaults to cwd.
    for (name, rel) in [("devin", ".devin"), ("windsurf", ".windsurf")] {
        let lobe = Paths::preset_lobe(name).unwrap();
        assert!(
            lobe.path.is_absolute(),
            "preset path must be absolute (STO-16)"
        );
        assert!(lobe.path.ends_with(rel), "{name}: {}", lobe.path.display());
        assert_eq!(lobe.kinds.as_deref(), Some([ItemKind::Skill].as_slice()));
    }

    // Removed presets are unknown.
    assert!(matches!(
        lookup_preset("antigravity"),
        Err(MindError::UnknownPreset { .. })
    ));
    assert!(matches!(
        lookup_preset("antigravity-cli"),
        Err(MindError::UnknownPreset { .. })
    ));

    // An unknown preset name is a structured error.
    assert!(matches!(
        lookup_preset("emacs"),
        Err(MindError::UnknownPreset { .. })
    ));

    // preset_lobe resolves the path to absolute and carries the kinds.
    let lobe = Paths::preset_lobe("gemini").unwrap();
    assert!(
        lobe.path.is_absolute(),
        "preset path must be absolute (STO-16)"
    );
    assert!(lobe.path.ends_with(".gemini/config"));
    assert_eq!(lobe.kinds.as_deref(), Some([ItemKind::Skill].as_slice()));
    assert!(Paths::preset_lobe("nope").is_err());
}

/// `detect_homes` against a fresh base holding exactly `dirs`.
fn detect_with(tag: &str, dirs: &[&str]) -> (PathBuf, Vec<(&'static str, Lobe)>) {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-detect-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    for d in dirs {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::set_var("MIND_DETECT_HOME", &base);
    }
    let detected = Paths::detect_homes();
    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_DETECT_HOME");
    }
    (base, detected.unwrap())
}

// HARN-5: detect_homes reports a preset only when its marker dir exists under
// the detection base ($MIND_DETECT_HOME), and reports the lobe under that base.
#[test]
fn detect_homes_reports_existing_marker_dirs() {
    // spec: HARN-5 HARN-24
    // .gemini, .agents, and the Windsurf-era Devin Desktop home, but no
    // .codex and no ~/.config/devin.
    let (base, detected) = detect_with("all", &[".gemini", ".agents", ".codeium/windsurf"]);

    let names: Vec<&str> = detected.iter().map(|(n, _)| *n).collect();
    assert!(names.contains(&"gemini"), "gemini marker exists: {names:?}");
    assert!(
        names.contains(&"universal"),
        "agents marker exists: {names:?}"
    );
    assert!(
        !names.contains(&"codex"),
        "no .codex dir, so codex must not be detected: {names:?}"
    );

    // The reported gemini lobe is under the detection base (.gemini/config) and carries kinds.
    let (_, gemini_lobe) = detected.iter().find(|(n, _)| *n == "gemini").unwrap();
    assert_eq!(gemini_lobe.path, base.join(".gemini/config"));
    assert_eq!(
        gemini_lobe.kinds.as_deref(),
        Some([ItemKind::Skill].as_slice())
    );

    // The Windsurf-era home is detected as the global devin-cli lobe
    // (<base>/.config/devin), never as a project preset.
    let (_, devin_lobe) = detected
        .iter()
        .find(|(n, _)| *n == "devin-cli")
        .expect("devin-cli detected");
    assert_eq!(devin_lobe.path, base.join(".config/devin"));
    assert_eq!(
        devin_lobe.kinds.as_deref(),
        Some([ItemKind::Skill].as_slice())
    );
    assert!(!names.contains(&"devin"), "{names:?}");
    assert!(!names.contains(&"windsurf"), "{names:?}");

    let _ = std::fs::remove_dir_all(&base);
}

// HARN-24/HARN-25: each Devin marker alone detects the global devin-cli
// lobe and no project preset; a bare `.windsurf` dir detects nothing.
#[test]
fn detect_homes_devin_markers() {
    // spec: HARN-24 HARN-25
    for marker in [".config/devin", ".devin", ".codeium/windsurf"] {
        let (base, detected) = detect_with("devin", &[marker]);
        let names: Vec<&str> = detected.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["devin-cli"], "{marker}");
        let _ = std::fs::remove_dir_all(&base);
    }
    let (base, detected) = detect_with("bare-windsurf", &[".windsurf"]);
    assert!(detected.is_empty(), "{detected:?}");
    let _ = std::fs::remove_dir_all(&base);
}

// HARN-25: ~/.config/devin detects devin-cli, a global lobe at that dir.
#[test]
fn detect_homes_devin_cli_is_global_at_config_devin() {
    // spec: HARN-25
    let (base, detected) = detect_with("devin-cli", &[".config/devin"]);
    let (_, lobe) = detected
        .iter()
        .find(|(n, _)| *n == "devin-cli")
        .expect("devin-cli detected");
    assert_eq!(lobe.path, base.join(".config/devin"));
    assert_eq!(lobe.kinds.as_deref(), Some([ItemKind::Skill].as_slice()));
    assert_eq!(lookup_preset("devin-cli").unwrap().scope, Scope::Global);
    let _ = std::fs::remove_dir_all(&base);
}

// HARN-1/HARN-2: a config lobe declaring a kinds filter flows through
// agent_homes carrying that filter, while a bare config lobe is all-kinds.
#[test]
fn agent_homes_carry_config_kinds_filter() {
    // spec: HARN-1
    // spec: HARN-2
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-harn-cfg-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();

    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
        std::env::remove_var("MIND_AGENT_HOMES");
    }

    std::fs::write(
        mind_home.join("config.toml"),
        "lobes = [\"/c/bare\", { path = \"/c/gem\", kinds = [\"skill\"] }]\n",
    )
    .unwrap();

    let paths = Paths::new(mind_home, claude_home);
    let homes = paths.agent_homes().unwrap();
    assert_eq!(homes.len(), 2);
    assert_eq!(homes[0].path, PathBuf::from("/c/bare"));
    assert_eq!(homes[0].kinds, None, "a bare config lobe is all-kinds");
    assert_eq!(homes[1].path, PathBuf::from("/c/gem"));
    assert_eq!(
        homes[1].kinds.as_deref(),
        Some([ItemKind::Skill].as_slice()),
        "a filtered config lobe must carry its kinds"
    );
    // And admits reflects the filter.
    assert!(homes[1].admits(ItemKind::Skill));
    assert!(!homes[1].admits(ItemKind::Rule));

    let _ = std::fs::remove_dir_all(&base);
}

// HARN-1/HARN-2: two config lobes naming the SAME path with DIFFERENT kinds
// dedup to a single lobe, and the first-seen kinds win. This is the direct
// collision case the codex+universal presets create (both resolve to
// ~/.agents): `agent_homes` must not emit the same path twice, and must keep
// the earlier entry's filter.
#[test]
fn agent_homes_dedup_collision_first_kinds_win() {
    // spec: HARN-1
    // spec: HARN-2
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-harn-dedup-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    let mind_home = base.join("mind");
    let claude_home = base.join("claude");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::create_dir_all(&claude_home).unwrap();

    // SAFETY: ENV_LOCK is held.
    unsafe {
        std::env::remove_var("MIND_POLICY_FILE");
        std::env::remove_var("MIND_AGENT_HOMES");
    }

    // Same path twice: first carries [skill], second carries [agent].
    std::fs::write(
            mind_home.join("config.toml"),
            "lobes = [{ path = \"/c/dup\", kinds = [\"skill\"] }, { path = \"/c/dup\", kinds = [\"agent\"] }]\n",
        )
        .unwrap();

    let paths = Paths::new(mind_home, claude_home);
    let homes = paths.agent_homes().unwrap();
    assert_eq!(
        homes.len(),
        1,
        "same-path lobes must dedup to one entry: {homes:?}"
    );
    assert_eq!(homes[0].path, PathBuf::from("/c/dup"));
    assert_eq!(
        homes[0].kinds.as_deref(),
        Some([ItemKind::Skill].as_slice()),
        "first-seen kinds must win on a dedup collision: {homes:?}"
    );
    assert!(homes[0].admits(ItemKind::Skill));
    assert!(
        !homes[0].admits(ItemKind::Agent),
        "the losing entry's [agent] kind must not leak in"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// HARN-2: the codex and universal presets both resolve to the SAME lobe path
// (~/.agents). `preset_lobe` must produce identical paths for the two, which
// is what lets `agent_homes`/detect dedup collapse them. (The dedup itself is
// covered above and in the CLI detect tests; this pins the precondition.)
#[test]
fn codex_and_universal_presets_share_a_path() {
    // spec: HARN-2
    // spec: HARN-4
    let codex = Paths::preset_lobe("codex").unwrap();
    let universal = Paths::preset_lobe("universal").unwrap();
    assert_eq!(
        codex.path, universal.path,
        "codex and universal must resolve to the same ~/.agents path"
    );
    assert!(codex.path.ends_with(".agents"));
    // Both are skill-only.
    assert_eq!(codex.kinds.as_deref(), Some([ItemKind::Skill].as_slice()));
    assert_eq!(
        universal.kinds.as_deref(),
        Some([ItemKind::Skill].as_slice())
    );
}

// ---- resolve_lobe + Lobe::reachable tests --------------------------------

// resolve_lobe: a Global preset with no explicit base resolves under home (~).
#[test]
fn resolve_lobe_global_preset_defaults_to_home() {
    // spec: STO-16
    // spec: HARN-4
    let (lobe, preset) = resolve_lobe(None, Some("gemini"), None).unwrap();
    assert!(
        lobe.path.is_absolute(),
        "path must be absolute: {:?}",
        lobe.path
    );
    assert!(
        lobe.path.ends_with(".gemini/config"),
        "gemini lobe must be at home/.gemini/config: {:?}",
        lobe.path
    );
    assert_eq!(
        lobe.kinds.as_deref(),
        Some([ItemKind::Skill].as_slice()),
        "gemini lobe must be skill-only"
    );
    let p = preset.expect("gemini must return a preset");
    assert_eq!(p.name, "gemini");
    assert_eq!(p.scope, Scope::Global);
}

// resolve_lobe: a Project preset with no explicit base defaults to cwd.
#[test]
fn resolve_lobe_project_preset_defaults_to_cwd() {
    // spec: STO-16
    // spec: HARN-4
    let (lobe, preset) = resolve_lobe(None, Some("windsurf"), None).unwrap();
    let cwd = std::env::current_dir().unwrap();
    assert!(
        lobe.path.is_absolute(),
        "path must be absolute: {:?}",
        lobe.path
    );
    assert_eq!(
        lobe.path,
        cwd.join(".windsurf"),
        "windsurf lobe with no base must resolve to cwd/.windsurf"
    );
    assert_eq!(lobe.kinds.as_deref(), Some([ItemKind::Skill].as_slice()));
    let p = preset.expect("windsurf must return a preset");
    assert_eq!(p.scope, Scope::Project);
}

// resolve_lobe: an explicit base overrides the default for a Global preset.
#[test]
fn resolve_lobe_preset_with_explicit_base() {
    // spec: STO-16
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir = std::env::temp_dir().join(format!("mind-rl-base-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base_dir).unwrap();

    let (lobe, preset) =
        resolve_lobe(Some(base_dir.to_str().unwrap()), Some("gemini"), None).unwrap();
    assert_eq!(
        lobe.path,
        base_dir.join(".gemini/config"),
        "explicit base must override the home default for gemini"
    );
    let p = preset.unwrap();
    assert_eq!(p.name, "gemini");

    let _ = std::fs::remove_dir_all(&base_dir);
}

// resolve_lobe: --subdir without a preset uses the cwd as default base.
#[test]
fn resolve_lobe_subdir_defaults_base_to_cwd() {
    // spec: STO-16
    let (lobe, preset) = resolve_lobe(None, None, Some(".windsurf")).unwrap();
    let cwd = std::env::current_dir().unwrap();
    assert_eq!(
        lobe.path,
        cwd.join(".windsurf"),
        "--subdir with no base must use cwd"
    );
    assert_eq!(
        lobe.kinds.as_deref(),
        Some([ItemKind::Skill].as_slice()),
        "--subdir lobe must be skill-only"
    );
    assert!(
        preset.is_none(),
        "--subdir with no preset returns None preset"
    );
}

// resolve_lobe: --subdir with an explicit base joins base/subdir.
#[test]
fn resolve_lobe_subdir_with_explicit_base() {
    // spec: STO-16
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base_dir = std::env::temp_dir().join(format!("mind-rl-sub-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base_dir).unwrap();

    let (lobe, _) =
        resolve_lobe(Some(base_dir.to_str().unwrap()), None, Some(".myharness")).unwrap();
    assert_eq!(lobe.path, base_dir.join(".myharness"));
    assert_eq!(lobe.kinds.as_deref(), Some([ItemKind::Skill].as_slice()));

    let _ = std::fs::remove_dir_all(&base_dir);
}

// resolve_lobe: bare path add -- just a base, no preset or subdir.
#[test]
fn resolve_lobe_bare_path_add() {
    // spec: STO-16
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let lobe_dir = std::env::temp_dir().join(format!("mind-rl-bare-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&lobe_dir).unwrap();

    let (lobe, preset) = resolve_lobe(Some(lobe_dir.to_str().unwrap()), None, None).unwrap();
    assert_eq!(
        lobe.path, lobe_dir,
        "bare path add must use base as the lobe path"
    );
    assert_eq!(lobe.kinds, None, "bare path add must be all-kinds");
    assert!(preset.is_none());

    let _ = std::fs::remove_dir_all(&lobe_dir);
}

// resolve_lobe: no base, no preset, no subdir -> LobeTargetRequired.
#[test]
fn resolve_lobe_no_args_returns_lobe_target_required() {
    // spec: STO-16
    let err = resolve_lobe(None, None, None).unwrap_err();
    assert!(
        matches!(err, MindError::LobeTargetRequired),
        "no base/preset/subdir must be LobeTargetRequired: {err:?}"
    );
}

// resolve_lobe: explicit base that does not exist -> LobeBaseMissing.
#[test]
fn resolve_lobe_missing_base_returns_lobe_base_missing() {
    // spec: STO-56
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let missing = std::env::temp_dir().join(format!("mind-rl-missing-{}-{n}", std::process::id()));
    // Do NOT create missing.
    let err = resolve_lobe(Some(missing.to_str().unwrap()), Some("windsurf"), None).unwrap_err();
    assert!(
        matches!(err, MindError::LobeBaseMissing { .. }),
        "nonexistent explicit base must be LobeBaseMissing: {err:?}"
    );
    // Also for --subdir with a missing base.
    let err2 = resolve_lobe(Some(missing.to_str().unwrap()), None, Some(".ws")).unwrap_err();
    assert!(
        matches!(err2, MindError::LobeBaseMissing { .. }),
        "--subdir with nonexistent base must be LobeBaseMissing: {err2:?}"
    );
}

// Lobe::reachable: true when the parent exists, false when it doesn't.
#[test]
fn lobe_reachable_true_when_parent_exists() {
    // spec: STO-56
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-reach-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();

    // base exists -> lobe at base/.windsurf: parent (base) exists -> reachable.
    let lobe = Lobe {
        path: base.join(".windsurf"),
        kinds: Some(vec![ItemKind::Skill]),
    };
    assert!(
        lobe.reachable(),
        "lobe is reachable when its parent dir exists (STO-56)"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn lobe_reachable_false_when_parent_missing() {
    // spec: STO-56
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let vanished = std::env::temp_dir().join(format!("mind-gone-{}-{n}", std::process::id()));
    // Do NOT create vanished.
    let lobe = Lobe {
        path: vanished.join(".windsurf"),
        kinds: Some(vec![ItemKind::Skill]),
    };
    assert!(
        !lobe.reachable(),
        "lobe is unreachable when its parent dir is missing (STO-56)"
    );
}

/// STO-56 explicitly carves `link_into_new_lobes` OUT of the reachability
/// gate: it is the HARN-7/HARN-8 backfill path that runs when a lobe is
/// newly added (e.g. `config lobes add` or a preset base such as
/// `base/.gemini/config`), and at that moment the lobe's parent may not
/// exist yet -- gating there would suppress the very links the backfill
/// exists to create. This is a unit test (not an integration test in
/// `tests/`) because `link_into_new_lobes` is a `pub fn` in `src/install/links.rs`
/// (a module this shard does not own) and the crate ships no `[lib]`
/// target, so an integration test in `tests/` can only drive the compiled
/// `mind` binary as a subprocess -- it has no way to call a Rust function
/// directly. Any test in this single-binary crate can call another
/// module's `pub`/`pub(crate)` items via `crate::...` without editing that
/// module, so this unit test (here, in `src/paths.rs`, which owns
/// `Lobe::reachable`) is the reachable option that requires no edit to
/// `install.rs`.
#[test]
fn link_into_new_lobes_links_into_a_lobe_with_a_missing_parent() {
    // spec: STO-56
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-link-new-lobes-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();

    let mind_home = base.join("mind");
    mkdir_p(&mind_home).unwrap();
    // A real store copy for the item to be symlinked from.
    let store_rel = "store/skill/greet";
    let store_abs = mind_home.join(store_rel);
    std::fs::create_dir_all(&store_abs).unwrap();
    std::fs::write(store_abs.join("SKILL.md"), "---\ndescription: greet\n---\n").unwrap();

    let paths = Paths::new(mind_home.clone(), base.join("claude-unused"));

    let item = crate::manifest::InstalledItem {
        kind: ItemKind::Skill,
        name: "greet".to_string(),
        bare_name: "greet".to_string(),
        source: "test-source".to_string(),
        plugin: None,
        commit: "deadbeef".to_string(),
        hash: "abc123".to_string(),
        store: store_rel.to_string(),
        links: vec![], // empty: link_rel falls back to default_link_rel
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: None,
    };

    // A lobe whose PARENT directory does not exist -- freshly added, not yet
    // materialized on disk (e.g. a project that has not run `mkdir .windsurf`
    // yet, or a preset base backfill).
    let missing_parent = base.join("not-yet-created");
    let lobe = Lobe::all_kinds(missing_parent.join(".windsurf"));
    assert!(
        !lobe.reachable(),
        "sanity: the lobe's parent must genuinely be missing for this test"
    );

    let (created, failed) = crate::install::link_into_new_lobes(&paths, &item, &[lobe], false);

    assert!(
        failed.is_empty(),
        "link_into_new_lobes must not fail when the lobe's parent is missing \
             (STO-56 explicitly excludes this call site from the reachability gate): {failed:?}"
    );
    assert_eq!(
        created.len(),
        1,
        "exactly one link must be created: {created:?}"
    );
    let expected = missing_parent.join(".windsurf/skills/greet");
    assert_eq!(
        created[0], expected,
        "created link must be at the expected path"
    );
    assert!(
        expected.symlink_metadata().is_ok(),
        "the symlink must actually exist on disk at {expected:?} -- a regression that \
             added the STO-56 gate to link_into_new_lobes would silently create nothing here \
             while this whole test suite otherwise stays green (HARN-7 preset backfill)"
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn lobe_reachable_global_home_always_reachable() {
    // spec: STO-56
    // A global home like ~/.claude always has a parent (~) that exists.
    let home = dirs::home_dir().expect("home dir must exist in test env");
    let claude = home.join(".claude");
    let lobe = Lobe::all_kinds(claude);
    assert!(
        lobe.reachable(),
        "global home lobe parent (~) always exists (STO-56)"
    );
}

// resolve_lobe: devin/windsurf are Project; gemini/codex/universal/devin-cli
// are Global.
#[test]
fn preset_scope_assignments() {
    // spec: HARN-4
    assert_eq!(lookup_preset("gemini").unwrap().scope, Scope::Global);
    assert_eq!(lookup_preset("codex").unwrap().scope, Scope::Global);
    assert_eq!(lookup_preset("universal").unwrap().scope, Scope::Global);
    assert_eq!(lookup_preset("devin-cli").unwrap().scope, Scope::Global);
    assert_eq!(lookup_preset("devin").unwrap().scope, Scope::Project);
    assert_eq!(lookup_preset("windsurf").unwrap().scope, Scope::Project);
}

// HOME-7: an absolute manifest `store` routes to its extra home only when
// that home is allowed; any other absolute entry stays confined to the
// default store root, so uninstall's LIFE-44 check refuses it.
#[test]
fn item_store_root_is_an_allowed_home_or_the_default() {
    // spec: HOME-7
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-home-store-{}-{n}", std::process::id()));
    let mind_home = base.join("mind");
    let extra = base.join("extra");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("mind-homes = [{:?}]\n", extra.display().to_string()),
    )
    .unwrap();
    let paths = Paths::new(mind_home.clone(), base.join("claude"));

    let listed = extra.join("store/skill/alpha");
    assert_eq!(
        paths.store_root_of_item(&listed.display().to_string()),
        extra.join("store")
    );
    let unlisted = base.join("elsewhere/store/skill/alpha");
    assert_eq!(
        paths.store_root_of_item(&unlisted.display().to_string()),
        mind_home.join("store"),
        "an absolute store under no allowed home must not pick its own root"
    );
    assert_eq!(
        paths.store_root_of_item("store/skill/alpha"),
        mind_home.join("store")
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// Scratch space is the default home's `.tmp` when it is writable, else
/// the first writable extra home's.
#[cfg(unix)]
#[test]
fn scratch_dir_falls_back_to_a_writable_extra_home() {
    // spec: HOME-14
    use std::os::unix::fs::PermissionsExt;
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-home-scratch-{}-{n}", std::process::id()));
    let mind_home = base.join("mind");
    let extra = base.join("extra");
    std::fs::create_dir_all(&mind_home).unwrap();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("mind-homes = [{:?}]\n", extra.display().to_string()),
    )
    .unwrap();
    let paths = Paths::new(mind_home.clone(), base.join("claude"));
    assert_eq!(paths.scratch_dir().unwrap(), mind_home.join(".tmp"));
    assert!(
        std::fs::read_dir(mind_home.join(".tmp"))
            .unwrap()
            .next()
            .is_none(),
        "the probe file is removed"
    );

    let ro = std::fs::Permissions::from_mode(0o555);
    std::fs::set_permissions(mind_home.join(".tmp"), ro).unwrap();
    let read_only = std::fs::write(mind_home.join(".tmp/x"), b"").is_err();
    if read_only {
        assert_eq!(paths.scratch_dir().unwrap(), extra.join(".tmp"));
    }
    let rw = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(mind_home.join(".tmp"), rw).unwrap();
    let _ = std::fs::remove_dir_all(&base);
}
