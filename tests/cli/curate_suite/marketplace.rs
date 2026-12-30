//! The external plugins of a marketplace in `curate`, and listed sources that
//! cannot be registered.

use serde_json::Value;

use super::*;

/// Write a marketplace to `catalog` whose plugins are `entries`, JSON objects.
fn list_plugins(catalog: &Repo, entries: &[String]) {
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(r#"{{"name":"m","plugins":[{}]}}"#, entries.join(",")),
    );
}

/// The entry `name` for `repo`, with `keys` as more members of its source.
fn plugin(name: &str, repo: &Repo, keys: &str) -> String {
    format!(
        r#"{{"name":"{name}","source":{{"url":"file://{}"{keys}}}}}"#,
        repo.spec()
    )
}

/// The entry `name` for the plugin in the directory `path` of `repo`.
fn plugin_in(name: &str, repo: &Repo, path: &str) -> String {
    let keys = format!(r#","source":"git-subdir","path":"{path}""#);
    plugin(name, repo, &keys)
}

/// A repo with one skill, and one commit more than the sha it is returned with.
fn moved_repo(env: &Env, name: &str) -> (Repo, String) {
    let repo = env.repo(name);
    repo.write_and_commit("skills/kit/SKILL.md", "---\ndescription: Kit\n---\n# one\n");
    let first = repo.head();
    repo.write_and_commit("skills/kit/SKILL.md", "---\ndescription: Kit\n---\n# two\n");
    (repo, first)
}

fn ok(run: Run) -> Run {
    assert!(run.success, "{} {}", run.stdout, run.stderr);
    run
}

/// The registered source `identity`.
fn source(env: &Env, identity: &str) -> Option<Value> {
    let doc: Value = serde_json::from_str(&env.sources_json()).expect("sources.json");
    let sources = doc["sources"].as_array().expect("sources array");
    sources.iter().find(|s| s["name"] == identity).cloned()
}

/// `kind:source` of each change a `--json` run reports.
fn changes(doc: &Value) -> Vec<String> {
    let of = |c: &Value| {
        format!(
            "{}:{}",
            c["kind"].as_str().unwrap(),
            c["source"].as_str().unwrap()
        )
    };
    doc["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .map(of)
        .collect()
}

fn curate_json(env: &Env, args: &[&str], envs: &[(&str, &str)]) -> Value {
    let mut all = vec!["curate", "--json"];
    all.extend(args);
    let r = ok(env.mind_env(&all, envs, None));
    serde_json::from_str(&r.stdout).expect("one JSON document")
}

// spec: CUR-5 MKT-9
#[test]
fn a_marketplace_entrys_new_pin_is_applied() {
    let env = Env::new();
    let (kit, first) = moved_repo(&env, "kit");
    git(&kit.path, &["tag", "v2"]);
    let latest = kit.head();
    let catalog = env.repo("catalog");
    list_plugins(
        &catalog,
        &[plugin("kit", &kit, &format!(r#","sha":"{first}""#))],
    );
    ok(env.mind(&["meld", &catalog.spec(), "--recursive", "--yes"]));
    let identity = format!("{}@kit", env.ident("kit"));
    assert_eq!(
        source(&env, &identity).expect("registered")["commit"],
        *first
    );
    let clean = ok(env.mind(&["curate", "--check"]));
    assert!(clean.stdout.contains("up to date"), "{}", clean.stdout);

    list_plugins(&catalog, &[plugin("kit", &kit, r#","ref":"v2""#)]);
    let check = curate_json(&env, &["--check"], &[]);
    assert_eq!(changes(&check), [format!("repin:{identity}")]);
    ok(env.mind(&["curate", "--yes"]));
    let moved = source(&env, &identity).expect("still registered");
    assert_eq!(moved["commit"], *latest, "{moved}");
    let store = std::fs::read_to_string(env.claude_home.join("skills/kit:kit/SKILL.md"));
    assert!(store.expect("installed").contains("# two"));

    assert_eq!(
        moved["pin"],
        serde_json::json!({"kind": "tag", "value": "v2"})
    );

    // The recorded pin is the one the entry declares.
    let again = ok(env.mind(&["curate", "--check"]));
    assert!(again.stdout.contains("up to date"), "{}", again.stdout);
}

// spec: CUR-5 MKT-25
// A version of mind that took `ref` for a commit recorded it as one, and the
// plugin never moved again.
#[test]
fn a_plugin_frozen_at_its_branch_follows_it_again() {
    let env = Env::new();
    let (kit, _) = moved_repo(&env, "kit");
    let catalog = env.repo("catalog");
    list_plugins(&catalog, &[plugin("kit", &kit, r#","ref":"main""#)]);
    ok(env.mind(&["meld", &catalog.spec(), "--yes"]));
    let identity = format!("{}@kit", env.ident("kit"));
    let clean = ok(env.mind(&["curate", "--check"]));
    assert!(clean.stdout.contains("up to date"), "{}", clean.stdout);

    super::pins::set_recorded_pin(&env, &identity, "main");
    let check = ok(env.mind(&["curate", "--check"]));
    assert!(
        check
            .stdout
            .contains("lists it at main; registered as ref main"),
        "{}",
        check.stdout
    );
    ok(env.mind(&["curate", "--yes"]));
    let pin = source(&env, &identity).expect("registered")["pin"].clone();
    assert_eq!(
        pin,
        serde_json::json!({"kind": "follow-branch", "value": "main"})
    );
}

// spec: CUR-4 CUR-3 MKT-19
#[test]
fn a_plugin_added_to_a_marketplace_is_registered() {
    let env = Env::new();
    let mono = env.repo("mono");
    mono.write_and_commit("a/skills/one/SKILL.md", "---\ndescription: One\n---\n");
    mono.write_and_commit("b/skills/two/SKILL.md", "---\ndescription: Two\n---\n");
    let catalog = env.repo("catalog");
    list_plugins(&catalog, &[plugin_in("a", &mono, "a")]);
    ok(env.mind(&["meld", &catalog.spec(), "--yes"]));

    // The other plugin of the repo is not the first one renamed.
    list_plugins(&catalog, &[plugin_in("b", &mono, "b")]);
    let (a, b) = (
        format!("{}@a", env.ident("mono")),
        format!("{}@b", env.ident("mono")),
    );
    let applied = curate_json(&env, &["--yes"], &[]);
    assert_eq!(
        changes(&applied),
        [format!("register:{b}"), format!("unlist:{a}")]
    );
    assert_eq!(
        applied["applied"],
        serde_json::json!([format!("register:{b}")])
    );
    let added = source(&env, &b).expect("registered");
    assert_eq!(added["plugin_path"], "b", "{added}");
    assert_eq!(added["curated_by"], *env.ident("catalog"), "{added}");
    assert!(
        !env.claude_home.join("skills/b:two").exists(),
        "register only"
    );
}

// spec: CUR-8 MKT-8
#[test]
fn a_renamed_plugin_is_a_namespace_change() {
    let env = Env::new();
    let (kit, _) = moved_repo(&env, "kit");
    let catalog = env.repo("catalog");
    list_plugins(&catalog, &[plugin("kit", &kit, "")]);
    ok(env.mind(&["meld", &catalog.spec(), "--yes"]));
    list_plugins(&catalog, &[plugin("gear", &kit, "")]);

    let doc = curate_json(&env, &["--yes", "--prune"], &[]);
    let old = format!("{}@kit", env.ident("kit"));
    assert_eq!(changes(&doc), [format!("namespace:{old}")]);
    assert!(source(&env, &old).is_some(), "reported, not applied");

    // The two commands it prints.
    ok(env.mind(&["unmeld", &old, "--yes"]));
    ok(env.mind(&["curate", "--yes"]));
    assert!(source(&env, &format!("{}@gear", env.ident("kit"))).is_some());
}

// spec: CUR-21 MKT-9
#[test]
fn a_marketplace_pin_outside_branches_and_tags_is_refused() {
    let env = Env::new();
    let (kit, _) = moved_repo(&env, "kit");
    let (gear, _) = moved_repo(&env, "gear");
    let catalog = env.repo("catalog");
    list_plugins(&catalog, &[plugin("kit", &kit, "")]);
    ok(env.mind(&["meld", &catalog.spec(), "--yes"]));

    let pull = r#","ref":"refs/pull/1/head""#;
    list_plugins(
        &catalog,
        &[plugin("kit", &kit, pull), plugin("gear", &gear, pull)],
    );
    let r = ok(env.mind(&["curate", "--yes"]));
    assert!(
        r.stdout.contains("no changes in what could be checked"),
        "{}",
        r.stdout
    );
    assert_eq!(
        r.stdout.matches("pin-ref-not-allowed").count(),
        2,
        "{}",
        r.stdout
    );
    assert!(
        r.stderr
            .contains("marketplace.json: curator-declared pin 'refs/pull/1/head'"),
        "{}",
        r.stderr
    );
}

// spec: CUR-24 DSC-79
#[test]
fn an_entry_that_cannot_be_cloned_does_not_stop_the_run() {
    let env = Env::new();
    let (kit, _) = moved_repo(&env, "kit");
    let (lib, curator) = lib_and_curator(&env, ", install = true");
    ok(env.mind(&["meld", &curator.spec(), "--yes"]));
    let entries = |more: &str| {
        let gone = format!("{{ source = \"{}\" }}", env.base.join("gone").display());
        let lib = format!("{{ source = \"{}\", install = true }}", lib.spec());
        let kit = format!("{{ source = \"{}\", install = true }}", kit.spec());
        curator.curate_list(&if more == "kit" {
            vec![gone, lib, kit]
        } else {
            vec![gone, lib]
        });
    };
    let gone = env.ident("gone");

    // With nothing else to do, the run says what it skipped, not that it was
    // never told to apply.
    entries("");
    let only = ok(env.mind(&["curate", "--yes"]));
    assert!(
        only.stderr
            .contains(&format!("skipping '{gone}': clone failed")),
        "{}",
        only.stderr
    );
    assert!(
        only.stdout.contains(&format!("{gone}: clone-failure")),
        "{}",
        only.stdout
    );
    assert!(!only.stdout.contains("nothing applied"), "{}", only.stdout);

    entries("kit");
    let doc = curate_json(&env, &["--yes"], &[]);
    let kit = env.ident("kit");
    assert_eq!(
        changes(&doc),
        [format!("register:{gone}"), format!("register:{kit}")]
    );
    assert_eq!(doc["outcome"], "applied");
    assert_eq!(
        doc["applied"],
        serde_json::json!([format!("register:{kit}")])
    );
    assert_eq!(
        doc["skipped"],
        serde_json::json!([{"source": gone, "reason": "clone-failure"}])
    );
    assert!(env.claude_home.join("skills/kit").exists());
}

// spec: CUR-24 DSC-68
#[test]
fn curate_keeps_an_entrys_auth_failure_policy() {
    let env = Env::new();
    let fake = crate::fake_git_bin_dir(&env.base);
    let path = crate::prepend_path(&fake);
    let envs = [("PATH", path.as_str())];
    let (lib, curator) = lib_and_curator(&env, ", install = true");
    ok(env.mind(&["meld", &curator.spec(), "--register-only"]));
    let private = |policy: &str| {
        curator.curate_list(&[
            format!("{{ source = \"https://example.com/o/private\"{policy} }}"),
            format!("{{ source = \"{}\", install = true }}", lib.spec()),
        ]);
    };

    private("");
    let stopped = env.mind_env(&["curate", "--yes"], &envs, None);
    assert!(!stopped.success, "{}", stopped.stdout);
    assert!(
        stopped
            .stderr
            .contains("stopped at `register` for example.com/o/private"),
        "{}",
        stopped.stderr
    );

    private(", on-auth-failure = { action = \"skip\" }");
    let doc = curate_json(&env, &["--yes"], &envs);
    assert_eq!(
        doc["skipped"],
        serde_json::json!([{"source": "example.com/o/private", "reason": "auth-failure"}])
    );
    assert_eq!(
        doc["applied"],
        serde_json::json!([format!("install:{}", env.ident("lib"))])
    );
}

// spec: CUR-15 DSC-57 DSC-64
#[test]
fn an_entry_the_curator_got_wrong_costs_only_itself() {
    let env = Env::new();
    let (kit, _) = moved_repo(&env, "kit");
    let (gear, _) = moved_repo(&env, "gear");
    let (lib, curator) = lib_and_curator(&env, "");
    ok(env.mind(&["meld", &curator.spec(), "--yes"]));
    let both = "install = true, install-items = [\"skill:kit\"]";
    curator.curate_list(&[
        format!("{{ source = \"{}\", {both} }}", kit.spec()),
        format!("{{ source = \"{}\" }}", gear.spec()),
        // Registered already, so its pins are not read for a new one.
        format!("{{ source = \"{}\" }}", lib.spec()),
    ]);
    let wrong = serde_json::json!([{"source": env.ident("kit"), "reason": "entry-invalid"}]);

    let doc = curate_json(&env, &["--check"], &[]);
    assert_eq!(changes(&doc), [format!("register:{}", env.ident("gear"))]);
    assert_eq!(doc["skipped"], wrong);

    let synced = ok(env.mind(&["sync", "--json"]));
    let doc: Value = serde_json::from_str(&synced.stdout).expect("one JSON document");
    assert_eq!(doc["skipped"], wrong, "{doc}");
    assert!(
        synced.stderr.contains("mutually exclusive"),
        "{}",
        synced.stderr
    );
    assert!(source(&env, &env.ident("gear")).is_some());
    assert!(source(&env, &env.ident("kit")).is_none());
}

// spec: CUR-15 NS-28 NS-29
#[test]
fn an_entry_with_a_namespace_that_is_refused_is_not_proposed() {
    let env = Env::new();
    let (kit, _) = moved_repo(&env, "kit");
    let (_lib, curator) = lib_and_curator(&env, "");
    ok(env.mind(&["meld", &curator.spec(), "--yes"]));
    for (namespace, reason) in [("prompt", "reserved-prefix"), ("a/b", "unsafe-prefix")] {
        curator.curate_list(&[format!(
            "{{ source = \"{}\", namespace = \"{namespace}\" }}",
            kit.spec()
        )]);
        let doc = curate_json(&env, &["--check"], &[]);
        let skipped = doc["skipped"].as_array().expect("skipped");
        assert_eq!(skipped.len(), 1, "{doc}");
        assert_eq!(skipped[0]["reason"], reason, "{doc}");
        assert!(
            !changes(&doc).iter().any(|c| c.starts_with("register:")),
            "{doc}"
        );
    }
}

// spec: CUR-15 CUR-23 MKT-29
// The entry may still be that of a source it registered, so nothing is dropped.
#[test]
fn an_invalid_marketplace_entry_gives_up_nothing() {
    let env = Env::new();
    let (kit, _) = moved_repo(&env, "kit");
    let (gear, _) = moved_repo(&env, "gear");
    let catalog = env.repo("catalog");
    list_plugins(&catalog, &[plugin("kit", &kit, "")]);
    ok(env.mind(&["meld", &catalog.spec(), "--recursive", "--yes"]));
    let installed = env.claude_home.join("skills/kit:kit");
    assert!(installed.exists());

    list_plugins(
        &catalog,
        &[
            plugin("kit", &kit, r#","ref":"a..b""#),
            plugin("gear", &gear, ""),
        ],
    );
    let doc = curate_json(&env, &["--yes", "--prune"], &[]);
    let gear = format!("{}@gear", env.ident("gear"));
    assert_eq!(changes(&doc), [format!("register:{gear}")]);
    assert_eq!(
        doc["skipped"],
        serde_json::json!([{"source": "kit", "reason": "entry-invalid"}])
    );
    assert!(installed.exists());
    assert!(source(&env, &gear).is_some());
}

// spec: CUR-20 MKT-19
#[test]
fn a_claim_on_another_directory_of_the_repo_is_refused() {
    let env = Env::new();
    let mono = env.repo("mono");
    mono.write_and_commit("skills/whole/SKILL.md", "---\ndescription: Whole\n---\n");
    mono.write_and_commit("kit/skills/one/SKILL.md", "---\ndescription: One\n---\n");
    let whole = format!("file://{}", mono.spec());
    ok(env.mind(&["meld", &whole, "--namespace", "kit", "--yes"]));
    let catalog = env.repo("catalog");
    list_plugins(&catalog, &[plugin_in("kit", &mono, "kit")]);
    ok(env.mind(&["meld", &catalog.spec(), "--register-only"]));

    let identity = format!("{}@kit", env.ident("mono"));
    let r = env.mind(&["curate", "--adopt", &identity]);
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr
            .contains("(the plugin in 'kit'), but it is registered from"),
        "{}",
        r.stderr
    );
    let kept = source(&env, &identity).expect("still registered");
    assert!(kept["curated_by"].is_null(), "{kept}");
}

// spec: MKT-30 CUR-16
// The source was read by what its repo has. Now the marketplace's entry says it.
#[test]
fn a_sync_names_what_adoption_by_a_marketplace_changes() {
    let env = Env::new();
    let kit = env.repo("kit");
    for name in ["skills/one", "extra/two"] {
        kit.write_and_commit(
            &format!("{name}/SKILL.md"),
            "---\ndescription: A skill\n---\n",
        );
    }
    for n in 1..=6 {
        kit.write_and_commit(&format!("rules/r{n}.md"), "---\ndescription: A rule\n---\n");
    }
    let spec = format!("file://{}", kit.spec());
    ok(env.mind(&["meld", &spec, "--namespace", "kit", "--yes"]));
    let catalog = env.repo("catalog");
    let entry = plugin("kit", &kit, "").replacen('{', r#"{"skills":"./extra","#, 1);
    list_plugins(&catalog, &[entry]);
    ok(env.mind(&["meld", &catalog.spec(), "--register-only"]));
    let note = "changes what it offers";
    let r = ok(env.mind(&["sync"]));
    assert!(!r.stdout.contains(note), "not adopted yet: {}", r.stdout);

    let identity = format!("{}@kit", env.ident("kit"));
    ok(env.mind(&["curate", "--adopt", &identity]));
    let r = ok(env.mind(&["sync"]));
    let want = format!(
        "note: the entry of {identity} in {} {note}: removed rule:kit:r1, rule:kit:r2, \
         rule:kit:r3, rule:kit:r4, rule:kit:r5, and 1 more; added skill:kit:two\n",
        env.ident("catalog")
    );
    assert!(r.stdout.contains(&want), "{want}\n{}", r.stdout);
    let r = ok(env.mind(&["sync"]));
    assert!(!r.stdout.contains(note), "said once: {}", r.stdout);
}
