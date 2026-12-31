use super::*;

/// `--json --yes` must bypass the ABS-7 destructive-confirm gate and complete
/// the absorb. The json refusal is only for the missing-confirmation case; an
/// explicit `--yes` is the documented bypass and must still work under json.
// spec: ABS-7
#[test]
fn abs7_json_mode_with_yes_proceeds() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("jsonyes");
    let dest = sb.dest_spec();

    let r = sb.mind(&["--json", "--yes", "absorb", "skill:jsonyes", "--to", &dest]);
    assert!(
        r.success,
        "absorb --json --yes must proceed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The lobe path is now a managed symlink (absorb completed).
    assert!(
        is_symlink(&lobe_path),
        "lobe must be a managed symlink after absorb --json --yes"
    );
    // The item is in the manifest.
    let recall = sb.mind(&["recall", "skill:jsonyes"]);
    assert!(
        recall.success,
        "skill:jsonyes must be installed after absorb --json --yes: {}",
        recall.stdout
    );
}

// ---- C5: legitimate nested scan root works ---------------------------------

/// A destination whose `mind.toml` declares a legitimate nested scan root
/// (`roots = ["sub"]`, fully contained in the repo) must NOT be rejected: the
/// containment check is only meant to reject escapes. The item lands under the
/// nested root's convention path and absorb completes.
// spec: ABS-10
#[test]
fn c5_legitimate_nested_root_is_accepted() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("nestedok");
    let dest = sb.dest_spec();

    // Declare a nested scan root that exists within the repo.
    std::fs::create_dir_all(sb.dest.join("sub")).unwrap();
    write_file(&sb.dest.join("mind.toml"), "[source]\nroots = [\"sub\"]\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add nested root"]);

    let r = sb.mind(&["absorb", "rule:nestedok", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb into a legitimate nested root must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The item file landed under the nested root's rules dir.
    let landed = sb.dest.join("sub").join("rules").join("nestedok.md");
    assert!(
        landed.exists(),
        "item must land under the nested scan root: {landed:?}"
    );
    // The lobe is now a managed symlink.
    assert!(
        is_symlink(&lobe_path),
        "lobe must be a managed symlink after absorb into a nested root"
    );
}

/// A destination spelled through a symlink takes the item in a scan root that
/// `absorb` has to create.
// spec: ABS-18
#[test]
fn a_symlinked_destination_gets_a_scan_root_that_does_not_exist_yet() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("viasymlink");
    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nroots = [\"library\"]\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "declare a scan root"]);
    let link = sb.base.join("dest-link");
    std::os::unix::fs::symlink(&sb.dest, &link).unwrap();

    let link = link.to_string_lossy().into_owned();
    let r = sb.mind(&["absorb", "rule:viasymlink", "--to", &link, "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(sb.dest.join("library/rules/viasymlink.md").is_file());
    assert!(is_symlink(&lobe_path), "the lobe entry is a managed link");
}

// ---- C5: escaping scan root that exists on disk ------------------------------

/// An escaping root that exists is refused like the missing one of
/// `c5_dest_roots_escaping_repo_is_error_nothing_moved`, and nothing is written
/// to it.
// spec: ABS-10
#[test]
fn c5_escaping_root_that_exists_on_disk_is_rejected() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("escapereal");
    let dest = sb.dest_spec();

    // Create the escape-target directory OUTSIDE the repo.
    let outside = sb.base.join("outside-real");
    std::fs::create_dir_all(&outside).unwrap();

    // Point roots at it via a relative path that climbs out of the repo.
    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nroots = [\"../outside-real\"]\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add existing escaping root"]);

    let r = sb.mind(&["absorb", "rule:escapereal", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "an existing escaping root must be rejected: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe entry must be untouched (rejection happens before any move).
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be unchanged after escaping-root rejection: {lobe_path:?}"
    );
    // Nothing must have been written into the escape target.
    let leaked = outside.join("rules").join("escapereal.md");
    assert!(
        !leaked.exists(),
        "nothing must be written outside the repo: {leaked:?}"
    );
    // The manifest must not have a rule:escapereal entry.
    let recall = sb.mind(&["recall", "rule:escapereal"]);
    assert!(
        !recall.success,
        "rule:escapereal must not be in manifest after rejection"
    );
}

// ---- C3 / ABS-7: json mode without --yes is ConfirmationRequired -----------

/// Under --json without --yes, when stray copies exist (multi-lobe), absorb must
/// return ConfirmationRequired rather than silently proceeding. json mode is
/// treated as non-interactive for destructive confirmations.
///
/// The test fixture uses a non-TTY process (piped stdin/stdout), which is the
/// same non-interactive context CI and automation use. The json flag must refuse
/// regardless of TTY status.
// spec: ABS-7
#[test]
fn abs7_json_mode_without_yes_when_stray_copies_is_confirmation_required() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-json-c3-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // Place the same unmanaged skill in both lobes (so there are stray copies
    // to trigger the ABS-7 destructive-confirm path).
    let skill1 = lobe1.join("skills").join("myjson");
    write_file(&skill1.join("SKILL.md"), "# myjson\n");
    let skill2 = lobe2.join("skills").join("myjson");
    write_file(&skill2.join("SKILL.md"), "# myjson\n");

    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    let dest_str = dest.to_string_lossy().into_owned();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_mind"))
        // --json flag but no --yes: destructive action must refuse.
        .args(["--json", "absorb", "skill:myjson", "--to", &dest_str])
        .env("MIND_HOME", &mind_home)
        .env("CLAUDE_HOME", &lobe1)
        .env_remove("MIND_ABSORB_TO")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .output()
        .expect("run mind");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();

    assert!(
        !out.status.success(),
        "absorb --json without --yes must fail when stray copies exist: stdout={stdout} stderr={stderr}"
    );
    // Under --json the ConfirmationRequired error goes to stdout as the CLI-181 envelope.
    // spec: CLI-181
    let v: serde_json::Value = serde_json::from_str(stdout.trim())
        .unwrap_or_else(|e| panic!("stdout must be a JSON error envelope, got {e}: {stdout:?}"));
    assert_eq!(v["schema"], 1, "schema must be 1: {stdout}");
    assert_eq!(
        v["error"]["kind"], "confirmation-required",
        "kind must be confirmation-required: {stdout}"
    );

    // Nothing must have been moved: both lobe entries must be original files.
    assert!(
        skill1.exists() && !is_symlink(&skill1),
        "lobe1 skill must be unchanged"
    );
    assert!(
        skill2.exists() && !is_symlink(&skill2),
        "lobe2 skill must be unchanged"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- C3 / ABS-7: single-lobe json mode without --yes is also guarded -------

/// Even in the single-lobe case (no stray copies), --json without --yes must
/// still refuse with ConfirmationRequired, because json is always non-interactive.
// spec: ABS-7
#[test]
fn abs7_json_mode_single_lobe_without_yes_is_confirmation_required() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("solo");
    let dest = sb.dest_spec();

    // Single lobe: no stray copies. Still json mode must refuse without --yes.
    let r = sb.mind(&["--json", "absorb", "skill:solo", "--to", &dest]);
    assert!(
        !r.success,
        "--json without --yes must fail even with single lobe: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // Under --json the ConfirmationRequired error goes to stdout as the CLI-181 envelope.
    // spec: CLI-181
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout must be a JSON error envelope, got {e}: {:?}",
            r.stdout
        )
    });
    assert_eq!(v["schema"], 1, "schema must be 1: {}", r.stdout);
    assert_eq!(
        v["error"]["kind"], "confirmation-required",
        "kind must be confirmation-required: {}",
        r.stdout
    );
    // Lobe must be unchanged.
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe must be unchanged after json refusal"
    );
}

