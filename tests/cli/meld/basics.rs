use super::*;

#[test]
fn meld_registers_source_and_lists_items() {
    // spec: CLI-10, CLI-72
    let sb = melded();
    let r = sb.mind(&["recall", "--sources"]);
    assert!(r.success);
    assert!(r.stdout.contains("agents"), "sources: {}", r.stdout);
}

#[test]
fn meld_without_git_on_path_names_the_missing_executable() {
    let sb = Sandbox::new();
    let empty = sb.mind_home.join("empty-bin");
    std::fs::create_dir_all(&empty).unwrap();
    // A bare path is read in place; a pin has to ask git.
    let r = sb.mind_env(
        &[
            "meld",
            &sb.source_spec(),
            "--pin",
            "tag=v1",
            "--register-only",
        ],
        &[("PATH", empty.to_str().unwrap())],
    );
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr
            .contains("git executable not found on PATH; install git to meld and sync sources"),
        "stderr: {}",
        r.stderr
    );
}

#[cfg(unix)]
#[test]
fn meld_with_an_unrunnable_git_reports_the_spawn_error_not_a_missing_one() {
    let sb = Sandbox::new();
    let bin = sb.mind_home.join("bad-bin");
    std::fs::create_dir_all(&bin).unwrap();
    // A `git` that exists but is not executable fails to spawn with
    // "permission denied", which is not "git is not installed".
    std::fs::write(bin.join("git"), "#!/bin/sh\n").unwrap();
    let r = sb.mind_env(
        &[
            "meld",
            &sb.source_spec(),
            "--pin",
            "tag=v1",
            "--register-only",
        ],
        &[("PATH", bin.to_str().unwrap())],
    );
    assert!(!r.success, "{}", r.stdout);
    assert!(
        !r.stderr.contains("not found on PATH"),
        "stderr: {}",
        r.stderr
    );
    assert!(
        r.stderr.to_lowercase().contains("permission denied"),
        "stderr: {}",
        r.stderr
    );
}

#[test]
fn meld_with_zero_discovered_items_reports_guidance() {
    // spec: CLI-205 - B7: a top-level meld of a repo with no items discoverable
    // by convention scanning must say so explicitly, naming the convention
    // paths and the escapes, with a non-success glyph, rather than reading
    // identically to a legitimate empty source (`melded X (0 item(s))`).
    let sb = Sandbox::bare("zero-item-repo");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "a zero-item meld is not a hard error: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("(0 item(s))"),
        "must still report the 0 item(s) count: {}",
        r.stdout
    );
    // ASCII fallback in this non-TTY harness (CLI-151): `!` is the warning
    // glyph, `+` is the success glyph (CLI-152). The zero-item line must use
    // the warning glyph, not the success one.
    assert!(
        r.stdout.contains("! melded"),
        "a zero-item meld must use the warning glyph, not the success one: {}",
        r.stdout
    );
    for hint in [
        "skills/<name>/SKILL.md",
        "agents/<name>.md",
        "rules/<name>.md",
        "tools/<name>/",
        "--root",
        "--add-root",
        "--flat-skills",
    ] {
        assert!(
            r.stdout.contains(hint),
            "guidance must mention `{hint}`: {}",
            r.stdout
        );
    }
}

#[test]
fn meld_with_add_root_discovering_items_suppresses_zero_item_note() {
    // spec: CLI-205 - the guidance from the previous test is exactly the fix
    // for the repro in the finding: the escape it names (`--add-root`) turns
    // the same zero-item repo into a normal, successful meld.
    let sb = Sandbox::bare("addroot-fixes-zero");
    sb.write_and_commit(
        ".claude/skills/foo/SKILL.md",
        "---\nname: foo\ndescription: foo\n---\n# foo\n",
    );
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--add-root", ".claude", "--register-only"]);
    assert!(
        r.success,
        "meld --add-root failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("(1 item(s))") && r.stdout.contains("+ melded"),
        "with --add-root discovering the item, the note must not fire: {}",
        r.stdout
    );
}

