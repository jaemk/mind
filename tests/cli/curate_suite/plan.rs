use super::*;

#[test]
fn curate_reports_up_to_date_when_nothing_is_curated() {
    // spec: CUR-1
    // No curators registered at all is a clean report, not an error.
    let env = Env::new();
    let plain = env.repo("plain");
    plain.write_and_commit(
        "skills/solo/SKILL.md",
        "---\ndescription: solo\n---\n# solo\n",
    );
    let m = env.mind(&["meld", &plain.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let r = env.mind(&["curate"]);
    assert!(r.success, "curate failed: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("up to date"),
        "expected a clean report: {}",
        r.stdout
    );
}

#[test]
fn a_newly_listed_entry_is_registered_and_installed() {
    // spec: CUR-1 CUR-3 CUR-4
    // The gap `sync` leaves: it registers a newly listed entry but installs
    // nothing, even when the curator marked it `install = true`.
    let env = Env::new();
    let curator = env.repo("curator");
    curator.write_and_commit("mind.toml", "[source]\ndescription = \"curator\"\n");
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review the diff\n---\n# review\n",
    );
    curator.curate_list(&[format!("{{ source = \"{}\", install = true }}", lib.spec())]);

    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.success, "curate --check failed: {}", plan.stderr);
    assert!(
        plan.stdout.contains("register") && plan.stdout.contains(&env.ident("lib")),
        "the plan must name the unregistered entry: {}",
        plan.stdout
    );

    let applied = env.mind(&["curate", "--yes"]);
    assert!(applied.success, "curate --yes failed: {}", applied.stderr);
    assert!(
        env.claude_home.join("skills/review").exists(),
        "the entry's declared items must install in the same run: {}",
        applied.stdout
    );
}

#[test]
fn check_changes_nothing() {
    // spec: CUR-9
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    // Register the curator only; the entry is listed but not yet registered.
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let before = env.sources_json();
    let r = env.mind(&["curate", "--check", "--yes"]);
    assert!(r.success, "curate --check failed: {}", r.stderr);
    assert!(
        !env.claude_home.join("skills/review").exists(),
        "--check must install nothing"
    );
    assert_eq!(
        before,
        env.sources_json(),
        "--check must not touch the registry, even with --yes"
    );
}

#[test]
fn declared_items_that_are_not_installed_are_offered() {
    // spec: CUR-4 CUR-12
    // The entry is registered (a `sync` re-walk got there first) but its
    // declared items were never installed.
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let s = env.mind(&["sync"]);
    assert!(s.success, "sync failed: {} {}", s.stdout, s.stderr);
    assert!(
        !env.claude_home.join("skills/review").exists(),
        "sync registers the entry but installs nothing (DSC-57)"
    );

    let plan = env.mind(&["curate", "--check"]);
    assert!(
        plan.stdout.contains("install") && plan.stdout.contains("skill:review"),
        "the plan must name the uninstalled declared item: {}",
        plan.stdout
    );
    let applied = env.mind(&["curate", "--yes"]);
    assert!(applied.success, "curate --yes failed: {}", applied.stderr);
    assert!(
        env.claude_home.join("skills/review").exists(),
        "applying must install it: {}",
        applied.stdout
    );
}

#[test]
fn an_item_installed_under_an_older_name_is_not_offered() {
    // spec: CUR-4 CLI-321
    for entry in [", install = true", ", install-items = [\"skill:review\"]"] {
        let env = Env::new();
        let (lib, curator) = lib_and_curator(&env, entry);
        lib.write_and_commit("mind.toml", "[source]\nnamespace = \"old\"\n");
        let m = env.mind(&["meld", &curator.spec(), "--yes"]);
        assert!(m.success, "{entry}: {} {}", m.stdout, m.stderr);
        assert!(env.claude_home.join("skills/old:review").exists());

        lib.write_and_commit("mind.toml", "");
        let plan = env.mind(&["curate", "--check", "--json"]);
        assert!(plan.success, "{entry}: {}", plan.stderr);
        assert!(
            !plan.stdout.contains("\"install\""),
            "{entry}: {}",
            plan.stdout
        );
        // Melding the curator again installs nothing next to it either.
        for args in [&["meld", &curator.spec(), "--yes"][..], &["sync"]] {
            let r = env.mind(args);
            assert!(r.success, "{entry}: {} {}", r.stdout, r.stderr);
            assert!(
                env.claude_home.join("skills/old:review").exists()
                    && !env.claude_home.join("skills/review").exists(),
                "{entry} {args:?}: {} {}",
                r.stdout,
                r.stderr
            );
        }
        // The pass renames it.
        let r = env.mind(&["curate", "--yes"]);
        assert!(r.success, "{entry}: {} {}", r.stdout, r.stderr);
        assert!(
            !env.claude_home.join("skills/old:review").exists()
                && env.claude_home.join("skills/review").exists(),
            "{entry}: {} {}",
            r.stdout,
            r.stderr
        );
    }
}

