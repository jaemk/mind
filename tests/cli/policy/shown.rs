//! What the read-only commands show under a managed policy.

use super::*;

/// Run `config <args>` as JSON under `policy`.
fn config_json(sb: &Sandbox, args: &[&str], policy: &str) -> serde_json::Value {
    let mut full = vec!["--json", "config"];
    full.extend(args);
    let r = sb.mind_env(&full, &[("MIND_POLICY_FILE", policy)]);
    assert!(r.success, "{full:?}: {}", r.stderr);
    serde_json::from_str(&r.stdout).expect("one JSON document")
}

#[test]
fn a_lobe_lock_shows_the_policy_lobes_not_the_config_ones() {
    // spec: POL-74 CLI-110 CLI-111 CLI-318
    let sb = Sandbox::named("agents");
    let mine = sb.base.join("my-lobe").display().to_string();
    let org = sb.base.join("org-lobe").display().to_string();
    assert!(sb.mind(&["config", "lobes", "add", &mine]).success);
    let policy = write_policy(
        &sb,
        &format!("[lobes]\nlock = true\ntargets = [\"{org}\"]\n"),
    );
    let envs = [
        ("MIND_POLICY_FILE", policy.as_str()),
        ("MIND_AGENT_HOMES", "/elsewhere"),
    ];

    let list = sb.mind_env(&["config", "lobes", "list"], &envs);
    assert!(list.success, "{}", list.stderr);
    assert_eq!(
        list.stdout,
        format!(
            "{org}  (managed policy)\n\
             note: the managed policy locks the lobes: the ones in config.toml and \
             MIND_AGENT_HOMES are not used\n"
        )
    );

    let show = sb.mind_env(&["config", "show"], &envs);
    assert!(show.success, "{}", show.stderr);
    assert!(
        show.stdout
            .contains(&format!("lobes = {org}  (managed policy)")),
        "{}",
        show.stdout
    );
    assert!(!show.stdout.contains(&mine), "{}", show.stdout);
    assert!(!show.stdout.contains("overrides"), "{}", show.stdout);
    assert!(
        show.stdout.contains("the managed policy locks the lobes"),
        "{}",
        show.stdout
    );

    for args in [&["lobes", "list"][..], &["show"][..]] {
        let doc = config_json(&sb, args, &policy);
        assert_eq!(doc["lobes_locked"], true, "{args:?}: {doc}");
        assert_eq!(
            doc["policy_lobes"],
            serde_json::json!([{"path": org, "kinds": null}]),
            "{args:?}: {doc}"
        );
        // `lobes` stays the config's own list.
        assert!(doc["lobes"].to_string().contains(&mine), "{args:?}: {doc}");
    }
}

#[test]
fn a_lobe_lock_without_targets_pins_the_claude_directory() {
    // spec: POL-74 POL-40 -- the user's variables do not move it.
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, "[lobes]\nlock = true\n");
    let home = sb.base.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let pinned = home.join(".claude").display().to_string();
    let home = home.display().to_string();
    let elsewhere = sb.base.join("elsewhere");
    let other = elsewhere.display().to_string();
    let list = |default: &str| {
        let envs = [
            ("MIND_POLICY_FILE", policy.as_str()),
            ("HOME", home.as_str()),
            ("MIND_DEFAULT_LOBE", default),
            ("CLAUDE_CONFIG_DIR", other.as_str()),
        ];
        let r = sb.mind_env(&["config", "lobes", "list"], &envs);
        assert!(r.success, "{}", r.stderr);
        let meld = sb.mind_env(&["meld", &sb.source_spec(), "--yes"], &envs);
        assert!(meld.success, "{} {}", meld.stdout, meld.stderr);
        r.stdout
    };
    // Nothing of the user's is ignored, so there is no note.
    assert_eq!(list(&pinned), format!("{pinned}  (managed policy)\n"));
    assert!(list(&other).starts_with(&format!("{pinned}  (managed policy)\n")));
    assert!(Path::new(&pinned).join("skills/review").exists());
    assert!(!elsewhere.exists());
}

