use super::*;

#[test]
fn upgrade_lists_a_breaking_release_without_applying_it() {
    // spec: VER-61
    let (sb, [_a, b, _c]) = released("ver-break-list", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    assert!(
        sb.installed_agent().contains("one-one"),
        "{}",
        sb.installed_agent()
    );
    for args in [vec!["upgrade"], vec!["upgrade", "--yes"]] {
        // spec: VER-63 -- no terminal and no --allow-breaking, and --yes alone,
        // both list the move and skip it.
        let r = sb.mind(&args);
        assert!(r.success, "{args:?}: {}", r.stderr);
        assert!(
            r.stdout.contains("1.1.0 -> 2.0.0 (breaking, not applied"),
            "{args:?}: {}",
            r.stdout
        );
        let (pin, commit) = sb.pin();
        assert_eq!(pin["value"]["range"], "^1", "{pin}");
        assert_eq!(commit, b);
        assert!(sb.installed_agent().contains("one-one"));
    }
}

#[test]
fn recall_shows_the_release_and_marks_breaking_and_yanked() {
    // spec: VER-90
    let (sb, _) = released("ver-recall-marks", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let take = format!(
        "breaking release 2.0.0 available; take it with `mind upgrade --allow-breaking --source '{}'`",
        sb.identity()
    );
    for args in [vec!["recall", "--sources"], vec!["recall"]] {
        let r = sb.mind(&args);
        assert!(r.success, "{args:?}: {}", r.stderr);
        assert!(
            r.stdout.contains("release 1.1.0 (^1)"),
            "{args:?}: {}",
            r.stdout
        );
        assert!(r.stdout.contains(&take), "{args:?}: {}", r.stdout);
        assert!(!r.stdout.contains("yanked"), "{args:?}: {}", r.stdout);
    }

    // 1.1.0 is yanked after the source resolved to it: sync records it and
    // recall marks it without a fetch.
    sb.commit(
        "yank",
        "[source]\nrelease-tags = \"v{version}\"\nyanked = [\"1.1.0\"]\n",
    );
    assert!(sb.mind(&["sync"]).success);
    let r = sb.mind(&["recall", "--sources"]);
    assert!(r.stdout.contains("release 1.1.0 is yanked"), "{}", r.stdout);
}

#[test]
fn the_breaking_release_lines_strip_control_bytes_from_the_source_name() {
    // spec: VER-61 VER-90 DSC-95
    let (sb, _) = released("ver-break-\u{202e}der", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind(&["upgrade"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    stripped_line(&r.stdout, "(breaking, not applied");
    let r = sb.mind(&["recall", "--sources"]);
    stripped_line(&r.stdout, "breaking release 2.0.0 available");
}

#[test]
fn json_reports_each_version_pinned_source_and_the_breaking_moves() {
    // spec: VER-91
    let (sb, _) = released("ver-json", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let expected = serde_json::json!({
        "range": "^1",
        "resolved": "1.1.0",
        "tag": "v1.1.0",
        "highest_available": "2.0.0",
        "breaking_available": true,
        "yanked": false,
        "recommended": null,
    });

    let r = sb.mind(&["recall", "--sources", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("recall JSON");
    assert_eq!(v["items"][0]["version"], expected, "{v}");

    let r = sb.mind(&["sync", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("sync JSON");
    assert_eq!(v["sources"][0]["source"], sb.identity().as_str(), "{v}");
    assert_eq!(v["sources"][0]["version"], expected, "{v}");

    let r = sb.mind(&["upgrade", "--yes", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("upgrade JSON");
    assert_eq!(v["sources"][0]["version"], expected, "{v}");
    assert_eq!(
        v["breaking"],
        serde_json::json!([{
            "source": sb.identity(),
            "from": "1.1.0",
            "to": "2.0.0",
            "applied": false,
            "recommended": false,
        }]),
        "{v}"
    );

    let r = sb.mind(&["upgrade", "--allow-breaking", "--yes", "--json"]);
    let v: Value = serde_json::from_str(r.stdout.trim()).expect("upgrade JSON");
    assert_eq!(v["breaking"][0]["applied"], true, "{v}");
    assert_eq!(v["sources"][0]["version"]["range"], "^2.0.0", "{v}");
    assert_eq!(
        v["sources"][0]["version"]["breaking_available"], false,
        "{v}"
    );
}

#[test]
fn allow_breaking_takes_the_new_major_and_upgrades_its_items() {
    // spec: VER-63
    let (sb, [_a, _b, c]) = released("ver-break-allow", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind(&["upgrade", "--allow-breaking", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(
        pin["value"]["range"], "^2.0.0",
        "the range moves to the new major"
    );
    assert_eq!(pin["value"]["resolved"], "2.0.0", "{pin}");
    assert_eq!(commit, c);
    assert!(
        sb.installed_agent().contains("two-zero"),
        "items upgrade through the ordinary pass: {}",
        sb.installed_agent()
    );
    // Nothing breaking is left to offer.
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(!r.stdout.contains("breaking"), "{}", r.stdout);
}

#[test]
fn a_terminal_prompts_for_each_breaking_release() {
    // spec: VER-62
    let (sb, [_a, b, c]) = released("ver-break-prompt", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );

    // Declined (the default): listed, not applied.
    let r = sb.mind_env(&["upgrade"], &[("MIND_TTY", "1")], Some("\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(r.stdout.contains("breaking, not applied"), "{}", r.stdout);
    assert_eq!(sb.pin().1, b);

    // Accepted, then the ordinary upgrade prompt for its items.
    let r = sb.mind_env(&["upgrade"], &[("MIND_TTY", "1")], Some("y\ny\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    let (pin, commit) = sb.pin();
    assert_eq!(pin["value"]["range"], "^2.0.0", "{pin}");
    assert_eq!(commit, c);
    assert!(
        sb.installed_agent().contains("two-zero"),
        "{}",
        sb.installed_agent()
    );
}

#[test]
fn the_breaking_prompt_shows_an_annotated_tags_notes() {
    // spec: VER-64
    let (sb, [_a, b, _c]) = released("ver-break-notes", RELEASE_TAGS);
    let d = sb.commit("three-zero", RELEASE_TAGS);
    git(
        &sb.source,
        &[
            "tag",
            "-a",
            "v3.0.0",
            "-m",
            "Drop the dev agent's \x1b[31mold\x1b[0m flags\n\nSee the migration notes.",
            &d,
        ],
    );
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind_env(&["upgrade"], &[("MIND_TTY", "1")], Some("\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(r.stderr.contains("notes for v3.0.0:"), "{}", r.stderr);
    assert!(
        r.stderr.contains("Drop the dev agent's old flags"),
        "sanitized: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("See the migration notes."),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains('\x1b'), "no escape reaches the terminal");
    assert_eq!(sb.pin().1, b, "declined");
}

#[test]
fn a_lightweight_breaking_tag_shows_no_notes() {
    // spec: VER-64
    let (sb, _) = released("ver-break-no-notes", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind_env(&["upgrade"], &[("MIND_TTY", "1")], Some("\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(!r.stderr.contains("notes for"), "{}", r.stderr);
}

#[test]
fn the_breaking_prompt_caps_long_notes_at_twenty_lines() {
    // spec: VER-64
    let (sb, _) = released("ver-break-notes-cap", RELEASE_TAGS);
    let d = sb.commit("three-zero", RELEASE_TAGS);
    let body: Vec<String> = (2..=30).map(|n| format!("body {n}")).collect();
    let message = format!("Release three\n\n{}", body.join("\n"));
    git(&sb.source, &["tag", "-a", "v3.0.0", "-m", &message, &d]);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind_env(&["upgrade"], &[("MIND_TTY", "1")], Some("\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    // The subject, the blank line after it, then the body: 20 lines in all.
    assert!(r.stderr.contains("Release three"), "{}", r.stderr);
    assert!(r.stderr.contains("body 19\n"), "{}", r.stderr);
    assert!(!r.stderr.contains("body 20"), "capped: {}", r.stderr);
    assert!(r.stderr.contains("\n  ...\n"), "{}", r.stderr);
}

#[test]
fn the_breaking_prompt_leaves_out_a_signed_tags_signature() {
    // spec: VER-64
    let (sb, _) = released("ver-break-notes-signed", RELEASE_TAGS);
    let key = sb.base.join("signing-key");
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(&key)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("ssh-keygen is needed to sign a test tag");
    assert!(status.success(), "ssh-keygen failed");
    let d = sb.commit("three-zero", RELEASE_TAGS);
    let signing_key = format!("user.signingkey={}", key.display());
    git(
        &sb.source,
        &[
            "-c",
            "gpg.format=ssh",
            "-c",
            &signing_key,
            "tag",
            "-s",
            "v3.0.0",
            "-m",
            "Signed release\n\nSee the migration notes.",
            &d,
        ],
    );
    let tag_object = Command::new("git")
        .args(["cat-file", "tag", "v3.0.0"])
        .current_dir(&sb.source)
        .output()
        .expect("read the tag object");
    assert!(
        String::from_utf8_lossy(&tag_object.stdout).contains("BEGIN SSH SIGNATURE"),
        "the tag is signed"
    );
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let r = sb.mind_env(&["upgrade"], &[("MIND_TTY", "1")], Some("\n"));
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(r.stderr.contains("notes for v3.0.0:"), "{}", r.stderr);
    assert!(r.stderr.contains("Signed release"), "{}", r.stderr);
    assert!(
        r.stderr.contains("See the migration notes."),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains("SIGNATURE"), "{}", r.stderr);
}
