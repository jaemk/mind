use super::*;

/// `--to <path>` takes precedence over MIND_ABSORB_TO.
// spec: ABS-2
#[test]
fn abs2_to_flag_beats_env() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // Create a second dest to use as MIND_ABSORB_TO (it should not be used).
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let other_dest = sb.base.join(format!("other-dest-{n}"));
    git_init(&other_dest);

    let dest = sb.dest_spec();
    let other_dest_str = other_dest.to_string_lossy().into_owned();
    let r = sb.mind_env(
        &["absorb", "skill:review", "--to", &dest, "--yes"],
        &[("MIND_ABSORB_TO", &other_dest_str)],
    );
    assert!(
        r.success,
        "--to flag must take precedence over MIND_ABSORB_TO: stderr={}",
        r.stderr
    );
    // Item moved to --to destination, not MIND_ABSORB_TO.
    let skill_in_dest = sb.dest.join("skills").join("review");
    assert!(
        skill_in_dest.exists(),
        "skill must be in --to destination, not the env destination: {skill_in_dest:?}"
    );
    let skill_in_other = other_dest.join("skills").join("review");
    assert!(
        !skill_in_other.exists(),
        "skill must NOT be in MIND_ABSORB_TO destination"
    );
}

/// MIND_ABSORB_TO is used when --to is absent and no config.absorb_to set.
// spec: ABS-2
#[test]
fn abs2_env_beats_config_absorb_to() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // A second dest for config.absorb_to — should not be used.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let config_dest = sb.base.join(format!("config-dest-{n}"));
    git_init(&config_dest);

    // Write a config.toml with absorb_to pointing at config_dest.
    let config_path = sb.mind_home.join("config.toml");
    std::fs::create_dir_all(&sb.mind_home).unwrap();
    std::fs::write(
        &config_path,
        format!("absorb_to = \"{}\"\n", config_dest.to_string_lossy()),
    )
    .unwrap();

    // MIND_ABSORB_TO points at the real dest — should win.
    let dest = sb.dest_spec();
    let r = sb.mind_env(
        &["absorb", "skill:review", "--yes"],
        &[("MIND_ABSORB_TO", &dest)],
    );
    assert!(
        r.success,
        "MIND_ABSORB_TO must beat config.absorb_to: stderr={}",
        r.stderr
    );
    let skill_in_dest = sb.dest.join("skills").join("review");
    assert!(
        skill_in_dest.exists(),
        "skill must be in MIND_ABSORB_TO destination"
    );
    let skill_in_config = config_dest.join("skills").join("review");
    assert!(
        !skill_in_config.exists(),
        "skill must NOT be in config.absorb_to destination"
    );
}

/// config.absorb_to is used when neither --to nor MIND_ABSORB_TO is set.
// spec: ABS-2
#[test]
fn abs2_config_absorb_to_is_used_as_fallback() {
    let sb = Sandbox::new();
    sb.place_unmanaged_rule("style");

    let dest = sb.dest_spec();
    // Write config.toml with absorb_to.
    std::fs::create_dir_all(&sb.mind_home).unwrap();
    std::fs::write(
        sb.mind_home.join("config.toml"),
        format!("absorb_to = \"{dest}\"\n"),
    )
    .unwrap();

    let r = sb.mind(&["absorb", "rule:style", "--yes"]);
    assert!(
        r.success,
        "config.absorb_to must be used as fallback: stderr={}",
        r.stderr
    );
    let rule_in_dest = sb.dest.join("rules").join("style.md");
    assert!(
        rule_in_dest.exists(),
        "rule must land in config.absorb_to destination"
    );
}

// ---- ABS-15: a relative destination ----------------------------------------

