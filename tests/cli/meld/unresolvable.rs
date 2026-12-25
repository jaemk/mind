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
    let r = sb.mind(&["meld", &spec, "--pin", bogus, "--register-only"]);
    assert!(
        !r.success,
        "unresolvable --pin must fail: stdout={} stderr={}",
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

    let r = sb.mind(&[
        "meld",
        &spec,
        "--pin",
        "tag=v9.9-does-not-exist",
        "--register-only",
    ]);
    assert!(
        !r.success,
        "unresolvable --pin tag= must fail: stdout={} stderr={}",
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
    let r = sb.mind(&[
        "meld",
        &spec,
        "--pin",
        "tag=nope",
        "--json",
        "--register-only",
    ]);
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

/// `git <args>` in `repo`, returning its trimmed stdout.
fn git_out(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn a_command_run_from_a_git_hook_leaves_the_users_repo_alone() {
    // spec: CLI-282 -- git exports GIT_DIR and GIT_INDEX_FILE to its hooks, and
    // they outrank the directory a git command runs in.
    let (sb, _v1, _v2) = make_pinnable_repo("caller-repo");
    let url = format!("file://{}", sb.source.display());

    // The user's project: a clone one commit ahead of its own remote.
    let upstream = sb.base.join("upstream");
    write(&upstream.join("app.txt"), "upstream\n");
    git(&upstream, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&upstream, &["config", "user.email", "t@t"]);
    git(&upstream, &["config", "user.name", "t"]);
    git(&upstream, &["add", "-A"]);
    git(&upstream, &["commit", "-qm", "upstream"]);
    let project = sb.base.join("project");
    git(
        &sb.base,
        &["clone", "-q", &upstream.to_string_lossy(), "project"],
    );
    git(&project, &["config", "user.email", "t@t"]);
    git(&project, &["config", "user.name", "t"]);
    write(&project.join("app.txt"), "mine\n");
    git(&project, &["commit", "-aqm", "mine"]);
    let state = || {
        (
            git_out(&project, &["rev-parse", "HEAD"]),
            git_out(&project, &["status", "--porcelain"]),
            git_out(&project, &["for-each-ref"]),
        )
    };
    let before = state();

    let git_dir = project.join(".git").to_string_lossy().into_owned();
    let index = project.join(".git/index").to_string_lossy().into_owned();
    let env = [
        ("GIT_DIR", git_dir.as_str()),
        ("GIT_INDEX_FILE", index.as_str()),
        ("GIT_PREFIX", ""),
    ];

    // A pin makes a clone; an unpinned local source is read in place.
    let r = sb.mind_env(&["meld", &url, "--pin", "branch=main", "--yes"], &env);
    assert_eq!(state(), before, "meld changed the user's repo");

    sb.write_and_commit(
        "agents/dev.md",
        "---\nname: dev\ndescription: dev agent v3\n---\n# dev v3\n",
    );
    let r2 = sb.mind_env(&["upgrade", "--yes"], &env);
    assert_eq!(state(), before, "upgrade changed the user's repo");
    for r in [r, r2] {
        assert!(r.success, "{} {}", r.stdout, r.stderr);
    }
    let installed = std::fs::read_to_string(sb.claude_home.join("agents/dev.md")).unwrap();
    assert!(installed.contains("dev v3"), "{installed}");
}

#[test]
fn a_mind_hook_does_not_see_the_callers_repo() {
    // spec: CLI-282 -- a hook that runs git means the repo it runs in.
    let sb = sandbox_with_declared_hook("caller-hook", "git rev-parse --show-toplevel > top.txt");
    let other = sb.base.join("other");
    git(&sb.base, &["init", "-q", "other"]);
    let git_dir = other.join(".git").to_string_lossy().into_owned();
    let url = format!("file://{}", sb.source.display());
    let r = sb.mind_env(
        &[
            "meld",
            &url,
            "--pin",
            "branch=main",
            "--accept-hooks",
            "--yes",
        ],
        &[
            ("GIT_DIR", &git_dir),
            ("GIT_WORK_TREE", &other.to_string_lossy()),
        ],
    );
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(!other.join("top.txt").exists());
    let clones = sb.mind_home.join("sources");
    let mut found = Vec::new();
    let mut dirs = vec![clones.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.ends_with("top.txt") {
                found.push(std::fs::read_to_string(&path).unwrap());
            } else if path.is_dir() && !path.ends_with(".git") {
                dirs.push(path);
            }
        }
    }
    let [top] = found.as_slice() else {
        panic!("one hook output expected: {found:?}");
    };
    let top = Path::new(top.trim());
    assert!(
        top.starts_with(clones.canonicalize().unwrap()),
        "the hook saw {}",
        top.display()
    );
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
fn meld_takes_the_name_of_a_melded_source() {
    // spec: CLI-289 -- the name `recall` shows is not a repo spec.
    let (sb, v1, _v2) = make_pinnable_repo("pintest-by-name");
    let spec = sb.source_spec();
    let link = format!("file://{spec}/blob/main/agents/dev.md");
    let bare = format!("local/{}/pintest-by-name", sb.base_name());
    let r = sb.mind(&["meld", &bare, "--yes"]);
    assert!(!r.success, "nothing has that name yet: {}", r.stdout);
    assert!(r.stderr.contains("not a valid repo spec"), "{}", r.stderr);

    for args in [
        &["meld", spec.as_str()][..],
        &["meld", spec.as_str(), "--namespace", "ns"][..],
        &["meld", link.as_str()][..],
        &["meld", link.as_str(), "--namespace", "ln"][..],
    ] {
        let r = sb.mind(&[args, &["--register-only"][..]].concat());
        assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
    }
    let names = || -> Vec<(String, serde_json::Value)> {
        let text = std::fs::read_to_string(sb.mind_home.join("sources.json")).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
        let sources = doc["sources"].as_array().unwrap();
        let of = |s: &serde_json::Value| (s["name"].as_str().unwrap().into(), s.clone());
        sources.iter().map(of).collect()
    };
    let before = names();
    let listed: Vec<&str> = before.iter().map(|(n, _)| n.as_str()).collect();
    let item = format!("{bare}#agents/dev.md");
    assert_eq!(
        listed,
        [
            bare.as_str(),
            &format!("{bare}@ns"),
            &item,
            &format!("{item}@ln")
        ]
    );
    for (name, _) in &before {
        let r = sb.mind(&["meld", name, "--pin", "tag=v1.0", "--register-only"]);
        assert!(r.success, "{name}: {} {}", r.stdout, r.stderr);
        let r = sb.mind(&["meld", name, "--register-only"]);
        assert!(r.success, "{name}: {} {}", r.stdout, r.stderr);
        assert!(!r.stdout.contains("note:"), "{name}: {}", r.stdout);
    }
    let after = names();
    assert_eq!(after.len(), before.len(), "nothing new is registered");
    for (name, source) in &after {
        assert_eq!(source["pin"]["value"], "v1.0", "{name}");
        assert_eq!(source["commit"], v1.as_str(), "{name}");
    }

    // Another namespace is another instance of the same repo.
    let r = sb.mind(&["meld", &bare, "--namespace", "two", "--register-only"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(names().last().unwrap().0, format!("{bare}@two"));
}

#[test]
fn pinned_local_meld_hook_failure_leaves_no_orphan_clone() {
    // spec: CLI-18, CLI-27, HOOK-30
    // A pinned local source (`--pin`) is snapshotted into the sources tree
    // rather than read from the working tree. When a hook fails during that meld,
    // the snapshot clone must be removed (no orphan) and the source must not be
    // registered. The working tree itself must be untouched (CLI-27).
    let sb = sandbox_with_declared_hook("agents", "exit 1");
    let spec = sb.source_spec();

    // Read HEAD sha to supply as --pin (so this becomes a pinned-local meld).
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
        "--pin",
        &sha,
        "--accept-hooks=install,update,uninstall",
        "--register-only",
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