// ---- C4: absorb --json emits structured result (ABS-11) ---------------------

/// `absorb --yes --json` must emit exactly one JSON object with the fields
/// mandated by ABS-11: action "absorb", outcome "absorbed", and a `key` field
/// set to the effective `kind:name` the item is now managed under.
// spec: ABS-11
#[test]
fn absorb_json_emits_structured_result() {
    let sb = Sandbox::new();
    let dest = sb.dest_spec();

    // Place an unmanaged agent and absorb it with --yes --json.
    sb.place_unmanaged_agent("jsonagent");
    let r = sb.mind(&[
        "--json",
        "absorb",
        "agent:jsonagent",
        "--to",
        &dest,
        "--yes",
    ]);
    assert!(
        r.success,
        "absorb --yes --json must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // Stdout must be exactly one parseable JSON object.
    let v: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "absorb --yes --json stdout must be one valid JSON object, got error {e}: '{}'",
            r.stdout
        )
    });
    assert_eq!(v["action"], "absorb", "action must be 'absorb': {v}");
    assert_eq!(v["outcome"], "absorbed", "outcome must be 'absorbed': {v}");
    let key = v["key"]
        .as_str()
        .unwrap_or_else(|| panic!("key field must be a string: {v}"));
    assert!(
        key.contains("agent") && key.contains("jsonagent"),
        "key must encode the managed kind:name (agent:jsonagent): '{key}'"
    );
}