#[test]
fn a_register_only_entry_proposes_no_install() {
    // spec: CUR-4 CUR-12
    // An entry declaring neither `install` nor `install-items` is register-only
    // by the curator's choice; `curate` never installs from it.
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, "");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let r = env.mind(&["curate", "--yes"]);
    assert!(r.success, "curate failed: {}", r.stderr);
    assert!(
        !env.claude_home.join("skills/review").exists(),
        "a register-only entry installs nothing: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("up to date"),
        "and it is not reported as pending: {}",
        r.stdout
    );
}

#[test]
fn install_items_offers_only_the_declared_subset() {
    // spec: CUR-4
    let env = Env::new();
    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    lib.write_and_commit(
        "skills/extra/SKILL.md",
        "---\ndescription: Extra\n---\n# extra\n",
    );
    let curator = env.repo("curator");
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install-items = [\"skill:review\"] }}",
        lib.spec()
    )]);
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let r = env.mind(&["curate", "--yes"]);
    assert!(r.success, "curate failed: {}", r.stderr);
    assert!(
        env.claude_home.join("skills/review").exists(),
        "the declared item installs: {}",
        r.stdout
    );
    assert!(
        !env.claude_home.join("skills/extra").exists(),
        "an undeclared item must not: {}",
        r.stdout
    );
}

#[test]
fn a_changed_pin_directive_is_reported_and_applied() {
    // spec: CUR-5
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, ", install = true");
    let first = lib.head();
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    // Upstream moves, and the curator pins the older commit.
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\nsecond\n",
    );
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install = true, pin-ref = \"{first}\" }}",
        lib.spec()
    )]);

    let plan = env.mind(&["curate", "--check"]);
    assert!(
        plan.stdout.contains("repin"),
        "a changed pin directive must be reported: {}",
        plan.stdout
    );
    let applied = env.mind(&["curate", "--yes"]);
    assert!(applied.success, "curate --yes failed: {}", applied.stderr);
    let sources = env.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains(&first[..8]),
        "the source must be re-pinned to the curator's commit: {}",
        sources.stdout
    );
}

/// The recorded pin of the source registered as `identity`.
fn recorded_pin(env: &Env, identity: &str) -> serde_json::Value {
    let doc: serde_json::Value = serde_json::from_str(&env.sources_json()).unwrap();
    doc["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == identity)
        .map(|s| s["pin"].clone())
        .unwrap_or_else(|| panic!("{identity} not registered: {doc}"))
}

#[test]
fn a_curator_pin_version_resolves_and_a_changed_range_is_re_pinned() {
    // spec: VER-110
    let env = Env::new();
    let lib = env.repo("lib");
    for (body, tag) in [
        ("one-zero", "v1.0.0"),
        ("one-one", "v1.1.0"),
        ("two", "v2.0.0"),
    ] {
        lib.write_and_commit(
            "skills/review/SKILL.md",
            &format!("---\ndescription: Review\n---\n# review\n{body}\n"),
        );
        git(&lib.path, &["tag", tag]);
    }
    let curator = env.repo("curator");
    let entry = |range: &str| {
        format!(
            "{{ source = \"{}\", install = true, pin-version = \"{range}\" }}",
            lib.spec()
        )
    };
    curator.curate_list(&[entry("^1")]);
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let pin = recorded_pin(&env, &env.ident("lib"));
    assert_eq!(pin["kind"], "version", "{pin}");
    assert_eq!(pin["value"]["range"], "^1", "{pin}");
    assert_eq!(pin["value"]["resolved"], "1.1.0", "{pin}");

    // An unchanged range is not a pin change, though a resolution is recorded.
    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.success, "{}", plan.stderr);
    assert!(!plan.stdout.contains("repin"), "{}", plan.stdout);

    // A changed range is re-pinned like any other pin change.
    curator.curate_list(&[entry("^2")]);
    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.stdout.contains("repin"), "{}", plan.stdout);
    let applied = env.mind(&["curate", "--yes"]);
    assert!(applied.success, "{} {}", applied.stdout, applied.stderr);
    let pin = recorded_pin(&env, &env.ident("lib"));
    assert_eq!(pin["value"]["range"], "^2", "{pin}");
    assert_eq!(pin["value"]["resolved"], "2.0.0", "{pin}");

    // A range that does not parse is skipped, not applied.
    curator.curate_list(&[entry("not-a-range")]);
    let plan = env.mind(&["curate", "--check", "--json"]);
    assert!(
        plan.stdout.contains("pin-directive-invalid"),
        "{}",
        plan.stdout
    );
}

