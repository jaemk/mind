use super::*;

#[test]
fn review_reports_a_dropped_item_and_tags_it_cannot_list() {
    // spec: VER-130
    let sb = Sandbox::new("ver-review-drop");
    write(&sb.source.join("mind.toml"), RELEASE_TAGS);
    write(&sb.source.join("agents/dev.md"), &agent("dev", "d"));
    write(&sb.source.join("agents/gone.md"), &agent("gone", "g"));
    release(&sb, "one-zero", "v1.0.0");
    std::fs::remove_file(sb.source.join("agents/gone.md")).unwrap();
    let r = sb.mind(&["review", &sb.spec()]);
    assert!(r.success, "advisory only: {}", r.stderr);
    assert!(
        r.stdout.contains(
            "advisory [apparent-break]: since release 1.0.0 (v1.0.0), this tree drops agent:gone"
        ),
        "{}",
        r.stdout
    );

    // A directory that is not a git repo has no tags to list.
    let plain = sb.base.join("plain");
    write(&plain.join("mind.toml"), RELEASE_TAGS);
    write(&plain.join("agents/dev.md"), &agent("dev", "d"));
    let r = sb.mind(&["review", &plain.to_string_lossy()]);
    assert!(r.success, "advisory only: {}", r.stderr);
    assert!(
        r.stdout.contains("advisory [release-tags-unchecked]"),
        "{}",
        r.stdout
    );
}

#[test]
fn init_source_declares_release_tags_when_the_repo_has_releases() {
    // spec: VER-131
    let sb = Sandbox::new("ver-init");
    let a = sb.commit("one", "");
    sb.tag("not-a-release", &a);
    let r = sb.mind(&["init-source", &sb.spec()]);
    assert!(r.success, "{}", r.stderr);
    let toml = std::fs::read_to_string(sb.source.join("mind.toml")).unwrap();
    assert!(!toml.contains("release-tags"), "{toml}");

    std::fs::remove_file(sb.source.join("mind.toml")).unwrap();
    sb.tag("v1.0.0", &a);
    let r = sb.mind(&["init-source", &sb.spec()]);
    assert!(r.success, "{}", r.stderr);
    let toml = std::fs::read_to_string(sb.source.join("mind.toml")).unwrap();
    assert!(toml.contains("release-tags = \"v{version}\""), "{toml}");
    assert!(r.stdout.contains("1 release tag(s)"), "{}", r.stdout);

    // An existing mind.toml is left as it is.
    write(&sb.source.join("mind.toml"), "[source]\n");
    assert!(sb.mind(&["init-source", &sb.spec()]).success);
    let toml = std::fs::read_to_string(sb.source.join("mind.toml")).unwrap();
    assert_eq!(toml, "[source]\n");
}

#[test]
fn recall_suggests_a_version_pin_for_a_release_tag_pin() {
    // spec: VER-82
    let (sb, _) = released("ver-tag-hint", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "tag=v1.0.0", "--yes"])
            .success
    );
    let hint = "--pin version=^1.0.0";
    for args in [vec!["recall", "--sources"], vec!["recall"]] {
        let r = sb.mind(&args);
        assert!(r.success, "{args:?}: {}", r.stderr);
        let line = r
            .stdout
            .lines()
            .find(|l| l.contains(hint))
            .unwrap_or_else(|| panic!("{args:?}: no hint in {}", r.stdout));
        assert!(line.contains(&sb.identity()), "{line}");
        let command = line.split('`').nth(1).expect("a backticked command");
        let argv = crate::shell_split(command);
        let args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        let r = sb.mind(&args);
        assert!(r.success, "{command}: {} {}", r.stdout, r.stderr);
        assert_eq!(sb.pin().0["value"]["range"], "^1.0.0", "{command}");
        assert!(
            sb.mind(&["meld", &sb.spec(), "--pin", "tag=v1.0.0", "--yes"])
                .success
        );
    }

    // A tag that is not a release under the template gets no suggestion.
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "tag=v1.2", "--yes"])
            .success
    );
    let r = sb.mind(&["recall", "--sources"]);
    assert!(!r.stdout.contains("--pin version="), "{}", r.stdout);

    // Nor does a source already on a version pin.
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind(&["recall", "--sources"]);
    assert!(!r.stdout.contains("--pin version="), "{}", r.stdout);
}

