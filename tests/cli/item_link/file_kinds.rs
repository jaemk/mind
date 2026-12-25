use super::*;

// ----- LNK-20..23: single-file item links (agent / rule / command) -----

/// A sandbox repo carrying one file item per kind, plus one at an
/// unconventional path.
pub(super) fn file_item_sandbox() -> Sandbox {
    let sb = Sandbox::bare("lib");
    sb.write_and_commit(
        "agents/dev.md",
        "---\ndescription: The dev agent\n---\n# dev\n",
    );
    sb.write_and_commit(
        "rules/style.md",
        "---\ndescription: House style\n---\n# style\n",
    );
    sb.write_and_commit(
        "commands/ship.md",
        "---\ndescription: Ship it\n---\n# ship\n",
    );
    sb
}

#[test]
fn blob_link_to_an_agent_file_installs_just_that_agent() {
    // spec: LNK-20 LNK-21 LNK-7
    // A blob link to `agents/dev.md` is a file link: the item is that one
    // file, kind from the containing directory, name from the file stem.
    let sb = file_item_sandbox();
    let r = sb.mind(&["learn", &sb.link("blob/main/agents/dev.md")]);
    assert!(r.success, "learn failed: {} {}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("agents/dev.md").exists(),
        "the linked agent must be installed"
    );
    assert!(
        !sb.claude_home.join("rules/style.md").exists(),
        "the repo's other items must NOT be installed"
    );
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("#agents/dev.md"),
        "the instance identity carries the file path: {}",
        sources.stdout
    );
    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("agent:dev") && !probe.stdout.contains("rule:style"),
        "the catalog is exactly the linked file: {}",
        probe.stdout
    );
}

#[test]
fn file_link_kind_comes_from_the_containing_directory() {
    // spec: LNK-21
    // rules/ -> rule and commands/ -> command, with no annotation.
    for (path, target) in [
        ("blob/main/rules/style.md", "rules/style.md"),
        ("blob/main/commands/ship.md", "commands/ship.md"),
    ] {
        let sb = file_item_sandbox();
        let r = sb.mind(&["learn", &sb.link(path)]);
        assert!(r.success, "{path}: learn failed: {} {}", r.stdout, r.stderr);
        assert!(
            sb.claude_home.join(target).exists(),
            "{path}: must install as {target}"
        );
    }
}

#[test]
fn file_link_kind_falls_back_to_frontmatter() {
    // spec: LNK-21
    // A file outside a conventional directory is classified by its own
    // frontmatter `kind:`.
    let sb = Sandbox::bare("lib");
    sb.write_and_commit(
        "vendor/style.md",
        "---\nkind: rule\ndescription: House style\n---\n# style\n",
    );
    let r = sb.mind(&["learn", &sb.link("blob/main/vendor/style.md")]);
    assert!(r.success, "learn failed: {} {}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("rules/style.md").exists(),
        "frontmatter kind decides where it links"
    );
}

#[test]
fn explicit_kind_outranks_the_containing_directory_and_is_recorded() {
    // spec: LNK-21 LNK-22 CLI-239 STO-81
    // `--kind` is step 1 of the resolution order, and it is persisted on the
    // instance so every later scan classifies the item the same way.
    let sb = file_item_sandbox();
    let r = sb.mind(&[
        "learn",
        &sb.link("blob/main/agents/dev.md"),
        "--kind",
        "rule",
    ]);
    assert!(r.success, "learn failed: {} {}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("rules/dev.md").exists()
            && !sb.claude_home.join("agents/dev.md").exists(),
        "--kind rule must win over the agents/ directory"
    );
    let json = std::fs::read_to_string(sb.mind_home.join("sources.json")).expect("sources.json");
    assert!(
        json.contains("\"item_kind\": \"rule\"") || json.contains("\"item_kind\":\"rule\""),
        "the explicit kind must be recorded on the instance: {json}"
    );
    // A later scan reads the recorded kind back.
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("rule:dev"),
        "the recorded kind is what recall reports: {}",
        recall.stdout
    );
}

