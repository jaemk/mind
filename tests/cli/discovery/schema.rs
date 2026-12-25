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
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(!r.success);
    assert!(r.stderr.contains("unknown item kind"), "{}", r.stderr);
}

#[test]
fn mind_toml_rejects_unknown_fields() {
    // spec: DSC-30
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nbogus = \"x\"\n");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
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
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let probe = sb.mind(&["probe"]).stdout;
    assert!(probe.contains("agent:special"), "from [[items]]: {probe}");
    assert!(probe.contains("skill:foo"), "from [discover]: {probe}");
}

#[test]
fn meld_rejects_source_requiring_a_newer_mind() {
    // spec: DSC-40, DSC-116 -- no terminal to ask on and no --yes: refuse.
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nmin-mind-version = \"9.0\"\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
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
    let r = ok.mind(&["meld", &ok.source_spec(), "--register-only"]);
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

#[test]
fn meld_refuses_a_removed_key_naming_its_replacement() {
    // spec: DSC-127
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nprefix = \"jk\"\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    for needle in ["`[source] prefix`", "rename it to `namespace`"] {
        assert!(r.stderr.contains(needle), "{needle}: {}", r.stderr);
    }
    assert!(
        !r.stderr.contains("mind unmeld"),
        "nothing is melded yet: {}",
        r.stderr
    );

    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(
        !r.success,
        "review reports it as a hard finding: {}",
        r.stdout
    );
    assert!(
        format!("{}{}", r.stdout, r.stderr).contains("rename it to `namespace`"),
        "{} {}",
        r.stdout,
        r.stderr
    );
}

#[test]
fn a_melded_source_that_sets_a_removed_key_names_the_source_and_remedies() {
    // spec: DSC-127 CLI-181 CLI-283 CLI-284
    // The clone predates the binary that dropped the key: `sync` brings it in
    // here, an update of `mind` does it in the field.
    let sb = Sandbox::new();
    let meld = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(meld.success, "{} {}", meld.stdout, meld.stderr);
    sb.write_and_commit("mind.toml", "[source]\ninstall = \"make\"\n");
    let _ = sb.mind(&["sync"]);

    let r = sb.mind(&["recall"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    for needle in [
        "warning: could not scan source '",
        "`[source] install`",
        "`[[hooks]]`",
        "mind sync ",
        "mind unmeld ",
    ] {
        assert!(r.stderr.contains(needle), "{needle}: {}", r.stderr);
    }
    let r = sb.mind(&["--json", "recall"]);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("one JSON document");
    assert_eq!(
        doc["items"][0]["error"]["kind"], "mind-toml-removed-key",
        "{doc}"
    );

    // Once the author fixes it, `sync` recovers the source.
    sb.write_and_commit("mind.toml", "[source]\ndescription = \"fixed\"\n");
    let r = sb.mind(&["sync"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&["recall"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(!r.stderr.contains("could not scan"), "{}", r.stderr);

    // Until then, `unmeld` drops it.
    sb.write_and_commit("mind.toml", "[source]\ninstall = \"make\"\n");
    let _ = sb.mind(&["sync"]);
    let r = sb.mind(&["recall"]);
    assert!(r.stderr.contains("could not scan"), "{}", r.stderr);
    let r = sb.mind(&["unmeld", "agents", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&["recall"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
}
