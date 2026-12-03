use super::*;

#[test]
fn json_reports_the_plan_and_what_was_applied() {
    // spec: CUR-13 CUR-14
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let pending = env.mind(&["curate", "--json", "--check"]);
    assert!(
        pending.success,
        "pending changes must still exit 0 (CUR-14): {}",
        pending.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(&pending.stdout).expect("json");
    assert_eq!(doc["schema"], 1);
    assert_eq!(doc["action"], "curate");
    assert_eq!(doc["outcome"], "pending");
    assert_eq!(doc["changes"][0]["kind"], "install");
    // spec: CUR-13 -- `applied` is always present, even empty, not omitted.
    assert_eq!(
        doc["applied"],
        serde_json::json!([]),
        "nothing applied under --check, but the key must still be an empty array: {}",
        pending.stdout
    );

    let applied = env.mind(&["curate", "--json", "--yes"]);
    assert!(applied.success, "apply failed: {}", applied.stderr);
    let doc: serde_json::Value = serde_json::from_str(&applied.stdout).expect("json");
    assert_eq!(doc["outcome"], "applied");
    assert!(
        doc["applied"][0]
            .as_str()
            .is_some_and(|s| s.starts_with("install:")),
        "the applied list names each change: {}",
        applied.stdout
    );
}

#[test]
fn changes_apply_in_a_fixed_order() {
    // spec: CUR-10
    // A plan with a register and an upgrade applies the register first, so a
    // newly listed entry's items are installed before the upgrade pass runs.
    let env = Env::new();
    let first = env.repo("first");
    let original = "---\ndescription: One\n---\n# one\n";
    first.write_and_commit("skills/one/SKILL.md", original);
    let curator = env.repo("curator");
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install = true }}",
        first.spec()
    )]);
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    // `first` moves upstream (an upgrade), and a second entry appears (a register).
    first.write_and_commit(
        "skills/one/SKILL.md",
        "---\ndescription: One\n---\n# one\nupdated\n",
    );
    let second = env.repo("second");
    second.write_and_commit("skills/two/SKILL.md", "---\ndescription: Two\n---\n# two\n");
    // Capture the installed version of `one` when registration installs `two`.
    second.write_and_commit(
        "mind.toml",
        r#"[[hooks]]
name = "capture-one"
event = "install"
run = 'cp "$CLAUDE_HOME/skills/one/SKILL.md" "$MIND_HOME/one-at-register.md"'
"#,
    );
    curator.curate_list(&[
        format!("{{ source = \"{}\", install = true }}", first.spec()),
        format!("{{ source = \"{}\", install = true }}", second.spec()),
    ]);

    let r = env.mind(&["curate", "--json", "--yes", "--accept-hooks=install"]);
    assert!(r.success, "curate failed: {}", r.stderr);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("json");
    let applied: Vec<&str> = doc["applied"]
        .as_array()
        .expect("applied")
        .iter()
        .map(|v| v.as_str().unwrap_or_default())
        .collect();
    let register_at = applied
        .iter()
        .position(|a| a.starts_with("register:"))
        .expect("a register change must have applied");
    let upgrade_at = applied
        .iter()
        .position(|a| a.starts_with("upgrade:"))
        .expect("an upgrade change must have applied");
    assert!(
        register_at < upgrade_at,
        "register must apply before upgrade: {applied:?}"
    );
    assert!(
        env.claude_home.join("skills/two/SKILL.md").is_file(),
        "the newly listed entry's item installs"
    );
    let at_registration = std::fs::read_to_string(env.mind_home.join("one-at-register.md"))
        .expect("the registration's install hook must capture the current version of one");
    assert_eq!(
        at_registration, original,
        "one still has its old content during registration"
    );
    let after_curate = std::fs::read_to_string(env.claude_home.join("skills/one/SKILL.md"))
        .expect("read one after curation");
    assert!(
        after_curate.lines().any(|line| line == "updated"),
        "one must be upgraded after registration: {after_curate}"
    );
}