#[test]
fn a_repin_upgrades_the_items_installed_from_the_source_in_the_same_run() {
    // spec: CUR-10 CUR-5 CUR-6
    // The items are current at plan time, so no `upgrade` change is planned;
    // the repin moves the clone, and the upgrade pass must still land it.
    let env = Env::new();
    let lib = env.repo("lib");
    for (body, tag) in [("one", "v1.0.0"), ("two", "v2.0.0")] {
        lib.write_and_commit(
            "skills/review/SKILL.md",
            &format!("---\ndescription: Review\n---\n# review\n{body}\n"),
        );
        git(&lib.path, &["tag", tag]);
    }
    let curator = env.repo("curator");
    let entry = |range: &str| {
        format!(
            "{{ source = \"{}\", install = true, pin-version = \"{range}\" }}",
            lib.spec()
        )
    };
    curator.curate_list(&[entry("^1")]);
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let installed = env.claude_home.join("skills/review/SKILL.md");
    assert!(std::fs::read_to_string(&installed).unwrap().contains("one"));

    curator.curate_list(&[entry("^2")]);
    let applied = env.mind(&["curate", "--yes"]);
    assert!(applied.success, "{} {}", applied.stdout, applied.stderr);
    let body = std::fs::read_to_string(&installed).unwrap();
    assert!(
        body.contains("two"),
        "the repinned source's items must be upgraded: {body}\n{}",
        applied.stdout
    );
    let again = env.mind(&["curate", "--check"]);
    assert!(again.stdout.contains("up to date"), "{}", again.stdout);
}

#[test]
fn an_outdated_curated_source_is_reported_and_upgraded() {
    // spec: CUR-6
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    assert!(env.claude_home.join("skills/review").exists());

    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\nupdated\n",
    );
    let plan = env.mind(&["curate", "--check"]);
    assert!(
        plan.stdout.contains("upgrade"),
        "an out-of-date curated source must be reported: {}",
        plan.stdout
    );
    let applied = env.mind(&["curate", "--yes"]);
    assert!(applied.success, "curate --yes failed: {}", applied.stderr);
    let installed =
        std::fs::read_to_string(env.claude_home.join("skills/review/SKILL.md")).expect("installed");
    assert!(
        installed.contains("updated"),
        "applying must land the new content: {installed}"
    );
}

#[test]
fn an_unlisted_source_is_reported_but_pruned_only_with_prune() {
    // spec: CUR-7
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    assert!(env.claude_home.join("skills/review").exists());

    // The curator drops the entry.
    curator.write_and_commit("mind.toml", "[discover]\nsources = []\n");

    let plan = env.mind(&["curate", "--check"]);
    assert!(
        plan.stdout.contains("unlist") && plan.stdout.contains(&env.ident("lib")),
        "a dropped entry must be reported: {}",
        plan.stdout
    );

    let yes = env.mind(&["curate", "--yes"]);
    assert!(yes.success, "curate --yes failed: {}", yes.stderr);
    assert!(
        env.claude_home.join("skills/review").exists(),
        "--yes alone must not uninstall a dropped entry's items: {}",
        yes.stdout
    );

    let pruned = env.mind(&["curate", "--yes", "--prune"]);
    assert!(pruned.success, "curate --prune failed: {}", pruned.stderr);
    assert!(
        !env.claude_home.join("skills/review").exists(),
        "--prune applies the unlist: {}",
        pruned.stdout
    );
    let sources = env.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains(&env.ident("lib")),
        "and drops the source: {}",
        sources.stdout
    );
}

#[test]
fn a_directly_melded_source_is_never_unlisted() {
    // spec: CUR-7 STO-82
    // Provenance is what separates "no longer listed" from "never curated": a
    // source melded by hand records no curator and is never proposed.
    let env = Env::new();
    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    let curator = env.repo("curator");
    curator.write_and_commit("mind.toml", "[discover]\nsources = []\n");
    for spec in [lib.spec(), curator.spec()] {
        let m = env.mind(&["meld", &spec, "--register-only"]);
        assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    }
    let json = env.sources_json();
    assert!(
        !json.contains("curated_by"),
        "a direct meld records no curator: {json}"
    );
    let r = env.mind(&["curate", "--check"]);
    assert!(
        !r.stdout.contains("unlist"),
        "a directly melded source must never be proposed for unlisting: {}",
        r.stdout
    );
}

#[test]
fn a_curated_meld_records_its_curator() {
    // spec: STO-82
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let json = env.sources_json();
    assert!(
        json.contains("\"curated_by\"") && json.contains(&env.ident("curator")),
        "the nested source must record the curator that listed it: {json}"
    );
}

