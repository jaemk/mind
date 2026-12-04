use super::*;

#[test]
fn meld_resolves_the_highest_release_in_range() {
    // spec: VER-30 VER-40 VER-42
    let (sb, [_a, b, _c]) = released("ver-meld", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["kind"], "version", "{pin}");
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(pin["value"]["tag"], "v1.1.0", "{pin}");
    // The highest stable release, outside the range; the prerelease is not it.
    assert_eq!(pin["value"]["highest"], "2.0.0", "{pin}");
    assert_eq!(commit, b, "the commit the resolved tag points at");
}

#[test]
fn meld_with_no_release_in_range_registers_nothing() {
    // spec: VER-42
    let (sb, _) = released("ver-none", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^3"]);
    assert!(!r.success, "meld must fail: {}", r.stdout);
    assert!(
        r.stderr.contains("no release matches ^3") && r.stderr.contains("highest release is 2.0.0"),
        "{}",
        r.stderr
    );
    assert!(sb.entry().is_none(), "nothing is registered");
}

#[test]
fn comparator_and_tilde_ranges_resolve_like_cargo() {
    // spec: VER-20 VER-40 -- a comparator, comparator-list, or tilde range
    // selects the highest release it admits and is recorded in cargo's form.
    for (range, recorded, resolved) in [
        ("<2.0", "<2.0", "1.1.0"),
        (">=1.0,<1.1", ">=1.0, <1.1", "1.0.0"),
        ("~1.0", "~1.0", "1.0.0"),
        ("1.*", "1.*", "1.1.0"),
        (">=1", ">=1", "2.0.0"),
        ("*", "*", "2.0.0"),
    ] {
        let (sb, _) = released("ver-comparator", RELEASE_TAGS);
        let pin_arg = format!("version={range}");
        let r = sb.mind(&["meld", &sb.spec(), "--pin", &pin_arg]);
        assert!(r.success, "{range}: {}", r.stderr);
        let (pin, _) = sb.pin();
        assert_eq!(pin["value"]["range"], recorded, "{range}: {pin}");
        assert_eq!(pin["value"]["resolved"], resolved, "{range}: {pin}");
    }
}

#[test]
fn a_star_range_takes_every_release_without_a_breaking_move() {
    // spec: VER-20 VER-61 -- `*` admits every stable release, so a new major
    // is an ordinary move and nothing is ever listed as breaking.
    let sb = Sandbox::new("ver-star");
    let a = sb.commit("one-zero", RELEASE_TAGS);
    sb.tag("v1.0.0", &a);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=*", "--yes"])
            .success
    );
    assert_eq!(sb.pin().0["value"]["resolved"], "1.0.0");
    let c = sb.commit("two-zero", RELEASE_TAGS);
    sb.tag("v2.0.0", &c);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(!r.stdout.contains("breaking"), "{}", r.stdout);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "*", "{pin}");
    assert_eq!(pin["value"]["resolved"], "2.0.0", "{pin}");
    assert_eq!(commit, c);
    assert!(
        sb.installed_agent().contains("two-zero"),
        "{}",
        sb.installed_agent()
    );
}

#[test]
fn a_release_above_a_comparator_range_is_a_breaking_move() {
    // spec: VER-61 VER-63 -- a release past the range's upper bound is offered
    // like one past a caret range; taking it moves to its caret.
    let (sb, [_a, b, c]) = released("ver-comparator-break", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=<2.0", "--yes"])
            .success
    );
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(
        r.stdout.contains("1.1.0 -> 2.0.0 (breaking, not applied"),
        "{}",
        r.stdout
    );
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "<2.0", "{pin}");
    assert_eq!(commit, b);

    let r = sb.mind(&["upgrade", "--allow-breaking", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^2.0.0", "{pin}");
    assert_eq!(commit, c);
}

#[test]
fn an_upgrade_preview_lists_a_breaking_release_without_taking_it() {
    // spec: CLI-263 VER-61
    let (sb, [_a, b, _c]) = released("ver-preview-break", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=<2.0", "--yes"])
            .success
    );
    let registry = std::fs::read(sb.mind_home.join("sources.json")).unwrap();
    let r = sb.mind(&["upgrade", "--dry-run", "--json"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let doc: Value = serde_json::from_str(&r.stdout).unwrap();
    assert_eq!(doc["breaking"][0]["from"], "1.1.0", "{doc}");
    assert_eq!(doc["breaking"][0]["to"], "2.0.0", "{doc}");
    assert_eq!(doc["breaking"][0]["applied"], false, "{doc}");
    let r = sb.mind(&["upgrade", "--dry-run"]);
    assert!(
        r.stdout.contains("1.1.0 -> 2.0.0 (breaking, not applied"),
        "{}",
        r.stdout
    );
    assert_eq!(
        std::fs::read(sb.mind_home.join("sources.json")).unwrap(),
        registry
    );
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "<2.0", "{pin}");
    assert_eq!(commit, b);
}

#[test]
fn a_range_that_does_not_parse_is_a_usage_error() {
    // spec: VER-22
    let (sb, _) = released("ver-bad-range", RELEASE_TAGS);
    for bad in ["version=<v2", "version=v1", "version=1.2.3.4", "version="] {
        let r = sb.mind(&["meld", &sb.spec(), "--pin", bad]);
        assert!(!r.success, "{bad}: {}", r.stdout);
        assert!(
            r.stderr.contains("invalid --pin value"),
            "{bad}: {}",
            r.stderr
        );
        assert!(sb.entry().is_none(), "{bad}: nothing is registered");
    }
}

#[test]
fn no_release_tags_uses_the_default_template() {
    // spec: VER-4
    let sb = Sandbox::new("ver-default-template");
    let a = sb.commit("bare", "");
    sb.tag("1.0.0", &a);
    let b = sb.commit("prefixed", "");
    sb.tag("v1.3.0", &b);
    sb.tag("release-1.9.0", &b);
    sb.commit("tip", "");
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=1"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.3.0", "{pin}");
    assert_eq!(commit, b);

    // No tag a release at all: the meld fails and registers nothing.
    let sb = Sandbox::new("ver-no-releases");
    let a = sb.commit("only", "");
    sb.tag("stable", &a);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1"]);
    assert!(!r.success);
    assert!(r.stderr.contains("no tag is a release"), "{}", r.stderr);
    assert!(sb.entry().is_none());
}

#[test]
fn the_template_comes_from_the_default_branch() {
    // spec: VER-3
    // The releases themselves declare no template; only the default-branch
    // tip does, with a prefix no default-template tag would match.
    let sb = Sandbox::new("ver-tip-template");
    let a = sb.commit("one", "");
    sb.tag("skills-v1.0.0", &a);
    sb.tag("v1.5.0", &a);
    sb.commit("tip", "[source]\nrelease-tags = \"skills-v{version}\"\n");
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, _) = sb.pin();
    assert_eq!(pin["value"]["tag"], "skills-v1.0.0", "{pin}");
}

