use super::*;

#[test]
fn a_plain_remote_meld_follows_compatible_releases_and_takes_a_new_major_on_consent() {
    // spec: VER-50 VER-52 VER-43 VER-60 VER-61 VER-63 VER-90
    let sb = Sandbox::new("ver-lifecycle");
    let a = sb.commit("one-zero", RELEASE_TAGS);
    sb.tag("v1.0.0", &a);
    sb.commit("unreleased", RELEASE_TAGS);

    // A plain meld pins the caret of the only release.
    let r = sb.mind(&["meld", &sb.remote_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(
        r.stderr.contains("follows releases ^1.0.0 (now 1.0.0)"),
        "{}",
        r.stderr
    );
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["value"]["range"], "^1.0.0", "{pin}");
    assert_eq!(commit, a);
    assert!(sb.installed_agent().contains("one-zero"));

    // A compatible release: upgrade syncs to it and installs it.
    let b = sb.commit("one-one", RELEASE_TAGS);
    sb.tag("v1.1.0", &b);
    sb.commit("unreleased", RELEASE_TAGS);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(r.stdout.contains("version 1.0.0 -> 1.1.0"), "{}", r.stdout);
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["value"]["range"], "^1.0.0", "the range never moves");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
    assert!(sb.installed_agent().contains("one-one"));

    // A new major: listed and left by upgrade, marked by recall.
    let c = sb.commit("two-zero", RELEASE_TAGS);
    sb.tag("v2.0.0", &c);
    sb.commit("unreleased", RELEASE_TAGS);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(
        r.stdout.contains("1.1.0 -> 2.0.0 (breaking, not applied"),
        "{}",
        r.stdout
    );
    assert_eq!(sb.remote_pin().1, b);
    assert!(sb.installed_agent().contains("one-one"));
    let r = sb.mind(&["recall", "--sources"]);
    assert!(r.stdout.contains("release 1.1.0 (^1.0.0)"), "{}", r.stdout);
    assert!(
        r.stdout.contains("breaking release 2.0.0 available"),
        "{}",
        r.stdout
    );

    // Taken on consent: the range moves to the new major and its items upgrade.
    let r = sb.mind(&["upgrade", "--allow-breaking", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["value"]["range"], "^2.0.0", "{pin}");
    assert_eq!(pin["value"]["resolved"], "2.0.0", "{pin}");
    assert_eq!(commit, c);
    assert!(sb.installed_agent().contains("two-zero"));
    let r = sb.mind(&["recall", "--sources"]);
    assert!(r.stdout.contains("release 2.0.0 (^2.0.0)"), "{}", r.stdout);
    assert!(!r.stdout.contains("breaking"), "{}", r.stdout);
}

#[test]
fn an_accepted_breaking_release_that_resolves_to_nothing_keeps_the_old_pin() {
    // spec: VER-62
    let (sb, [_a, b, _c]) = released("ver-break-fails", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    // 2.0.0 is yanked after the last sync recorded it as the highest release,
    // so `^2.0.0` has nothing selectable.
    sb.commit(
        "yank",
        "[source]\nrelease-tags = \"v{version}\"\nyanked = [\"2.0.0\"]\n",
    );
    let r = sb.mind(&[
        "upgrade",
        "--no-sync",
        "--allow-breaking",
        "--yes",
        "--json",
    ]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(
        r.stderr.contains("could not take breaking release"),
        "{}",
        r.stderr
    );
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("upgrade JSON");
    assert_eq!(v["breaking"][0]["applied"], false, "{v}");
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
    assert!(sb.installed_agent().contains("one-one"));
}

/// A second source repo beside `sb.source`, named `name`, with an agent
/// `other` released as v1.0.0 and v2.0.0. Returns its path.
fn second_source(sb: &Sandbox, name: &str) -> PathBuf {
    let dir = sb.base.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    for args in [
        vec!["-c", "init.defaultBranch=main", "init", "-q"],
        vec!["config", "user.email", "t@t"],
        vec!["config", "user.name", "t"],
    ] {
        git(&dir, &args);
    }
    write(&dir.join("mind.toml"), RELEASE_TAGS);
    for (desc, tag) in [("other-one", "v1.0.0"), ("other-two", "v2.0.0")] {
        write(&dir.join("agents/other.md"), &agent("other", desc));
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", desc]);
        git(&dir, &["tag", tag]);
    }
    dir
}

#[test]
fn source_and_item_filters_narrow_the_breaking_moves() {
    // spec: VER-63 CLI-63
    let (sb, [_a, b, c]) = released("ver-break-scope", RELEASE_TAGS);
    let other = second_source(&sb, "ver-break-scope-other");
    let other_identity = format!(
        "local/{}/ver-break-scope-other",
        sb.base.file_name().unwrap().to_string_lossy()
    );
    for spec in [sb.spec(), other.to_string_lossy().into_owned()] {
        assert!(
            sb.mind(&["meld", &spec, "--pin", "version=^1", "--yes"])
                .success
        );
    }
    let other_range = || {
        pin_of(sb.entry_named(&other_identity).expect("other is melded")).0["value"]["range"]
            .clone()
    };

    // `--source` takes only the named source's new major.
    let r = sb.mind(&[
        "upgrade",
        "--allow-breaking",
        "--yes",
        "--source",
        &sb.identity(),
    ]);
    assert!(r.success, "upgrade: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^2.0.0", "{pin}");
    assert_eq!(commit, c);
    assert_eq!(other_range(), "^1", "the other source is out of scope");
    let _ = b;

    // An `[item]` filter takes the new major of the source it names.
    let r = sb.mind(&["upgrade", "agent:other", "--allow-breaking", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert_eq!(other_range(), "^2.0.0");
    let installed = std::fs::read_to_string(sb.claude_home.join("agents/other.md")).unwrap();
    assert!(installed.contains("other-two"), "{installed}");
}

#[test]
fn json_on_a_terminal_lists_a_breaking_release_without_prompting() {
    // spec: VER-63 LIFE-45
    let (sb, [_a, b, _c]) = released("ver-break-json-tty", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind_env(&["upgrade", "--json"], &[("MIND_TTY", "1")], Some("y\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    let v: Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is one JSON document ({e}): {}", r.stdout));
    assert_eq!(v["breaking"][0]["applied"], false, "{v}");
    assert_eq!(sb.pin().1, b, "the reply on stdin is never read");
}

#[test]
fn an_exact_hold_is_never_offered_a_breaking_release() {
    // spec: VER-61
    let (sb, [a, _b, _c]) = released("ver-break-exact", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version==1.0.0", "--yes"])
            .success
    );
    let r = sb.mind(&["upgrade", "--allow-breaking", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(!r.stdout.contains("breaking"), "{}", r.stdout);
    assert_eq!(sb.pin().1, a);
}

/// The default-branch `mind.toml` with `pin-version = <range>` on top of the
/// release template.
fn recommending(range: &str) -> String {
    format!("{RELEASE_TAGS}pin-version = \"{range}\"\n")
}

#[test]
fn a_recommended_range_nudges_toward_the_breaking_release_without_taking_it() {
    // spec: VER-140 VER-141 VER-142
    let (sb, [_a, b, _c]) = released("ver-recommend", &recommending("^2"));
    // A first meld records the recommendation; the consumer's range stands.
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let (pin, _) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(pin["value"]["recommended"], "^2", "{pin}");

    let id = sb.identity();
    let quoted = format!("'{id}'");
    for args in [vec!["upgrade"], vec!["upgrade", "--yes"]] {
        let r = sb.mind(&args);
        assert!(r.success, "{args:?}: {}", r.stderr);
        assert!(
            r.stdout.contains(&format!(
                "1.1.0 -> 2.0.0 (breaking, not applied; {id} recommends ^2; take it with `mind upgrade --allow-breaking --source {quoted}`)"
            )),
            "{args:?}: {}",
            r.stdout
        );
        // spec: VER-141 -- a recommendation is not consent.
        let (pin, commit) = sb.pin();
        assert_eq!(pin["value"]["range"], "^1", "{pin}");
        assert_eq!(commit, b);
    }
    let r = sb.mind(&["recall", "--sources"]);
    assert!(
        r.stdout.contains(&format!(
            "breaking release 2.0.0 available ({id} recommends ^2); take it with"
        )),
        "{}",
        r.stdout
    );
    let r = sb.mind_env(&["upgrade"], &[("MIND_TTY", "1")], Some("\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(
        format!("{}{}", r.stdout, r.stderr).contains(&format!(
            "take breaking release {id} 1.1.0 -> 2.0.0 (breaking, {id} recommends ^2)?"
        )),
        "{}{}",
        r.stdout,
        r.stderr
    );

    // spec: VER-142
    let r = sb.mind(&["recall", "--sources", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("recall JSON");
    assert_eq!(v["items"][0]["version"]["recommended"], "^2", "{v}");
    let r = sb.mind(&["upgrade", "--yes", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("upgrade JSON");
    assert_eq!(v["breaking"][0]["recommended"], true, "{v}");

    // A recommendation that does not admit the breaking release gives no hint.
    sb.commit("recommend-one", &recommending("^1"));
    assert!(sb.mind(&["sync"]).success);
    assert_eq!(sb.pin().0["value"]["recommended"], "^1");
    let r = sb.mind(&["upgrade"]);
    assert!(r.stdout.contains("(breaking, not applied;"), "{}", r.stdout);
    assert!(!r.stdout.contains("recommends"), "{}", r.stdout);
    let r = sb.mind(&["upgrade", "--yes", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("upgrade JSON");
    assert_eq!(v["breaking"][0]["recommended"], false, "{v}");

    // A range that does not parse records nothing and fails nothing, and a
    // dropped recommendation is dropped.
    for tip in [recommending("v1"), RELEASE_TAGS.to_string()] {
        sb.commit("recommend-none", &tip);
        let r = sb.mind(&["sync"]);
        assert!(r.success, "{tip}: {}", r.stderr);
        let (pin, _) = sb.pin();
        assert!(pin["value"].get("recommended").is_none(), "{tip}: {pin}");
    }

    // A re-pin records it as well.
    sb.commit("recommend-two", &recommending("^2"));
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1.0", "--yes"]);
    assert!(r.success, "re-pin: {}", r.stderr);
    let (pin, _) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1.0", "{pin}");
    assert_eq!(pin["value"]["recommended"], "^2", "{pin}");

    // An exact hold has no breaking release, so no hint either.
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version==1.0.0", "--yes"]);
    assert!(r.success, "re-pin: {}", r.stderr);
    let r = sb.mind(&["upgrade"]);
    assert!(!r.stdout.contains("recommends"), "{}", r.stdout);
    let r = sb.mind(&["recall", "--sources"]);
    assert!(!r.stdout.contains("recommends"), "{}", r.stdout);
}
