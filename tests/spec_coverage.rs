//! Spec-coverage gate.
//!
//! Every normative spec ID defined in `spec/*.md` (as a `- `ID` ...` list item)
//! must either be cited by a test (`// spec: ID` comments in `src/` or `tests/`)
//! or appear in the ALLOWLIST below. This fails the build when a new spec
//! requirement is added without a coverage decision, so coverage cannot silently
//! regress. See spec/README.md.

mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;

use common::src_scan::{files_with_ext, find_test_module};

/// Spec IDs intentionally not cited by a dedicated test: structural invariants
/// and schema facts exercised indirectly by many tests, or secondary behaviors
/// not yet given their own test. To add a NEW spec ID, either cite it from a
/// test or add it here with a reason.
const ALLOWLIST: &[&str] = &[
    // Storage layout and JSON schema invariants, exercised by every test that
    // reads/writes the registry or manifest, or installs an item.
    "STO-1", "STO-3", "STO-10", "STO-12", "STO-20", "STO-21", "STO-22", "STO-23", "STO-30",
    // An accepted risk, not a behavior: it states that `mind` does NOT cap the
    // size of the ITEM CONTENT it hashes and copies. Asserting the absence of a
    // cap would mean allocating a file large enough to matter, which is exactly
    // the cost the decision declines to pay. Carries an ID so the decision is
    // findable and so a future cap is recognizable as a behavior change.
    "DSC-90",
    // Lifecycle invariants covered indirectly: swap mechanics, idempotent
    // reinstall, removing an absent path.
    "LIFE-3", "LIFE-6", "LIFE-21",
    // Namespacing: install-time application is definitional, exercised by the
    // expansion tests.
    "NS-3",
    // Tombstone: INIT-8 proposed an `init-source` scaffold of a
    // `[source].install` stub, dropped when that field was deprecated
    // (HOOK-90). Kept, marked removed, so the number is not reused.
    "INIT-8",
    // Tombstone: the `private = true` flag was dropped before implementation in
    // favor of the DSC-68 `on-auth-failure` inline-table form.
    "DSC-67",
    // `evolve`'s atomic binary swap needs a real release and a writable install
    // path, so it cannot run headlessly.
    "CLI-143",
    // Observations about Claude Code, not mind behavior: WF-11 (the harness
    // loader admits a symlinked workflow file) and WF-20 (the harness keys a
    // workflow by `meta.name`). What mind does about WF-20 is WF-21 and WF-24,
    // which are cited.
    "WF-11", "WF-20",
    // `evolve`'s download, verification, extraction, and in-place swap are the
    // `self_update` crate's, so these have no mind-side code path a test could
    // drive without a real release and network; that crate tests them.
    //   STO-45: the atomic same-filesystem swap and the pre-download
    //   writability probe.
    //   STO-57: reading GH_TOKEN/GITHUB_TOKEN and gating the header to the API
    //   host.
    "STO-45", "STO-57",
    // Tombstones: STO-61 (the curl `--config` file that kept the bearer token
    // off argv) and STO-62 (its token handling) described a downloader `evolve`
    // no longer has; superseded by STO-57.
    "STO-61", "STO-62",
    // Tombstone: STO-66 (the `gh attestation verify` check), superseded by
    // STO-88's signature check.
    "STO-66",
    // `evolve` locking: the serialization needs two concurrent processes and a
    // real binary swap, so it has no headless test.
    "STO-46", // The interactive TUI launch requires a physical TTY.
    "TUI-1",
    // Tombstone: the `-n` short form of `--no-tui` was removed (TUI-54,
    // CLI-163).
    "TUI-3",
    // An umbrella statement for the selective/local lobe mode; HARN-20
    // (`--local` scoping) and HARN-21 (project-lobe detection) carry its
    // citations, and it names no behavior beyond them.
    "HARN-19",
    // A limitation (a moved non-resolved tag is not detected), which no test
    // can observe.
    "VER-45",
];

