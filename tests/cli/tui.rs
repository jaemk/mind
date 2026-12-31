//! The interactive TUI (spec/tui.md) on a real terminal: that it starts, acts on
//! what it shows, and leaves the terminal as it found it. What it draws and what
//! each key means are covered by the unit tests in `src/tui/`.

use super::*;
use crate::terminal::Term;

/// `mind probe <args>` on a terminal.
fn probe(sb: &Sandbox, args: &[&str]) -> Term {
    Term::start(sb, &[&["probe"], args].concat(), &[])
}

#[test]
fn probe_opens_on_a_terminal_and_gives_it_back() {
    // spec: TUI-1 TUI-10 TUI-41
    let sb = melded();
    let mut term = probe(&sb, &[]);
    term.shows(&[
        "Installed (0)",
        "Available (3)",
        "review",
        "Implements a spec",
    ]);
    assert!(term.used_alternate);
    assert!(term.changed_modes());
    term.keys("q");
    assert!(term.exit().success());
    term.assert_restored();
}

#[test]
fn an_item_is_installed_and_uninstalled_from_its_row() {
    // spec: TUI-20 TUI-24 TUI-92
    let sb = melded();
    let link = sb.claude_home.join("skills/review");
    let mut term = probe(&sb, &["--kind", "skill"]);
    term.shows(&["--kind skill", "Available (1)"]);
    term.select("review", "j");
    term.keys("i");
    term.shows(&["Confirm", "skill:review"]);
    assert!(!link.exists(), "nothing changes before the answer");
    term.keys("y");
    term.shows(&["Installed (1)", "Available (0)"]);
    assert!(link.exists());

    term.select("review", "k");
    term.keys("d");
    term.shows(&["Confirm"]);
    term.keys("y");
    term.shows(&["Installed (0)", "Available (1)"]);
    assert!(!link.exists());
    term.keys("\u{3}\u{3}");
    assert!(term.exit().success());
    term.assert_restored();
}

#[test]
fn what_stops_the_first_load_is_printed_on_the_normal_screen() {
    // spec: TUI-95 TUI-96
    let sb = melded();
    let mut term = probe(&sb, &["--source", "["]);
    assert!(!term.exit().success());
    assert!(!term.used_alternate);
    assert!(term.text().contains("error: "), "{}", term.text());

    write(&sb.mind_home.join("sources.json"), "{");
    let mut term = probe(&sb, &[]);
    assert!(!term.exit().success());
    assert!(!term.used_alternate);
    assert!(term.text().contains("sources.json"), "{}", term.text());
    term.assert_restored();
}

#[test]
fn an_action_gives_up_on_a_lock_that_stays_busy() {
    // spec: TUI-95 TUI-24
    let sb = melded();
    let mut term = probe(&sb, &["--kind", "skill"]);
    term.select("review", "j");
    let file = std::fs::File::open(sb.mind_home.join(".lock")).unwrap();
    let mut lock = fd_lock::RwLock::new(file);
    let held = lock.write().unwrap();
    term.keys("i");
    term.shows(&["another mind command is running"]);
    drop(held);
    // The keys work again, and so does the same action.
    term.keys("i");
    term.shows(&["Confirm", "skill:review"]);
    term.keys("nq");
    assert!(term.exit().success());
    term.assert_restored();
}

/// A source with one tool and an items hook that appends to `ran.log`.
fn source_with_items_hook() -> Sandbox {
    let sb = Sandbox::bare("agents");
    write(
        &sb.source.join("tools/kit/TOOL.md"),
        "---\ndescription: a tool\n---\n",
    );
    let log = sb.base.join("ran.log");
    let hook = format!(
        "[[hooks]]\nname = \"index\"\nrun = \"echo index >> '{}'\"\nevent = \"items\"\n",
        log.display()
    );
    sb.write_and_commit("mind.toml", &hook);
    sb
}

#[test]
fn a_meld_line_takes_the_flags_of_meld() {
    // spec: TUI-30 TUI-44 TUI-77 HOOK-191 - `--accept-hooks` covers the items
    // hook that runs when the meld is done.
    let sb = source_with_items_hook();
    let mut term = probe(&sb, &[]);
    term.shows(&["no sources melded"]);
    term.keys("m");
    term.shows(&["--pin"]);
    term.keys(&format!("{} --accept-hooks\r", sb.source_spec()));
    // The install offer, on the normal screen.
    term.shows(&["kit", "[Y/n]"]);
    term.keys("y\n");
    term.shows(&["press Enter to return"]);
    let log = std::fs::read_to_string(sb.base.join("ran.log"));
    assert_eq!(log.unwrap_or_default(), "index\n", "{}", term.text());
    term.keys("\n");
    term.shows(&["Installed (1)", "kit"]);
    term.keys("q");
    assert!(term.exit().success());
    term.assert_restored();
}

#[test]
fn a_meld_line_cannot_accept_hooks_against_the_policy() {
    // spec: TUI-77 POL-79
    let sb = source_with_items_hook();
    let policy = write_policy(&sb, "[hooks]\nallow-accept-hooks = false\n");
    let mut term = Term::start(&sb, &["probe"], &[("MIND_POLICY_FILE", &policy)]);
    term.shows(&["no sources melded"]);
    term.keys("m");
    term.keys(&format!("{} --accept-hooks\r", sb.source_spec()));
    term.shows(&["press Enter to return"]);
    term.keys("\n");
    term.shows(&["--accept-hooks is turned off by the managed policy"]);
    assert_eq!(source_count(&sb), 0);
    term.keys("q");
    assert!(term.exit().success());
    term.assert_restored();
}
