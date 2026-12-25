use super::*;

#[test]
fn meld_flat_skills_flag_discovers_root_level_skill_dirs() {
    // spec: DSC-74 DSC-75 CLI-158 STO-44
    // `meld --flat-skills` discovers skills as bare-name directories at the repo
    // root (no `skills/` container), records the override on the source, and
    // leaves agent discovery (a conventional `agents/` dir) unchanged.
    let sb = make_flat_source("flatsrc", None);
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--flat-skills", "--yes"]);
    assert!(
        r.success,
        "meld --flat-skills failed: {} {}",
        r.stdout, r.stderr
    );

    let recall = sb.mind(&["recall"]);
    for item in ["alpha", "beta", "dev"] {
        assert!(
            recall.stdout.contains(item),
            "flat skill/agent '{item}' must be discovered: {}",
            recall.stdout
        );
    }

    // STO-44: the consumer override is persisted on the source.
    let json = read_sources_json(&sb);
    assert!(
        json.contains("\"flat_skills\": true"),
        "the --flat-skills override must be persisted on the source: {json}"
    );
}

#[test]
fn meld_without_flat_skills_skips_root_level_skill_dirs() {
    // spec: DSC-74
    // Control: without the flag (and with no `[source].flat-skills`), the same
    // root-level skill directories are NOT discovered (the DSC-10 container layout
    // is required), while the conventional `agents/` dir still yields its item.
    let sb = make_flat_source("flatsrc-control", None);
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--yes"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let probe = sb.mind(&["probe"]);
    assert!(
        !probe.stdout.contains("skill:alpha") && !probe.stdout.contains("skill:beta"),
        "root-level skill dirs must NOT be discovered without flat-skills: {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("agent:dev"),
        "the conventional agents/ item must still be discovered: {}",
        probe.stdout
    );
}

#[test]
fn source_flat_skills_directive_discovers_without_flag() {
    // spec: DSC-74
    // A source that declares `[source].flat-skills = true` (non-authoritative
    // mind.toml) gets flat skill discovery with no consumer flag.
    let sb = make_flat_source("flatsrc-declared", Some("[source]\nflat-skills = true\n"));
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--yes"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:alpha") && probe.stdout.contains("skill:beta"),
        "[source].flat-skills must enable flat discovery without a flag: {}",
        probe.stdout
    );
}

#[test]
fn meld_flat_skills_ignored_for_authoritative_mindfile() {
    // spec: DSC-76
    // For an authoritative mind.toml (declaring [[items]]), --flat-skills affects
    // nothing and `meld` prints a note that it is ignored. The explicitly declared
    // item is found; the root-level flat dirs are not.
    let toml = "[[items]]\nkind = \"skill\"\nname = \"alpha\"\npath = \"alpha\"\n";
    let sb = make_flat_source("flatsrc-auth", Some(toml));
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--flat-skills", "--yes"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("--flat-skills is ignored"),
        "an authoritative mind.toml must note that --flat-skills is ignored: {}",
        r.stdout
    );

    // Authoritative discovery: only the declared `alpha`, and `beta` (a sibling
    // root dir) is NOT scanned in.
    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:alpha") && !probe.stdout.contains("skill:beta"),
        "authoritative mind.toml must ignore the flat layout: {}",
        probe.stdout
    );
}

#[test]
fn curator_flat_skills_applies_when_nested_has_no_mind_toml() {
    // spec: DSC-77
    // A super-source curates an un-onboarded nested flat-layout source (no
    // mind.toml of its own), supplying `flat-skills = true`. The flag applies
    // (the DSC-60 gate permits it), so the nested source's root-level skill dirs
    // are discovered.
    let nested = make_flat_source("flat-nested", None);
    let registry = Sandbox::bare("registry-flat");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             flat-skills = true\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    let probe = registry.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:alpha") && probe.stdout.contains("skill:beta"),
        "curator flat-skills must govern discovery of the un-onboarded nested source: {}",
        probe.stdout
    );
}

#[test]
fn curator_flat_skills_ignored_with_warning_when_nested_has_mind_toml() {
    // spec: DSC-77 DSC-60
    // When the nested source ships its own mind.toml, a curator-supplied
    // `flat-skills = true` is gated out (the DSC-60 gate, closed by the
    // mind.toml's own `roots`) and a warning fires. The nested mind.toml does
    // not declare flat-skills, so its root-level skill dirs are NOT discovered;
    // its conventional agents/ item still is.
    let nested = make_flat_source(
        "flat-onboarded",
        Some("[source]\ndescription = \"onboarded\"\nroots = [\".\"]\n"),
    );
    let registry = Sandbox::bare("registry-flat-gated");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             flat-skills = true\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // DSC-60: the warning fires (flat-skills is a gated field) and names the source.
    assert!(
        r.stderr.contains("declares its own discovery or hooks")
            && r.stderr.contains("ignored")
            && r.stderr.contains("flat-onboarded"),
        "a DSC-60 warning must be emitted naming the onboarded source: {}",
        r.stderr
    );

    let probe = registry.mind(&["probe"]);
    assert!(
        !probe.stdout.contains("skill:alpha") && !probe.stdout.contains("skill:beta"),
        "curator flat-skills must be suppressed: root-level skill dirs must not appear: {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("agent:dev"),
        "the nested source's conventional agents/ item must still be discovered: {}",
        probe.stdout
    );
}
