use super::*;

#[test]
fn an_exact_pin_version_directive_reads_as_its_caret() {
    // spec: VER-53
    let tip = "[source]\nrelease-tags = \"v{version}\"\npin-version = \"=1.0.0\"\n";
    let (sb, [_a, b, _c]) = released("ver-directive-exact", tip);
    let r = sb.mind(&["meld", &sb.spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^1.0.0", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);

    // review says so, as advice.
    let r = sb.mind(&["review", &sb.spec()]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(
            "advisory [exact-pin-version]: [source].pin-version \"=1.0.0\" reads as \"^1.0.0\""
        ),
        "{}",
        r.stdout
    );

    // A consumer still holds one release.
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version==1.0.0", "--yes"]);
    assert!(r.success, "{}", r.stderr);
    assert_eq!(sb.pin().0["value"]["range"], "=1.0.0");
}

#[test]
fn a_pin_version_directive_resolves_and_a_consumer_pin_overrides_it() {
    // spec: VER-51
    let tip = "[source]\nrelease-tags = \"v{version}\"\npin-version = \"^1\"\n";
    let (sb, [a, b, _c]) = released("ver-directive", tip);
    let r = sb.mind(&["meld", &sb.spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["kind"], "version", "{pin}");
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);

    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version==1.0.0", "--yes"]);
    assert!(r.success, "re-pin: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "=1.0.0", "{pin}");
    assert_eq!(commit, a);
}

#[test]
fn a_bad_or_conflicting_pin_version_directive_fails_the_meld() {
    // spec: VER-51
    for (name, extra) in [
        ("ver-directive-bad", "pin-version = \"v1\"\n"),
        (
            "ver-directive-conflict",
            "pin-version = \"^1\"\npin-tag = \"v1.0.0\"\n",
        ),
    ] {
        let tip = format!("{RELEASE_TAGS}{extra}");
        let (sb, _) = released(name, &tip);
        let r = sb.mind(&["meld", &sb.spec(), "--yes"]);
        assert!(!r.success, "{name}: {}", r.stdout);
        assert!(r.stderr.contains("mind.toml"), "{name}: {}", r.stderr);
        assert!(sb.entry().is_none(), "{name}: nothing is registered");
    }
}

#[test]
fn sync_moves_to_a_new_compatible_release() {
    // spec: VER-43
    let (sb, [_a, b, c]) = released("ver-sync", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"])
            .success
    );
    assert_eq!(sb.pin().1, b);

    // A new 1.x release, and a 3.0.0 past the range.
    let d = sb.commit("one-two", RELEASE_TAGS);
    sb.tag("v1.2.0", &d);
    let e = sb.commit("three", RELEASE_TAGS);
    sb.tag("v3.0.0", &e);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(commit, d, "moved to the new in-range release");
    assert_eq!(pin["value"]["range"], "^1", "sync never changes the range");
    assert_eq!(pin["value"]["resolved"], "1.2.0", "{pin}");
    assert_eq!(pin["value"]["tag"], "v1.2.0", "{pin}");
    assert_eq!(pin["value"]["highest"], "3.0.0", "{pin}");
    let _ = c;

    // Nothing new: sync stays put.
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    assert_eq!(sb.pin().1, d);
}

/// The `version` recorded on the installed `dev` agent, if any.
pub(super) fn installed_version(sb: &Sandbox) -> Option<String> {
    let raw = std::fs::read_to_string(sb.mind_home.join("manifest.json")).ok()?;
    let v: Value = serde_json::from_str(&raw).expect("manifest.json is JSON");
    v["items"]["agent:dev"]["version"]
        .as_str()
        .map(str::to_string)
}
