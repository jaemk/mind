use super::*;

#[test]
fn super_source_meld_is_cycle_safe() {
    // spec: DSC-38
    // aa and bb each list the other; melding aa must terminate.
    let a = Sandbox::bare("aa");
    let b = Sandbox::bare("bb");
    a.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            b.source_spec()
        ),
    );
    b.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            a.source_spec()
        ),
    );
    let spec = a.source_spec();
    let r = a.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "{}", r.stderr);
    // Each source was registered once, not once per time the cycle reached it.
    let registry = parse_json(&read_sources_json(&a));
    let mut names: Vec<&str> = registry["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| source["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    let a_name = format!("local/{}/aa", a.base_name());
    let b_name = format!("local/{}/bb", b.base_name());
    let mut expected = [a_name.as_str(), b_name.as_str()];
    expected.sort_unstable();
    assert_eq!(names, expected, "the cycle must register each source once");
}

#[test]
fn super_source_meld_breaks_multi_level_cycle() {
    // spec: DSC-38
    // A multi-level chain that loops: aa -> bb -> cc -> aa. Each repo is itself a
    // super-source, so resolution must follow the chain, detect the cycle back to
    // aa, and process each source exactly once (no infinite recursion, no dupes).
    let a = Sandbox::bare("aa");
    let b = Sandbox::bare("bb");
    let c = Sandbox::bare("cc");
    a.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            b.source_spec()
        ),
    );
    b.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            c.source_spec()
        ),
    );
    c.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            a.source_spec()
        ),
    );
    let spec = a.source_spec();
    let r = a.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "a cyclic chain must terminate: {}", r.stderr);
    // Each source is melded exactly once: the per-source "melding" progress line
    // appears three times, not more (a missed cycle guard would loop or repeat).
    assert_eq!(
        r.stdout.matches("melding").count(),
        3,
        "each source melds exactly once: {}",
        r.stdout
    );
    // All three are registered, each exactly once (no duplicate push).
    let recall = a.mind(&["recall", "--sources", "--json"]).stdout;
    for name in ["aa", "bb", "cc"] {
        assert_eq!(
            recall.matches(&format!("\"repo\": \"{name}\"")).count(),
            1,
            "{name} must be registered exactly once: {recall}"
        );
    }
}

#[test]
fn super_source_meld_does_not_auto_install_nested_items() {
    // spec: DSC-54
    let tools = Sandbox::named("tools"); // a normal source with items
    let registry = Sandbox::bare("registry"); // curates `tools`, no items of its own
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "{}", r.stderr);
    // The nested source is registered and its items are available...
    assert!(
        registry.mind(&["probe"]).stdout.contains("skill:review"),
        "the curated source's items must be available"
    );
    // ...but NOT auto-installed: no link is created for a nested item by default.
    assert!(
        !registry.claude_home.join("skills/review").exists(),
        "a curated super-source must not auto-install the nested chain's items"
    );
    // The user can still install it explicitly.
    assert!(registry.mind(&["learn", "review"]).success);
    assert!(registry.claude_home.join("skills/review").exists());
}

#[test]
fn meld_recursive_installs_nested_items() {
    // spec: DSC-55
    let tools = Sandbox::named("tools"); // a normal source with items
    let registry = Sandbox::bare("registry"); // curates `tools`, no items of its own
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    // With --recursive (and --yes to skip prompts), the nested chain's items install.
    let r = registry.mind(&["meld", &spec, "--recursive", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        registry.claude_home.join("skills/review").exists(),
        "the nested source's items must install with --recursive"
    );
}

#[test]
fn meld_recursive_short_flag_installs_nested_items() {
    // spec: DSC-55 - the `-r` short form is equivalent to `--recursive`.
    let tools = Sandbox::named("tools");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "-r", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        registry.claude_home.join("skills/review").exists(),
        "-r must install the nested source's items"
    );
}

#[test]
fn remeld_recursive_installs_nested_chain() {
    // spec: DSC-55
    let tools = Sandbox::named("tools");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            tools.source_spec()
        ),
    );
    let spec = registry.source_spec();
    // First meld without the flag: chain registered, nested items not installed.
    assert!(registry.mind(&["meld", &spec, "--register-only"]).success);
    assert!(!registry.claude_home.join("skills/review").exists());
    // Re-melding the already-registered super-source with the flag installs the
    // curated chain's items (nothing is re-registered).
    let r = registry.mind(&["meld", &spec, "--recursive", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        registry.claude_home.join("skills/review").exists(),
        "a re-meld must honor --recursive"
    );
}