#[test]
fn a_directory_resolved_kind_records_nothing() {
    // spec: LNK-22
    // Only an explicit kind is persisted; a directory-resolved one is
    // re-derived from the pinned clone on every scan.
    let sb = file_item_sandbox();
    let r = sb.mind(&["learn", &sb.link("blob/main/agents/dev.md")]);
    assert!(r.success, "learn failed: {} {}", r.stdout, r.stderr);
    let json = std::fs::read_to_string(sb.mind_home.join("sources.json")).expect("sources.json");
    assert!(
        !json.contains("item_kind"),
        "no explicit kind was given, so none is recorded: {json}"
    );
}

#[test]
fn file_link_with_no_resolvable_kind_errors_and_registers_nothing() {
    // spec: LNK-21
    let sb = Sandbox::bare("lib");
    sb.write_and_commit(
        "vendor/thing.md",
        "---\ndescription: mystery\n---\n# thing\n",
    );
    let r = sb.mind(&["learn", &sb.link("blob/main/vendor/thing.md")]);
    assert!(!r.success, "an unclassifiable file must fail: {}", r.stdout);
    assert!(
        r.stderr.contains("--kind") && r.stderr.contains("frontmatter"),
        "the error must name the ways to resolve it: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

#[test]
fn kind_agent_rule_command_are_the_only_cli_kind_flag_values() {
    // spec: CLI-239
    // Unlike a curated entry's `kind =` (a bare TOML string, DSC-100), the CLI
    // flag is a clap ValueEnum over just agent/rule/command: a file link can
    // never resolve to a directory kind (LNK-21), so `skill`/`tool` are
    // rejected before any clone, with a real "possible values" list.
    let sb = file_item_sandbox();
    let r = sb.mind(&[
        "learn",
        &sb.link("blob/main/agents/dev.md"),
        "--kind",
        "skill",
    ]);
    assert!(!r.success, "--kind skill on a file must fail: {}", r.stdout);
    assert!(
        r.stderr.contains("possible values") && r.stderr.contains("agent"),
        "the error must name the legal set: {}",
        r.stderr
    );
    assert_eq!(source_count(&sb), 0, "nothing registered on failure");
}

#[test]
fn a_kind_no_file_link_installs_on_a_curated_file_link_is_a_mismatch() {
    // spec: LNK-21 DSC-100
    // The CLI flag can no longer name such a kind (see the sibling test
    // above), but a curator's `kind =` is a bare TOML string and can still
    // declare one; the mismatch LNK-21 describes is still reachable that way.
    let lib = Sandbox::bare("lib");
    lib.write_and_commit("agents/dev.md", "---\ndescription: dev\n---\n# dev\n");
    let curator = Sandbox::bare("curator");
    let spec = curator.source.to_string_lossy().into_owned();
    for kind in ["skill", "workflow", "resource"] {
        curator.write_and_commit(
            "mind.toml",
            &format!(
                "[discover]\nsources = [{{ source = \"{}\", kind = \"{kind}\" }}]\n",
                lib.link("blob/main/agents/dev.md")
            ),
        );
        let r = curator.mind(&["meld", &spec, "--register-only"]);
        assert!(!r.success, "{kind}: {}", r.stdout);
        assert!(
            r.stderr.contains(&format!(
                "cannot be a {kind}: a link to a file installs an agent, rule, or command"
            )),
            "the error must name the mismatch: {}",
            r.stderr
        );
    }
}

#[test]
fn a_non_skill_kind_on_a_directory_link_is_a_mismatch() {
    // spec: LNK-21
    let sb = Sandbox::new();
    let r = sb.mind(&[
        "learn",
        &sb.link("tree/main/skills/review"),
        "--kind",
        "agent",
    ]);
    assert!(
        !r.success,
        "--kind agent on a directory must fail: {}",
        r.stdout
    );
    assert!(
        r.stderr.contains("cannot be an agent"),
        "the error must name the mismatch: {}",
        r.stderr
    );
}

#[test]
fn kind_flag_without_an_item_link_is_refused() {
    // spec: CLI-239
    // --kind describes an item link's file; with a plain repo spec (meld) or a
    // plain item ref (learn) it is a usage error, not a silent no-op.
    let sb = file_item_sandbox();
    let spec = sb.source.to_string_lossy().into_owned();
    let m = sb.mind(&["meld", &spec, "--kind", "agent", "--register-only"]);
    assert!(
        !m.success,
        "--kind with a repo spec must fail: {}",
        m.stdout
    );
    assert!(
        m.stderr.contains("--kind") && m.stderr.contains("item link"),
        "the error must say --kind applies to an item link: {}",
        m.stderr
    );
    let l = sb.mind(&["learn", "agent:dev", "--kind", "agent"]);
    assert!(
        !l.success,
        "--kind with an item ref must fail: {}",
        l.stdout
    );
    assert!(
        l.stderr.contains("--kind"),
        "the error must name the flag: {}",
        l.stderr
    );
}

#[test]
fn an_unknown_kind_value_is_refused() {
    // spec: CLI-239
    let sb = file_item_sandbox();
    let r = sb.mind(&[
        "learn",
        &sb.link("blob/main/agents/dev.md"),
        "--kind",
        "wizard",
    ]);
    assert!(!r.success, "an unknown kind must fail: {}", r.stdout);
    assert!(
        r.stderr.contains("possible values") && r.stderr.contains("agent"),
        "the error must name the legal set: {}",
        r.stderr
    );
}

/// The `[possible values: ...]` line out of a clap usage error. A test asserts
/// on that line rather than on the whole message because the rejected value's
/// own name appears elsewhere in the message ("invalid value 'skill'"), which
/// would defeat a negative match against the set.
fn possible_values_line(stderr: &str) -> String {
    stderr
        .lines()
        .find(|l| l.contains("possible values:"))
        .unwrap_or_else(|| panic!("clap must print the legal value set: {stderr}"))
        .to_string()
}

#[test]
fn the_link_kind_value_set_excludes_every_non_file_kind() {
    // spec: LNK-21 CLI-239
    // LNK-21 is normative that `meld`/`learn --kind` is "typed to accept only
    // `agent`, `rule`, or `command` in the first place ... so `skill`/`tool`
    // there is refused before any clone rather than reaching this mismatch".
    // `kind_agent_rule_command_are_the_only_cli_kind_flag_values` pins one
    // corner of that (`learn --kind skill`, asserted by the PRESENCE of a
    // "possible values" list); this pins the set itself, from the other side:
    // every kind that must NOT be in it (`skill`, `tool`, `workflow`), on BOTH
    // verbs that take the flag (two separate `#[arg]` sites), asserting the
    // rejected kind is absent from the advertised list rather than only that
    // some list was printed -- a variant added to `LinkKindArg` would still
    // print a list, and would still name `agent`.
    let sb = file_item_sandbox();
    let url = sb.link("blob/main/agents/dev.md");
    for verb in ["learn", "meld"] {
        for bad in ["skill", "tool", "workflow"] {
            let r = sb.mind(&[verb, &url, "--kind", bad]);
            assert!(
                !r.success,
                "`{verb} --kind {bad}` must be a usage error: {}",
                r.stdout
            );
            assert!(
                r.stderr.contains(&format!("invalid value '{bad}'")),
                "clap must reject `{bad}` by name on `{verb}`: {}",
                r.stderr
            );
            let values = possible_values_line(&r.stderr);
            assert!(
                values.contains("agent") && values.contains("rule") && values.contains("command"),
                "the file-link kinds stay in the set on `{verb}`: {values}"
            );
            assert!(
                !values.contains(bad),
                "`{bad}` must not be offered as a `{verb} --kind` value: {values}"
            );
            // "Refused before any clone": no registration and no fetch, so the
            // rejection cannot have cost a network round trip.
            assert_eq!(source_count(&sb), 0, "nothing registered on failure");
            let cloned = std::fs::read_dir(sb.mind_home.join("sources"))
                .map(|d| d.flatten().count())
                .unwrap_or(0);
            assert_eq!(cloned, 0, "`{verb} --kind {bad}` must not clone anything");
        }
    }
}