#[test]
fn remeld_notes_the_discovery_flags_it_ignored() {
    // spec: CLI-206 - a re-meld never re-clones or re-registers, so the
    // discovery flags cannot take effect. Silently dropping them is the worse
    // failure: the flag help reads as though they are settable later, so a
    // user changing them on an existing source otherwise gets no command that
    // works and no error saying so. `--pin` is deliberately excluded here: a
    // re-meld DOES honor it (CLI-209, see the `remeld_pin_*` tests below), so
    // it must not appear in this ignored-flags note.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let first = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(first.success, "first meld failed: {}", first.stderr);

    let again = sb.mind(&[
        "meld",
        &spec,
        "--register-only",
        "--add-root",
        ".claude",
        "--flat-skills",
    ]);
    assert!(
        again.success,
        "a re-meld is not an error: {} {}",
        again.stdout, again.stderr
    );
    assert!(
        again.stdout.contains("--add-root") && again.stdout.contains("--flat-skills"),
        "the note must name each ignored flag: {}",
        again.stdout
    );
    assert!(
        again.stdout.contains("ignored") && again.stdout.contains("unmeld"),
        "the note must say they were ignored and what to do instead: {}",
        again.stdout
    );
    assert!(
        !again.stdout.contains("--pin"),
        "the ignored-flags note must not name --pin now that a re-meld honors it (CLI-209): {}",
        again.stdout
    );

    // A re-meld carrying none of those flags stays quiet.
    let quiet = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(
        !quiet.stdout.contains("ignored"),
        "a re-meld with no discovery flags must print no note: {}",
        quiet.stdout
    );
}

#[test]
fn meld_yes_installs_all_source_items() {
    // spec: CLI-23 - `meld --yes` registers the source and installs all of its
    // items without prompting (so it works in this non-TTY harness too).
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--yes"]);
    assert!(r.success, "meld --yes failed: {} {}", r.stdout, r.stderr);
    let recall = sb.mind(&["recall"]);
    for item in ["review", "dev", "style"] {
        assert!(
            recall.stdout.contains(item),
            "{item} should be installed after `meld --yes`: {}",
            recall.stdout
        );
    }
}

#[test]
fn meld_link_only_registers_without_installing() {
    // spec: CLI-23 - `--register-only` stops at registering the source; nothing is
    // installed and there is no install prompt.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
    assert!(
        sb.mind(&["recall", "--sources"]).stdout.contains("agents"),
        "the source must be registered"
    );
    assert!(
        !sb.mind(&["recall"]).stdout.contains("installed @"),
        "--register-only must not install any items"
    );
}

#[test]
fn meld_with_nobody_to_ask_is_refused() {
    // spec: CLI-306 CLI-23 - a new source off a TTY without `--yes` or
    // `--register-only` is an error that names both, and registers nothing.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    for extra in [&[][..], &["--learn", "review"], &["--recursive"]] {
        let mut args = vec!["meld", spec.as_str()];
        args.extend_from_slice(extra);
        let r = sb.mind(&args);
        assert!(!r.success, "{extra:?}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stderr.contains("was not melded")
                && r.stderr.contains("--yes")
                && r.stderr.contains("--register-only"),
            "{extra:?}: {}",
            r.stderr
        );
        assert!(
            sb.mind(&["recall", "--sources"])
                .stdout
                .contains("no sources melded"),
            "{extra:?} must register nothing"
        );
    }
}

#[test]
fn meld_with_nobody_to_ask_is_refused_before_the_clone() {
    // spec: CLI-306 - a source that cannot be cloned is refused for the missing
    // answer, not for the clone. `--json` never asks, a TTY included.
    let sb = Sandbox::new();
    let spec = "https://mind.invalid/owner/repo";
    let r = sb.mind(&["meld", spec]);
    assert!(!r.success);
    assert!(
        r.stderr
            .contains("mind.invalid/owner/repo was not melded: installing its items needs"),
        "{}",
        r.stderr
    );
    let r = sb.mind_tty(&["--json", "meld", spec], "y\n");
    assert!(!r.success);
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).expect("one JSON document");
    assert_eq!(doc["error"]["kind"], "confirmation-required", "{doc:#}");
}

