//! The managed policy's `[hooks]` table (POL-77..79).

use super::*;

const ACCEPT: &str = "[hooks]\naccept = [\"local/*/agents\"]\n";
const LOCK: &str = "[hooks]\nlock = true\n";
const NO_FLAG: &str = "[hooks]\nallow-accept-hooks = false\n";

/// A shell command that appends `word` to the sandbox's hook log.
fn log(sb: &Sandbox, word: &str) -> String {
    format!("echo {word} >> '{}'", sb.base.join("ran.log").display())
}

/// The hooks that ran since the last call, in order.
fn ran(sb: &Sandbox) -> Vec<String> {
    let path = sb.base.join("ran.log");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    text.lines().map(str::to_string).collect()
}

fn tool(body: &str) -> String {
    format!("---\ndescription: a tool\n---\n{body}\n")
}

/// A source named `agents` with one tool, and a hook on every event a source
/// and an item can have.
fn hooked() -> Sandbox {
    let sb = Sandbox::bare("agents");
    let mut toml = format!(
        "[[items]]\nkind = \"tool\"\nname = \"kit\"\npath = \"tools/kit\"\n\
         build = \"{}\"\ninstall = \"{}\"\nupdate = \"{}\"\nuninstall = \"{}\"\n",
        log(&sb, "build"),
        log(&sb, "item-install"),
        log(&sb, "item-update"),
        log(&sb, "item-uninstall"),
    );
    for event in ["install", "update", "uninstall", "items"] {
        let run = log(&sb, &format!("src-{event}"));
        toml.push_str(&format!(
            "\n[[hooks]]\nname = \"src-{event}\"\nrun = \"{run}\"\nevent = \"{event}\"\n"
        ));
    }
    write(&sb.source.join("tools/kit/TOOL.md"), &tool("one"));
    sb.write_and_commit("mind.toml", &toml);
    sb
}

/// Run `mind` under a policy file holding `body`, with no terminal.
fn under(sb: &Sandbox, body: &str, args: &[&str]) -> Run {
    let policy = write_policy(sb, body);
    sb.mind_env(args, &[("MIND_POLICY_FILE", policy.as_str())])
}

/// Run `mind` under a policy as if at a terminal, with `input` as the replies.
fn under_tty(sb: &Sandbox, body: &str, args: &[&str], input: &str) -> Run {
    let policy = write_policy(sb, body);
    let env = [("MIND_POLICY_FILE", policy.as_str()), ("MIND_TTY", "1")];
    sb.run(args, Some(input), &env)
}

fn ok(r: &Run) -> String {
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(r.success, "{all}");
    all
}

fn refused(r: &Run) -> String {
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(!r.success, "should be refused: {all}");
    all
}