/// A bare relative path is a directory under the working directory, from the
/// flag and from the variable.
// spec: ABS-15 ABS-2
#[test]
fn abs15_a_bare_relative_destination_is_a_directory() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    sb.place_unmanaged_rule("style");
    let mind = |args: &[&str], env: Option<&str>| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mind"));
        cmd.args(args)
            .current_dir(&sb.base)
            .env("MIND_HOME", &sb.mind_home)
            .env("CLAUDE_HOME", &sb.claude_home)
            .env_remove("MIND_ABSORB_TO")
            .stdin(Stdio::null());
        if let Some(to) = env {
            cmd.env("MIND_ABSORB_TO", to);
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    mind(
        &["absorb", "skill:review", "--to", "personal", "--yes"],
        None,
    );
    mind(&["absorb", "rule:style", "--yes"], Some("personal"));
    assert!(sb.dest.join("skills/review/SKILL.md").is_file());
    assert!(sb.dest.join("rules/style.md").is_file());
    assert!(is_symlink(&sb.claude_home.join("skills/review")));
    assert!(is_symlink(&sb.claude_home.join("rules/style.md")));
}

// ---- ABS-16: the recorded commit -------------------------------------------

/// An item absorbed into a directory that is already a source is recorded at
/// the commit that added it, like the first one.
// spec: ABS-16
#[test]
fn abs16_a_second_absorb_records_its_own_commit() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    sb.place_unmanaged_rule("style");
    let dest = sb.dest_spec();
    for item in ["skill:review", "rule:style"] {
        let r = sb.mind(&["absorb", item, "--to", &dest, "--yes"]);
        assert!(r.success, "{} {}", r.stdout, r.stderr);
        let head = Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&sb.dest)
            .output()
            .unwrap();
        let head = String::from_utf8(head.stdout).unwrap();
        let manifest = std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&manifest).unwrap();
        assert_eq!(manifest["items"][item]["commit"], head.trim(), "{item}");
        let sources = std::fs::read_to_string(sb.mind_home.join("sources.json")).unwrap();
        assert!(sources.contains(head.trim()), "{item}: {sources}");
    }
}

// ---- ABS-3: non-TTY, none set => NoAbsorbDestination -----------------------

/// `--yes` does not stand in for a destination, and the error says what does.
// spec: ABS-3
#[test]
fn abs3_yes_and_json_without_a_destination_name_the_ways_to_set_one() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let r = sb.mind(&["absorb", "skill:review", "--yes"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    for way in ["--to", "absorb-to", "MIND_ABSORB_TO"] {
        assert!(r.stderr.contains(way), "{way}: {}", r.stderr);
    }
    assert!(!r.stderr.contains("--yes"), "{}", r.stderr);
    let r = sb.mind(&["absorb", "skill:review", "--yes", "--json"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        format!("{}{}", r.stdout, r.stderr).contains("\"no-absorb-destination\""),
        "{} {}",
        r.stdout,
        r.stderr
    );
    assert!(!sb.mind_home.join("personal").exists());
}

/// A non-TTY run with no destination configured fails and changes nothing.
// spec: ABS-3
#[test]
fn abs3_non_tty_no_dest_is_refused() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    // No --to, no MIND_ABSORB_TO, no config.absorb_to.
    // The test harness drives stdin as piped (non-TTY).
    let r = sb.mind(&["absorb", "skill:review"]);
    assert!(
        !r.success,
        "non-TTY with no dest must fail: stderr={}",
        r.stderr
    );
    assert!(
        r.stderr.contains("no destination to absorb into"),
        "error must say that no destination is set: {}",
        r.stderr
    );
    // Lobe entry must still exist (nothing changed).
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe entry must be unchanged after a refused absorb"
    );
}

// ---- ABS-4: only interactive destination triggers the save prompt ----------

/// When --to supplies the destination, no save-to-config prompt is given.
/// We verify by checking config.toml is NOT created/modified after --to absorb.
// spec: ABS-4
#[test]
fn abs4_to_flag_dest_does_not_save_absorb_to() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // No config.toml exists before absorb.
    let config_path = sb.mind_home.join("config.toml");
    assert!(
        !config_path.exists(),
        "sanity: config.toml must not exist before absorb"
    );

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb must succeed: stderr={}", r.stderr);

    // config.toml may have been created by the layout setup, but if it was it
    // must NOT contain absorb_to.
    if config_path.exists() {
        let contents = std::fs::read_to_string(&config_path).unwrap();
        assert!(
            !contents.contains("absorb_to"),
            "--to destination must not save absorb_to in config: {contents}"
        );
    }
}

