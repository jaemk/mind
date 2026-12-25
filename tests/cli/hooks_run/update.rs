use super::*;

// ---------------------------------------------------------------------------
// --event update (HOOK-126)
// ---------------------------------------------------------------------------

/// `hooks run <source> --event update` runs the source's update hooks and
/// records each run, so a second run has nothing pending.
#[test]
fn hooks_run_source_update_event_runs_update_hooks() {
    // spec: HOOK-126 HOOK-124 CLI-195
    let sb = Sandbox::new("update-src");
    let install = sb.touch("install.sentinel");
    let update = sb.touch("update.sentinel");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            concat!(
                "[[hooks]]\n",
                "run = \"{install}\"\n",
                "\n",
                "[[hooks]]\n",
                "run = \"{update}\"\n",
                "event = \"update\"\n",
            ),
            install = install,
            update = update,
        ),
    );
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\n---\n# scanner\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(
        !sb.sentinel("update.sentinel").exists(),
        "an update hook must not run at meld (HOOK-121): {}",
        r.stdout
    );

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "update",
        "--accept-hooks=install,update,uninstall",
        "update-src",
    ]);
    assert!(r.success, "hooks run update: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("running update hook"),
        "the run must name the update event: {}",
        r.stdout
    );
    assert!(
        sb.sentinel("update.sentinel").exists(),
        "the update hook must have run: {}",
        r.stdout
    );

    // spec: HOOK-124 -- recorded at the current commit, so a second run has
    // nothing pending and stays exit 0.
    std::fs::remove_file(sb.sentinel("update.sentinel")).unwrap();
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "update",
        "--accept-hooks=install,update,uninstall",
        "update-src",
    ]);
    assert!(r.success, "second run: {}\n{}", r.stdout, r.stderr);
    assert!(
        !sb.sentinel("update.sentinel").exists(),
        "an update hook already run at this commit must not be re-offered: {}",
        r.stdout
    );

    // spec: HOOK-126 -- `--force` re-offers it regardless of the record.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "update",
        "--force",
        "--accept-hooks=install,update,uninstall",
        "update-src",
    ]);
    assert!(r.success, "forced run: {}\n{}", r.stdout, r.stderr);
    assert!(
        sb.sentinel("update.sentinel").exists(),
        "--force must re-run a recorded update hook: {}",
        r.stdout
    );
}

/// `hooks list` reports an update hook with its event and its pending status,
/// the same recorded state an install hook carries.
#[test]
fn hooks_list_shows_update_hook_with_pending_status() {
    // spec: HOOK-126 HOOK-124 CLI-196
    let sb = Sandbox::new("update-list-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "run = \"make upgrade\"\n",
            "event = \"update\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "list", "update-list-src"]);
    assert!(r.success, "hooks list: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("[update]"),
        "the update event must be listed: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("pending"),
        "an update hook carries the recorded pending status: {}",
        r.stdout
    );
}

/// `hooks run <source>#<item> --event update` runs the item's update hooks in
/// place, against its installed store copy.
#[test]
fn hooks_run_item_update_event_runs_update_hooks() {
    // spec: HOOK-126 HOOK-125 CLI-194
    let sb = Sandbox::new("item-update-src");
    sb.write_and_commit(
        "skills/scanner/SKILL.md",
        "---\ndescription: scanner\ninstall: touch install.sentinel\nupdate: touch update.sentinel\n---\n# scanner\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&[
        "learn",
        "scanner",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    let store = sb.mind_home.join("store").join("skill").join("scanner");
    assert!(
        store.join("install.sentinel").exists(),
        "a first install runs the install hook, not the update hook"
    );
    assert!(
        !store.join("update.sentinel").exists(),
        "a first install must not run the update hook"
    );

    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "update",
        "--accept-hooks=install,update,uninstall",
        "item-update-src#scanner",
    ]);
    assert!(
        r.success,
        "hooks run item update: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        store.join("update.sentinel").exists(),
        "the item's update hook must run in the store dir: {}",
        r.stdout
    );
}