#[test]
fn a_changed_namespace_is_advisory_only() {
    // spec: CUR-8
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    curator.curate_list(&[format!(
        "{{ source = \"{}\", install = true, namespace = \"acme\" }}",
        lib.spec()
    )]);
    let r = env.mind(&["curate", "--yes"]);
    assert!(r.success, "curate failed: {}", r.stderr);
    assert!(
        r.stdout.contains(&format!(
            "adopt it with `mind unmeld '{}' --yes && mind curate`",
            env.ident("lib")
        )),
        "the advisory must name the two-step adoption: {}",
        r.stdout
    );
    let sources = env.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains("@acme"),
        "an advisory change must never be applied: {}",
        sources.stdout
    );
}

#[test]
fn adopting_a_changed_namespace_keeps_what_the_entry_declares() {
    // spec: CUR-8 -- the printed commands register the entry again, so its
    // item list, pin, and curator still apply. A `meld` of its URL dropped them.
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, ", install-items = [\"skill:review\"]");
    lib.write_and_commit("skills/extra/SKILL.md", "---\ndescription: x\n---\n# x\n");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install-items = [\"skill:review\"], namespace = \"acme\", \
         follow-branch = \"main\" }}",
        lib.spec()
    )]);

    let u = env.mind(&["unmeld", &env.ident("lib"), "--yes"]);
    assert!(u.success, "unmeld failed: {}", u.stderr);
    let c = env.mind(&["curate", "--yes"]);
    assert!(c.success, "curate failed: {}", c.stderr);

    assert!(env.claude_home.join("skills/acme:review").exists());
    assert!(!env.claude_home.join("skills/acme:extra").exists());
    let json = env.sources_json();
    assert!(
        json.contains("\"curated_by\"") && json.contains("follow-branch"),
        "{json}"
    );
    let again = env.mind(&["curate", "--check"]);
    assert!(again.stdout.contains("up to date"), "{}", again.stdout);
}

#[test]
fn a_second_namespace_for_one_repo_is_registered() {
    // spec: CUR-8 -- the namespace the source was registered under is still
    // listed, so the other entry is a new one, not a change of it.
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, ", install = true, namespace = \"one\"");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    // The new entry comes first, so the listed one has not been read yet.
    curator.curate_list(&["two", "one"].map(|ns| {
        format!(
            "{{ source = \"{}\", install = true, namespace = \"{ns}\" }}",
            lib.spec()
        )
    }));
    let r = env.mind(&["curate", "--yes"]);
    assert!(r.success, "curate failed: {}", r.stderr);
    assert!(r.stdout.contains("register"), "{}", r.stdout);
    for ns in ["one", "two"] {
        assert!(
            env.claude_home.join(format!("skills/{ns}:review")).exists(),
            "{ns}: {} {}",
            r.stdout,
            r.stderr
        );
    }
}

#[test]
fn an_install_items_ref_the_source_does_not_offer_is_reported() {
    // spec: CUR-15 -- on an entry being registered and on a registered one.
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, "");
    curator.curate_list(&[]);
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install-items = [\"skill:review\", \"skill:gone\"] }}",
        lib.spec()
    )]);

    for step in ["register", "registered"] {
        let r = env.mind(&["curate", "--yes"]);
        assert!(r.success, "{step}: curate failed: {}", r.stderr);
        assert!(env.claude_home.join("skills/review").exists(), "{step}");
        assert_eq!(
            r.stderr.matches("skill:gone").count(),
            1,
            "{step}: the ref is named once: {}",
            r.stderr
        );
    }
    let j = env.mind(&["curate", "--check", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&j.stdout).expect("curate --json");
    assert_eq!(
        doc["skipped"][0]["reason"], "install-item-not-offered",
        "{doc}"
    );
}

#[test]
fn no_sync_plans_against_the_clone_on_disk() {
    // spec: CUR-2
    // A pinned local curator is cloned (CLI-27), so an edit upstream is
    // invisible until the fetch `curate` performs by default.
    let env = Env::new();
    let curator = env.repo("curator");
    curator.write_and_commit("mind.toml", "[discover]\nsources = []\n");
    let m = env.mind(&[
        "meld",
        &curator.spec(),
        "--pin",
        "branch=main",
        "--register-only",
    ]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    curator.curate_list(&[format!("{{ source = \"{}\", install = true }}", lib.spec())]);

    let stale = env.mind(&["curate", "--check", "--no-sync"]);
    assert!(stale.success, "curate --no-sync failed: {}", stale.stderr);
    assert!(
        stale.stdout.contains("up to date"),
        "--no-sync plans against the clone, which has not seen the new entry: {}",
        stale.stdout
    );

    let fresh = env.mind(&["curate", "--check"]);
    assert!(
        fresh.stdout.contains("register"),
        "the default fetch must pick the new entry up: {}",
        fresh.stdout
    );
}
