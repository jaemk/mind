use super::*;

#[test]
fn a_default_release_pin_the_policy_refuses_is_not_announced() {
    // spec: VER-52 VER-100 -- the note follows the policy check, so a refused
    // meld never claims to follow releases.
    let (sb, _) = released("ver-policy-note", RELEASE_TAGS);
    let policy = sb.base.join("policy.toml");
    write(&policy, "[sources]\npinned = true\n");
    let policy_env = policy.to_string_lossy().into_owned();
    let r = sb.mind_env(
        &["meld", &sb.remote_spec(), "--yes"],
        &[("MIND_POLICY_FILE", policy_env.as_str())],
        None,
    );
    assert!(!r.success, "the default range is refused: {}", r.stdout);
    assert!(r.stderr.contains("must be pinned"), "{}", r.stderr);
    assert!(!r.stderr.contains("follows releases"), "{}", r.stderr);
}

#[test]
fn sync_upgrade_json_reports_the_passes_breaking_moves() {
    // spec: VER-91
    let (sb, _) = released("ver-sync-upgrade-json", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind(&["sync", "--upgrade", "--yes", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("sync JSON");
    assert_eq!(v["action"], "sync", "{v}");
    assert_eq!(v["sources"][0]["version"]["resolved"], "1.1.0", "{v}");
    assert_eq!(v["breaking"][0]["to"], "2.0.0", "{v}");
    assert_eq!(v["breaking"][0]["applied"], false, "{v}");
}

#[test]
fn a_policy_auto_meld_entry_takes_a_version_range() {
    // spec: VER-101
    let (sb, [_a, b, c]) = released("ver-auto-meld", RELEASE_TAGS);
    let policy = sb.base.join("policy.toml");
    write(
        &policy,
        &format!(
            "[sources]\npinned = true\nallow-version-ranges = true\n\n\
             [[sources.auto_meld]]\nrepo = \"{}\"\nversion = \"^1\"\n",
            sb.spec()
        ),
    );
    let sync = || {
        Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(["sync"])
            .env("MIND_HOME", &sb.mind_home)
            .env("CLAUDE_HOME", &sb.claude_home)
            .env("MIND_POLICY_FILE", &policy)
            .stdin(Stdio::null())
            .output()
            .expect("run mind")
    };
    let out = sync();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);

    // The recorded resolution is not drift from the declared range.
    let out = sync();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("re-pinned"), "{stdout}");
    assert_eq!(sb.pin().0["value"]["resolved"], "1.1.0");

    // spec: POL-55 -- a changed range is drift: re-pinned, then resolved by
    // the same sync.
    write(
        &policy,
        &format!(
            "[sources]\npinned = true\nallow-version-ranges = true\n\n\
             [[sources.auto_meld]]\nrepo = \"{}\"\nversion = \"^2\"\n",
            sb.spec()
        ),
    );
    let out = sync();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("re-pinned"), "{stdout}");
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^2", "{pin}");
    assert_eq!(pin["value"]["resolved"], "2.0.0", "{pin}");
    assert_eq!(commit, c);
}

#[test]
fn review_checks_release_tags_and_breaks_since_the_highest_release() {
    // spec: VER-130
    let (sb, _) = released("ver-review", RELEASE_TAGS);
    let r = sb.mind(&["review", &sb.spec()]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    // `v1.2` fits `v{version}` but is not semver.
    assert!(
        r.stdout
            .contains("advisory [non-semver-release-tag]: tag v1.2 fits"),
        "{}",
        r.stdout
    );
    assert!(!r.stdout.contains("apparent-break"), "{}", r.stdout);

    // The tree since v2.0.0 turns the dev agent into a rule.
    std::fs::remove_file(sb.source.join("agents/dev.md")).unwrap();
    write(
        &sb.source.join("rules/dev.md"),
        "---\ndescription: d\n---\n",
    );
    let r = sb.mind(&["review", &sb.spec()]);
    assert!(r.success, "advisory only: {}", r.stderr);
    assert!(
        r.stdout.contains(
            "advisory [apparent-break]: since release 2.0.0 (v2.0.0), this tree changes dev from agent to rule"
        ),
        "{}",
        r.stdout
    );

    // The comparison is with the highest stable release consumers are on,
    // not a newer prerelease or a yanked version.
    let pre = Sandbox::new("ver-review-prerelease");
    write(&pre.source.join("mind.toml"), RELEASE_TAGS);
    write(&pre.source.join("agents/dev.md"), &agent("dev", "one"));
    write(&pre.source.join("agents/gone.md"), &agent("gone", "x"));
    release(&pre, "one-zero", "v1.0.0");
    std::fs::remove_file(pre.source.join("agents/gone.md")).unwrap();
    let rc = release(&pre, "two-rc", "v2.0.0-rc.1");
    pre.tag("v1.1.0", &rc);
    write(
        &pre.source.join("mind.toml"),
        "[source]\nrelease-tags = \"v{version}\"\nyanked = [\"1.1.0\"]\n",
    );
    let r = pre.mind(&["review", &pre.spec()]);
    assert!(r.success, "advisory only: {}", r.stderr);
    assert!(
        r.stdout.contains(
            "advisory [apparent-break]: since release 1.0.0 (v1.0.0), this tree drops agent:gone"
        ),
        "{}",
        r.stdout
    );

    // A template that matches no tag.
    let bare = Sandbox::new("ver-review-none");
    bare.commit("one", RELEASE_TAGS);
    let r = bare.mind(&["review", &bare.spec()]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stdout.contains("advisory [no-release-tags]"),
        "{}",
        r.stdout
    );

    // A template that does not parse is a hard finding.
    bare.commit("two", "[source]\nrelease-tags = \"v{major}\"\n");
    let r = bare.mind(&["review", &bare.spec()]);
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr.contains("error [toml-parse-error]") && r.stderr.contains("release-tags"),
        "{}",
        r.stderr
    );
}