#[test]
fn meld_defaults_to_the_caret_of_the_highest_release() {
    // spec: VER-50 VER-52
    let (sb, [_a, _b, c]) = released("ver-default-pin", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.remote_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(
        r.stderr.contains("follows releases ^2.0.0 (now 2.0.0)")
            && r.stderr.contains("asks before a new major"),
        "the meld says it follows releases: {}",
        r.stderr
    );
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["kind"], "version", "{pin}");
    assert_eq!(pin["value"]["range"], "^2.0.0", "{pin}");
    assert_eq!(pin["value"]["resolved"], "2.0.0", "{pin}");
    assert_eq!(pin["value"]["tag"], "v2.0.0", "{pin}");
    assert_eq!(commit, c, "the release commit, not the default-branch tip");
    assert!(sb.installed_agent().contains("two-zero"));
}

#[test]
fn the_default_pin_skips_prereleases_and_yanked_versions() {
    // spec: VER-50
    let tip = "[source]\nrelease-tags = \"v{version}\"\nyanked = [\"2.0.0\"]\n";
    let (sb, [_a, b, _c]) = released("ver-default-yanked", tip);
    let r = sb.mind(&["meld", &sb.remote_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["value"]["range"], "^1.1.0", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
}

#[test]
fn the_default_pin_skips_a_release_that_needs_a_newer_mind() {
    // spec: VER-50 VER-41 -- the caret of the highest release this binary
    // meets, not of one it would only warn about.
    let sb = Sandbox::new("ver-default-min-mind");
    let a = sb.commit("one-zero", RELEASE_TAGS);
    sb.tag("v1.0.0", &a);
    let b = sb.commit("two-zero", NEEDS_NEWER_MIND);
    sb.tag("v2.0.0", &b);
    sb.commit("tip", RELEASE_TAGS);

    let r = sb.mind(&["meld", &sb.remote_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(
        r.stderr.contains("skipped 2.0.0: needs mind 99.0"),
        "{}",
        r.stderr
    );
    let (pin, commit) = sb.remote_pin();
    assert_eq!(pin["value"]["range"], "^1.0.0", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.0.0", "{pin}");
    assert_eq!(pin["value"]["highest"], "2.0.0", "{pin}");
    assert_eq!(commit, a);
}

#[test]
fn no_stable_release_follows_the_default_branch_and_says_so() {
    // spec: VER-50
    let sb = Sandbox::new("ver-default-rc-only");
    let rc = sb.commit("rc", RELEASE_TAGS);
    sb.tag("v1.0.0-rc.1", &rc);
    let tip = sb.commit("tip", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.remote_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(
        r.stderr
            .contains("has no stable release; following the default branch"),
        "{}",
        r.stderr
    );
    let (pin, commit) = sb.remote_pin();
    assert_ne!(pin["kind"], "version", "{pin}");
    assert_eq!(commit, tip);
}

#[test]
fn a_local_meld_stays_linked_to_its_working_tree() {
    // spec: VER-50 CLI-27
    let (sb, _) = released("ver-default-local", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_ne!(pin["kind"], "version", "{pin}");
    assert_eq!(commit, sb.head(), "the working-tree HEAD");
    assert!(sb.installed_agent().contains("unreleased"));
}