#[test]
fn unlocked_policy_lobes_are_listed_before_the_users() {
    // spec: POL-74 POL-41
    let sb = Sandbox::named("agents");
    let org = sb.base.join("org-lobe").display().to_string();
    let policy = write_policy(&sb, &format!("[lobes]\ntargets = [\"{org}\"]\n"));
    let envs = [("MIND_POLICY_FILE", policy.as_str())];
    let default = sb.claude_home.display().to_string();

    let list = sb.mind_env(&["config", "lobes", "list"], &envs);
    assert_eq!(list.stdout, format!("{org}  (managed policy)\n{default}\n"));

    // A configured lobe the policy also names is one lobe.
    let mine = sb.base.join("my-lobe").display().to_string();
    for lobe in [&mine, &org] {
        let r = sb.mind(&["config", "lobes", "add", lobe]);
        assert!(r.success, "{}", r.stderr);
    }
    let list = sb.mind_env(&["config", "lobes", "list"], &envs);
    assert_eq!(
        list.stdout,
        format!("{org}  (managed policy)\n{default}\n{mine}\n")
    );
    let show = sb.mind_env(&["config", "show"], &envs);
    assert!(
        show.stdout.contains(&format!(
            "lobes = {org}  (managed policy), {default}, {mine}\n"
        )),
        "{}",
        show.stdout
    );
    let doc = config_json(&sb, &["show"], &policy);
    assert_eq!(doc["lobes_locked"], false, "{doc}");
    assert_eq!(
        doc["policy_lobes"],
        serde_json::json!([{"path": org, "kinds": null}]),
        "{doc}"
    );
}

#[test]
fn a_locked_link_project_names_the_command_that_was_run() {
    // spec: POL-40
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, "[lobes]\nlock = true\n");
    let home = sb.base.display().to_string();
    let envs = [("MIND_POLICY_FILE", policy.as_str()), ("HOME", &home)];
    let dir = sb.base.join("project");
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.display().to_string();

    let r = sb.mind_env(&["link-project", &dir], &envs);
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr.contains("`mind link-project` is refused"),
        "{}",
        r.stderr
    );
    let r = sb.mind_env(&["config", "lobes", "remove", &dir], &envs);
    assert!(
        r.stderr.contains("`mind config lobes remove` is refused"),
        "{}",
        r.stderr
    );
}

#[test]
fn recall_works_while_the_policy_cannot_be_read() {
    // spec: POL-73
    let sb = melded();
    assert!(sb.mind(&["learn", "skill:review"]).success);
    let stray = sb.claude_home.join("skills/stray");
    write(&stray.join("SKILL.md"), "---\nname: stray\n---\n");
    let policy = write_policy(&sb, "[sources]\nallowed = []\n");
    let envs = [("MIND_POLICY_FILE", policy.as_str())];

    let r = sb.mind_env(&["recall"], &envs);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("skill:review"), "{}", r.stdout);
    assert!(!r.stdout.contains("skill:stray"), "{}", r.stdout);
    assert!(
        r.stderr
            .contains("warning: unmanaged items are not listed: invalid managed policy at"),
        "{}",
        r.stderr
    );
    // The parser's own lines, not run together.
    assert!(r.stderr.contains("\n2 | allowed = []\n"), "{}", r.stderr);

    for args in [
        &["recall", "--sources"][..],
        &["recall", "--json"][..],
        &["recall", "--tree"][..],
        &["recall", "skill:review"][..],
    ] {
        let r = sb.mind_env(args, &envs);
        assert!(r.success, "{args:?}: {}", r.stderr);
    }

    // A command that changes something still refuses.
    let r = sb.mind_env(&["learn", "agent:dev", "--yes"], &envs);
    assert!(!r.success, "{}", r.stdout);
}

#[test]
fn review_policy_keeps_the_lines_of_a_parse_error() {
    // spec: POL-50
    let sb = Sandbox::named("agents");
    let policy = write_policy(&sb, "[sources]\nallowed = []\n");
    let r = sb.mind(&["review", "--policy", &policy]);
    assert!(!r.success, "{}", r.stdout);
    assert!(r.stderr.contains("\n2 | allowed = []\n"), "{}", r.stderr);
}
