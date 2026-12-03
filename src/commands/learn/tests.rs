#![cfg(test)]

use super::*;
use crate::commands::test_support::*;
use crate::error::MindError;

/// The `<source>#<key>` spelling mind prints for the user to paste survives
/// the round trip back through `learn`'s own ref grammar.
// spec: CLI-236 DSC-95
#[test]
fn learn_target_display_escapes_a_key_the_user_would_paste_back() {
    let items = vec![
        catalog_skill("pdf[x]", "s", None),
        catalog_skill("pdfx", "s", None),
    ];
    let target = target("s", "skill:pdf[x]");
    let printed = target.display();
    // mind never re-parses this, but the user pastes it into `mind learn`,
    // which DOES read the name half as a glob. Unescaped it would select
    // the wrong item, exactly as the `--learn` pattern would.
    let parsed = crate::resolve::parse_item_ref(&printed).expect("a valid ref");
    let selected = crate::resolve::select(&items, &parsed);
    assert_eq!(
        selected
            .iter()
            .map(|it| it.name.as_str())
            .collect::<Vec<_>>(),
        vec!["pdf[x]"],
        "the printed ref must select the item it names: {printed}"
    );
    // And the unescaped spelling really would have selected the other one.
    let raw = format!("{}#{}", target.source, target.key);
    let raw_parsed = crate::resolve::parse_item_ref(&raw).expect("a valid ref");
    assert_eq!(
        crate::resolve::select(&items, &raw_parsed)
            .iter()
            .map(|it| it.name.as_str())
            .collect::<Vec<_>>(),
        vec!["pdfx"],
        "the unescaped spelling selects the wrong item, which is why it is escaped"
    );
}

/// A `--learn` pattern matches the bare name as well as the effective one,
/// is scoped to the melded source, and yields exact kind-qualified
/// identities.
// spec: CLI-236
#[test]
fn learn_pattern_matches_bare_and_effective_names_within_the_source() {
    let items = vec![
        catalog_skill("review", "github.com/o/r", Some("jk")),
        catalog_skill("extra", "github.com/o/r", Some("jk")),
        catalog_skill("review", "github.com/other/r", None),
    ];
    // The bare name resolves even though the item installs as `jk:review`,
    // which is what a first-time melder can actually type.
    assert_eq!(
        learn_pattern_targets(&items, "github.com/o/r", "review").unwrap(),
        vec![target("github.com/o/r", "skill:jk:review")]
    );
    // So does the effective name.
    assert_eq!(
        learn_pattern_targets(&items, "github.com/o/r", "jk:review").unwrap(),
        vec![target("github.com/o/r", "skill:jk:review")]
    );
    // A glob matches either reading, and never reaches another source.
    assert_eq!(
        learn_pattern_targets(&items, "github.com/o/r", "*e*").unwrap(),
        vec![
            target("github.com/o/r", "skill:jk:review"),
            target("github.com/o/r", "skill:jk:extra"),
        ]
    );
    // A kind qualifier that does not match filters everything out.
    assert!(matches!(
        learn_pattern_targets(&items, "github.com/o/r", "agent:review"),
        Err(MindError::LearnPatternNoMatch { .. })
    ));
}

/// A matched selection resolves back to the SAME catalog item, whatever the
/// item is named. The selection is carried as an identity, so the two
/// characters that used to break the round trip -- a glob metacharacter
/// (re-read as a pattern) and a `#` (re-split into the wrong source) --
/// resolve exactly.
// spec: CLI-236
#[test]
fn a_matched_selection_round_trips_to_the_same_item() {
    let items = vec![
        catalog_skill("pdf[x]", "s", None),
        catalog_skill("pdfx", "s", None),
        catalog_skill("x#skill:review", "s", None),
        catalog_skill("review", "s", None),
    ];
    // A glob-metacharacter name, selected by the escaped literal pattern
    // the LNK-18 remedy emits, resolves back to itself and not to its
    // near-twin.
    let escaped = format!("skill:{}", glob::Pattern::escape("pdf[x]"));
    let matched = learn_pattern_targets(&items, "s", &escaped).unwrap();
    assert_eq!(matched, vec![target("s", "skill:pdf[x]")]);
    assert_eq!(
        exact_index(&items, &matched[0]),
        Some(0),
        "the selection must resolve back to `pdf[x]`, not `pdfx`"
    );
    // A `#`-carrying name is reachable only by a glob (a `#` in the pattern
    // itself is refused as a source-qualified ref), and its selection must
    // still resolve to that item.
    let matched = learn_pattern_targets(&items, "s", "skill:x*").unwrap();
    assert_eq!(matched, vec![target("s", "skill:x#skill:review")]);
    assert_eq!(
        exact_index(&items, &matched[0]),
        Some(2),
        "the `#`-carrying selection must resolve to its own item"
    );
    // The failure the identity carry exists to prevent: that same key,
    // joined into `<source>#<key>` and split on the last `#` the way the
    // ref round trip did, names a DIFFERENT item that also exists.
    let joined = matched[0].display();
    let (_src, key) = joined.rsplit_once('#').unwrap();
    assert_eq!(
        key, "skill:review",
        "the joined spelling really is ambiguous: {joined}"
    );
    assert_ne!(
        exact_index(&items, &matched[0]),
        exact_index(&items, &target("s", "skill:review")),
        "the two readings must be different items"
    );
}

