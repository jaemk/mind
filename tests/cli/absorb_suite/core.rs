use super::*;

/// Absorbing an unmanaged skill moves it to the destination convention path,
/// commits it, melds the destination, and installs a managed symlink.
// spec: ABS-1
#[test]
fn abs1_absorb_skill_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_skill("review");
    assert!(lobe_path.exists(), "sanity: unmanaged skill must exist");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "skill:review", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb skill:review must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );

    // The lobe path is now a managed symlink, not the original file.
    assert!(
        is_symlink(&lobe_path),
        "after absorb the lobe path must be a managed symlink, not the original dir"
    );

    // The item must appear in `recall` as a managed item.
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("review"),
        "absorbed item must appear in recall: {}",
        recall.stdout
    );
}

/// Absorbing an unmanaged agent moves it to agents/<name>.md in the destination.
// spec: ABS-1
#[test]
fn abs1_absorb_agent_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_agent("dev");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "agent:dev", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb agent:dev must succeed: stderr={}",
        r.stderr
    );
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("dev"),
        "dev must appear in recall after absorb"
    );
}

/// Absorbing an unmanaged command moves it to commands/<name>.md in the
/// destination and leaves a managed symlink in the lobe.
// spec: ABS-1 CMD-8
#[test]
fn abs1_absorb_command_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_command("ship");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "command:ship", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb command:ship must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
    assert!(
        sb.dest.join("commands/ship.md").is_file(),
        "the command must land at commands/<name>.md in the destination source"
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("command:ship"),
        "the absorbed command must be managed: {}",
        recall.stdout
    );
}

/// Absorbing an unmanaged workflow moves it to workflows/<name>.js in the
/// destination, commits it there, and leaves a managed symlink in the lobe.
/// A workflow is a one-file kind like a command, but with the `.js` extension
/// the harness loads (WF-50), so it is the one absorb path where the
/// convention name is not `<name>.md`.
// spec: ABS-1 ABS-5 WF-50
#[test]
fn abs1_absorb_workflow_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_workflow("deploy");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "workflow:deploy", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb workflow:deploy must succeed: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // spec: WF-50 -- the convention path is workflows/<name>.js, not .md.
    assert!(
        sb.dest.join("workflows/deploy.js").is_file(),
        "the workflow must land at workflows/<name>.js in the destination source"
    );
    assert!(
        !sb.dest.join("workflows/deploy.md").exists(),
        "the workflow must not be written under a markdown extension"
    );
    // spec: ABS-5 -- absorb commits the moved item in the destination repo.
    assert_eq!(
        last_commit_msg(&sb.dest),
        "absorb workflow:deploy",
        "absorb must commit the workflow in the destination repo"
    );
    // spec: ABS-1 -- and the lobe entry is replaced by a managed symlink.
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("workflow:deploy"),
        "the absorbed workflow must be managed: {}",
        recall.stdout
    );
}

