use super::*;

/// When an unmanaged item occupies multiple lobes, all stray copies are removed
/// and a single confirmation prompt is shown. With --yes this is skipped.
// spec: ABS-7
#[test]
fn abs7_multi_lobe_stray_copies_deleted_with_yes() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-ml-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // Place the same unmanaged skill in both lobes.
    let skill1 = lobe1.join("skills").join("myskill");
    write_file(&skill1.join("SKILL.md"), "# myskill\n");
    let skill2 = lobe2.join("skills").join("myskill");
    write_file(&skill2.join("SKILL.md"), "# myskill\n");

    // Configure both lobes.
    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    let dest_str = dest.to_string_lossy().into_owned();
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "skill:myskill", "--to", &dest_str, "--yes"])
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
        out.status.success(),
        "multi-lobe absorb with --yes must succeed: stdout={stdout} stderr={stderr}"
    );

    // The primary lobe path must be a managed symlink.
    assert!(
        is_symlink(&skill1),
        "primary lobe path must be managed symlink after absorb"
    );
    // The stray lobe copy must be gone (replaced by a managed symlink).
    // learn links into all lobes, so skill2 should now be a symlink.
    assert!(
        is_symlink(&skill2),
        "stray copy in lobe2 must be replaced by managed symlink after absorb"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// Non-TTY without --yes when there are stray copies fails with ConfirmationRequired.
// spec: ABS-7
#[test]
fn abs7_multi_lobe_non_tty_without_yes_is_confirmation_required() {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let base = std::env::temp_dir().join(format!("mind-abs-ml-nontty-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join("personal");
    let mind_home = base.join("mind");
    let lobe1 = base.join("lobe1");
    let lobe2 = base.join("lobe2");

    git_init(&dest);

    // Place unmanaged skill in both lobes.
    let skill1 = lobe1.join("skills").join("myskill");
    write_file(&skill1.join("SKILL.md"), "# myskill\n");
    let skill2 = lobe2.join("skills").join("myskill");
    write_file(&skill2.join("SKILL.md"), "# myskill\n");

    std::fs::create_dir_all(&mind_home).unwrap();
    let lobe1_str = lobe1.to_string_lossy();
    let lobe2_str = lobe2.to_string_lossy();
    std::fs::write(
        mind_home.join("config.toml"),
        format!("lobes = [\"{lobe1_str}\", \"{lobe2_str}\"]\n"),
    )
    .unwrap();

    let dest_str = dest.to_string_lossy().into_owned();
    let out = Command::new(env!("CARGO_BIN_EXE_mind"))
        .args(["absorb", "skill:myskill", "--to", &dest_str])
        .env("MIND_HOME", &mind_home)
        .env("CLAUDE_HOME", &lobe1)
        .env_remove("MIND_ABSORB_TO")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::piped())
        .output()
        .expect("run mind");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !out.status.success(),
        "multi-lobe non-TTY without --yes must fail: stderr={stderr}"
    );
    assert!(
        stderr.contains("needs confirmation"),
        "must say it needs confirmation: {stderr}"
    );
    // Nothing moved.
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

// ---- ABS-8: post-absorb manifest entry with effective name -----------------

/// After absorb, the manifest has a managed entry keyed kind:effective-name,
/// with the destination source. Effective name follows the destination prefix.
// spec: ABS-8
#[test]
fn abs8_manifest_keyed_effective_name() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(r.success, "absorb must succeed: stderr={}", r.stderr);

    // `recall skill:review` must show the item as managed.
    let recall = sb.mind(&["recall", "skill:review"]);
    assert!(
        recall.success,
        "recall skill:review must succeed after absorb: stderr={}",
        recall.stderr
    );
    assert!(
        recall.stdout.contains("review"),
        "recall must show the absorbed item: {}",
        recall.stdout
    );
}

/// With a destination source that has a prefix in mind.toml, the installed
/// item's effective name is prefixed.
// spec: ABS-8
#[test]
fn abs8_effective_name_follows_destination_prefix() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");

    // Write a mind.toml with namespace = "mypfx" to the destination.
    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nnamespace = \"mypfx\"\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add mind.toml"]);

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb must succeed with prefixed dest: stderr={}",
        r.stderr
    );

    // The effective name should be mypfx:review.
    let recall = sb.mind(&["recall", "skill:mypfx:review"]);
    assert!(
        recall.success,
        "recall skill:mypfx:review must work after absorb with prefix: stderr={}",
        recall.stderr
    );
    // The lobe symlink must be at skills/mypfx:review.
    let link = sb.claude_home.join("skills").join("mypfx:review");
    assert!(
        is_symlink(&link),
        "managed link must be at skills/mypfx:review when destination has prefix mypfx: {link:?}"
    );
}