// ---- C5: dest mind.toml roots escaping the repo => error --------------------

/// When the destination's mind.toml declares a `roots` entry that escapes the
/// repo directory (e.g. `../../outside`), absorb must error before any filesystem
/// mutation. Nothing must be moved and the lobe entry must be intact.
// spec: ABS-10
#[test]
fn c5_dest_roots_escaping_repo_is_error_nothing_moved() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("escaperule");
    let dest = sb.dest_spec();

    // Write a mind.toml whose roots entry escapes the repo.
    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nroots = [\"../../outside\"]\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add escaping roots"]);

    let r = sb.mind(&["absorb", "rule:escaperule", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "a dest with escaping roots must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe entry must be intact (nothing was moved).
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be unchanged after escaping-roots error: {lobe_path:?}"
    );

    // The manifest must not have a rule:escaperule entry.
    let recall = sb.mind(&["recall", "rule:escaperule"]);
    assert!(
        !recall.success,
        "rule:escaperule must not be in manifest after failed absorb"
    );
}

/// A learn failure after the dest commit and a fresh meld restores the lobe
/// entry, unregisters the source this absorb call melded, and names the
/// residual dest commit in a warning.
// spec: ABS-12
#[test]
fn abs12_learn_failure_restores_lobe_and_unregisters_fresh_meld() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("probe");
    let original = std::fs::read_to_string(lobe_path.join("SKILL.md")).unwrap();
    let dest = sb.dest_spec();

    // An authoritative mind.toml whose [discover] skill glob matches nothing:
    // the absorbed skill is committed into dest but never offered by the
    // catalog, so the learn step fails after the commit and the fresh meld.
    // Committed here: absorb commits only the item's own path (ABS-13).
    write_file(
        &sb.dest.join("mind.toml"),
        "[discover.skills]\ninclude = [\"nomatch/*/SKILL.md\"]\n",
    );
    git(&sb.dest, &["add", "mind.toml"]);
    git(&sb.dest, &["commit", "-qm", "discover nothing"]);

    let r = sb.mind(&["absorb", "skill:probe", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "absorb must fail when learn cannot resolve the item: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe entry is restored as a real file (ABS-10), same content.
    assert!(
        lobe_path.exists() && !is_symlink(&lobe_path),
        "lobe entry must be restored after the failed learn: {lobe_path:?}"
    );
    assert_eq!(
        std::fs::read_to_string(lobe_path.join("SKILL.md")).unwrap(),
        original,
        "restored lobe content must match the original"
    );

    // The dest source registered by this call is unregistered again.
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains("personal"),
        "the freshly-melded dest source must be unregistered after the \
         failed learn: {}",
        sources.stdout
    );

    // The dest commit is left in place and named in a warning.
    assert_eq!(
        last_commit_msg(&sb.dest),
        "absorb skill:probe",
        "the dest commit must be left in place"
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("absorb left commit 'absorb skill:probe'"),
        "the residual commit must be named in a warning: {combined}"
    );
}