#[test]
fn remeld_with_nobody_to_ask_fails_only_while_items_are_missing() {
    // spec: CLI-306 CLI-12 - the source is already registered, so the refusal
    // is about its missing items; with none missing the re-meld succeeds.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
    let r = sb.mind(&["meld", &spec]);
    assert!(!r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("has 3 item(s) to install") && r.stderr.contains("--yes"),
        "{}",
        r.stderr
    );
    assert!(!sb.mind(&["recall"]).stdout.contains("installed @"));

    assert!(sb.mind(&["meld", &spec, "--yes"]).success);
    let r = sb.mind(&["meld", &spec]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("already melded"), "{}", r.stdout);
}

#[test]
fn meld_uses_declared_prefix_when_installing() {
    // spec: CLI-24 - a non-interactive meld accepts a source's declared
    // `[source].namespace`; installed items are namespaced `<prefix>:<name>`.
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nnamespace = \"jk\"\n");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--yes"]).success,
        "meld of a prefixed source should succeed"
    );
    let recall = sb.mind(&["recall"]).stdout;
    assert!(
        recall.contains("jk:review"),
        "items must carry the declared prefix: {recall}"
    );
}

#[test]
fn meld_namespace_empty_overrides_a_declared_prefix() {
    // spec: CLI-159 CLI-24 - `--namespace ''` is the explicit "no prefix"
    // override and suppresses a declared `[source].namespace`.
    let sb = Sandbox::new();
    sb.write_and_commit("mind.toml", "[source]\nnamespace = \"jk\"\n");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--namespace", "", "--yes"])
            .success,
        "meld --namespace '' should succeed"
    );
    let recall = sb.mind(&["recall"]).stdout;
    assert!(recall.contains("review"), "items must install: {recall}");
    assert!(
        !recall.contains("jk:"),
        "the declared prefix must be overridden to none: {recall}"
    );
}

#[test]
fn meld_with_no_arg_melds_the_current_directory() {
    // spec: CLI-25 - `mind meld` with no repo argument melds the directory it is
    // run in. `--register-only` keeps the test to just the registration.
    let sb = Sandbox::new();
    let r = sb.mind_cwd(&["meld", "--register-only"], &sb.source);
    assert!(
        r.success,
        "no-arg meld of the cwd failed: {} {}",
        r.stdout, r.stderr
    );
    let sources = sb.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("agents"),
        "the current directory must be registered as a source: {sources}"
    );
}

#[test]
fn local_source_is_read_from_its_working_tree() {
    // spec: CLI-27 - a linked local source is read from its working tree, so an
    // untracked mind.toml is seen; it is never cloned, and unmeld never deletes it.
    let sb = Sandbox::bare("worktree-src");
    // Commit an item, then add an UNTRACKED mind.toml (in no commit).
    sb.write_and_commit("skills/a/SKILL.md", "---\ndescription: a\n---\n# a\n");
    write(
        &sb.source.join("mind.toml"),
        "[source]\ndescription = \"live working tree\"\n",
    );
    let spec = sb.source_spec();

    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
    // No clone is made under the sources tree; the working tree is the source.
    assert!(
        !clone_dir_of(&sb, "worktree-src").exists(),
        "a linked local source must not be cloned"
    );
    // The untracked mind.toml is read live from the working tree.
    let sources = sb.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("live working tree"),
        "the untracked mind.toml must be read from the working tree: {sources}"
    );

    // unmeld leaves the working tree intact.
    assert!(
        sb.mind(&["unmeld", "worktree-src", "--keep-items", "--yes"])
            .success
    );
    assert!(
        sb.source.join("skills/a/SKILL.md").exists(),
        "unmeld must not delete the linked working tree"
    );
}
