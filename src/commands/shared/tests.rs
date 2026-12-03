#![cfg(test)]

use super::*;
use crate::commands::test_support::*;
use crate::discovery::catalog;
use crate::error::MindError;

// CLI-153: the mutating-verb JSON result has the stable
// action/target/outcome shape; optional fields appear only when populated.
#[test]
fn mutation_result_minimal_shape() {
    let r = MutationResult::new("forget", "skill:review", "removed");
    let v: serde_json::Value = serde_json::to_value(&r).unwrap();
    assert_eq!(v["action"], "forget");
    assert_eq!(v["target"], "skill:review");
    assert_eq!(v["outcome"], "removed");
    // Unpopulated optional fields are omitted entirely.
    assert!(v.get("count").is_none(), "count must be omitted: {v}");
    assert!(v.get("installed").is_none(), "installed omitted: {v}");
    assert!(v.get("removed").is_none(), "removed omitted: {v}");
}

#[test]
fn mutation_result_populated_optional_fields() {
    let mut r = MutationResult::new("learn", "skill:review", "installed");
    r.installed = vec!["agent:reviewer".to_string(), "skill:review".to_string()];
    r.count = Some(2);
    let v: serde_json::Value = serde_json::to_value(&r).unwrap();
    assert_eq!(v["action"], "learn");
    assert_eq!(v["outcome"], "installed");
    assert_eq!(v["count"], 2);
    assert_eq!(
        v["installed"],
        serde_json::json!(["agent:reviewer", "skill:review"])
    );
    // `removed` is still empty, so it is omitted.
    assert!(v.get("removed").is_none(), "empty removed omitted: {v}");
}

/// expand_tilde expands a leading `~` to the home directory.
// spec: ABS-2 ABS-3
#[test]
fn expand_tilde_handles_home_prefix() {
    let home = dirs::home_dir().expect("home dir");
    // Bare `~` expands to home.
    let expanded = expand_tilde("~");
    assert_eq!(expanded, home, "bare ~ must expand to home directory");
    // `~/foo` expands to home/foo.
    let expanded2 = expand_tilde("~/foo");
    assert_eq!(
        expanded2,
        home.join("foo"),
        "~/foo must expand to <home>/foo"
    );
    // An absolute path passes through unchanged.
    let abs = expand_tilde("/tmp/mydir");
    assert_eq!(
        abs,
        PathBuf::from("/tmp/mydir"),
        "absolute path must be unchanged"
    );
    // A relative path (no tilde) passes through unchanged.
    let rel = expand_tilde("relpath/dir");
    assert_eq!(
        rel,
        PathBuf::from("relpath/dir"),
        "relative path must be unchanged"
    );
}

/// `scan_one` is the non-degrading counterpart of
/// `catalog::scan(paths, &single(src))`, and the difference between the two
/// is the whole point of every site that moved onto it. The DSC-80 curator
/// guard in `meld_recursive` is the one such site that cannot be driven into
/// this state from the CLI hermetically (it scans the primary source it just
/// registered, whose directory was verified moments earlier), so the contract
/// it now rests on is pinned here directly: for the SAME gone source, the
/// registry walk yields an empty catalog and the single-source scan errors.
/// Were the guard still on the degrading scan, a `LinkedSourceGone` primary
/// would scan as empty and be reported as `CuratorAllNestedFailed` -- a real
/// condition, but not this one.
#[test]
fn scan_one_hard_fails_where_the_registry_walk_degrades() {
    // spec: CLI-212 CLI-213
    let (paths, base) = ns_paths();
    let gone = base.join("never-created");
    let src = crate::source::parse_spec(&gone.to_string_lossy()).expect("parse local spec");
    assert!(
        src.is_linked(),
        "sanity: a local unpinned source is linked (CLI-27), which is what \
             LinkedSourceGone applies to"
    );

    let degraded =
        catalog::scan(&paths, &single(&src)).expect("the registry walk degrades, CLI-213");
    assert!(
        degraded.is_empty(),
        "the degraded result is indistinguishable from a healthy source with \
             no items, which is exactly why a single-source caller cannot use it"
    );

    let err = scan_one(&paths, &src).expect_err("a single-source scan must not degrade");
    assert!(
        matches!(err, MindError::LinkedSourceGone { .. }),
        "the vanished working tree must surface as LinkedSourceGone (with its \
             `mind unmeld` remedy), got: {err:?}"
    );
    let _ = std::fs::remove_dir_all(&base);
}

