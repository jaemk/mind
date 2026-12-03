use super::*;

#[test]
fn invalid_mind_toml_errors_clearly() {
    // spec: DSC-31
    let sb = Sandbox::new();
    sb.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"spell\"\nname = \"x\"\npath = \"x\"\n",
    );
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec]);
    assert!(!r.success);
    assert!(r.stderr.contains("unknown item kind"), "{}", r.stderr);
}

#[test]
fn mind_toml_rejects_unknown_fields() {
    // spec: DSC-30
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nbogus = \"x\"\n");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec]);
    assert!(!r.success);
    assert!(r.stderr.contains("invalid mind.toml"), "{}", r.stderr);
}

#[test]
fn mind_toml_unions_items_and_discover() {
    // spec: DSC-34
    let sb = Sandbox::new();
    sb.write_and_commit(
        "packages/foo/SKILL.md",
        "---\ndescription: foo\n---\n# foo\n",
    );
    sb.write_and_commit(
        "extra/special.md",
        "---\nname: special\ndescription: x\n---\n# special\n",
    );
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"agent\"\n",
            "name = \"special\"\n",
            "path = \"extra/special.md\"\n\n",
            "[discover]\n",
            "skills = { include = [\"packages/*/SKILL.md\"] }\n",
        ),
    );
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec]).success);

    let probe = sb.mind(&["probe"]).stdout;
    assert!(probe.contains("agent:special"), "from [[items]]: {probe}");
    assert!(probe.contains("skill:foo"), "from [discover]: {probe}");
}

#[test]
fn meld_rejects_source_requiring_a_newer_mind() {
    // spec: DSC-40, DSC-116 -- no terminal to ask on and no --yes: refuse.
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nmin-mind-version = \"9.0\"\n");
    let r = sb.mind(&["meld", &sb.source_spec()]);
    assert!(!r.success, "should refuse a too-new source");
    assert!(r.stderr.contains("requires mind >= 9.0"), "{}", r.stderr);
    assert!(r.stderr.contains("mind evolve"), "{}", r.stderr);
    assert!(r.stderr.contains("--yes"), "{}", r.stderr);
    // Rejected: the source is not registered.
    assert!(
        sb.mind(&["recall", "--sources"])
            .stdout
            .contains("no sources melded")
    );

    // A satisfiable floor melds fine.
    let ok = Sandbox::new();
    ok.write_and_commit("mind.toml", "[source]\nmin-mind-version = \"0.0.1\"\n");
    let r = ok.mind(&["meld", &ok.source_spec()]);
    assert!(r.success, "{}", r.stderr);
    assert!(!r.stderr.contains("requires mind"), "{}", r.stderr);
}

#[test]
fn meld_yes_melds_a_source_requiring_a_newer_mind_with_a_warning() {
    // spec: DSC-116 -- --yes carries on past the version question, warning.
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nmin-mind-version = \"9.0\"\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stderr.contains("may not work as expected"),
        "{}",
        r.stderr
    );
    assert!(r.stderr.contains("mind evolve"), "{}", r.stderr);
    // One warning for the meld, not one per scan.
    assert_eq!(
        r.stderr.matches("requires mind >= 9.0").count(),
        1,
        "{}",
        r.stderr
    );
    assert!(sb.claude_home.join("skills/review").exists());

    // spec: DSC-40 -- later verbs scan the source with a warning, not an error.
    let probe = sb.mind(&["probe", "--no-tui"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(probe.stdout.contains("review"), "{}", probe.stdout);
    assert!(
        probe.stderr.contains("requires mind >= 9.0"),
        "{}",
        probe.stderr
    );
}

#[test]
fn meld_asks_before_melding_a_source_requiring_a_newer_mind() {
    // spec: DSC-116 -- on a terminal, warn and ask; the default is no.
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nmin-mind-version = \"9.0\"\n");
    let spec = sb.source_spec();

    let no = sb.run(&["meld", &spec], Some("\n"), &[("MIND_TTY", "1")]);
    assert!(!no.success, "a bare Enter declines");
    assert!(no.stdout.contains("anyway?"), "{}", no.stdout);
    assert!(
        no.stderr.contains("may not work as expected"),
        "{}",
        no.stderr
    );
    assert!(
        sb.mind(&["recall", "--sources"])
            .stdout
            .contains("no sources melded")
    );

    let yes = sb.run(&["meld", &spec], Some("y\n"), &[("MIND_TTY", "1")]);
    assert!(yes.success, "{}", yes.stderr);
    assert!(
        !sb.mind(&["recall", "--sources"])
            .stdout
            .contains("no sources melded")
    );
}

#[test]
fn meld_json_on_a_terminal_refuses_a_source_requiring_a_newer_mind_without_asking() {
    // spec: DSC-116 LIFE-45
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nmin-mind-version = \"9.0\"\n");
    let r = sb.run(
        &["meld", &sb.source_spec(), "--json"],
        Some("y\n"),
        &[("MIND_TTY", "1")],
    );
    assert!(!r.success, "declined, as with no terminal");
    assert!(!r.stdout.contains("anyway?"), "{}", r.stdout);
    assert!(
        sb.mind(&["recall", "--sources"])
            .stdout
            .contains("no sources melded"),
        "the reply on stdin is never read"
    );
}

#[test]
fn meld_names_the_version_gap_when_a_newer_mind_toml_does_not_parse() {
    // spec: DSC-117
    let sb = Sandbox::new();
    sb.write_and_commit(
        "mind.toml",
        "[source]\nmin-mind-version = \"9.0\"\nfuture-key = true\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(!r.success, "an unreadable mind.toml cannot be melded");
    assert!(r.stderr.contains("requires mind >= 9.0"), "{}", r.stderr);
    assert!(r.stderr.contains("future-key"), "{}", r.stderr);
    assert!(r.stderr.contains("mind evolve"), "{}", r.stderr);
}