#[test]
fn meld_installs_curator_flagged_nested_source_without_recursive() {
    // spec: DSC-58 - a `[discover].sources` entry marked `install = true` has its
    // items offered for install on a plain meld (no --recursive). A sibling entry
    // without the flag is registered but its items are left available.
    let want = Sandbox::bare("want"); // curator recommends installing this one
    want.write_and_commit(
        "skills/want-skill/SKILL.md",
        "---\nname: want-skill\ndescription: wanted\n---\n# want\n",
    );
    let skip = Sandbox::bare("skip"); // registered only, not installed
    skip.write_and_commit(
        "skills/skip-skill/SKILL.md",
        "---\nname: skip-skill\ndescription: skipped\n---\n# skip\n",
    );
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\", install = true }}, {{ source = \"{}\" }}]\n",
            want.source_spec(),
            skip.source_spec()
        ),
    );
    // Plain meld, no --recursive. --yes auto-confirms the flagged source's prompt.
    let r = registry.mind(&["meld", &registry.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    // Both nested sources are registered.
    let sources = registry.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("/want") && sources.contains("/skip"),
        "both nested sources should be registered: {sources}"
    );
    // The flagged source's item installed; the unflagged source's item did not.
    assert!(
        registry.claude_home.join("skills/want-skill").exists(),
        "the install=true nested source's item must be installed"
    );
    assert!(
        !registry.claude_home.join("skills/skip-skill").exists(),
        "the unflagged nested source's item must not be auto-installed"
    );
}

/// A source whose one skill, `<name>-skill`, installs, or fails to on a
/// reference that names nothing.
fn curated(name: &str, installs: bool) -> Sandbox {
    let sb = Sandbox::bare(name);
    let body = if installs { "fine" } else { "{{ns:nowhere}}" };
    sb.write_and_commit(
        &format!("skills/{name}-skill/SKILL.md"),
        &format!("---\nname: {name}-skill\ndescription: d\n---\n{body}\n"),
    );
    sb
}

/// A source that lists `sources`, each to be installed.
fn installing_curator(sources: &[&Sandbox]) -> Sandbox {
    let sb = Sandbox::bare("registry");
    let entries: String = sources
        .iter()
        .map(|s| {
            format!(
                "[[discover.sources]]\nsource = \"{}\"\ninstall = true\n",
                s.source_spec()
            )
        })
        .collect();
    sb.write_and_commit("mind.toml", &entries);
    sb
}