/// Files changed in the commit at `rev` in `dir`, one per line.
fn commit_files(dir: &Path, rev: &str) -> String {
    let out = Command::new("git")
        .args(["show", "--name-only", "--pretty=format:", rev])
        .current_dir(dir)
        .output()
        .expect("git show");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

// ---- ABS-13: the commit holds only the item ------------------------------------

/// Unrelated changes in the destination repo stay out of absorb's commit.
// spec: ABS-13
#[test]
fn abs13_commit_holds_only_the_absorbed_item() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    write_file(&sb.dest.join(".env"), "TOKEN=secret\n");
    write_file(&sb.dest.join("README.md"), "# personal\nedited\n");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb failed: {} {}", r.stdout, r.stderr);

    assert_eq!(commit_files(&sb.dest, "HEAD"), "skills/review/SKILL.md");
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&sb.dest)
        .output()
        .unwrap();
    let status = String::from_utf8(status.stdout).unwrap();
    assert!(
        status.contains("?? .env"),
        "untracked file left alone: {status}"
    );
    assert!(
        status.contains(" M README.md"),
        "edit left uncommitted: {status}"
    );
}

// ---- ABS-14: symlinks ----------------------------------------------------------

/// A symlink inside the item is refused before anything reaches the
/// destination: no copy of its target, no commit, the lobe entry untouched.
// spec: ABS-14 ABS-10
#[test]
fn abs14_nested_symlink_is_refused_before_any_copy() {
    let sb = Sandbox::new();
    let secret_dir = sb.base.join("secrets");
    write_file(&secret_dir.join("id_rsa"), "PRIVATE KEY\n");
    let lobe_path = sb.place_unmanaged_skill("leaky");
    std::os::unix::fs::symlink(&secret_dir, lobe_path.join("data")).unwrap();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:leaky", "--to", &dest, "--yes"]);
    assert!(!r.success, "absorb must refuse: {} {}", r.stdout, r.stderr);
    assert!(
        format!("{}{}", r.stdout, r.stderr).contains("must not contain symlinks"),
        "the refusal should name the symlink: {} {}",
        r.stdout,
        r.stderr
    );
    assert!(
        !sb.dest.join("skills/leaky").exists(),
        "nothing may be written to the destination"
    );
    assert_eq!(
        last_commit_msg(&sb.dest),
        "init",
        "nothing may be committed"
    );
    assert!(lobe_path.join("SKILL.md").is_file(), "lobe entry kept");
    assert!(
        is_symlink(&lobe_path.join("data")),
        "lobe entry kept as it was"
    );
}

/// A lobe entry that is itself a symlink is absorbed by its target's content.
// spec: ABS-14
#[test]
fn abs14_top_level_symlink_is_absorbed_by_content() {
    let sb = Sandbox::new();
    let real = sb.base.join("dev").join("review");
    write_file(&real.join("SKILL.md"), "# review skill\n");
    std::fs::create_dir_all(sb.claude_home.join("skills")).unwrap();
    std::os::unix::fs::symlink(&real, sb.claude_home.join("skills/review")).unwrap();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb failed: {} {}", r.stdout, r.stderr);
    let copied = sb.dest.join("skills/review/SKILL.md");
    assert!(
        std::fs::symlink_metadata(&copied).is_ok_and(|m| m.file_type().is_file()),
        "the target's content is copied in as a real file"
    );
    assert_eq!(std::fs::read_to_string(copied).unwrap(), "# review skill\n");
    assert!(
        real.join("SKILL.md").is_file(),
        "the link target is untouched"
    );
}

/// A learn failure restores a symlinked lobe entry as the same symlink.
// spec: ABS-12
#[test]
fn abs12_learn_failure_restores_a_symlinked_entry_as_the_symlink() {
    let sb = Sandbox::new();
    let real = sb.base.join("dev").join("badref");
    write_file(
        &real.join("SKILL.md"),
        "# badref skill\n\nhand off to {{ns:nonexistent}}\n",
    );
    let lobe_path = sb.claude_home.join("skills").join("badref");
    std::fs::create_dir_all(lobe_path.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&real, &lobe_path).unwrap();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:badref", "--to", &dest, "--yes"]);
    assert!(!r.success, "learn must fail: {} {}", r.stdout, r.stderr);
    assert!(is_symlink(&lobe_path), "restored as a symlink, not a copy");
    assert_eq!(std::fs::read_link(&lobe_path).unwrap(), real);
    assert!(
        real.join("SKILL.md").is_file(),
        "the link target is untouched"
    );
}