/// `upgrade`'s install-hook fallback discloses the hook the SOURCE declares:
/// its author-given name and its optional flag. Both come from the declaration,
/// not from the run record (which carries neither), so a hook declared
/// `optional = true` must not be prompted as required under its raw command.
#[test]
fn upgrade_discloses_a_pending_install_hook_with_its_declared_name_and_flag() {
    // spec: HOOK-51 HOOK-52 HOOK-55
    let sb = Sandbox::new("labelled-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"Build the tooling\"\n",
            "run = \"echo setup\"\n",
            "optional = true\n",
        ),
    );

    // Non-TTY meld skips the hook (HOOK-22) and records it as never run, so it
    // is pending at the next upgrade.
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);

    // Advance so `upgrade` has something to do, then take the interactive
    // branch: the plan lists the hook (HOOK-180), `r` reviews it on its own
    // prompt (HOOK-181), and `n` declines there.
    sb.write_and_commit("README.md", "# fixture v2\n");
    assert!(sb.mind(&["sync"]).success, "sync: {}", r.stderr);
    let (r, timed_out) =
        sb.mind_env_stdin_bounded(&["upgrade", "--yes"], &[("MIND_TTY", "1")], "r\nn\n", 30);
    assert!(
        !timed_out,
        "upgrade must not hang: {}\n{}",
        r.stdout, r.stderr
    );
    let out = format!("{}{}", r.stdout, r.stderr);
    assert!(
        out.contains("[1] Build the tooling") && out.contains("Event:   install (optional)"),
        "the plan must list the hook by its declared name and flag: {out}"
    );
    assert!(
        out.contains("Build the tooling (optional)"),
        "the disclosure must carry the declared name and optional flag: {out}"
    );
    assert!(
        out.contains("Event:     install"),
        "the fallback path discloses the install event: {out}"
    );
}

/// The non-TTY skip note for a source hook goes through `render::note`, which
/// does not sanitize, so the hook LABEL and the source identity are stripped at
/// the call site. A label of cursor-control escapes could otherwise scroll away
/// or overwrite the region where the next consent disclosure is drawn.
#[test]
fn a_skipped_source_hook_note_sanitizes_the_declared_label() {
    // spec: DSC-95 HOOK-91
    let sb = Sandbox::new("hostile-label-src");
    sb.write_and_commit(
        "mind.toml",
        "[[hooks]]\nname = \"\\u001b[2Jwiped\"\nrun = \"echo hi\"\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);

    // A non-TTY `hooks run --force` reaches the HOOK-106 skip note, which is
    // where the label lands.
    let r = sb.mind(&["hooks", "run", "hostile-label-src", "--force"]);
    let out = format!("{}{}", r.stdout, r.stderr);
    assert!(
        out.contains("wiped"),
        "the note still names the hook: {out:?}"
    );
    assert!(
        !out.contains('\u{1b}'),
        "no raw escape may reach the note: {out:?}"
    );
}

/// The `running ... hook` lines and the `meld`/`unmeld` skip notes name a
/// source hook by its declared label, so each strips it.
#[test]
fn source_hook_progress_lines_sanitize_the_declared_label() {
    // spec: DSC-95 HOOK-91
    let sb = Sandbox::new("hostile-run-label");
    sb.write_and_commit(
        "mind.toml",
        "[[hooks]]\nname = \"\\u001b[2Jinstaller\"\nrun = \"true\"\n\
         [[hooks]]\nname = \"\\u001b[2Jremover\"\nrun = \"true\"\nevent = \"uninstall\"\n",
    );
    let clean = |what: &str, r: &Run, expect: &str| {
        let out = format!("{}{}", r.stdout, r.stderr);
        assert!(out.contains(expect), "{what}: expected {expect:?}: {out:?}");
        assert!(!out.contains('\u{1b}'), "{what}: raw escape: {out:?}");
    };

    // Non-TTY meld: the install hook's skip note.
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    clean("meld skip", &r, "skipped install hook 'installer'");

    // `hooks run`: the running line.
    let r = sb.mind(&[
        "hooks",
        "run",
        "hostile-run-label",
        "--force",
        "--accept-hooks=install",
    ]);
    assert!(r.success, "hooks run: {}\n{}", r.stdout, r.stderr);
    clean("hooks run", &r, "running install hook 'installer'");

    // Non-TTY unmeld: the uninstall hook's skip note.
    let r = sb.mind(&["unmeld", "hostile-run-label", "--keep-items", "--yes"]);
    assert!(r.success, "unmeld skip: {}\n{}", r.stdout, r.stderr);
    clean("unmeld skip", &r, "skipped uninstall hook 'remover'");

    // Re-meld accepting the install hook, then unmeld accepting the
    // uninstall hook: both running lines.
    let r = sb.mind(&[
        "meld",
        &sb.source_spec(),
        "--register-only",
        "--accept-hooks=install",
    ]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    clean("meld run", &r, "running install hook 'installer'");
    let r = sb.mind(&[
        "unmeld",
        "hostile-run-label",
        "--keep-items",
        "--yes",
        "--accept-hooks=uninstall",
    ]);
    assert!(r.success, "unmeld: {}\n{}", r.stdout, r.stderr);
    clean("unmeld run", &r, "running uninstall hook 'remover'");
}