/// The `(event, item, outcome)` rows of `hooks history`, oldest first.
fn history(sb: &Sandbox) -> Vec<(String, bool, String)> {
    let r = sb.mind(&["--json", "hooks", "history"]);
    let mut rows: Vec<_> = parse_json(&r.stdout)["records"]
        .as_array()
        .unwrap_or_else(|| panic!("{}", r.stdout))
        .iter()
        .map(|h| {
            (
                h["event"].as_str().unwrap().to_string(),
                h["item"].is_string(),
                h["outcome"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    rows.reverse();
    rows
}

#[test]
fn an_accepted_sources_hooks_all_run_with_no_terminal() {
    // spec: POL-77
    let sb = hooked();
    let spec = sb.source_spec();
    let r = under(&sb, ACCEPT, &["--yes", "meld", &spec]);
    ok(&r);
    assert_eq!(
        ran(&sb),
        ["src-install", "build", "item-install", "src-items"]
    );

    sb.write_and_commit("tools/kit/TOOL.md", &tool("two"));
    let r = under(&sb, ACCEPT, &["--yes", "upgrade"]);
    let all = ok(&r);
    let mut updated = ran(&sb);
    updated.sort();
    assert_eq!(updated, ["build", "item-update", "src-items", "src-update"]);
    assert!(all.contains("(the managed policy accepts it)"), "{all}");

    let r = under(&sb, ACCEPT, &["hooks", "run", "agents#kit"]);
    ok(&r);
    assert_eq!(ran(&sb), ["item-install"]);

    let r = under(&sb, ACCEPT, &["--yes", "unmeld", "agents"]);
    ok(&r);
    assert_eq!(ran(&sb), ["item-uninstall", "src-items", "src-uninstall"]);
}

#[test]
fn an_unmatched_source_still_needs_consent() {
    // spec: POL-77
    let sb = hooked();
    let other = "[hooks]\naccept = [\"local/*/other\", \"github.com/*/agents\"]\n";
    let r = under(&sb, other, &["--yes", "meld", &sb.source_spec()]);
    let all = ok(&r);
    assert!(ran(&sb).is_empty(), "{all}");
    assert!(all.contains("--accept-hooks"), "{all}");
    let r = under(&sb, other, &["hooks", "run", "agents", "--accept-hooks"]);
    ok(&r);
    assert_eq!(ran(&sb), ["src-install"]);
}

#[test]
fn an_accepted_hook_is_listed_in_the_plan_and_not_asked_about() {
    // spec: POL-77
    let sb = hooked();
    // Only the item set is asked about: there is no `s` (skip hooks) choice.
    let r = under_tty(&sb, ACCEPT, &["meld", &sb.source_spec()], "y\n");
    let all = ok(&r);
    assert!(!all.contains("/s/"), "{all}");
    assert!(!all.contains("====== hook: "), "{all}");
    assert_eq!(
        ran(&sb),
        ["src-install", "build", "item-install", "src-items"]
    );

    sb.write_and_commit("tools/kit/TOOL.md", &tool("two"));
    let r = under(&sb, ACCEPT, &["upgrade", "--dry-run"]);
    let all = ok(&r);
    assert!(all.contains("(accepted by the managed policy)"), "{all}");
    assert!(ran(&sb).is_empty(), "a dry run runs nothing: {all}");
}

#[test]
fn a_locked_policy_runs_no_other_sources_hooks_on_any_event() {
    // spec: POL-78
    let sb = hooked();
    let spec = sb.source_spec();
    let r = under(&sb, LOCK, &["--yes", "meld", &spec, "--accept-hooks"]);
    let all = ok(&r);
    assert!(ran(&sb).is_empty(), "{all}");
    assert_eq!(installed_keys(&sb), ["tool:kit"], "it installs unbuilt");
    for note in [
        "note: skipped install hook 'src-install' for local/",
        "note: skipped build hook for tool:kit: the managed policy does not allow it",
        "note: skipped install hook for tool:kit: the managed policy does not allow it",
        "note: skipped items hook 'src-items' for local/",
    ] {
        assert!(all.contains(note), "{note:?} missing: {all}");
    }

    sb.write_and_commit("tools/kit/TOOL.md", &tool("two"));
    let r = under(&sb, LOCK, &["--yes", "upgrade", "--accept-hooks"]);
    let all = ok(&r);
    assert!(ran(&sb).is_empty(), "{all}");
    for note in [
        "note: skipped update hook 'src-update' for local/",
        "note: skipped update hook for tool:kit: the managed policy does not allow it",
    ] {
        assert!(all.contains(note), "{note:?} missing: {all}");
    }
    let kit = std::fs::read_to_string(sb.mind_home.join("store/tool/kit/TOOL.md")).unwrap();
    assert!(kit.contains("two"), "the upgrade applied: {kit}");

    let r = under(&sb, LOCK, &["--yes", "unmeld", "agents", "--accept-hooks"]);
    let all = ok(&r);
    assert!(ran(&sb).is_empty(), "{all}");
    for note in [
        "note: skipped uninstall hook for tool:kit: the managed policy does not allow it",
        "note: skipped uninstall hook 'src-uninstall' for local/",
    ] {
        assert!(all.contains(note), "{note:?} missing: {all}");
    }
    assert!(installed_keys(&sb).is_empty());
    assert_eq!(source_count(&sb), 0);

    // Each event left a `forbidden` record, for the source and the item.
    let rows = history(&sb);
    assert!(rows.iter().all(|(_, _, o)| o == "forbidden"), "{rows:?}");
    for (event, item) in [
        ("install", false),
        ("items", false),
        ("update", false),
        ("uninstall", false),
        ("build", true),
        ("install", true),
        ("update", true),
        ("uninstall", true),
    ] {
        let found = rows.iter().any(|(e, i, _)| e == event && *i == item);
        assert!(found, "no record for {event} (item: {item}): {rows:?}");
    }
    let r = sb.mind(&["hooks", "history", "--outcome", "forbidden"]);
    assert!(ok(&r).contains("forbidden"), "{}", r.stdout);
}

#[test]
fn a_forbidden_hook_is_neither_asked_about_nor_planned() {
    // spec: POL-78
    let sb = hooked();
    let spec = sb.source_spec();
    let r = under_tty(&sb, LOCK, &["meld", &spec], "y\n");
    let all = ok(&r);
    assert!(!all.contains("echo src-install"), "no disclosure: {all}");
    assert!(!all.contains("====== hook"), "no plan or prompt: {all}");
    assert!(ran(&sb).is_empty(), "{all}");
    assert_eq!(installed_keys(&sb), ["tool:kit"]);

    sb.write_and_commit("tools/kit/TOOL.md", &tool("two"));
    let r = under(&sb, LOCK, &["--json", "upgrade", "--dry-run"]);
    let doc = parse_json(&r.stdout);
    let hooks = doc["hooks"].as_array().map_or(0, Vec::len);
    assert_eq!(hooks, 0, "{doc}");
    let r = under(&sb, "", &["--json", "upgrade", "--dry-run"]);
    let doc = parse_json(&r.stdout);
    let hooks = doc["hooks"].as_array().map_or(0, Vec::len);
    assert!(hooks > 0, "without the policy they are listed: {doc}");
}

#[test]
fn a_forbidden_hook_is_offered_again_once_the_policy_allows_it() {
    // spec: POL-78 POL-77
    let sb = hooked();
    let spec = sb.source_spec();
    ok(&under(&sb, LOCK, &["--yes", "meld", &spec]));
    assert!(ran(&sb).is_empty());
    let locked = format!("{ACCEPT}lock = true\n");
    ok(&under(&sb, &locked, &["hooks", "run", "agents"]));
    ok(&under(
        &sb,
        &locked,
        &["hooks", "run", "agents", "--event", "items"],
    ));
    assert_eq!(ran(&sb), ["src-install", "src-items"]);
}

#[test]
fn hooks_run_is_refused_for_a_forbidden_source_or_item() {
    // spec: POL-78 POL-37
    let sb = hooked();
    ok(&under(&sb, LOCK, &["--yes", "meld", &sb.source_spec()]));
    let before = history(&sb).len();
    for args in [
        &["hooks", "run", "agents"][..],
        &["hooks", "run", "agents", "--event", "update"],
        &["hooks", "run", "agents", "--event", "items"],
        &["hooks", "run", "agents", "--event", "uninstall"],
        &["hooks", "run", "agents#kit"],
        &["hooks", "run", "agents#kit", "--event", "build"],
        &["hooks", "run", "agents#kit", "--event", "uninstall"],
    ] {
        let mut args = args.to_vec();
        args.extend(["--accept-hooks", "--force"]);
        let all = refused(&under(&sb, LOCK, &args));
        assert!(
            all.contains("does not allow hooks from 'local/"),
            "{args:?}: {all}"
        );
        assert!(all.contains("hint: managed policy at"), "{args:?}: {all}");
    }
    let r = under(&sb, LOCK, &["--json", "hooks", "run", "agents"]);
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["error"]["kind"], "hooks-forbidden", "{doc}");
    assert!(ran(&sb).is_empty());
    assert_eq!(history(&sb).len(), before, "nothing was considered");
}

#[test]
fn an_override_follows_the_sources_own_ruling() {
    // spec: POL-77 POL-78
    let sb = hooked();
    let spec = sb.source_spec();
    let mine = log(&sb, "mine");
    let r = under(
        &sb,
        LOCK,
        &["--yes", "meld", &spec, "--install-hook", &mine],
    );
    let all = ok(&r);
    assert!(ran(&sb).is_empty(), "{all}");
    let r = under(&sb, ACCEPT, &["hooks", "run", "agents"]);
    ok(&r);
    assert_eq!(ran(&sb), ["mine"]);
    let bye = log(&sb, "bye");
    let args = ["--yes", "unmeld", "agents", "--uninstall-hook", &bye];
    ok(&under(&sb, ACCEPT, &args));
    assert_eq!(ran(&sb), ["item-uninstall", "bye"]);
}

/// A curator named `index` that declares an install and an items hook for a
/// nested source named `widgets`, which has none of its own.
fn curated() -> (Sandbox, Sandbox) {
    let nested = Sandbox::named("widgets");
    let curator = Sandbox::bare("index");
    let hook = |event: &str| {
        format!(
            "\n[[discover.sources.hooks]]\nname = \"cur-{event}\"\nrun = \"{}\"\nevent = \"{event}\"\n",
            log(&curator, &format!("cur-{event}"))
        )
    };
    let toml = format!(
        "[[discover.sources]]\nsource = \"{}\"\ninstall = true\n{}{}",
        nested.source_spec(),
        hook("install"),
        hook("items")
    );
    curator.write_and_commit("mind.toml", &toml);
    (curator, nested)
}

#[test]
fn a_curated_hook_needs_both_its_source_and_its_curator_accepted() {
    // spec: POL-77 POL-78
    let both = "[hooks]\naccept = [\"local/*/widgets\", \"local/*/index\"]\n";
    let source_only = "[hooks]\naccept = [\"local/*/widgets\"]\n";
    let curator_only = "[hooks]\naccept = [\"local/*/index\"]\n";
    for lock in ["", "lock = true\n"] {
        let (sb, _nested) = curated();
        let body = format!("{both}{lock}");
        ok(&under(&sb, &body, &["--yes", "meld", &sb.source_spec()]));
        assert_eq!(ran(&sb), ["cur-install", "cur-items"], "lock: {lock:?}");

        for accept in [source_only, curator_only] {
            let (sb, _nested) = curated();
            let body = format!("{accept}{lock}");
            let r = under(&sb, &body, &["--yes", "meld", &sb.source_spec()]);
            let all = ok(&r);
            assert!(ran(&sb).is_empty(), "{body}: {all}");
            let forbidden = all.contains("the managed policy does not allow it");
            assert_eq!(forbidden, !lock.is_empty(), "{body}: {all}");
            assert!(
                installed_keys(&sb).contains(&"skill:review".to_string()),
                "{body}: the items install either way: {all}"
            );
        }
    }
}

#[test]
fn hooks_run_names_the_curator_whose_hook_is_forbidden() {
    // spec: POL-78
    let (sb, _nested) = curated();
    let body = "[hooks]\nlock = true\naccept = [\"local/*/widgets\"]\n";
    ok(&under(&sb, body, &["--yes", "meld", &sb.source_spec()]));
    for event in ["install", "items"] {
        let args = [
            "hooks",
            "run",
            "widgets",
            "--event",
            event,
            "--force",
            "--accept-hooks",
        ];
        let all = refused(&under(&sb, body, &args));
        let named = format!("does not allow hooks from 'local/{}/index'", sb.base_name());
        assert!(all.contains(&named), "{event}: {all}");
    }
    assert!(ran(&sb).is_empty());
}

#[test]
fn adopting_a_source_does_not_accept_its_former_curators_hooks() {
    // spec: CUR-16 POL-78 HOOK-127 HOOK-190
    let (sb, nested) = curated();
    let good = Sandbox::bare("good");
    let kept = log(&sb, "cur-items");
    good.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = \"{}\"\n\
             [[discover.sources.hooks]]\nrun = \"{kept}\"\nevent = \"items\"\n",
            nested.source_spec()
        ),
    );
    let body = "[hooks]\nlock = true\naccept = [\"local/*/widgets\", \"local/*/good\"]\n";
    ok(&under(&sb, body, &["--yes", "meld", &sb.source_spec()]));
    ok(&under(&sb, body, &["--yes", "meld", &good.source_spec()]));
    assert!(
        ran(&sb).is_empty(),
        "the policy forbids the first curator's"
    );

    sb.write_and_commit("mind.toml", "[source]\ndescription = \"no list\"\n");
    ok(&under(&sb, body, &["sync"]));
    let widgets = format!("local/{}/widgets", nested.base_name());
    let all = ok(&under(&sb, body, &["curate", "--adopt", &widgets]));
    assert!(all.contains("dropped the hook 'echo cur-install"), "{all}");
    assert!(!all.contains("dropped the hook 'echo cur-items"), "{all}");

    // The new curator declares the same items hook, so that one is its own.
    ok(&under(&sb, body, &["--yes", "upgrade"]));
    assert_eq!(ran(&sb), ["cur-items"]);
    let listed = parse_json(&sb.mind(&["--json", "hooks", "list", "widgets"]).stdout);
    let hooks = listed["sources"][0]["hooks"].as_array().unwrap();
    assert_eq!(hooks.len(), 1, "{listed}");
    assert_eq!(hooks[0]["event"], "items", "{listed}");
}

#[test]
fn hooks_list_shows_what_the_policy_settles() {
    // spec: POL-77 POL-78 CLI-220
    let sb = hooked();
    ok(&sb.mind(&["--yes", "meld", &sb.source_spec()]));
    let doc = |body: &str, target: &str| {
        let r = under(&sb, body, &["--json", "hooks", "list", target]);
        ok(&r);
        parse_json(&r.stdout)
    };
    for (body, word) in [
        (ACCEPT, Some("accepted")),
        (LOCK, Some("forbidden")),
        (NO_FLAG, None),
    ] {
        let source = doc(body, "agents");
        let hooks = source["sources"][0]["hooks"].as_array().unwrap();
        assert_eq!(hooks.len(), 4, "{source}");
        for h in hooks {
            assert_eq!(h["policy"].as_str(), word, "{h}");
        }
        for items in [
            &source["sources"][0]["items"],
            &doc(body, "agents#kit")["items"],
        ] {
            let hooks = items[0]["hooks"].as_array().unwrap();
            assert_eq!(hooks.len(), 4, "{items}");
            for h in hooks {
                assert_eq!(h["policy"].as_str(), word, "{h}");
            }
        }
        for target in ["agents", "agents#kit"] {
            let r = under(&sb, body, &["hooks", "list", target]);
            let all = ok(&r);
            let shown = word.map(|w| format!("({w} by the managed policy)"));
            match shown {
                Some(text) => assert!(all.contains(&text), "{all}"),
                None => assert!(!all.contains("managed policy"), "{all}"),
            }
        }
    }

    // A curated hook is ruled on with its curator, the source's own is not.
    let (sb, _nested) = curated();
    ok(&sb.mind(&["--yes", "meld", &sb.source_spec()]));
    let body = "[hooks]\naccept = [\"local/*/widgets\"]\n";
    let r = under(&sb, body, &["hooks", "list", "widgets"]);
    assert!(!ok(&r).contains("managed policy"), "{}", r.stdout);
}

#[test]
fn a_policy_can_turn_accept_hooks_off() {
    // spec: POL-79 POL-37
    let sb = hooked();
    let spec = sb.source_spec();
    let refuse = |args: &[&str]| {
        let all = refused(&under(&sb, NO_FLAG, args));
        assert!(
            all.contains("--accept-hooks is turned off by the managed policy"),
            "{args:?}: {all}"
        );
        assert!(all.contains("hint: managed policy at"), "{args:?}: {all}");
    };
    refuse(&["--yes", "meld", &spec, "--accept-hooks"]);
    refuse(&["--yes", "meld", &spec, "--accept-hooks=build"]);
    assert_eq!(source_count(&sb), 0, "refused before anything changed");
    // Without the flag the command runs, the hooks wait for a terminal, and no
    // message recommends the flag.
    let all = ok(&under(&sb, NO_FLAG, &["--yes", "meld", &spec]));
    assert!(ran(&sb).is_empty());
    assert!(!all.contains("--accept-hooks"), "{all}");
    assert!(all.contains("from a terminal"), "{all}");
    for args in [
        &["hooks", "run", "agents"][..],
        &["hooks", "run", "agents#kit"],
        &["hooks", "run", "agents", "--event", "items"],
    ] {
        let all = refused(&under(&sb, NO_FLAG, args));
        assert!(!all.contains("--accept-hooks"), "{args:?}: {all}");
        assert!(
            all.contains("re-run from a terminal with"),
            "{args:?}: {all}"
        );
    }

    for args in [
        &["learn", "tool:kit"][..],
        &["upgrade"],
        &["upgrade", "--dry-run"],
        &["sync", "--upgrade"],
        &["curate"],
        &["hooks", "run", "agents"],
        &["prune"],
        &["forget", "tool:kit"],
        &["unmeld", "agents"],
    ] {
        let mut args = args.to_vec();
        args.push("--accept-hooks");
        refuse(&args);
    }
    assert!(ran(&sb).is_empty());
    assert_eq!(installed_keys(&sb), ["tool:kit"]);

    let r = under(&sb, NO_FLAG, &["--json", "upgrade", "--accept-hooks"]);
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["error"]["kind"], "accept-hooks-forbidden", "{doc}");

    // What the policy accepts needs no flag.
    let body = format!("{ACCEPT}allow-accept-hooks = false\n");
    ok(&under(&sb, &body, &["hooks", "run", "agents"]));
    assert_eq!(ran(&sb), ["src-install"]);

    // At a terminal the user can still say yes.
    let args = ["hooks", "run", "agents#kit"];
    let r = under_tty(&sb, NO_FLAG, &args, "r\n");
    let all = ok(&r);
    assert_eq!(ran(&sb), ["item-install"], "{all}");
}

#[test]
fn an_auto_meld_install_follows_the_hooks_table() {
    // spec: POL-77 POL-78 POL-59
    let entry = |sb: &Sandbox| {
        format!(
            "[[sources.auto-meld]]\nrepo = \"{}\"\ninstall = true\n",
            sb.source_spec()
        )
    };
    let sb = hooked();
    ok(&under(&sb, &format!("{}{ACCEPT}", entry(&sb)), &["sync"]));
    let mut hooks = ran(&sb);
    hooks.dedup();
    assert_eq!(hooks[..3], ["src-install", "build", "item-install"]);

    let sb = hooked();
    ok(&under(&sb, &format!("{}{LOCK}", entry(&sb)), &["sync"]));
    assert!(ran(&sb).is_empty());
    assert_eq!(installed_keys(&sb), ["tool:kit"]);

    // An entry that asks for build hooks the table forbids is an invalid file.
    let body = format!("{}run-build-hooks = true\n{LOCK}", entry(&sb));
    let all = refused(&under(&sb, &body, &["sync"]));
    assert!(all.contains("run-build-hooks"), "{all}");
}
