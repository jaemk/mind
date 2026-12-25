use super::*;

#[test]
fn a_source_on_a_since_yanked_release_stays_until_a_newer_one() {
    // spec: VER-46
    let (sb, [_a, b, _c]) = released("ver-yanked-later", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(sb.pin().1, b);

    // 1.1.0 is yanked after the source resolved to it: sync does not step
    // down to 1.0.0.
    sb.commit(
        "yank",
        "[source]\nrelease-tags = \"v{version}\"\nyanked = [\"1.1.0\"]\n",
    );
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);

    // A newer in-range release moves it.
    let d = sb.commit(
        "one-two",
        "[source]\nrelease-tags = \"v{version}\"\nyanked = [\"1.1.0\"]\n",
    );
    sb.tag("v1.2.0", &d);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.2.0", "{pin}");
    assert_eq!(commit, d);
}

#[test]
fn re_pinning_a_linked_local_or_remote_source_to_a_range() {
    // spec: VER-80 VER-81 VER-42
    let (sb, [_a, b, _c]) = released("ver-repin-linked", RELEASE_TAGS);
    // A plain local meld links the working tree (CLI-27).
    assert!(sb.mind(&["meld", &sb.spec(), "--yes"]).success);
    assert!(sb.installed_agent().contains("unreleased"));

    // The template is read from the working tree; the snapshot is the release.
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"]);
    assert!(r.success, "re-pin: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
    assert!(
        std::fs::read_to_string(sb.source.join("agents/dev.md"))
            .unwrap()
            .contains("unreleased"),
        "the working tree is untouched"
    );

    // A range nothing matches fails and leaves the pin as it was.
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^5", "--register-only"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(r.stderr.contains("no release matches ^5"), "{}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(commit, b);

    // A remote clone on its default pin re-pins to an older major.
    let r = sb.mind(&["meld", &sb.remote_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(sb.remote_pin().0["value"]["range"], "^2.0.0");
    let r = sb.mind(&[
        "meld",
        &sb.remote_spec(),
        "--pin",
        "version=^1",
        "--register-only",
    ]);
    assert!(r.success, "re-pin: {}", r.stderr);
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
}

#[test]
fn re_pinning_switches_between_range_exact_and_other_pins() {
    // spec: VER-80
    let (sb, [a, b, c]) = released("ver-repin", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"])
            .success
    );
    assert_eq!(sb.pin().1, b);

    // Step back to an older release with an exact hold.
    let r = sb.mind(&[
        "meld",
        &sb.spec(),
        "--pin",
        "version==1.0.0",
        "--register-only",
    ]);
    assert!(r.success, "exact: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "=1.0.0", "{pin}");
    assert_eq!(commit, a);

    // Over to another pin kind, then back to a range.
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "tag=v2.0.0", "--register-only"]);
    assert!(r.success, "tag: {}", r.stderr);
    assert_eq!(sb.pin().0["kind"], "tag");
    assert_eq!(sb.pin().1, c);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^2", "--register-only"]);
    assert!(r.success, "range: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["kind"], "version");
    assert_eq!(pin["value"]["resolved"], "2.0.0", "{pin}");
    assert_eq!(commit, c);
}

#[test]
fn a_version_range_is_unpinned_under_require_pinned_policy() {
    // spec: VER-100 -- a range floats, so POL-20's pinned policy refuses it;
    // an exact version is pinned.
    let (sb, [a, b, _c]) = released("ver-policy", RELEASE_TAGS);
    let policy = sb.base.join("policy.toml");
    write(&policy, "[sources]\npinned = true\n");
    let run = |pin: &str| {
        Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(["meld", &sb.spec(), "--pin", pin, "--register-only"])
            .env("MIND_HOME", &sb.mind_home)
            .env("CLAUDE_HOME", &sb.claude_home)
            .env("MIND_POLICY_FILE", &policy)
            .stdin(Stdio::null())
            .output()
            .expect("run mind")
    };
    let out = run("version=^1");
    assert!(!out.status.success(), "a range must be refused");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("must be pinned"), "{stderr}");
    assert!(sb.entry().is_none());
    let out = run("version==1.0.0");
    assert!(
        out.status.success(),
        "an exact version is pinned: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(sb.pin().1, a);

    // With allow-version-ranges, a range counts as pinned.
    write(
        &policy,
        "[sources]\npinned = true\nallow-version-ranges = true\n",
    );
    let out = run("version=^1");
    assert!(
        out.status.success(),
        "a range is pinned under allow-version-ranges: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(commit, b);
    // A branch still is not.
    let out = run("branch=main");
    assert!(!out.status.success(), "a branch stays unpinned");
}