#[test]
fn a_curated_source_that_fails_to_install_does_not_stop_the_others() {
    // spec: DSC-131
    let (bad, good) = (curated("bad", false), curated("good", true));
    let registry = installing_curator(&[&bad, &good]);
    let spec = registry.source_spec();

    let r = registry.mind(&["meld", &spec, "--yes"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("{{ns:nowhere}}") && r.stderr.contains("/bad'"),
        "the error is the failing source's own: {}",
        r.stderr
    );
    assert!(registry.claude_home.join("skills/good-skill").exists());
    assert!(!registry.claude_home.join("skills/bad-skill").exists());

    // Once the author fixes it, a re-meld installs what was missing.
    bad.write_and_commit(
        "skills/bad-skill/SKILL.md",
        "---\nname: bad-skill\ndescription: d\n---\nfixed\n",
    );
    let r = registry.mind(&["meld", &spec, "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(registry.claude_home.join("skills/bad-skill").exists());
}

#[test]
fn every_curated_source_that_fails_to_install_is_named() {
    // spec: DSC-131
    let (one, good, two) = (
        curated("one", false),
        curated("good", true),
        curated("two", false),
    );
    let registry = installing_curator(&[&one, &good, &two]);
    let r = registry.mind(&["meld", &registry.source_spec(), "--yes", "--json"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["error"]["kind"], "curated-install-failed");
    // The envelope has what the meld did all the same.
    let details = &doc["details"];
    assert_eq!(details["action"], "meld", "{doc}");
    assert_eq!(details["outcome"], "failed", "{doc}");
    assert_eq!(details["count"], 4, "{doc}");
    assert_eq!(
        details["installed"],
        serde_json::json!(["skill:good-skill"])
    );
    let failed = details["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 2, "{doc}");
    for (failed, name) in failed.iter().zip(["/one", "/two"]) {
        assert!(failed["source"].as_str().unwrap().ends_with(name), "{doc}");
        assert_eq!(failed["kind"], "bad-reference", "{doc}");
        let message = failed["message"].as_str().unwrap();
        assert!(message.contains("{{ns:nowhere}}"), "{doc}");
    }
    for name in ["/one'", "/two'"] {
        assert!(
            r.stderr
                .lines()
                .any(|l| l.contains("install failed for") && l.contains(name)),
            "{name}: {}",
            r.stderr
        );
    }
    assert!(registry.claude_home.join("skills/good-skill").exists());
}

#[test]
fn a_re_meld_says_which_curated_source_failed() {
    // spec: DSC-131 CLI-221
    let (bad, good) = (curated("bad", false), curated("good", true));
    let registry = installing_curator(&[&bad, &good]);
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = registry.mind(&["meld", &spec, "--yes", "--json"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["error"]["kind"], "bad-reference", "{doc}");
    let details = &doc["details"];
    assert_eq!(details["outcome"], "failed", "{doc}");
    assert_eq!(
        details["installed"],
        serde_json::json!(["skill:good-skill"])
    );
    assert_eq!(details["failed"].as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(details["failed"][0]["message"], doc["error"]["message"]);
}

#[test]
fn a_hook_that_stops_a_curated_chain_leaves_the_rest_alone() {
    // spec: DSC-131 HOOK-172
    let (bad, hooked, last) = (
        curated("bad", false),
        curated("hooked", true),
        curated("last", true),
    );
    hooked.write_and_commit(
        "skills/hooked-skill/SKILL.md",
        "---\nname: hooked-skill\ndescription: d\ninstall: exit 7\n---\nfine\n",
    );
    let registry = installing_curator(&[&bad, &hooked, &last]);
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--yes", "--accept-hooks"]);
    assert_eq!(r.code, Some(3), "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr
            .lines()
            .any(|l| l.contains("install failed for") && l.contains("/bad'")),
        "the source that had failed is named: {}",
        r.stderr
    );
    assert!(!registry.claude_home.join("skills/last-skill").exists());

    let r = registry.mind(&["meld", &spec, "--yes", "--accept-hooks", "--json"]);
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["error"]["kind"], "hook-failed", "{doc}");
    let failed = doc["details"]["failed"].as_array().unwrap();
    let kinds: Vec<_> = failed.iter().map(|f| f["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["bad-reference", "hook-failed"], "{doc}");
}

#[test]
fn aborting_the_curators_hook_stops_the_chain() {
    // spec: DSC-131 HOOK-21 HOOK-183
    let (one, two) = (curated("one", true), curated("two", true));
    let registry = installing_curator(&[&one, &two]);
    let toml = std::fs::read_to_string(registry.source.join("mind.toml")).unwrap();
    registry.write_and_commit(
        "mind.toml",
        &format!("[[hooks]]\nevent = \"install\"\nrun = \"exit 1\"\n\n{toml}"),
    );
    // The first curated source's plan holds the hook: review it, then abort.
    let r = registry.mind_tty(&["meld", &registry.source_spec()], "r\na\ny\ny\n");
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("aborted; nothing installed"),
        "{}",
        r.stdout
    );
    for skill in ["one-skill", "two-skill"] {
        assert!(
            !registry.claude_home.join("skills").join(skill).exists(),
            "{skill}: {}",
            r.stdout
        );
    }
}

#[test]
fn curated_items_that_need_a_yes_ask_for_it() {
    // spec: DSC-131 CLI-306 -- nobody to ask is not a failed install.
    let (one, two) = (curated("one", true), curated("two", true));
    let registry = installing_curator(&[&one, &two]);
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);

    let r = registry.mind(&["meld", &spec, "--json"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    let error = &parse_json(&r.stdout)["error"];
    assert_eq!(error["kind"], "confirmation-required", "{error}");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("--yes") && message.contains("--register-only"),
        "{message}"
    );
}

#[test]
fn a_curator_melded_without_profiles_leaves_what_nobody_was_asked_about() {
    // spec: CLI-306 PROF-10
    let (one, two) = (curated("one", true), curated("two", true));
    let registry = installing_curator(&[&one, &two]);
    let spec = registry.source_spec();
    let none = ["meld", spec.as_str(), "--no-default-profile"];

    // `--recursive` asks for the curated items, so this one is refused.
    let r = registry.mind(&[&none[..], &["--recursive"]].concat());
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.contains("was not melded"), "{}", r.stderr);

    // The first melds; the second is a re-meld.
    for _ in 0..2 {
        let r = registry.mind(&none);
        assert!(r.success, "{} {}", r.stdout, r.stderr);
        assert!(
            r.stdout
                .contains("2 item(s) of the sources it lists are not installed"),
            "{}",
            r.stdout
        );
    }
    let r = registry.mind(&[&none[..], &["--json"]].concat());
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(parse_json(&r.stdout)["installed"].is_null(), "{}", r.stdout);
    assert!(!registry.claude_home.join("skills/one-skill").exists());

    let r = registry.mind(&[&none[..], &["--yes"]].concat());
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    for skill in ["one-skill", "two-skill"] {
        assert!(registry.claude_home.join("skills").join(skill).exists());
    }
}

#[test]
fn a_curated_source_whose_list_does_not_read_does_not_stop_the_others() {
    // spec: DSC-131
    let deep = curated("deep", true);
    let good = installing_curator(&[&deep]);
    let bad = Sandbox::bare("bad");
    let registry = Sandbox::bare("top");
    let entries: String = [&good, &bad]
        .iter()
        .map(|s| format!("[[discover.sources]]\nsource = \"{}\"\n", s.source_spec()))
        .collect();
    registry.write_and_commit("mind.toml", &entries);
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);

    // Local sources are read where they are, so this one breaks in place.
    bad.write_and_commit("mind.toml", "[discover\n");
    let r = registry.mind(&["meld", &spec, "--yes"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.contains("bad/mind.toml"), "{}", r.stderr);
    assert!(
        registry.claude_home.join("skills/deep-skill").exists(),
        "{} {}",
        r.stdout,
        r.stderr
    );
}

#[test]
fn meld_recursive_installs_even_unflagged_nested_sources() {
    // spec: DSC-55 DSC-58 - --recursive is the superset: it installs every nested
    // source, including ones the curator did not mark `install = true`.
    let want = Sandbox::bare("want");
    want.write_and_commit(
        "skills/want-skill/SKILL.md",
        "---\nname: want-skill\ndescription: wanted\n---\n# want\n",
    );
    let skip = Sandbox::bare("skip");
    skip.write_and_commit(
        "skills/skip-skill/SKILL.md",
        "---\nname: skip-skill\ndescription: skipped\n---\n# skip\n",
    );
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\", install = true }}, {{ source = \"{}\" }}]\n",
            want.source_spec(),
            skip.source_spec()
        ),
    );
    let r = registry.mind(&["meld", &registry.source_spec(), "--recursive", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        registry.claude_home.join("skills/want-skill").exists()
            && registry.claude_home.join("skills/skip-skill").exists(),
        "--recursive installs every nested source regardless of the install flag"
    );
}

#[test]
fn meld_super_source_suggests_probe() {
    // spec: DSC-56
    let tools = Sandbox::named("tools");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            tools.source_spec()
        ),
    );
    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stdout.contains("mind probe"),
        "melding a curated super-source should suggest probe: {}",
        r.stdout
    );
    // A plain source (no [discover].sources) does not get the hint.
    let plain = Sandbox::named("plain");
    let r2 = plain.mind(&["meld", &plain.source_spec(), "--register-only"]);
    assert!(
        !r2.stdout.contains("mind probe"),
        "a normal source must not get the probe hint: {}",
        r2.stdout
    );
}

#[test]
fn sync_rewalks_super_source_for_new_nested_sources() {
    // spec: DSC-57
    let a = Sandbox::bare("aa"); // the curated super-source
    let b = Sandbox::named("bb"); // initially curated
    let c = Sandbox::named("cc"); // added to the list later
    a.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            b.source_spec()
        ),
    );
    let spec = a.source_spec();
    assert!(a.mind(&["meld", &spec, "--register-only"]).success);
    // Match the `/bb` path segment, not a bare `bb`: a short commit hash is hex,
    // so the two-letter source names (all valid hex) can appear inside it and
    // false-match a bare `contains` (a flaky failure when a hash holds "cc").
    let before = a.mind(&["recall", "--sources"]).stdout;
    assert!(before.contains("/bb"), "{before}");
    assert!(!before.contains("/cc"), "cc not yet listed: {before}");

    // Add cc to aa's discover list.
    a.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}, {{ source = \"{}\" }}]\n",
            b.source_spec(),
            c.source_spec()
        ),
    );
    // sync re-walks aa's [discover].sources and registers the newly listed cc.
    let r = a.mind(&["sync"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        a.mind(&["recall", "--sources"]).stdout.contains("/cc"),
        "sync must register the newly-listed nested source"
    );
}