#[test]
fn the_version_pin_hint_for_a_tag_with_build_metadata_is_a_valid_range() {
    // spec: VER-82 VER-20 -- a range refuses build metadata, so the hint for
    // `v1.3.0+build.7` suggests `^1.3.0`, and that command succeeds.
    let (sb, _) = released("ver-hint-build", RELEASE_TAGS);
    let built = sb.commit("one-three", RELEASE_TAGS);
    sb.tag("v1.3.0+build.7", &built);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "tag=v1.3.0+build.7", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["recall", "--sources"]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stdout.contains("--pin version=^1.3.0`"),
        "the hint must drop the build metadata: {}",
        r.stdout
    );
    assert!(!r.stdout.contains("+build.7`"), "{}", r.stdout);

    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1.3.0", "--yes"]);
    assert!(r.success, "the suggested pin must apply: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1.3.0", "{pin}");
    assert_eq!(pin["value"]["tag"], "v1.3.0+build.7", "{pin}");
    assert_eq!(commit, built);
}

#[test]
fn the_version_pin_hint_strips_control_bytes_from_the_source_name() {
    // spec: VER-82 DSC-95 -- the suggested command quotes a sanitized name.
    // A repo spec refuses control characters, but not a bidi override.
    let (sb, _) = released("ver-hint-\u{202e}der", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "tag=v1.0.0", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["recall", "--sources"]);
    assert!(r.success, "{}", r.stderr);
    let line = r
        .stdout
        .lines()
        .find(|l| l.contains("--pin version=^1.0.0"))
        .unwrap_or_else(|| panic!("no hint in {:?}", r.stdout));
    assert!(!line.contains('\u{202e}'), "{line:?}");
}

#[test]
fn dump_ranges_emits_the_range_and_plain_dump_still_freezes() {
    // spec: VER-120
    let (sb, [_a, b, _c]) = released("ver-dump", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );

    let plain = sb.mind(&["dump"]);
    assert!(plain.success, "{}", plain.stderr);
    assert!(
        plain.stdout.contains(&format!("pin-ref = \"{b}\"")),
        "{}",
        plain.stdout
    );
    assert!(!plain.stdout.contains("pin-version"), "{}", plain.stdout);

    let ranged = sb.mind(&["dump", "--ranges"]);
    assert!(ranged.success, "{}", ranged.stderr);
    assert!(
        ranged.stdout.contains("pin-version = \"^1\""),
        "{}",
        ranged.stdout
    );
    assert!(!ranged.stdout.contains("pin-ref"), "{}", ranged.stdout);

    // The output re-melds: the nested source resolves its range afresh.
    let dumped = sb.base.join("dumped");
    write(&dumped.join("mind.toml"), &ranged.stdout);
    for args in [
        vec!["-c", "init.defaultBranch=main", "init", "-q"],
        vec!["config", "user.email", "t@t"],
        vec!["config", "user.name", "t"],
        vec!["add", "-A"],
        vec!["commit", "-qm", "dump"],
    ] {
        git(&dumped, &args);
    }
    let fresh = sb.base.join("mind-fresh");
    let fresh_home = fresh.to_string_lossy().into_owned();
    let fresh_lobe = sb.base.join("claude-fresh").to_string_lossy().into_owned();
    let r = sb.mind_env(
        &["meld", &dumped.to_string_lossy(), "--yes"],
        &[("MIND_HOME", &fresh_home), ("CLAUDE_HOME", &fresh_lobe)],
        None,
    );
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let raw = std::fs::read_to_string(fresh.join("sources.json")).unwrap();
    let doc: Value = serde_json::from_str(&raw).unwrap();
    let nested = doc["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == sb.identity())
        .unwrap_or_else(|| panic!("nested source not registered: {doc}"));
    assert_eq!(nested["pin"]["value"]["range"], "^1", "{nested}");
    assert_eq!(nested["commit"], b.as_str(), "{nested}");
}