// ---- ABS-5: destination must be a git repo; commit message ----------------

/// The built-in ~/.mind/personal is created and git-init'd on demand when
/// selected interactively. Here we test that when the dest already exists as a
/// git repo, absorb commits with the expected message `absorb <kind>:<name>`.
// spec: ABS-5
#[test]
fn abs5_commit_message_is_absorb_kind_name() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb must succeed: stderr={}", r.stderr);

    let msg = last_commit_msg(&sb.dest);
    assert_eq!(
        msg, "absorb skill:review",
        "commit message must be 'absorb skill:review', got: {msg}"
    );
}

/// A --to path that is not a git repository is an error (DestinationNotRepo).
// spec: ABS-5
#[test]
fn abs5_non_repo_dest_is_error() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // A plain directory (not a git repo).
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let plain_dir = sb.base.join(format!("notarepo-{n}"));
    std::fs::create_dir_all(&plain_dir).unwrap();
    let plain_str = plain_dir.to_string_lossy().into_owned();

    let r = sb.mind(&["absorb", "skill:review", "--to", &plain_str, "--yes"]);
    assert!(
        !r.success,
        "a non-repo destination must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("not a git repository"),
        "error must mention not a git repository: {}",
        r.stderr
    );
    // Lobe must be unchanged.
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after failed absorb"
    );
}

// ---- ABS-6: collision errors; --force overwrites --------------------------

/// A kind:name collision at the destination errors without --force.
// spec: ABS-6
#[test]
fn abs6_collision_without_force_is_error() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // Create a collision at the destination convention path.
    let collision = sb.dest.join("skills").join("review");
    write_file(&collision.join("SKILL.md"), "# existing skill\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add existing skill"]);

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "collision without --force must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("already has"),
        "error must mention collision: {}",
        r.stderr
    );
    // The original lobe entry must be untouched (ABS-10).
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after a collision error"
    );
    // The destination must not have been clobbered.
    let dest_content = std::fs::read_to_string(collision.join("SKILL.md")).unwrap();
    assert!(
        dest_content.contains("existing skill"),
        "destination must not be clobbered: {dest_content}"
    );
}

/// With --force, a collision is overwritten: the destination content is REPLACED
/// (not merged), so a file present only in the old destination copy is gone.
// spec: ABS-6
#[test]
fn abs6_collision_with_force_overwrites() {
    let sb = Sandbox::new();
    // The lobe skill carries a distinctive marker so we can confirm it replaced
    // the destination content.
    let lobe_skill = sb.claude_home.join("skills").join("review");
    write_file(&lobe_skill.join("SKILL.md"), "# LOBE VERSION\n");

    let dest = sb.dest_spec();

    // Create a collision whose dir has BOTH a different SKILL.md and an extra
    // file that exists only in the old destination copy.
    let collision = sb.dest.join("skills").join("review");
    write_file(&collision.join("SKILL.md"), "# DEST VERSION\n");
    write_file(&collision.join("stale.txt"), "only in old dest\n");
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add existing"]);

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--force", "--yes"]);
    assert!(
        r.success,
        "absorb --force must overwrite collision: stderr={}",
        r.stderr
    );
    // The lobe is now a managed symlink.
    let lobe = sb.claude_home.join("skills").join("review");
    assert!(
        is_symlink(&lobe),
        "lobe must be a managed symlink after --force absorb"
    );

    // The destination content is the LOBE version (replaced), not merged.
    let dest_skill = std::fs::read_to_string(collision.join("SKILL.md")).unwrap();
    assert!(
        dest_skill.contains("LOBE VERSION"),
        "destination SKILL.md must be the absorbed lobe version: {dest_skill}"
    );
    // The stale file that existed only in the old dest copy must be gone
    // (overwrite is a replace of the whole convention path, not a merge).
    assert!(
        !collision.join("stale.txt").exists(),
        "old destination-only file must be removed by --force overwrite (replace, not merge)"
    );
}

// ---- ABS-7: multi-lobe: stray copies deleted; --yes skips; non-TTY errors -