#[test]
fn every_spec_id_is_cited_or_allowlisted() {
    let defined = defined_ids();
    assert!(
        defined.len() > 50,
        "found only {} spec IDs; the parser or spec layout likely changed",
        defined.len()
    );
    let cited = cited_ids();
    let allow: BTreeSet<String> = ALLOWLIST.iter().map(|s| s.to_string()).collect();

    // Every ID a test cites must be defined in the spec (catches typos and
    // behavior added without a spec entry).
    let undefined: Vec<_> = cited.difference(&defined).cloned().collect();
    assert!(
        undefined.is_empty(),
        "tests cite spec IDs not defined in spec/ (document them): {undefined:?}"
    );

    // The allowlist must not rot: every entry must be a real defined ID.
    let stale: Vec<_> = allow.difference(&defined).cloned().collect();
    assert!(
        stale.is_empty(),
        "ALLOWLIST references unknown spec IDs: {stale:?}"
    );

    // Keep the allowlist tight: a now-cited ID should be removed from it.
    let redundant: Vec<_> = allow.intersection(&cited).cloned().collect();
    assert!(
        redundant.is_empty(),
        "these IDs are now cited by tests; remove them from ALLOWLIST: {redundant:?}"
    );

    let uncovered: Vec<_> = defined
        .iter()
        .filter(|id| !cited.contains(*id) && !allow.contains(*id))
        .cloned()
        .collect();
    assert!(
        uncovered.is_empty(),
        "spec IDs with no test citation (add a test that cites them, or ALLOWLIST them): {uncovered:?}"
    );
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// True for tokens shaped like a spec ID: 2-4 uppercase letters, `-`, digits.
fn is_id(tok: &str) -> bool {
    match tok.split_once('-') {
        Some((alpha, num)) => {
            (2..=4).contains(&alpha.len())
                && alpha.bytes().all(|b| b.is_ascii_uppercase())
                && !num.is_empty()
                && num.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

/// IDs defined in the spec: the backticked token leading a `- ` list item.
fn defined_ids() -> BTreeSet<String> {
    definitions().into_iter().map(|(id, _)| id).collect()
}

/// Every spec ID definition, with the `file:line` that defines it.
fn definitions() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for md in files_with_ext(&root().join("spec"), "md") {
        let text = std::fs::read_to_string(&md).unwrap();
        for (n, line) in text.lines().enumerate() {
            if let Some(rest) = line.trim_start().strip_prefix("- `")
                && let Some(end) = rest.find('`')
            {
                let tok = &rest[..end];
                if is_id(tok) {
                    let file = md.file_name().unwrap().to_string_lossy();
                    out.push((tok.to_string(), format!("{file}:{}", n + 1)));
                }
            }
        }
    }
    out
}

#[test]
fn no_spec_id_is_defined_twice() {
    // A second definition makes a citation ambiguous: a test could verify one
    // statement while the other drifts. Retire an ID instead of reusing it.
    let mut seen: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (id, at) in definitions() {
        seen.entry(id).or_default().push(at);
    }
    let dupes: Vec<_> = seen.into_iter().filter(|(_, at)| at.len() > 1).collect();
    assert!(
        dupes.is_empty(),
        "spec IDs defined more than once: {dupes:?}"
    );
}

/// IDs cited from TEST code via `// spec:` comments. Only text after a
/// `// spec:` marker is scanned, so incidental tokens like "UTF-8" in prose are
/// not mistaken for IDs.
///
/// A citation only counts when it sits in test code: everything under `tests/`,
/// and the `#[cfg(test)]` regions of `src/`. A `// spec:` comment on production
/// code documents the implementation site, which is useful, but it asserts
/// nothing, so counting it would let an ID satisfy the gate with no test behind
/// it and without the ALLOWLIST decision this gate exists to force.
fn cited_ids() -> BTreeSet<String> {
    const MARKER: &str = "// spec:";
    let mut out = BTreeSet::new();
    let mut sources: Vec<(std::path::PathBuf, bool)> = files_with_ext(&root().join("src"), "rs")
        .into_iter()
        .map(|f| (f, true))
        .collect();
    sources.extend(
        files_with_ext(&root().join("tests"), "rs")
            .into_iter()
            .map(|f| (f, false)),
    );
    for (f, tests_only) in sources {
        if f.file_name().is_some_and(|n| n == "spec_coverage.rs") {
            continue; // don't count the ALLOWLIST literals as citations
        }
        let text = std::fs::read_to_string(&f).unwrap();
        // In `src/`, a citation counts only from the first `#[cfg(test)]` that
        // gates a test MODULE. A `#[cfg(test)]` on a non-module item (e.g. a
        // test-only accessor method mid-file) must NOT start the region, or the
        // production `// spec:` comments after it would be miscounted as
        // citations. A file with no test module contributes nothing -- and that
        // is often a SILENT loss, not a loud one: most `src/` modules have the
        // same IDs also cited from a `tests/*.rs` integration test (e.g.
        // `plugin_manifest.rs`'s DSC-91/MKT-9 also live in `tests/cli/`), so
        // missing the module here does not flip the gate to failing. Only an ID
        // cited *exclusively* from an undetected module, with no allowlist entry,
        // fails loudly. Do not rely on "the gate will tell me" -- verify
        // `find_test_module` itself against every mod-declaration form the repo
        // uses (see `find_test_module_recognizes_every_mod_form` below).
        let scanned = if tests_only {
            match find_test_module(&text) {
                Some(i) => &text[i..],
                None => continue,
            }
        } else {
            text.as_str()
        };
        for line in scanned.lines() {
            if let Some(idx) = line.find(MARKER) {
                for tok in id_tokens(&line[idx + MARKER.len()..]) {
                    out.insert(tok);
                }
            }
        }
    }
    out
}

#[test]
fn find_test_module_recognizes_every_mod_form() {
    // Each case: (label, source text, expected TAIL of the source starting at
    // the `#[cfg(test)]` that should be matched -- `None` if no test module
    // should be found. Comparing the tail (rather than a hand-computed byte
    // offset) pins down *which* occurrence matched without brittle counting.
    let cases: &[(&str, &str, Option<&str>)] = &[
        (
            "plain: #[cfg(test)] mod tests",
            "// spec: FOO-1\nfn helper() {}\n#[cfg(test)]\nmod tests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\nmod tests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "pub mod tests",
            "fn helper() {}\n#[cfg(test)]\npub mod tests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\npub mod tests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "pub(crate) mod tests",
            "fn helper() {}\n#[cfg(test)]\npub(crate) mod tests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\npub(crate) mod tests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "pub(in crate::foo) mod tests",
            "fn helper() {}\n#[cfg(test)]\npub(in crate::foo) mod tests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\npub(in crate::foo) mod tests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "an intervening attribute: #[cfg(test)] #[allow(dead_code)] mod tests",
            "fn helper() {}\n#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "an intervening comment between the attribute and mod",
            "fn helper() {}\n#[cfg(test)]\n// why this module exists\nmod tests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\n// why this module exists\nmod tests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "mod on its own line (newline form)",
            "fn helper() {}\n#[cfg(test)]\nmod\ntests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\nmod\ntests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "a #[cfg(test)] gating a plain fn, not a module -- must be skipped",
            "fn helper() {}\n#[cfg(test)]\nfn only_in_tests() {}\n// spec: FOO-2\n",
            None,
        ),
        (
            "a #[cfg(test)] gating a pub fn, not a module -- must be skipped",
            "fn helper() {}\n#[cfg(test)]\npub fn only_in_tests() {}\n// spec: FOO-2\n",
            None,
        ),
        (
            "a non-module #[cfg(test)] followed later by a real test module",
            "#[cfg(test)]\npub fn accessor_for_tests_only() {}\n\n#[cfg(test)]\nmod tests {\n    // spec: BAR-1\n}\n",
            Some("#[cfg(test)]\nmod tests {\n    // spec: BAR-1\n}\n"),
        ),
        (
            "no #[cfg(test)] at all",
            "fn helper() {}\n// spec: FOO-3\n",
            None,
        ),
        (
            "the literal text appears only inside a doc comment, never gating real code",
            "/// Test-only (`#[cfg(test)]`): it must never be reachable from prod.\nfn helper() {}\n// spec: FOO-4\n",
            None,
        ),
        (
            "a file-backed test module: #![cfg(test)] heads the file",
            "//! Unit tests for the parent.\n\n#![cfg(test)]\n\nuse super::*;\n// spec: BAR-2\n",
            Some(
                "//! Unit tests for the parent.\n\n#![cfg(test)]\n\nuse super::*;\n// spec: BAR-2\n",
            ),
        ),
        (
            "#![cfg(test)] after code does not make the whole file test code",
            "fn helper() {}\n// spec: FOO-5\n#![cfg(test)]\n",
            None,
        ),
    ];

    for (label, src, expected_tail) in cases {
        let got = find_test_module(src);
        match expected_tail {
            Some(tail) => {
                let idx = got.unwrap_or_else(|| {
                    panic!("case {label:?}: expected a match, got None for input:\n{src}")
                });
                assert_eq!(
                    &src[idx..],
                    *tail,
                    "case {label:?}: matched at the wrong occurrence"
                );
            }
            None => {
                assert_eq!(
                    got, None,
                    "case {label:?}: expected no match, got {got:?} for input:\n{src}"
                );
            }
        }
    }
}

/// A regression guard for the specific bug class this gate exists to prevent:
/// once `find_test_module` locates the region, citations inside it must still
/// be collected. This is a smoke test on the region-slicing behavior, not a
/// re-test of `find_test_module` itself.
#[test]
fn find_test_module_region_includes_citations_after_the_match() {
    let src = "fn helper() {}\n#[cfg(test)]\npub(crate) mod tests {\n    // spec: QUX-9\n}\n";
    let at = find_test_module(src).expect("expected a test module to be found");
    assert!(
        src[at..].contains("QUX-9"),
        "the sliced region must still contain the citation after the match point"
    );
}

/// Extract the LEADING run of spec IDs after the `// spec:` marker.
///
/// Only the ids at the head of the comment count, stopping at the first token
/// that is not one. A citation line reads `// spec: ID[, ID...] optional prose`,
/// and the prose routinely mentions other IDs for context ("HOOK-51 (HOOK-3
/// generalized)"). Crediting those would let an ID satisfy the coverage gate on
/// the strength of a passing mention in a test that asserts something else,
/// which is how HOOK-3 came to have a citation and no test.
///
/// Tokens are whitespace-separated and may carry a trailing `,` or `;`. A token
/// wrapped in anything else (a parenthesis, a backtick) is prose, so it stops
/// the run.
fn id_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let tok = raw.trim_end_matches([',', ';']);
        if is_id(tok) {
            out.push(tok.to_string());
        } else {
            break;
        }
    }
    out
}

#[test]
fn id_tokens_takes_the_leading_run_only() {
    let ids = |s: &str| id_tokens(s);
    // The ordinary forms: one id, several, with or without commas.
    assert_eq!(ids(" CLI-10"), ["CLI-10"]);
    assert_eq!(ids(" CLI-10 CLI-72"), ["CLI-10", "CLI-72"]);
    assert_eq!(ids(" CLI-10, CLI-72"), ["CLI-10", "CLI-72"]);
    // Prose after the ids is not scanned, so an id named for context does not
    // become a citation. This is the HOOK-3 case: the test asserts HOOK-51 and
    // merely mentions HOOK-3.
    assert_eq!(
        ids(" HOOK-51 (HOOK-3 generalized): blank run entries are skipped"),
        ["HOOK-51"]
    );
    assert_eq!(
        ids(" CLI-11 (repo spec parsing), CLI-61 (compare url)"),
        ["CLI-11"]
    );
    // A leading non-id stops the run immediately.
    assert_eq!(ids(" see CLI-10").len(), 0);
    assert_eq!(ids("").len(), 0);
}
