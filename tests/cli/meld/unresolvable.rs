use super::*;

#[test]
fn meld_pin_ref_unresolvable_is_refused_and_registers_nothing() {
    // spec: CLI-18 - a pin that does not resolve in the remote is an error
    // and nothing is registered. The two-step clone re-clones at the resolved
    // pin after reading mind.toml; a failure of that second clone must not leave
    // a registered source nor a stray clone dir on disk.
    let (sb, _v1, _v2) = make_pinnable_repo("pintest-bad-ref");
    let spec = sb.source_spec();

    // A 40-char hex sha that does not exist in the remote.
    let bogus = "0123456789abcdef0123456789abcdef01234567";
    let r = sb.mind(&["meld", &spec, "--pin-ref", bogus]);
    assert!(
        !r.success,
        "unresolvable --pin-ref must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    // The error names the sha, without git's own output.
    assert_eq!(
        r.stderr.trim(),
        format!(
            "error: invalid ref value '{bogus}': no branch or tag on the remote reaches this commit"
        )
    );

    // Nothing registered.
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("no sources melded"),
        "no source must be registered after an unresolvable pin: {}",
        sources.stdout
    );
    // sources.json, if present, must not list the source.
    let sources_json = sb.mind_home.join("sources.json");
    if sources_json.exists() {
        let json = std::fs::read_to_string(&sources_json).unwrap();
        assert!(
            !json.contains("pintest-bad-ref"),
            "sources.json must not contain the failed source: {json}"
        );
    }
    // No stray clone dir is left under MIND_HOME for this source.
    let clone = clone_dir_of(&sb, "pintest-bad-ref");
    assert!(
        !clone.exists(),
        "an unresolvable pin must not leave a stray clone dir at {}",
        clone.display()
    );
}

#[test]
fn meld_pin_tag_unresolvable_is_refused_and_registers_nothing() {
    // spec: CLI-18 - same as above for a tag that does not exist in the remote.
    // Here the re-clone uses `clone --branch <tag>` which fails outright, so the
    // staging clone dir never materializes.
    let (sb, _v1, _v2) = make_pinnable_repo("pintest-bad-tag");
    let spec = sb.source_spec();

    let r = sb.mind(&["meld", &spec, "--pin-tag", "v9.9-does-not-exist"]);
    assert!(
        !r.success,
        "unresolvable --pin-tag must fail: stdout={} stderr={}",
        r.stdout, r.stderr
    );
    assert_eq!(
        r.stderr.trim(),
        "error: invalid ref value 'v9.9-does-not-exist': the remote has no tag with this name"
    );

    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("no sources melded"),
        "no source must be registered after an unresolvable tag pin: {}",
        sources.stdout
    );
    let clone = clone_dir_of(&sb, "pintest-bad-tag");
    assert!(
        !clone.exists(),
        "an unresolvable tag pin must not leave a stray clone dir at {}",
        clone.display()
    );
}

