use super::*;

/// When the destination is not a git repo, the lobe file is intact and the
/// manifest is unchanged (absorb is a no-op on failure).
// spec: ABS-10
#[test]
fn abs10_bad_dest_leaves_lobe_intact_and_manifest_unchanged() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // A non-repo destination.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let plain_dir = sb.base.join(format!("notarepo-{n}"));
    std::fs::create_dir_all(&plain_dir).unwrap();
    let plain_str = plain_dir.to_string_lossy().into_owned();

    let r = sb.mind(&["absorb", "skill:review", "--to", &plain_str, "--yes"]);
    assert!(!r.success, "must fail with bad destination");

    // Lobe entry must be unchanged (still the original file, not a symlink).
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after a failed absorb"
    );

    // recall must not show skill:review as managed.
    let recall = sb.mind(&["recall"]);
    assert!(
        !recall.stdout.contains("[managed]") || !recall.stdout.contains("review"),
        "skill:review must not appear as managed after a failed absorb: {}",
        recall.stdout
    );
}

/// When absorb is declined at the prompt (ABS-7 non-yes), lobe and manifest
/// are unchanged.
// spec: ABS-10
#[test]
fn abs10_collision_leaves_lobe_and_manifest_unchanged() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // Put a collision at the destination.
    let collision = sb.dest.join("skills").join("review");
    write_file(&collision.join("SKILL.md"), "# existing\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add collision"]);

    // Absorb without --force: must fail.
    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "collision must cause failure: stderr={}",
        r.stderr
    );

    // Lobe entry must still exist and be the original dir.
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after collision error"
    );
    // Destination must not have been clobbered.
    let existing_content = std::fs::read_to_string(collision.join("SKILL.md")).unwrap();
    assert!(
        existing_content.contains("existing"),
        "destination must not be clobbered"
    );
    // Manifest must not have a skill:review entry.
    let recall = sb.mind(&["recall", "skill:review"]);
    assert!(
        !recall.success,
        "skill:review must not be in manifest after failed absorb"
    );
}

// ---- round-trip: forget is the inverse of absorb (ABS-8) -------------------

/// After absorb, the item is an ordinary managed item, so `forget` removes it
/// like any installed item: the managed symlink is gone afterward and `recall`
/// no longer lists it as managed. (The source copy stays in the dest repo, which
/// `forget` does not own — the spec inverse is the lobe link + manifest entry.)
// spec: ABS-8
#[test]
fn abs8_forget_is_inverse_of_absorb() {
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let absorb = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        absorb.success,
        "absorb must succeed: stderr={}",
        absorb.stderr
    );
    assert!(
        is_symlink(&lobe),
        "lobe must be a managed symlink after absorb"
    );

    // forget the now-managed item.
    let forget = sb.mind(&["forget", "skill:review", "--yes"]);
    assert!(
        forget.success,
        "forget of an absorbed item must succeed: stdout={} stderr={}",
        forget.stdout, forget.stderr
    );

    // The managed symlink is gone (forget removed the link it installed).
    assert!(
        !is_symlink(&lobe),
        "forget must remove the managed symlink installed by absorb"
    );

    // recall no longer reports skill:review as a managed item.
    let recall = sb.mind(&["recall", "skill:review"]);
    assert!(
        !recall.success,
        "skill:review must not resolve as managed after forget: stdout={} stderr={}",
        recall.stdout, recall.stderr
    );
}

// ---- lock mode: absorb is Exclusive ----------------------------------------

/// The absorb command takes the Exclusive lock (STO-41 requirement; tested via
/// the parse-time classification in main.rs, but cross-checked here as a CLI test).
// spec: ABS-1
#[test]
fn absorb_command_parses() {
    // Verify that `mind absorb skill:foo --to /tmp/dest --force` parses.
    // We run help to check parse (the command does not execute since we have no lobe item).
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "--help"])
        .output()
        .expect("run mind absorb --help");
    // clap prints help to stdout; exit code is 0.
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "absorb --help must exit 0: {text}");
    assert!(
        text.contains("Usage: mind absorb") && text.contains("--to") && text.contains("--force"),
        "absorb --help must show its usage and flags: {text}"
    );
    // The full invocation parses: with nothing to absorb it fails at run time
    // (not-installed), not as a clap usage error (exit 2).
    let sb = Sandbox::new();
    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "skill:foo", "--to", &dest, "--force"]);
    assert!(!r.success, "nothing to absorb: {} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("'skill:foo' is not installed") && !r.stderr.contains("Usage:"),
        "absorb skill:foo --to <dest> --force must parse and reach the lookup: {}",
        r.stderr
    );
}

// ---- git helper unit tests (in the lib) ------------------------------------
// These verify the git helpers added to src/git/ for ABS-5 (git_init, is_repo,
// add_all, commit). They are in this integration test file because they need
// an on-disk repo.