/// Absorbing an unmanaged rule moves it to rules/<name>.md in the destination.
// spec: ABS-1
#[test]
fn abs1_absorb_rule_installs_managed_symlink() {
    let sb = Sandbox::new();
    let lobe_path = sb.place_unmanaged_rule("style");

    let dest = sb.dest_spec();
    let r = sb.mind(&["absorb", "rule:style", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "absorb rule:style must succeed: stderr={}",
        r.stderr
    );
    assert!(
        is_symlink(&lobe_path),
        "lobe path must be a managed symlink after absorb"
    );
}

/// A glob ref is rejected with InvalidItemRef before resolve is called.
// spec: ABS-1
#[test]
fn abs1_glob_ref_is_invalid_item_ref() {
    let sb = Sandbox::new();
    sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:*", "--to", &dest]);
    assert!(
        !r.success,
        "a glob ref must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("not a valid item ref"),
        "error must mention invalid item ref: {}",
        r.stderr
    );
}

/// A source-qualified ref (`owner/repo#name`) never matches an unmanaged item
/// (unmanaged items have no source), so absorb fails with NotInstalled and the
/// lobe entry is untouched.
// spec: ABS-1
#[test]
fn abs1_source_qualified_ref_never_matches() {
    let sb = Sandbox::new();
    let lobe = sb.place_unmanaged_skill("review");
    let dest = sb.dest_spec();

    // The ref names a source; unmanaged items are sourceless, so this never matches.
    let r = sb.mind(&["absorb", "owner/repo#skill:review", "--to", &dest, "--yes"]);
    assert!(
        !r.success,
        "a source-qualified ref must not match an unmanaged item: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("is not installed"),
        "error must be NotInstalled: {}",
        r.stderr
    );
    // The lobe entry must be untouched (ABS-10): still the original dir.
    assert!(
        lobe.exists() && !is_symlink(&lobe),
        "lobe must be unchanged after a sourceless ref miss"
    );
}

/// A bare name shared across two kinds is ambiguous; absorb refuses and changes
/// nothing. A kind prefix disambiguates and absorbs exactly the named kind,
/// leaving the same-named item of the other kind unmanaged.
// spec: ABS-1
#[test]
fn abs1_kind_prefix_disambiguates_same_name() {
    let sb = Sandbox::new();
    // Two unmanaged items share the name "shared": one skill, one agent.
    let skill_lobe = sb.place_unmanaged_skill("shared");
    let agent_lobe = sb.place_unmanaged_agent("shared");
    let dest = sb.dest_spec();

    // A bare ref is ambiguous: must fail, nothing moved.
    let ambiguous = sb.mind(&["absorb", "shared", "--to", &dest, "--yes"]);
    assert!(
        !ambiguous.success,
        "a bare name shared across kinds must be ambiguous: stdout={} stderr={}",
        ambiguous.stdout, ambiguous.stderr
    );
    assert!(
        ambiguous
            .stderr
            .contains("'shared' is ambiguous; matches: ")
            && ambiguous.stderr.contains("skill:shared")
            && ambiguous.stderr.contains("agent:shared"),
        "error must name both candidates: {}",
        ambiguous.stderr
    );
    assert!(
        skill_lobe.exists() && !is_symlink(&skill_lobe),
        "skill lobe must be unchanged after an ambiguous ref"
    );
    assert!(
        agent_lobe.exists() && !is_symlink(&agent_lobe),
        "agent lobe must be unchanged after an ambiguous ref"
    );

    // The kind prefix disambiguates: absorb only the agent.
    let r = sb.mind(&["absorb", "agent:shared", "--to", &dest, "--yes"]);
    assert!(
        r.success,
        "agent:shared must resolve and absorb: stderr={}",
        r.stderr
    );
    assert!(
        is_symlink(&agent_lobe),
        "the agent lobe must become a managed symlink"
    );
    // The agent landed at the agent convention path, not the skill path.
    assert!(
        sb.dest.join("agents").join("shared.md").exists(),
        "the agent must be at agents/shared.md in the destination"
    );
    assert!(
        !sb.dest.join("skills").join("shared").exists(),
        "the skill must NOT have been absorbed by an agent: ref"
    );
    // The same-named skill remains unmanaged.
    assert!(
        skill_lobe.exists() && !is_symlink(&skill_lobe),
        "the same-named skill must remain unmanaged after absorbing only the agent"
    );
}

/// A ref that names no unmanaged item is NotInstalled.
// spec: ABS-1
#[test]
fn abs1_unresolved_ref_is_not_installed() {
    let sb = Sandbox::new();
    let dest = sb.dest_spec();

    let r = sb.mind(&["absorb", "skill:nonexistent", "--to", &dest]);
    assert!(
        !r.success,
        "ref with no match must fail: stderr={}",
        r.stderr
    );
    assert!(
        r.stderr.contains("is not installed"),
        "error must indicate not installed: {}",
        r.stderr
    );
}

/// An item `mind` installed has nothing to absorb; the error says so.
// spec: ABS-1
#[test]
fn abs1_an_installed_item_is_refused_as_managed() {
    let sb = Sandbox::new();
    let dest = sb.dest_spec();
    sb.place_unmanaged_skill("review");
    let r = sb.mind(&["absorb", "review", "--to", &dest, "--yes"]);
    assert!(r.success, "{}", r.stderr);

    for name in ["review", "skill:review"] {
        let r = sb.mind(&["--json", "absorb", name, "--to", &dest, "--yes"]);
        assert!(!r.success, "{}", r.stdout);
        let doc: serde_json::Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(doc["error"]["kind"], "absorb-managed", "{doc}");
        let message = doc["error"]["message"].as_str().unwrap();
        assert!(
            message.starts_with("skill:review is already managed by mind, installed from '"),
            "{message}"
        );
    }
}

// ---- UNM-9: an unsafe derived item name is skipped, not surfaced ----------