/// The same, for a workflow: the destination's prefix reaches the one kind
/// whose convention path is not `<name>.md`, so the file lands bare at
/// `workflows/deploy.js` in the source while the lobe link takes the prefixed
/// name with the extension AFTER it (`workflows/mypfx:deploy.js`, WF-22) --
/// not `workflows/mypfx:deploy` and not `mypfx:deploy.js.js`.
///
/// It also makes a WF-24 divergence out of nothing the user wrote: the file's
/// `meta.name` is still `deploy` while mind installed it as `mypfx:deploy`, so
/// the absorb must say so rather than leave a silently shadowed workflow.
// spec: ABS-8 WF-22 WF-24 WF-50
#[test]
fn abs8_effective_name_follows_destination_prefix_for_a_workflow() {
    let sb = Sandbox::new();
    sb.place_unmanaged_workflow("deploy");

    write_file(
        &sb.dest.join("mind.toml"),
        "[source]\nnamespace = \"mypfx\"\n",
    );
    git(&sb.dest, &["add", "-A"]);
    git(&sb.dest, &["commit", "-qm", "add mind.toml"]);

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "workflow:deploy", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb must succeed with a prefixed dest: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The source copy keeps the BARE name: the prefix is an install-time
    // transform, not part of the item's identity in the repo.
    assert!(
        sb.dest.join("workflows/deploy.js").is_file(),
        "the destination source must hold the bare workflows/deploy.js"
    );
    assert!(
        !sb.dest.join("workflows/mypfx:deploy.js").exists(),
        "the prefix must not be baked into the source path"
    );

    let recall = sb.mind(&["recall", "workflow:mypfx:deploy"]);
    assert!(
        recall.success,
        "recall workflow:mypfx:deploy must work after a prefixed absorb: \
         stdout={} stderr={}",
        recall.stdout, recall.stderr
    );

    // spec: WF-22 -- prefix in the stem, `.js` still last.
    let link = sb.claude_home.join("workflows").join("mypfx:deploy.js");
    assert!(
        is_symlink(&link),
        "managed link must be at workflows/mypfx:deploy.js: {link:?}"
    );
    assert!(
        !sb.claude_home.join("workflows/deploy.js").exists(),
        "the unprefixed lobe entry must be gone (absorb claimed it)"
    );
    assert!(
        !sb.claude_home.join("workflows/mypfx:deploy").exists(),
        "the link must not drop the extension"
    );

    // spec: WF-24 -- the prefix created a divergence; absorb's install reports it.
    assert!(
        r.stderr
            .contains("the harness resolves it as 'deploy', not 'mypfx:deploy'"),
        "a prefixed absorb must report the harness-name divergence it created: {}",
        r.stderr
    );
}

/// `forget` is the inverse for a workflow too: the `.js` lobe link and the
/// store copy go, and the destination repo's own copy stays (forget does not
/// own the source). The kind's non-`.md` extension is exactly the sort of
/// detail an uninstall that recomputed paths from kind+name would get wrong;
/// the file registry is what makes it right.
// spec: ABS-8 WF-50
#[test]
fn abs8_forget_is_inverse_of_absorb_for_a_workflow() {
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_workflow("deploy");
    let dest = sb.dest_spec();

    let absorb = sb.mind(&["absorb", "workflow:deploy", "--to", &dest, "--yes"]);
    assert!(
        absorb.success,
        "absorb must succeed: stdout={} stderr={}",
        absorb.stdout, absorb.stderr
    );
    assert!(
        is_symlink(&lobe),
        "lobe must be a managed symlink after absorb"
    );
    let store = sb.mind_home.join("store/workflow/deploy");
    assert!(
        store.exists(),
        "the absorbed workflow must have a store copy: {store:?}"
    );

    let forget = sb.mind(&["forget", "workflow:deploy", "--yes"]);
    assert!(
        forget.success,
        "forget of an absorbed workflow must succeed: stdout={} stderr={}",
        forget.stdout, forget.stderr
    );

    assert!(
        !is_symlink(&lobe) && !lobe.exists(),
        "forget must remove the managed .js symlink absorb installed"
    );
    assert!(
        !store.exists(),
        "forget must remove the store copy as well: {store:?}"
    );
    // The destination repo keeps its copy: forget does not own the source.
    assert!(
        sb.dest.join("workflows/deploy.js").is_file(),
        "forget must not reach into the destination source repo"
    );
    let recall = sb.mind(&["recall", "workflow:deploy"]);
    assert!(
        !recall.success,
        "workflow:deploy must not resolve as managed after forget: \
         stdout={} stderr={}",
        recall.stdout, recall.stderr
    );
}

// ---- ABS-9: help text states the three destination ways --------------------

/// absorb --help contains the three destination ways and their precedence.
// spec: ABS-9
#[test]
fn abs9_help_text_states_destination_ways() {
    let sb = Sandbox::new();
    // Run `absorb --help`; clap prints help to stdout (success exit).
    let r = sb.mind(&["absorb", "--help"]);
    // clap may exit 0 or 2 for --help; stdout always has the help text.
    let text = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        text.contains("MIND_ABSORB_TO") || text.contains("absorb_to"),
        "help must mention at least one of the three destination ways: {text}"
    );
    assert!(
        text.contains("MIND_ABSORB_TO"),
        "help must mention MIND_ABSORB_TO env var: {text}"
    );
    assert!(
        text.contains("config.toml"),
        "help must mention config.toml absorb_to: {text}"
    );
    assert!(
        text.contains("precedence") || text.contains("takes precedence"),
        "help must explicitly state precedence: {text}"
    );
    // Stricter: the three ways must appear in the documented precedence ORDER
    // (--to before MIND_ABSORB_TO before absorb_to). A reordering that silently
    // contradicted ABS-2 would regress this.
    let to_pos = text.find("--to").expect("help mentions --to");
    let env_pos = text
        .find("MIND_ABSORB_TO")
        .expect("help mentions MIND_ABSORB_TO");
    let cfg_pos = text.find("absorb_to").expect("help mentions absorb_to");
    assert!(
        to_pos < env_pos && env_pos < cfg_pos,
        "help must list the destination ways in precedence order \
         (--to < MIND_ABSORB_TO < absorb_to); got positions to={to_pos} env={env_pos} cfg={cfg_pos} in:\n{text}"
    );
}

// ---- ABS-10: transactional: failures leave lobe intact and manifest unchanged
