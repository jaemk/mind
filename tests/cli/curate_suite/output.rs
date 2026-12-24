use super::*;

#[test]
fn curate_adopt_stamps_provenance_then_curate_manages_the_source_normally() {
    // spec: CUR-16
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

    let curator = env.repo("curator");
    curator.curate_list(&[format!("{{ source = \"{}\", install = true }}", lib.spec())]);
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.success, "curate failed: {}", plan.stderr);
    let identity = env.ident("lib");
    assert!(
        plan.stdout.contains("adopt") && plan.stdout.contains(&identity),
        "an unowned identity a curator lists must be reported as adoptable: {}",
        plan.stdout
    );

    let adopted = env.mind(&["curate", "--adopt", &identity]);
    assert!(
        adopted.success,
        "curate --adopt failed: {} {}",
        adopted.stdout, adopted.stderr
    );
    assert!(
        env.sources_json().contains("\"curated_by\""),
        "adopt must stamp curated_by: {}",
        env.sources_json()
    );

    let after = env.mind(&["curate", "--check"]);
    assert!(after.success, "curate failed: {}", after.stderr);
    assert!(
        after.stdout.contains("install") && !after.stdout.contains("adopt"),
        "once adopted, curate must plan install/repin/upgrade for it normally: {}",
        after.stdout
    );
}