/// The pattern forms `--learn` refuses, each with its own reason.
// spec: CLI-236
#[test]
fn learn_pattern_rejects_unusable_values() {
    let items = vec![catalog_skill("review", "github.com/o/r", None)];
    let reason = |p: &str| match learn_pattern_targets(&items, "github.com/o/r", p) {
        Err(MindError::InvalidLearnPattern { reason, .. }) => reason,
        other => panic!("expected InvalidLearnPattern for {p:?}, got {other:?}"),
    };
    assert!(reason("").contains("empty"));
    assert!(reason("   ").contains("empty"));
    assert!(reason("other/repo#review").contains("selects within the source being melded"));
    assert!(reason("[bad").contains("not a valid glob"));
}

/// The miss half of the exact-selection lookup. Unreachable in practice --
/// the target is composed from the very catalog it is looked up in, one
/// statement earlier -- but it is what stops a future caller that composes
/// a target from a stale scan from silently installing the wrong item.
// spec: CLI-236
#[test]
fn exact_index_misses_a_target_that_is_not_in_the_catalog() {
    let items = vec![
        catalog_skill("review", "s", None),
        catalog_skill("review", "other", None),
    ];
    assert_eq!(exact_index(&items, &target("s", "skill:review")), Some(0));
    // Right key, wrong source: identity is the PAIR, so this is a miss and
    // not a fallback onto the same-named item of another source.
    assert_eq!(exact_index(&items, &target("nope", "skill:review")), None);
    // Right source, wrong kind: `key()` is kind-qualified.
    assert_eq!(exact_index(&items, &target("s", "agent:review")), None);
    // Right source, unknown name.
    assert_eq!(exact_index(&items, &target("s", "skill:absent")), None);
}

/// Answer the overwrite prompt's choices with `input`, as the terminal would.
fn overwrite_answer(input: &str) -> OverwriteAnswer {
    let mut reader = std::io::Cursor::new(input.as_bytes().to_vec());
    let mut out: Vec<u8> = Vec::new();
    crate::prompt::ask_from(
        &mut reader,
        &mut out,
        "overwrite? [y/N/a] ",
        &OVERWRITE_CHOICES,
        OverwriteAnswer::No,
    )
    .unwrap()
}

#[test]
fn overwrite_prompt_answers_yes_all_or_no() {
    // spec: CLI-247 CLI-257 CLI-258 - `a` accepts this conflict and every
    // later one; Enter and EOF take the default (refuse); an unrecognized
    // reply is asked again rather than refusing.
    assert_eq!(overwrite_answer("y\n"), OverwriteAnswer::Yes);
    assert_eq!(overwrite_answer(" YES \n"), OverwriteAnswer::Yes);
    assert_eq!(overwrite_answer("a\n"), OverwriteAnswer::All);
    assert_eq!(overwrite_answer("All\n"), OverwriteAnswer::All);
    assert_eq!(overwrite_answer("\n"), OverwriteAnswer::No);
    assert_eq!(overwrite_answer(""), OverwriteAnswer::No);
    assert_eq!(overwrite_answer("n\n"), OverwriteAnswer::No);
    assert_eq!(overwrite_answer("maybe\ny\n"), OverwriteAnswer::Yes);
    // The flags overwrite without a prompt; `Error` never does.
    assert!(Clobber::Force.overwrites());
    assert!(Clobber::Overwrite.overwrites());
    assert!(!Clobber::Error.overwrites());
}
