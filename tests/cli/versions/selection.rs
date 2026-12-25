use super::*;

#[test]
fn resolution_skips_a_release_that_needs_a_newer_mind() {
    // spec: VER-41
    let sb = Sandbox::new("ver-min-mind");
    let a = sb.commit("one-zero", RELEASE_TAGS);
    sb.tag("v1.0.0", &a);
    let b = sb.commit("one-one", NEEDS_NEWER_MIND);
    sb.tag("v1.1.0", &b);
    let c = sb.commit("one-two", NEEDS_NEWER_MIND);
    sb.tag("v1.2.0", &c);
    sb.commit("tip", RELEASE_TAGS);

    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    for v in ["1.2.0", "1.1.0"] {
        assert!(
            r.stderr.contains(&format!("skipped {v}: needs mind 99.0")),
            "{v}: {}",
            r.stderr
        );
    }
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.0.0", "{pin}");
    assert_eq!(commit, a);

    // sync re-resolves on the same terms: a newer release that fits wins.
    let d = sb.commit("one-three", RELEASE_TAGS);
    sb.tag("v1.3.0", &d);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.3.0", "{pin}");
    assert_eq!(commit, d);
}

#[test]
fn the_skip_report_strips_control_bytes_from_the_source_name() {
    // spec: VER-41 DSC-95
    let sb = Sandbox::new("ver-skip-\u{202e}der");
    let a = sb.commit("one-zero", RELEASE_TAGS);
    sb.tag("v1.0.0", &a);
    let b = sb.commit("one-one", NEEDS_NEWER_MIND);
    sb.tag("v1.1.0", &b);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let line = r
        .stderr
        .lines()
        .find(|l| l.contains("skipped 1.1.0"))
        .unwrap_or_else(|| panic!("no skip report in {:?}", r.stderr));
    assert!(!line.contains('\u{202e}'), "{line:?}");
}

#[test]
fn with_no_release_that_fits_the_highest_is_selected_with_the_warning() {
    // spec: VER-41 DSC-40
    let sb = Sandbox::new("ver-min-mind-none");
    let a = sb.commit("one-zero", NEEDS_NEWER_MIND);
    sb.tag("v1.0.0", &a);
    let b = sb.commit("one-one", NEEDS_NEWER_MIND);
    sb.tag("v1.1.0", &b);
    sb.commit("tip", RELEASE_TAGS);

    // No terminal and no --yes: the DSC-116 gate refuses the meld.
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(sb.entry().is_none());

    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
}

#[test]
fn a_local_version_pin_is_a_snapshot_of_the_release() {
    // spec: VER-81 CLI-27
    let (sb, [_a, b, _c]) = released("ver-local-snapshot", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(sb.pin().1, b);
    // Read from the sources tree, not the working tree (which is at the tip).
    assert!(sb.installed_agent().contains("one-one"));
    assert!(
        std::fs::read_to_string(sb.source.join("agents/dev.md"))
            .unwrap()
            .contains("unreleased"),
        "the working tree is untouched"
    );
}

#[test]
fn a_local_directory_that_is_not_a_repo_is_refused_by_name() {
    // spec: VER-81
    let sb = Sandbox::new("ver-not-a-repo");
    let plain = sb.base.join("plain");
    write(&plain.join("agents/dev.md"), &agent("dev", "x"));
    let r = sb.mind(&[
        "meld",
        &plain.to_string_lossy(),
        "--pin",
        "version=^1",
        "--register-only",
    ]);
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr.contains("error: ") && r.stderr.contains("plain"),
        "the error must name the non-repo directory: {}",
        r.stderr
    );
}

#[test]
fn an_item_link_instance_accepts_a_version_pin() {
    // spec: VER-81 LNK-4
    let sb = Sandbox::new("ver-item-link");
    write(&sb.source.join("mind.toml"), RELEASE_TAGS);
    let skill = |desc: &str| format!("---\nname: greet\ndescription: {desc}\n---\n# greet\n");
    write(&sb.source.join("skills/greet/SKILL.md"), &skill("one-zero"));
    write(&sb.source.join("agents/other.md"), &agent("other", "x"));
    let a = release(&sb, "one-zero", "v1.0.0");
    write(&sb.source.join("skills/greet/SKILL.md"), &skill("tip"));
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "tip"]);

    let link = format!("file://{}/tree/main/skills/greet", sb.spec());
    let r = sb.mind(&["meld", &link, "--pin", "version=^1", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let e = sb
        .entry_named(&format!("{}#skills/greet", sb.identity()))
        .expect("the link instance is registered");
    let (pin, commit) = pin_of(e);
    assert_eq!(pin["kind"], "version", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.0.0", "{pin}");
    assert_eq!(commit, a);
    let installed =
        std::fs::read_to_string(sb.claude_home.join("skills/greet/SKILL.md")).unwrap_or_default();
    assert!(installed.contains("one-zero"), "{installed}");
    assert!(
        !sb.claude_home.join("agents/other.md").exists(),
        "only the linked item"
    );

    // spec: VER-120 -- `dump --ranges` keeps the link's commit, which is also
    // its URL's ref segment.
    let ranged = sb.mind(&["dump", "--ranges"]);
    assert!(ranged.success, "{}", ranged.stderr);
    assert!(
        ranged.stdout.contains(&format!("pin-ref = \"{a}\"")),
        "{}",
        ranged.stdout
    );
    assert!(!ranged.stdout.contains("pin-version"), "{}", ranged.stdout);

    // spec: VER-43 -- a newer compatible release moves the instance, and its
    // one item upgrades.
    write(&sb.source.join("skills/greet/SKILL.md"), &skill("one-one"));
    let b = release(&sb, "one-one", "v1.1.0");
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    let (pin, commit) = pin_of(
        sb.entry_named(&format!("{}#skills/greet", sb.identity()))
            .expect("still registered"),
    );
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
    let installed =
        std::fs::read_to_string(sb.claude_home.join("skills/greet/SKILL.md")).unwrap_or_default();
    assert!(installed.contains("one-one"), "{installed}");
    assert!(!sb.claude_home.join("agents/other.md").exists());
}
