use super::*;

#[test]
fn sync_stays_put_when_no_release_in_range_is_left() {
    // spec: VER-43
    let (sb, [_a, b, _c]) = released("ver-tags-gone", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"])
            .success
    );
    git(&sb.source, &["tag", "-d", "v1.0.0", "v1.1.0"]);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");
    assert_eq!(commit, b);
}

#[test]
fn a_version_move_never_grants_hook_consent() {
    // spec: VER-70 HOOK-22 HOOK-23
    let sb = Sandbox::new("ver-hooks");
    let log = sb.base.join("update.log");
    let toml = format!(
        "{RELEASE_TAGS}\n[[hooks]]\nrun = \"echo ran >> {}\"\nevent = \"update\"\n",
        log.display()
    );
    let runs = || {
        std::fs::read_to_string(&log)
            .map(|s| s.lines().count())
            .unwrap_or(0)
    };
    let a = sb.commit("one-zero", &toml);
    sb.tag("v1.0.0", &a);
    let b = sb.commit("two-zero", &toml);
    sb.tag("v2.0.0", &b);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );

    // A compatible move under --yes, with no terminal: the hook is skipped.
    let c = sb.commit("one-one", &toml);
    sb.tag("v1.1.0", &c);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert_eq!(sb.pin().1, c);
    assert_eq!(runs(), 0, "--yes is not hook consent: {}", r.stdout);

    // A breaking move taken with --allow-breaking: still skipped.
    let r = sb.mind(&["upgrade", "--allow-breaking", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert_eq!(sb.pin().1, b);
    assert_eq!(runs(), 0, "--allow-breaking is not hook consent");

    // Only the dangerous flag runs it.
    let r = sb.mind(&[
        "upgrade",
        "--yes",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert_eq!(runs(), 1, "{}", r.stdout);
}

#[test]
fn sync_does_not_follow_a_moved_release_tag() {
    // spec: VER-44
    let (sb, [_a, b, _c]) = released("ver-moved", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"])
            .success
    );
    assert_eq!(sb.pin().1, b);

    // Re-point v1.1.0 at a new commit, with no newer 1.x release.
    let moved = sb.commit("moved", RELEASE_TAGS);
    sb.tag("v1.1.0", &moved);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    assert!(
        r.stderr.contains("release tag v1.1.0 moved"),
        "warns about the moved tag: {}",
        r.stderr
    );
    let (pin, commit) = sb.pin();
    assert_eq!(commit, b, "keeps the recorded commit");
    assert_eq!(pin["value"]["tag"], "v1.1.0");

    // Re-melding with --pin accepts the moved tag.
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"]);
    assert!(r.success, "re-pin: {}", r.stderr);
    assert_eq!(sb.pin().1, moved);
}

/// Assert that the stderr line containing `needle` carries no U+202E.
pub(super) fn stripped_line(stderr: &str, needle: &str) {
    let line = stderr
        .lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?} in {stderr:?}"));
    assert!(!line.contains('\u{202e}'), "{line:?}");
}

#[test]
fn release_warnings_and_errors_strip_control_bytes_from_the_source_name() {
    // spec: VER-11 VER-42 VER-44 DSC-95
    // No release-tags: the default template reads both `v1.0.0` and `1.0.0`,
    // here at different commits, so 1.0.0 is ambiguous and skipped.
    let sb = Sandbox::new("ver-warn-\u{202e}der");
    let a = sb.commit("one-zero", "");
    sb.tag("v1.0.0", &a);
    let b = sb.commit("one-zero-again", "");
    sb.tag("1.0.0", &b);
    let c = sb.commit("one-one", "");
    sb.tag("v1.1.0", &c);

    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^3", "--register-only"]);
    assert!(!r.success, "meld must fail: {}", r.stdout);
    stripped_line(&r.stderr, "no release matches ^3");

    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    stripped_line(
        &r.stderr,
        "tags 1.0.0 and v1.0.0 name the same version at different commits",
    );
    assert_eq!(sb.pin().1, c);

    let moved = sb.commit("moved", "");
    sb.tag("v1.1.0", &moved);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    stripped_line(&r.stderr, "release tag v1.1.0 moved");
}

#[test]
fn a_yanked_release_is_never_selected() {
    // spec: VER-46
    // The yanked list is read from the default-branch tip.
    let tip = "[source]\nrelease-tags = \"v{version}\"\nyanked = [\"1.1.0\"]\n";
    let (sb, [a, _b, _c]) = released("ver-yanked", tip);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["resolved"], "1.0.0", "{pin}");
    assert_eq!(commit, a);
}

#[test]
fn sync_puts_a_clone_back_at_the_recorded_release() {
    // spec: VER-44 CLI-293 -- a clone made again after the tag moved, and one a
    // stopped run left at another release, end at the recorded commit.
    let (sb, [_a, b, c]) = released("ver-put-back", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--register-only"])
            .success
    );
    let doc = sb.mind(&["--json", "unmeld", "ver-put-back", "--dry-run"]);
    let doc: Value = serde_json::from_str(&doc.stdout).unwrap();
    let clone = PathBuf::from(doc["sources"][0]["clone"].as_str().unwrap());
    let agent = || std::fs::read_to_string(clone.join("agents/dev.md")).unwrap();
    assert!(agent().contains("one-one"));

    git(&clone, &["fetch", "-q", "origin", &c]);
    git(&clone, &["reset", "-q", "--hard", &c]);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    assert_eq!(sb.pin().1, b);
    assert!(agent().contains("one-one"), "{}", agent());

    let moved = sb.commit("moved", RELEASE_TAGS);
    sb.tag("v1.1.0", &moved);
    std::fs::remove_dir_all(&clone).unwrap();
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);
    assert!(
        r.stderr.contains("release tag v1.1.0 moved"),
        "{}",
        r.stderr
    );
    assert_eq!(sb.pin().1, b);
    assert!(agent().contains("one-one"), "{}", agent());
}