#[test]
fn adopting_an_identity_no_curator_lists_is_refused() {
    // spec: CUR-16
    let env = Env::new();
    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    let m = env.mind(&["meld", &lib.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let identity = env.ident("lib");
    let adopted = env.mind(&["curate", "--adopt", &identity]);
    assert!(
        !adopted.success,
        "adopting an identity no curator lists must fail, not silently do nothing: {}",
        adopted.stdout
    );
}

#[test]
fn ansi_in_a_curators_install_items_is_stripped_from_the_plan() {
    // spec: CUR-18
    // The register detail echoes a curator's raw install-items refs before
    // anything validates them against a real catalog, which is exactly why
    // that path (unlike the install detail's already-matched item keys) can
    // carry attacker-controlled text: the entry must still be unregistered
    // when `curate` reads it, so the curator is melded before the entry (with
    // its ANSI-laden ref) exists in its list, mirroring
    // `a_newly_listed_entry_is_registered_and_installed`.
    let env = Env::new();
    let curator = env.repo("curator");
    curator.write_and_commit("mind.toml", "[source]\ndescription = \"curator\"\n");
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    curator.curate_list(&[format!(
        "{{ source = \"{}\", install-items = [\"skill:review\\u001b[31mHIDDEN\\u001b[0m\"] }}",
        lib.spec()
    )]);

    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.success, "curate failed: {}", plan.stderr);
    assert!(
        !plan.stdout.contains('\u{1b}'),
        "curator-controlled text reaching the plan must have ANSI stripped: {:?}",
        plan.stdout
    );
}

#[test]
fn curate_sync_does_not_touch_a_source_that_is_neither_curator_nor_curated() {
    // spec: CUR-19
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let unrelated = env.repo("unrelated");
    unrelated.write_and_commit("skills/x/SKILL.md", "---\ndescription: X\n---\n# x\n");
    let u = env.mind(&[
        "meld",
        &unrelated.spec(),
        "--pin",
        "branch=main",
        "--register-only",
    ]);
    assert!(u.success, "meld failed: {} {}", u.stdout, u.stderr);
    let before = env.sources_json();

    // Upstream moves; a scoped sync must not notice, since `unrelated` is
    // neither a curator nor curated by one.
    unrelated.write_and_commit(
        "skills/x/SKILL.md",
        "---\ndescription: X\n---\n# x\nsecond\n",
    );

    let plan = env.mind(&["curate", "--check"]);
    assert!(plan.success, "curate failed: {}", plan.stderr);
    assert_eq!(
        before,
        env.sources_json(),
        "curate's refresh must not touch a source that is neither a curator nor curated"
    );
}

#[test]
fn json_clean_run_still_emits_empty_applied_and_skipped_arrays() {
    // spec: CUR-13
    // `applied` and `skipped` must always be present, as `[]` when there is
    // nothing to report, never omitted -- a caller should not have to
    // distinguish "key absent" from "key present but empty".
    let env = Env::new();
    let plain = env.repo("plain");
    plain.write_and_commit(
        "skills/solo/SKILL.md",
        "---\ndescription: solo\n---\n# solo\n",
    );
    let m = env.mind(&["meld", &plain.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let r = env.mind(&["curate", "--json"]);
    assert!(r.success, "curate failed: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("json");
    assert_eq!(doc["outcome"], "clean");
    assert_eq!(
        doc["changes"],
        serde_json::json!([]),
        "changes must be an empty array, not absent: {}",
        r.stdout
    );
    assert_eq!(
        doc["applied"],
        serde_json::json!([]),
        "applied must be an empty array, not absent: {}",
        r.stdout
    );
    assert_eq!(
        doc["skipped"],
        serde_json::json!([]),
        "skipped must be an empty array, not absent: {}",
        r.stdout
    );
}
#[test]
fn invisible_unicode_in_curator_and_source_identities_is_stripped_from_json() {
    // spec: CUR-18
    // Unlike a curator-controlled *value* embedded in `detail` (an
    // install-items ref, a pin directive), `curator` and `source` are
    // identity strings assembled from directory names. The identity
    // validator (`validate_identity_part` in source.rs) only rejects Rust's
    // narrow `char::is_control()` set, which blocks a raw ANSI escape (ESC is
    // a C0 control) but NOT the wider "blocked Unicode" set `strip_ansi` also
    // removes (a bidi override, a zero-width character). So a curator or
    // curated source whose local directory name carries one of those must
    // still have it stripped from `--json`'s `curator`/`source` fields, not
    // just from `detail`.
    let env = Env::new();
    let curator = env.repo("curator\u{202E}evil");
    curator.write_and_commit("mind.toml", "[source]\ndescription = \"curator\"\n");
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);

    let lib = env.repo("lib\u{200B}sneaky");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review the diff\n---\n# review\n",
    );
    curator.curate_list(&[format!("{{ source = \"{}\", install = true }}", lib.spec())]);

    let plan = env.mind(&["curate", "--check", "--json"]);
    assert!(
        plan.success,
        "curate failed: {} {}",
        plan.stdout, plan.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(&plan.stdout).expect("json");
    let change = &doc["changes"][0];
    let curator_field = change["curator"].as_str().expect("curator field");
    let source_field = change["source"].as_str().expect("source field");
    assert!(
        !curator_field.contains('\u{202E}'),
        "the bidi override must be stripped from the curator field: {curator_field:?}"
    );
    assert!(
        !source_field.contains('\u{200B}'),
        "the zero-width space must be stripped from the source field: {source_field:?}"
    );
    assert!(
        curator_field.contains("curator"),
        "curator field must still name the curator: {curator_field:?}"
    );
    assert!(
        source_field.contains("lib"),
        "source field must still name the entry: {source_field:?}"
    );
}
#[test]
fn a_skipped_entry_strips_invisible_unicode_from_the_identity_it_names() {
    // spec: CUR-18 CUR-13
    // `Change` is not the only curator-controlled text `curate` prints: the
    // CUR-13 `skipped` array names identities too, and an identity is
    // assembled from directory names that `validate_identity_part` screens
    // only for C0/C1 controls -- a bidi override or a zero-width character
    // passes it (the same reasoning that made `Change::new` sanitize `curator`
    // and `source`). Text mode strips it on the way out; `--json` is the
    // surface that could still hand a reader an invisible character.
    let env = Env::new();
    let lib = env.repo("lib");
    lib.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: Review\n---\n# review\n",
    );
    let curator = env.repo("curator\u{202E}evil");
    curator.curate_list(&[format!("{{ source = \"{}\", install = true }}", lib.spec())]);
    let m = env.mind(&["meld", &curator.spec(), "--register-only"]);
    assert!(m.success, "meld failed: {} {}", m.stdout, m.stderr);
    assert!(
        env.sources_json().contains('\u{202E}'),
        "the fixture is only meaningful if the identity really carries the \
         bidi override: {}",
        env.sources_json()
    );

    // The curator's clone disappears: CUR-15 reports it as `curator_unreadable`,
    // naming the identity.
    std::fs::rename(&curator.path, env.base.join("curator-moved")).unwrap();

    let text = env.mind(&["curate", "--check"]);
    assert!(
        text.success,
        "curate failed: {} {}",
        text.stdout, text.stderr
    );
    assert!(
        !text.stdout.contains('\u{202E}'),
        "text mode must not print the bidi override: {:?}",
        text.stdout
    );

    let json = env.mind(&["curate", "--check", "--json"]);
    assert!(
        json.success,
        "curate --json failed: {} {}",
        json.stdout, json.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(&json.stdout).expect("json");
    assert_eq!(
        doc["skipped"][0]["reason"], "curator_unreadable",
        "fixture must produce the skipped entry under test: {doc}"
    );
    let named = doc["skipped"][0]["source"]
        .as_str()
        .expect("skipped source");
    assert!(
        !named.contains('\u{202E}'),
        "the bidi override must be stripped from the skipped identity too: {named:?}"
    );
    assert!(
        named.contains("curator"),
        "while still naming the curator: {named:?}"
    );
}

#[test]
fn register_detail_names_the_resolved_url_or_path() {
    // spec: CUR-1 CUR-3
    // A `register` change's `detail` must name the entry's resolved URL/path
    // (from parsing its spec), not just the curator identity and the item
    // refs, so a reader sees what is about to be cloned.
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

    let plan = env.mind(&["curate", "--check", "--json"]);
    assert!(
        plan.success,
        "curate failed: {} {}",
        plan.stdout, plan.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(&plan.stdout).expect("json");
    let detail = doc["changes"][0]["detail"].as_str().expect("detail field");
    assert_eq!(doc["changes"][0]["kind"], "register");
    assert!(
        detail.contains(&lib.spec()),
        "the register detail must name the resolved path: {detail:?}"
    );

    // Also visible in the plain-text plan, not just `--json`.
    let text_plan = env.mind(&["curate", "--check"]);
    assert!(
        text_plan.stdout.contains(&lib.spec()),
        "the printed plan must also name the resolved path: {}",
        text_plan.stdout
    );
}

#[test]
fn an_unreadable_curator_is_reported_with_its_error() {
    // spec: CUR-15 CUR-22
    let env = Env::new();
    let (_lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "{} {}", m.stdout, m.stderr);
    let clean = env.mind(&["curate"]);
    assert!(
        clean.stdout.contains("curated sources are up to date"),
        "{} {}",
        clean.stdout,
        clean.stderr
    );

    curator.write_and_commit("mind.toml", "[discover\n");
    let r = env.mind(&["curate"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains(&format!(
            "warning: could not read what it curates for {}",
            env.ident("curator")
        )) && r.stderr.contains("mind.toml"),
        "{}",
        r.stderr
    );
    assert!(!r.stdout.contains("up to date"), "{}", r.stdout);
    assert!(
        r.stdout.contains("no changes in what could be checked"),
        "{}",
        r.stdout
    );

    std::fs::rename(&curator.path, env.base.join("curator-moved")).unwrap();
    let r = env.mind(&["curate", "--no-sync"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("could not read what it curates") && r.stderr.contains(&curator.spec()),
        "{}",
        r.stderr
    );
}

#[test]
fn an_unreadable_curated_source_is_reported_once() {
    // spec: CUR-15
    let env = Env::new();
    let (lib, curator) = lib_and_curator(&env, ", install = true");
    let m = env.mind(&["meld", &curator.spec(), "--yes"]);
    assert!(m.success, "{} {}", m.stdout, m.stderr);

    lib.write_and_commit("mind.toml", "[discover\n");
    let r = env.mind(&["curate"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stderr.matches("warning:").count(), 1, "{}", r.stderr);
    let r = env.mind(&["curate", "--json"]);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("json");
    assert_eq!(
        doc["skipped"],
        serde_json::json!([{"source": env.ident("lib"), "reason": "curator_unreadable"}]),
        "{doc}"
    );
}
