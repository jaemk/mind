use super::*;

// ---------------------------------------------------------------------------
// U40 / CLI-212 / CLI-213: a linked source whose working tree vanishes after
// meld must degrade the listing verbs, not take the whole command down.
// ---------------------------------------------------------------------------

#[test]
fn remeld_of_an_uninstalled_source_offers_to_install() {
    // spec: CLI-12 - re-melding is not an error; with items still uninstalled it
    // routes to the default install flow (here non-TTY, so it notes how to install).
    let sb = melded(); // non-TTY meld registers but does not install
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec]);
    assert!(r.success, "re-meld should not error: {}", r.stderr);
    assert!(
        r.stdout.contains("already melded"),
        "re-meld must report the source is already melded: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("to install"),
        "with items uninstalled, re-meld must offer to install them: {}",
        r.stdout
    );
}

#[test]
fn remeld_of_an_installed_source_shows_item_status() {
    // spec: CLI-12 - when nothing remains to install, re-melding prints each
    // item's install state and the commit it was installed from.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--yes"]).success,
        "initial meld+install"
    );
    let r = sb.mind(&["meld", &spec]);
    assert!(r.success, "re-meld should not error: {}", r.stderr);
    assert!(
        r.stdout.contains("already melded"),
        "re-meld must report the source is already melded: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("skill:review") && r.stdout.contains("installed @"),
        "re-meld of a fully installed source must show item status with commits: {}",
        r.stdout
    );
}

#[test]
fn learn_pin_on_a_plain_ref_is_ignored_with_a_note() {
    // spec: CLI-200 - `--pin` applies only to a deep-link URL; for a plain item
    // ref it is a no-op and prints a note, but the install still proceeds.
    let sb = melded();
    let r = sb.mind(&["learn", "review", "--pin"]);
    assert!(
        r.success,
        "learn --pin on a plain ref should still install: {}",
        r.stderr
    );
    assert!(
        r.stderr.contains("--pin is ignored"),
        "expected the ignored-pin note on stderr, got: {}",
        r.stderr
    );
    assert!(
        sb.claude_home.join("skills/review").exists(),
        "the skill must still be installed despite the ignored --pin"
    );
}