#[test]
fn a_missing_pin_is_named_on_a_first_meld_a_repin_and_a_sync() {
    // spec: CLI-18
    let (sb, _v1, _v2) = make_pinnable_repo("pintest-missing");
    let spec = sb.source_spec();
    let no_branch = "invalid ref value 'nope': the remote has no branch with this name";
    let no_tag = "invalid ref value 'nope': the remote has no tag with this name";
    let no_name = "invalid ref value 'nope': the remote has no branch or tag with this name";
    let cases = [
        ("branch=nope", no_branch),
        ("tag=nope", no_tag),
        ("nope", no_name),
        // A branch does not stand in for a tag, nor a tag for a branch.
        (
            "tag=main",
            "invalid ref value 'main': the remote has no tag with this name",
        ),
        (
            "branch=v1.0",
            "invalid ref value 'v1.0': the remote has no branch with this name",
        ),
    ];
    for (pin, want) in cases {
        let r = sb.mind(&["meld", &spec, "--pin", pin, "--register-only"]);
        assert!(!r.success, "{pin}: {}", r.stdout);
        assert_eq!(r.stderr.trim(), format!("error: {want}"), "{pin}");
    }
    let r = sb.mind(&["meld", &spec, "--pin", "tag=nope", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("json error envelope");
    assert_eq!(doc["error"]["kind"], "invalid-ref");
    assert_eq!(doc["error"]["message"], no_tag);

    // A re-pin of a linked source clones; one of a pinned source fetches.
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
    for linked in [true, false] {
        for (pin, want) in cases {
            let r = sb.mind(&["meld", &spec, "--pin", pin, "--yes"]);
            assert!(!r.success, "{pin} linked={linked}: {}", r.stdout);
            assert_eq!(r.stderr.trim(), format!("error: {want}"), "{pin}");
        }
        let r = sb.mind(&["meld", &spec, "--pin", "tag=v1.0", "--yes"]);
        assert!(r.success, "{} {}", r.stdout, r.stderr);
    }

    // The followed tag is deleted upstream.
    git(&sb.source, &["tag", "-d", "v1.0"]);
    let r = sb.mind(&["sync"]);
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(
        all.contains("invalid ref value 'v1.0': the remote has no tag with this name"),
        "{all}"
    );
    assert!(!all.contains("couldn't find remote ref"), "{all}");
}

#[test]
fn a_renamed_default_remote_does_not_break_meld_or_sync() {
    // spec: CLI-280 -- the user's git config names a clone's remote `upstream`.
    let (sb, _v1, v2) = make_pinnable_repo("pintest-remote-name");
    let url = format!("file://{}", sb.source.display());
    let env = [
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "clone.defaultRemoteName"),
        ("GIT_CONFIG_VALUE_0", "upstream"),
    ];
    for pin in ["branch=main", "tag=v1.0", "HEAD", &v2] {
        let r = sb.mind_env(&["meld", &url, "--pin", pin, "--register-only"], &env);
        assert!(r.success, "{pin}: {} {}", r.stdout, r.stderr);
        let r = sb.mind_env(&["sync"], &env);
        assert!(r.success, "{pin}: {} {}", r.stdout, r.stderr);
        let r = sb.mind_env(&["unmeld", "*", "--yes"], &env);
        assert!(r.success, "{pin}: {} {}", r.stdout, r.stderr);
    }
}

#[test]
fn recall_shows_what_a_source_is_pinned_to() {
    // spec: CLI-278
    let (sb, v1, v2) = make_pinnable_repo("pintest-shown");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--yes"]).success);
    let shown = |want: &str| {
        for args in [&["recall"][..], &["recall", "--sources"][..]] {
            let r = sb.mind(args);
            assert!(r.stdout.contains(want), "{args:?} {want}: {}", r.stdout);
        }
    };
    let (v1, v2) = (&v1[..8], &v2[..8]);
    shown(&format!("[{v2}]"));
    for (pin, want) in [
        ("tag=v1.0", format!("[{v1} tag v1.0]")),
        ("branch=main", format!("[{v2} branch main]")),
        ("v1.0", format!("[{v1} pinned]")),
    ] {
        let r = sb.mind(&["meld", &spec, "--pin", pin, "--yes"]);
        assert!(r.success, "{} {}", r.stdout, r.stderr);
        shown(&want);
    }
}

#[test]
fn pinned_local_meld_hook_failure_leaves_no_orphan_clone() {
    // spec: CLI-18, CLI-27, HOOK-30
    // A pinned local source (`--pin-ref`) is snapshotted into the sources tree
    // rather than read from the working tree. When a hook fails during that meld,
    // the snapshot clone must be removed (no orphan) and the source must not be
    // registered. The working tree itself must be untouched (CLI-27).
    let sb = sandbox_with_declared_hook("agents", "exit 1");
    let spec = sb.source_spec();

    // Read HEAD sha to supply as --pin-ref (so this becomes a pinned-local meld).
    let sha = {
        let out = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&sb.source)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };

    let r = sb.mind(&[
        "meld",
        &spec,
        "--pin-ref",
        &sha,
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(
        !r.success,
        "hook failure must fail the meld: {} {}",
        r.stdout, r.stderr
    );

    // Nothing registered.
    assert!(
        sb.mind(&["recall", "--sources"])
            .stdout
            .contains("no sources melded"),
        "source must not be registered after a failed hook"
    );

    // The snapshot clone must be gone -- no orphan under the sources tree.
    let sources_tree = sb.mind_home.join("sources");
    if sources_tree.exists() {
        let clone = sources_tree
            .join("local")
            .join(sb.base_name())
            .join("agents");
        assert!(
            !clone.exists(),
            "pinned-local clone must be removed on hook failure, found orphan at {}",
            clone.display()
        );
    }

    // The working tree itself must be untouched (CLI-27).
    assert!(
        sb.source.exists(),
        "working tree must survive a failed pinned-local meld: {}",
        sb.source.display()
    );
}