#[test]
fn hook_consent_passes_through_to_the_registrations_curate_applies() {
    // spec: CUR-11
    // `curate` adds no hook path of its own: a newly registered entry's source
    // install hook takes the ordinary consent route (skipped on a non-TTY run,
    // HOOK-22), and the skip flag passes through to it.
    let env = Env::new();
    let curator = env.repo("curator");
    curator.write_and_commit("mind.toml", "[discover]\nsources = []\n");
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    let marker = env.base.join("hook-ran");
    lib.write_and_commit(
        "mind.toml",
        &format!(
            "[[hooks]]\nname = \"setup\"\nrun = \"touch {}\"\nevent = \"install\"\n",
            marker.display()
        ),
    );
    curator.curate_list(&[format!("{{ source = \"{}\", install = true }}", lib.spec())]);

    // No TTY and no skip flag: the hook is disclosed and skipped, not run.
    let guarded = env.mind(&["curate", "--yes"]);
    assert!(guarded.success, "curate failed: {}", guarded.stderr);
    assert!(
        !marker.exists(),
        "an unconsented hook must not run: {} {}",
        guarded.stdout,
        guarded.stderr
    );

    // With the skip flag it runs, on the same path any meld would take.
    let un = env.mind(&["unmeld", &env.ident("lib"), "--yes"]);
    assert!(un.success, "unmeld failed: {} {}", un.stdout, un.stderr);
    let skipped = env.mind(&["curate", "--yes", "--accept-hooks=install,update,uninstall"]);
    assert!(skipped.success, "curate failed: {}", skipped.stderr);
    assert!(
        marker.exists(),
        "the skip flag must reach the registration's hook: {} {}",
        skipped.stdout,
        skipped.stderr
    );
}

#[test]
fn a_marketplace_entry_still_listed_is_not_proposed_for_unlisting() {
    // spec: CUR-4 CUR-7
    // A marketplace catalog curates too (MKT-7): its entries declare no install
    // directive, so they propose nothing while they are listed, and drop out of
    // the listed set (an `unlist`) when the manifest stops naming them.
    let env = Env::new();
    let plugin = env.repo("plugin");
    plugin.write_and_commit("skills/kit/SKILL.md", "---\ndescription: Kit\n---\n# kit\n");
    let catalog = env.repo("catalog");
    // An external entry: a source object with a `url`, which for a hermetic
    // fixture is the plugin repo's local path.
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"Cat","plugins":[{{"name":"kit","source":{{"url":"{}"}}}}]}}"#,
            plugin.spec()
        ),
    );
    let m = env.mind(&["meld", &catalog.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    let sources = env.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("@kit"),
        "the external marketplace entry must register: {}",
        sources.stdout
    );

    let listed = env.mind(&["curate", "--check"]);
    assert!(listed.success, "curate failed: {}", listed.stderr);
    assert!(
        !listed.stdout.contains("unlist"),
        "an entry still in the manifest must not be proposed for unlisting: {}",
        listed.stdout
    );

    // The catalog drops the entry.
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"Cat","plugins":[]}"#,
    );
    let dropped = env.mind(&["curate", "--check"]);
    assert!(
        dropped.stdout.contains("unlist") && dropped.stdout.contains("@kit"),
        "a dropped catalog entry must be reported: {}",
        dropped.stdout
    );
}