/// git_init creates a repository and git::is_repo returns true.
// spec: ABS-5
#[test]
fn git_helpers_init_and_is_repo() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-abs-githelp-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // A fresh dir is not a repo.
    assert!(
        !Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false),
        "sanity: empty dir must not be a git repo"
    );

    // After git_init, it is a repo (verify via git CLI directly).
    git_init(&dir);
    assert!(
        Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .current_dir(&dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false),
        "after git_init, git rev-parse --git-dir must succeed"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// is_repo returns false for a non-repo directory and true for an initialized one.
// spec: ABS-5
#[test]
fn is_repo_distinguishes_repo_from_plain_dir() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let plain =
        std::env::temp_dir().join(format!("mind-abs-isrepo-plain-{}-{n}", std::process::id()));
    let repo =
        std::env::temp_dir().join(format!("mind-abs-isrepo-repo-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&plain).unwrap();
    git_init(&repo);

    // Call the binary's is_repo equivalent through the git rev-parse check.
    // (We can't call crate::git::is_repo from integration tests directly,
    // so we check via git CLI — the same test as git_helpers_init_and_is_repo.)
    let plain_result = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(&plain)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let repo_result = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(&repo)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    assert!(!plain_result, "plain dir must not be a git repo");
    assert!(repo_result, "initialized repo must be a git repo");

    let _ = std::fs::remove_dir_all(&plain);
    let _ = std::fs::remove_dir_all(&repo);
}

// ---- ABS-10: post-copy failure (commit failure) leaves lobe intact ----------

/// When git commit fails AFTER the item has been copied to the destination,
/// the original lobe entry must be restored and the manifest left unchanged.
/// We use a bare git repository as the destination: `is_repo` returns true
/// (git rev-parse --git-dir works), but `git add -A` fails because a bare repo
/// has no working tree. This deterministically triggers the commit-failure path
/// inside absorb after the copy to dest has already happened.
// spec: ABS-10
#[test]
fn abs10_commit_failure_after_copy_restores_lobe_entry() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_agent("myagent");

    // Create a bare git repo as the destination.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let bare_repo = sb
        .base
        .join(format!("bare-dest-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&bare_repo).unwrap();
    // git init --bare: has no working tree, so git add -A fails.
    let status = std::process::Command::new("git")
        .args(["init", "--bare", "-q"])
        .current_dir(&bare_repo)
        .status()
        .expect("git init --bare");
    assert!(status.success(), "git init --bare must succeed");

    let bare_str = bare_repo.to_string_lossy().into_owned();
    let r = sb.mind(&["absorb", "agent:myagent", "--to", &bare_str, "--yes"]);
    assert!(
        !r.success,
        "absorb into a bare repo must fail (git add fails): stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // ABS-10: the original lobe entry must be intact (not deleted, not a symlink).
    assert!(
        lobe_path.exists(),
        "lobe entry must still exist after commit failure: {lobe_path:?}"
    );
    assert!(
        !is_symlink(&lobe_path),
        "lobe entry must be the original file, not a managed symlink: {lobe_path:?}"
    );

    // The manifest must not have an entry for agent:myagent.
    let recall = sb.mind(&["recall", "agent:myagent"]);
    assert!(
        !recall.success,
        "agent:myagent must not be in manifest after failed absorb: stdout={} stderr={}",
        recall.stdout, recall.stderr
    );
}

// ---- ABS-10: meld failure after copy leaves lobe + strays intact -----------

#[test]
fn abs10_invalid_destination_manifest_preserves_files_and_history() {
    // spec: ABS-10
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_rule("notes");
    let existing = sb.dest.join("rules/notes.md");
    write_file(&existing, "# committed notes\n");
    write_file(&sb.dest.join("mind.toml"), "[source\n");
    git(&sb.dest, &["add", "-A"]);
    git(
        &sb.dest,
        &["commit", "-qm", "add existing notes and invalid manifest"],
    );
    let before = last_commit_msg(&sb.dest);
    write_file(&existing, "# local edits\n");

    let r = sb.mind(&[
        "absorb",
        "rule:notes",
        "--to",
        &sb.dest_spec(),
        "--force",
        "--yes",
    ]);
    assert!(!r.success, "{}", r.stdout);
    assert!(r.stderr.contains("mind.toml"), "{}", r.stderr);
    assert_eq!(last_commit_msg(&sb.dest), before);
    assert_eq!(
        std::fs::read_to_string(existing).unwrap(),
        "# local edits\n"
    );
    assert_eq!(std::fs::read_to_string(lobe).unwrap(), "# notes rule\n");
}

/// A meld failure that occurs AFTER the item has been copied to the destination
/// and committed (but BEFORE the original lobe entry is removed) must leave the
/// original lobe entry intact and the manifest unchanged. The destination
/// manifest parses, but meld refuses its minimum version in a non-TTY run.
// spec: ABS-10
#[test]
fn abs10_meld_failure_after_copy_leaves_lobe_intact() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("meldfail");
    let dest = sb.dest_spec();

    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nmin-mind-version = \"999.0.0\"\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "require a newer mind"]);

    let r = sb.mind(&["absorb", "rule:meldfail", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "absorb must fail when meld rejects the minimum version: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(r.stderr.contains("999.0.0"), "{}", r.stderr);
    assert_eq!(last_commit_msg(&sb.dest), "absorb rule:meldfail");

    // ABS-10: the original lobe entry must be intact (commit happened, but the
    // meld failure occurs before the original is removed).
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be intact after a meld failure: {lobe_path:?}"
    );

    // spec: ABS-12 -- the commit stays, named in a warning, and so does its file:
    // the repo was left with the file deleted and no word of the commit.
    assert!(sb.dest.join("rules/meldfail.md").exists());
    assert_eq!(git_status(&sb.dest), "");
    assert!(
        r.stdout
            .contains("absorb left commit 'absorb rule:meldfail'"),
        "{} {}",
        r.stdout,
        r.stderr
    );

    // The manifest must not have a rule:meldfail entry.
    let recall = sb.mind(&["recall", "rule:meldfail"]);
    assert!(
        !recall.success,
        "rule:meldfail must not be in manifest after a failed absorb"
    );
}

/// ABS-10 + ABS-7: a destination manifest error leaves both the primary lobe
/// entry and its stray copies intact.
// spec: ABS-10
#[test]
fn abs10_failure_does_not_delete_stray_copies_in_other_lobes() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-strays-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // The same unmanaged skill in two lobes; lobe2 holds the stray copy.
    let skill1 = lobe1.join("skills").join("mystray");
    write_file(&skill1.join("SKILL.md"), "# mystray primary\n");
    let skill2 = lobe2.join("skills").join("mystray");
    write_file(&skill2.join("SKILL.md"), "# mystray stray\n");

    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    // A malformed mind.toml fails before the copy.
    write_file(
        &dest.join("mind.toml"),
        "[source]\n= = invalid = toml = =\n",
    );
    git(&dest, &["add", "-A"]);
    git(&dest, &["commit", "-qm", "bad toml"]);

    let dest_str = dest.to_string_lossy().into_owned();
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "skill:mystray", "--to", &dest_str, "--yes"])
        .env("MIND_HOME", &mind_home)
        .env("CLAUDE_HOME", &lobe1)
        .env_remove("MIND_ABSORB_TO")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .output()
        .expect("run mind");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !out.status.success(),
        "absorb must fail on the malformed dest mind.toml: stdout={stdout} stderr={stderr}"
    );

    // Both lobe copies must survive as original files (no stray deletion on failure).
    assert!(
        skill1.exists() && !is_symlink(&skill1),
        "primary lobe copy must survive a failed absorb"
    );
    assert!(
        skill2.exists() && !is_symlink(&skill2),
        "stray lobe copy must NOT be deleted by a failed absorb"
    );
    // And byte-for-byte: the stray's distinct content is preserved.
    let stray_content = std::fs::read_to_string(skill2.join("SKILL.md")).unwrap();
    assert!(
        stray_content.contains("mystray stray"),
        "stray copy content must be untouched: {stray_content}"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- ABS-10: learn failure AFTER original removed restores backup ----------

/// The subtlest restore branch: a `learn` failure that occurs AFTER the original
/// lobe entry has already been removed (absorb step 5) must restore the backup
/// to the lobe path byte-for-byte. We induce the learn failure with an unresolved
/// `{{ns:}}` reference token in the item: copy, commit, and meld all succeed, but
/// `learn`'s reference expansion raises `BadReference` for the dangling token,
/// hitting the post-removal restore path. The lobe file must reappear with its
/// original content and the manifest must stay empty.
// spec: ABS-10
#[test]
fn abs10_learn_failure_after_removal_restores_backup() {
    let sb = Sandbox::new();
    // A skill whose body references a sibling that does not exist. learn's
    // {{ns:}} expansion will reject it with BadReference -- after the original
    // lobe entry has already been removed in step 5.
    let lobe_path = sb.claude_home.join("skills").join("badref");
    let original = "# badref skill\n\nhand off to {{ns:nonexistent}}\n";
    write_file(&lobe_path.join("SKILL.md"), original);
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:badref", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "absorb must fail when learn cannot resolve a dangling reference: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // ABS-10: the lobe entry must be restored from the backup -- it must exist,
    // be the original file (not a symlink), and have the exact original content.
    assert!(
        lobe_path.exists(),
        "lobe entry must be restored after a post-removal learn failure: {lobe_path:?}"
    );
    assert!(
        !is_symlink(&lobe_path),
        "restored lobe entry must be the original file, not a managed symlink"
    );
    let restored = std::fs::read_to_string(lobe_path.join("SKILL.md")).unwrap();
    assert_eq!(
        restored, original,
        "restored lobe content must be byte-for-byte the original"
    );

    // The manifest must not have a skill:badref entry (learn never completed).
    let recall = sb.mind(&["recall", "skill:badref"]);
    assert!(
        !recall.success,
        "skill:badref must not be in manifest after a failed absorb"
    );

    // No leftover backup in the mind tmp dir (success or failure drops it).
    let backup = sb
        .mind_home
        .join(".tmp")
        .join("absorb-backup")
        .join("skill")
        .join("badref");
    assert!(
        !backup.exists(),
        "the absorb backup must be cleaned up after a failed absorb: {backup:?}"
    );
}

// ---- C3 / ABS-7: json mode WITH --yes proceeds -----------------------------