// ---- DSC-93: the absolute entry wins ----

/// The DSC-93 predicate, at its four boundaries. It is structural (a
/// non-existent path inside mind's managed sources tree) rather than
/// name-based, so it must not fire for a remote entry, for a mistyped
/// relative path in a LINKED curator (which resolves into the user's own
/// tree and still fails as DSC-79/DSC-80 describe), or for a path that
/// actually exists (a sibling clone the same walk already created, which the
/// DSC-70 already-registered guard handles).
#[test]
fn dsc93_skips_only_a_missing_path_inside_the_managed_sources_tree() {
    // spec: DSC-93
    let (paths, base) = ns_paths();

    // (1) A remote entry: never a local path, never skipped.
    assert_eq!(
        unresolvable_managed_local_entry(&paths, "github:acme/nested"),
        None,
        "a remote entry must never be skipped"
    );

    // (2) A local path outside the sources tree that does not exist: a
    // curator typo in the user's own working tree, which keeps failing.
    let typo = base.join("curator-worktree").join("nested-lib");
    assert_eq!(
        unresolvable_managed_local_entry(&paths, &typo.to_string_lossy()),
        None,
        "a missing path outside the sources tree is a real error, not a skip"
    );

    // (3) A path inside the sources tree that does not exist: the misresolved
    // relative reference of a cloned curator.
    let phantom = paths.sources_dir().join("local/owner/nested-lib");
    assert_eq!(
        unresolvable_managed_local_entry(&paths, &phantom.to_string_lossy()),
        Some(phantom.clone()),
        "a missing sibling inside mind's own sources tree is the DSC-93 case"
    );

    // (4) The same path, once something IS cloned there: attempted as usual,
    // so DSC-70's already-registered guard stays in charge of it.
    std::fs::create_dir_all(&phantom).expect("create the sibling clone dir");
    assert_eq!(
        unresolvable_managed_local_entry(&paths, &phantom.to_string_lossy()),
        None,
        "an entry that resolves to a directory that exists must be attempted"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// The DSC-93 predicate reaches the sources tree through
/// `parse_spec_quiet`, which has more local-path branches than the plain
/// absolute path the test above uses. Each of them can appear verbatim in a
/// curator's `[discover].sources`, so each must classify the same way; a
/// branch the predicate silently misses is a curator entry that goes back
/// to being attempted, failing to clone, and (DSC-80) aborting a whole
/// `dump` reproduction.
#[test]
fn dsc93_classifies_every_local_spec_form_the_parser_accepts() {
    // spec: DSC-93 CLI-216
    let (paths, base) = ns_paths();
    let phantom = paths.sources_dir().join("local/owner/nested-lib");

    // The `file://` spelling of the same missing path. `parse_spec` treats
    // it as the identical local repo, so the predicate must too.
    let file_url = format!("file://{}", phantom.display());
    assert_eq!(
        unresolvable_managed_local_entry(&paths, &file_url),
        Some(phantom.clone()),
        "the file:// spelling of a missing sources-tree path is the same case \
             as the bare path"
    );

    // A local ITEM LINK (LNK-1) inside the sources tree: the predicate must
    // classify by the REPO part (what would be cloned), not by the deep
    // path, which never exists as a directory in its own right.
    let link = format!("file://{}/tree/main/skills/greet", phantom.display());
    assert_eq!(
        unresolvable_managed_local_entry(&paths, &link),
        Some(phantom.clone()),
        "a local item-link entry must be classified by its repo part"
    );

    // A relative spec is resolved against the CWD, never against the
    // sources tree, so it can never be the DSC-93 case. (DSC-92 has already
    // rewritten a curator's relative entry to an absolute path by the time
    // the predicate sees it; this pins that a leftover relative string does
    // not accidentally match.)
    assert_eq!(
        unresolvable_managed_local_entry(&paths, "../nested-lib"),
        None,
        "a relative entry resolves against the cwd, never into the sources tree"
    );

    // A sibling whose name merely SHARES A PREFIX with the sources dir is
    // outside it: `starts_with` is component-wise, and this pins that.
    let neighbour = format!("{}-elsewhere/owner/nested", paths.sources_dir().display());
    assert_eq!(
        unresolvable_managed_local_entry(&paths, &neighbour),
        None,
        "a path whose string merely shares a prefix with the sources dir is \
             not inside it"
    );

    // Something exists at the path, but as a FILE. `exists()` is true, so
    // the entry is attempted and fails as an ordinary nested clone failure
    // rather than being skipped. Documented, not incidental: mind never
    // writes a file there, so this cannot arise from mind's own bookkeeping.
    std::fs::create_dir_all(phantom.parent().expect("parent")).expect("mkdir");
    std::fs::write(&phantom, b"not a clone").expect("write file at the clone path");
    assert_eq!(
        unresolvable_managed_local_entry(&paths, &phantom.to_string_lossy()),
        None,
        "a path occupied by a FILE exists, so it is attempted (and fails as a \
             clone error) rather than skipped"
    );

    let _ = std::fs::remove_dir_all(&base);
}

// ---- NS-44: collision prompt parsing (parse_collision_answer) ----

#[test]
fn multi_source_upgrade_note_none_for_empty_scope() {
    // spec: CLI-233 -- an unscoped `--upgrade` pass (bare `mind upgrade`,
    // or `sync --upgrade` with no `[source]` filter) must not grow the
    // prompt: `scope_names` is empty in that case.
    assert!(multi_source_upgrade_note(&[], &[]).is_none());
}

#[test]
fn multi_source_upgrade_note_none_for_single_match() {
    // spec: CLI-233 -- a filter that resolved to exactly one source reads
    // like naming that source already; the prompt must not grow.
    let names = vec!["github.com/acme/skills".to_string()];
    assert!(
        multi_source_upgrade_note(&names, &["skills"]).is_none(),
        "a single-match filter must not grow the confirmation"
    );
}

#[test]
fn multi_source_upgrade_note_names_every_match_for_multi_match() {
    // spec: CLI-233 -- the defect this covers: `mind sync skills
    // --upgrade` can match several sources while reading as if it named
    // one. When the filter matches more than one source, the note must
    // name every one of them so the blast radius (each matched source's
    // items upgraded, and its install hook possibly re-run) is visible
    // before consent.
    let names = vec![
        "github.com/acme/skills".to_string(),
        "github.com/other/skills".to_string(),
    ];
    let note = multi_source_upgrade_note(&names, &["skills"])
        .expect("a multi-match filter must produce a naming note");
    assert!(
        note.contains("github.com/acme/skills"),
        "note must name the first matched source: {note}"
    );
    assert!(
        note.contains("github.com/other/skills"),
        "note must name the second matched source: {note}"
    );
    assert!(
        note.contains('2'),
        "note must state the match count: {note}"
    );
}

#[test]
fn multi_source_upgrade_note_echoes_the_filter_string() {
    // spec: CLI-235 -- M19: the note must echo the filter TEXT that did
    // the matching, not just the count/names of what it matched.
    let names = vec![
        "github.com/acme/skills".to_string(),
        "github.com/other/skills".to_string(),
    ];
    let note = multi_source_upgrade_note(&names, &["skills"]).expect("multi-match note");
    assert!(
        note.contains("skills"),
        "note must echo the filter string: {note}"
    );
}

#[test]
fn multi_source_upgrade_note_quotes_both_filters_when_combined() {
    // spec: CLI-244 -- `upgrade <item> --source <filter>`'s scope is the
    // intersection of both, so the note quotes both, not the item alone.
    let names = vec![
        "github.com/acme/skills".to_string(),
        "github.com/other/skills".to_string(),
    ];
    let note =
        multi_source_upgrade_note(&names, &["skills#*", "*/skills"]).expect("multi-match note");
    assert!(
        note.contains("\"skills#*\"") && note.contains("\"*/skills\""),
        "note must quote both filters: {note}"
    );
}

#[test]
fn multi_source_upgrade_note_names_a_narrowing_remedy() {
    // spec: CLI-235 -- M19: the note must end with a real next step (a
    // longer suffix, or the full `host/owner/repo` identity), matching
    // every other confirmation in this module.
    let names = vec![
        "github.com/acme/skills".to_string(),
        "github.com/other/skills".to_string(),
    ];
    let note = multi_source_upgrade_note(&names, &["skills"]).expect("multi-match note");
    assert!(
        note.contains("Narrow with a longer suffix, or the full host/owner/repo identity"),
        "note must state a narrowing remedy: {note}"
    );
}

#[test]
fn multi_source_upgrade_note_omits_filter_clause_when_no_filter_text() {
    // spec: CLI-234 -- the TUI's key-scoped apply has no textual filter
    // to echo (`filter_desc = None`); the note must still fire (the union
    // scope can still span more than one source) without claiming to
    // quote a filter that was never given.
    let names = vec![
        "github.com/acme/skills".to_string(),
        "github.com/other/skills".to_string(),
    ];
    let note = multi_source_upgrade_note(&names, &[]).expect("multi-match note");
    assert!(
        !note.contains('"'),
        "must not fabricate a quoted filter string: {note}"
    );
}

#[test]
fn multi_source_upgrade_note_strips_ansi_from_source_names() {
    // spec: CLI-233 DSC-95 -- a source name is source-controlled (an
    // `[source].description`-adjacent identity string can be influenced by
    // the melded repo); sanitize each name before composing the note,
    // mirroring every other DSC-95 print site in this module.
    let names = vec![
        "\x1b[2Jevil".to_string(),
        "github.com/other/skills".to_string(),
    ];
    let note = multi_source_upgrade_note(&names, &[]).expect("multi-match note");
    assert!(
        !note.contains('\x1b'),
        "ANSI escape byte must be stripped: {note:?}"
    );
    assert!(note.contains("evil"), "printable text must survive: {note}");
}

#[test]
fn json_confirmation_action_embeds_multi_source_note() {
    // spec: CLI-233 -- under `--json`, `sync <filter> --upgrade`'s
    // `ConfirmationRequired` (LIFE-45: --json never prompts) still names
    // the matched sources in its `action` text, so a machine caller sees
    // the same blast-radius disclosure a human would at the text prompt,
    // rather than a generic message that reads as a single-source
    // upgrade regardless of how many sources the filter actually matched.
    let names = vec![
        "github.com/acme/skills".to_string(),
        "github.com/other/skills".to_string(),
    ];
    let note = multi_source_upgrade_note(&names, &["skills"]).expect("multi-match note");
    let action = json_confirmation_action(format!("applying pending upgrades ({note})"), true);
    assert!(
        action.contains("github.com/acme/skills"),
        "action: {action}"
    );
    assert!(
        action.contains("github.com/other/skills"),
        "action: {action}"
    );
    assert!(
        action.contains("--json is always non-interactive"),
        "action must still carry the LIFE-45 --json remedy text: {action}"
    );
}

#[test]
fn json_confirmation_action_unchanged_for_single_source() {
    // spec: CLI-233 -- a single-match filter (or no filter) must not
    // widen the --json refusal's action text either.
    let action = json_confirmation_action("applying pending upgrades", true);
    assert_eq!(
        action,
        "applying pending upgrades (--json is always non-interactive; --yes is the only way to proceed)"
    );
}