#[test]
fn an_entry_naming_a_directly_melded_source_proposes_nothing_against_it() {
    // spec: CUR-4 CUR-5 CUR-12 CUR-16
    // A curator's entry can resolve to the same identity as a source the
    // consumer melded by hand (same repo, no alias). That entry must not be
    // able to install into or repin a source it does not own: CUR-12 says
    // `curate` never changes a directly-melded source, and that must hold
    // even when some OTHER curator's list happens to name it.
    let env = Env::new();
    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    let direct = env.mind(&["meld", &lib.spec(), "--register-only"]);
    assert!(
        direct.success,
        "meld failed: {} {}",
        direct.stdout, direct.stderr
    );
    assert!(
        !env.sources_json().contains("curated_by"),
        "a direct meld records no curator: {}",
        env.sources_json()
    );

    let curator = env.repo("curator");
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install = true, pin-ref = \"{}\" }}",
        lib.spec(),
        lib.head()
    )]);
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.success, "curate failed: {}", plan.stderr);
    assert!(
        !plan.stdout.contains("repin") && !plan.stdout.contains("install"),
        "an entry naming an identity it does not own must propose nothing: {}",
        plan.stdout
    );
    // spec: CUR-16
    assert!(
        plan.stdout.contains("adopt") && plan.stdout.contains("--adopt"),
        "the unowned identity must be reported as an adopt candidate: {}",
        plan.stdout
    );

    let applied = env.mind(&["curate", "--yes"]);
    assert!(applied.success, "curate --yes failed: {}", applied.stderr);
    assert!(
        !env.sources_json().contains("\"kind\": \"ref\""),
        "the directly melded source's pin must not move off the default branch: {}",
        env.sources_json()
    );
}

#[test]
fn a_marketplace_entry_naming_a_directly_melded_source_proposes_no_upgrade() {
    // spec: CUR-6 CUR-12
    // The same ownership guard applies to the marketplace `market` loop as to
    // the `[discover].sources` entry loop: a catalog plugin that resolves to
    // an identity it does not itself own must not pull that source into the
    // CUR-6 upgrade sweep.
    let env = Env::new();
    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    let direct = env.mind(&["meld", &lib.spec(), "--namespace", "mine", "--yes"]);
    assert!(
        direct.success,
        "meld failed: {} {}",
        direct.stdout, direct.stderr
    );
    assert!(
        !env.sources_json().contains("curated_by"),
        "a direct meld records no curator: {}",
        env.sources_json()
    );

    let catalog = env.repo("catalog");
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"Cat","plugins":[{{"name":"mine","source":{{"url":"{}"}}}}]}}"#,
            lib.spec()
        ),
    );
    let m = env.mind(&["meld", &catalog.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    // Upstream moves, so a source curate is willing to touch would be flagged.
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\nsecond\n",
    );

    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.success, "curate failed: {}", plan.stderr);
    assert!(
        !plan.stdout.contains("upgrade"),
        "a marketplace entry naming an identity it does not own must propose nothing: {}",
        plan.stdout
    );
}

#[test]
fn a_source_cannot_shield_itself_from_unlisting_by_listing_itself() {
    // spec: CUR-17
    // Without the self-listing exclusion, a curated source could list its own
    // identity in its own mind.toml and stay in the CUR-7 "still listed" set
    // forever, even after the curator that actually registered it drops it.
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    assert!(
        env.claude_home.join("skills/review").exists(),
        "the curated item must install: {}",
        m.stdout
    );

    // The curated source lists itself.
    lib.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = \"{}\" }}]\n",
            lib.spec()
        ),
    );
    // The real curator drops it.
    curator.curate_list(&[]);

    let plan = env.mind(&["curate", "--check", "--prune"]);
    assert!(plan.success, "curate failed: {}", plan.stderr);
    assert!(
        plan.stdout.contains("unlist") && plan.stdout.contains(&env.ident("lib")),
        "self-listing must not shield a source from unlisting once its real curator drops it: {}",
        plan.stdout
    );
}

#[test]
fn an_unreadable_curator_does_not_sweep_its_sources_into_unlist() {
    // spec: CUR-15
    // A curator's clone disappearing (moved, unmounted) must not read the
    // same as "this curator lists nothing now": that would propose `unlist`
    // for every source it legitimately owns.
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    assert!(env.claude_home.join("skills/review").exists());

    std::fs::rename(&curator.path, env.base.join("curator-moved")).unwrap();

    let plan = env.mind(&["curate", "--check", "--prune"]);
    assert!(
        plan.success,
        "curate failed: {} {}",
        plan.stdout, plan.stderr
    );
    assert!(
        !plan.stdout.contains("unlist"),
        "an unreadable curator must not sweep the sources it owns into unlist: {}",
        plan.stdout
    );
    assert!(
        plan.stdout.contains("skipped"),
        "the unreadable curator should be reported, not silently dropped: {}",
        plan.stdout
    );
}

#[test]
fn a_curator_entry_with_a_remote_helper_scheme_is_refused_before_any_clone() {
    // spec: CLI-265 CUR-15
    // A curator's list is upstream-controlled. An `ext::` entry would make
    // `git clone` run its address as a shell command, so it must be refused
    // at parse time and reported, while the curator's other entries apply.
    let env = Env::new();
    let ok_lib = env.repo("ok-lib");
    ok_lib.write_and_commit("skills/ok/SKILL.md", "---\ndescription: Ok\n---\n# ok\n");
    let curator = env.repo("curator");
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install = true }}",
        ok_lib.spec()
    )]);
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let marker = env.base.join("pwned");
    let hostile = format!("ext::sh -c 'touch {}'://h/o/r", marker.display());
    let other = env.repo("other-lib");
    other.write_and_commit(
        "skills/other/SKILL.md",
        "---\ndescription: Other\n---\n# other\n",
    );
    curator.curate_list(&[
        format!("{{ source = \"{}\", install = true }}", ok_lib.spec()),
        format!("{{ source = \"{hostile}\", install = true }}"),
        format!("{{ source = \"{}\", install = true }}", other.spec()),
    ]);

    let run = env.mind(&["curate", "--yes"]);
    let out = format!("{}{}", run.stdout, run.stderr);
    assert!(!marker.exists(), "the ext:: command ran: {out}");
    assert!(
        out.contains("is not one of https"),
        "the refused scheme should be reported: {out}"
    );
    assert!(
        env.claude_home.join("skills/other").exists(),
        "the curator's other entries should still apply: {out}"
    );
}

#[test]
fn one_entrys_invalid_pin_directive_does_not_abort_the_whole_plan() {
    // spec: CUR-15
    let env = Env::new();
    let ok_lib = env.repo("ok-lib");
    ok_lib.write_and_commit("skills/ok/SKILL.md", "---\ndescription: Ok\n---\n# ok\n");
    let bad_lib = env.repo("bad-lib");
    bad_lib.write_and_commit("skills/bad/SKILL.md", "---\ndescription: Bad\n---\n# bad\n");

    let curator = env.repo("curator");
    curator.curate_list(&[
        format!("{{ source = \"{}\", install = true }}", ok_lib.spec()),
        format!("{{ source = \"{}\", install = true }}", bad_lib.spec()),
    ]);
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    assert!(env.claude_home.join("skills/ok").exists());
    assert!(env.claude_home.join("skills/bad").exists());

    // bad-lib's entry gains conflicting pin directives (DSC-41's one-of rule).
    curator.curate_list(&[
        format!("{{ source = \"{}\", install = true }}", ok_lib.spec()),
        format!(
            "{{ source = \"{}\", install = true, pin-ref = \"deadbeef\", follow-branch = \"main\" }}",
            bad_lib.spec()
        ),
    ]);
    // Upstream moves, so ok-lib shows an upgrade if the run reaches that far.
    ok_lib.write_and_commit(
        "skills/ok/SKILL.md",
        "---\ndescription: Ok\n---\n# ok\nsecond\n",
    );

    let plan = env.mind(&["curate", "--check"]);
    assert!(
        plan.success,
        "one entry's bad pin directive must not abort the whole plan: {} {}",
        plan.stdout, plan.stderr
    );
    assert!(
        plan.stdout.contains("upgrade") && plan.stdout.contains(&env.ident("ok-lib")),
        "the other entry must still be planned: {}",
        plan.stdout
    );
}
