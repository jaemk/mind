use super::*;

// ---------------------------------------------------------------------------
// CLI-224: finding messages are sanitized before they reach either output
// path (stderr text, `--json`'s `details`/document).
// ---------------------------------------------------------------------------

/// The sibling of the advisory test for the HARD finding path (CLI-224 covers
/// both constructors). A `{{ns:}}` token in the frontmatter `name:` field is a
/// hard `misplaced-reference` finding, and its message embeds the token name
/// verbatim -- source-controlled text. A bidi override there must be stripped
/// from the stderr text (hard findings print to stderr) and from the `--json`
/// `hard` array, exactly as the advisory path is. Without this, the
/// `Finding::hard` sanitize call could regress to identity undetected: no other
/// test drives a hard finding through the sanitize boundary.
/// spec: CLI-224
#[test]
fn hard_finding_message_strips_a_bidi_override_in_text_and_json_output() {
    let sb = fixture();
    // A `{{ns:}}` token in the frontmatter `name:` field -> hard
    // misplaced-reference; the token name (with the bidi override) is embedded
    // in the message verbatim.
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: {{ns:evil\u{202E}x}}\ndescription: runner\n---\n# Runner\n",
    );

    let target = sb.source_spec();

    // Text mode: a hard finding fails the run and prints to stderr.
    let text = sb.mind(&["review", &target]);
    assert!(
        text.stderr.contains("[misplaced-reference]"),
        "the hard finding must fire on stderr: {} {}",
        text.stdout,
        text.stderr
    );
    assert!(
        !text.stderr.contains('\u{202E}') && !text.stdout.contains('\u{202E}'),
        "bidi override must be stripped from the hard finding output: {} {}",
        text.stdout,
        text.stderr
    );

    // `--json`: the hard array carries the same sanitized message.
    let json = sb.mind(&["review", &target, "--json"]);
    assert!(
        !json.stdout.contains('\u{202E}'),
        "bidi override must be stripped from the --json output: {}",
        json.stdout
    );
    // Hard findings fail the run, so under `--json` the review document is the
    // CLI-181 error envelope's `details` member (CLI-221), not the top level.
    let doc: serde_json::Value =
        serde_json::from_str(&json.stdout).expect("--json must emit one JSON document");
    let hard = doc["details"]["hard"]
        .as_array()
        .expect("hard array present under details");
    let msg = hard
        .iter()
        .find(|f| f["kind"] == "misplaced-reference")
        .expect("a misplaced-reference hard finding is present")["message"]
        .as_str()
        .expect("message is a string");
    assert!(
        !msg.contains('\u{202E}'),
        "the parsed JSON hard message field must not carry the bidi override: {msg}"
    );
}

/// A token whose inner text carries a bidi-override character (U+202E) is
/// source-controlled, and it flows verbatim into the advisory finding's
/// message. Both the human-readable text output and the `--json` document
/// must have it stripped, not just serde-escaped: a bidi override renders
/// visually even when it round-trips through valid JSON.
///
/// The fixture still writes a sibling tool dir carrying the same bidi-laced
/// name, but DSC-96 now rejects that name at scan, so the sibling never enters
/// the catalog and the token no longer resolves: the advisory that fires is
/// `bad-reference`, not `inert-token`. The sanitize boundary under test is the
/// same either way -- the finding message is source-controlled text on its way
/// to the terminal -- so this asserts on that, not on which check fired.
/// spec: CLI-224, DSC-96
#[test]
fn finding_message_strips_a_bidi_override_in_text_and_json_output() {
    let sb = fixture();
    write(
        &sb.source.join("tools/evil\u{202E}here/evil\u{202E}here"),
        "#!/bin/sh\n",
    );
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    write(&script, "#!/bin/sh\n{{tools:evil\u{202E}here}} --scan\n");

    let target = sb.source_spec();

    // Human text output: the raw bidi-override byte sequence must not survive.
    // The dropped tool is a hard finding (CLI-295), so the run fails.
    let text = sb.mind(&["review", &target]);
    assert!(!text.success, "{} {}", text.stdout, text.stderr);
    let shown = format!("{}{}", text.stdout, text.stderr);
    assert!(
        !shown.contains('\u{202E}'),
        "bidi override must be stripped from the human-readable finding: {shown}"
    );
    assert!(shown.contains("[item-not-offered]"), "{shown}");
    assert!(
        text.stdout.contains("[bad-reference]"),
        "the finding must still fire (only the character is stripped): {}",
        text.stdout
    );

    // `--json`: the raw character must not survive inside the message field
    // either, even though serde keeps the document structurally valid JSON.
    let json = sb.mind(&["review", &target, "--json"]);
    assert!(!json.success, "{} {}", json.stdout, json.stderr);
    assert!(
        !json.stdout.contains('\u{202E}'),
        "bidi override must be stripped from the --json output: {}",
        json.stdout
    );
    let doc: serde_json::Value =
        serde_json::from_str(&json.stdout).expect("--json must emit one JSON document");
    let advisory = doc["details"]["advisory"]
        .as_array()
        .expect("advisory array present");
    let msg = advisory
        .iter()
        .find(|f| f["kind"] == "bad-reference")
        .expect("a bad-reference advisory is present")["message"]
        .as_str()
        .expect("message is a string");
    assert!(
        !msg.contains('\u{202E}'),
        "the parsed JSON message field must not carry the bidi override: {msg}"
    );
}

/// The suppression side of CLI-223: a single RESOLVABLE `{{ns:}}` token in a
/// non-markdown file used to draw BOTH `misplaced-reference` (Check 11) and
/// `inert-token` (Check 14) for the same span -- one broken/misplaced
/// reference reported as two findings. Check 11 unconditionally reports every
/// `{{ns:}}` token in a non-markdown file (misplaced by construction there),
/// so it already names this span; the generic `inert-token` net now excludes
/// any `{{ns:...}}` token for that reason, leaving exactly one finding.
/// spec: CLI-223
#[test]
fn resolvable_ns_token_in_a_script_draws_only_misplaced_not_inert() {
    let sb = fixture();
    // cos-spec is a real sibling, so Check 5 (ns resolution) does NOT hard-fail;
    // the token simply sits in a script where it will never expand.
    let script = sb.source.join("skills/cos-spec/run.sh");
    write(&script, "#!/bin/sh\n# see {{ns:cos-cert-setup}}\n");

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(
        r.success,
        "a resolvable token must not hard-fail review: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("[misplaced-reference]"),
        "Check 11 still fires for a non-markdown ns token: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("[inert-token]"),
        "Check 14 must not re-report the same {{{{ns:}}}} span Check 11 already \
         named, or a single broken/misplaced reference reads as two findings: {}",
        r.stdout
    );
}

/// An UNRESOLVABLE `{{ns:}}` token in a NON-markdown file must not hard-fail
/// review: install expands `{{ns:}}` in markdown only (NS-53), so the token is
/// dead text that can never become a `BadReference` at install. Check 5 mirrors
/// Check 8's non-markdown downgrade (CLI-132, CLI-135) and reports the miss as
/// an advisory instead. Check 11 also fires (every `{{ns:}}` token in a
/// non-markdown file is misplaced there, whether or not it resolves), but the
/// generic `inert-token` net (Check 14) does NOT re-report the same span a
/// third time: it excludes every `{{ns:...}}` token in a non-markdown file,
/// since Check 11 already names all of them unconditionally (CLI-223).
/// spec: CLI-132 CLI-223
#[test]
fn unresolvable_ns_token_in_a_script_is_advisory_not_hard() {
    let sb = fixture();
    let script = sb.source.join("skills/cos-spec/run.sh");
    write(&script, "#!/bin/sh\n# call {{ns:nosuchsibling}} here\n");

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(
        r.success,
        "an unresolved ns token in a non-markdown file must not hard-fail review: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        !r.stderr.contains("[bad-reference]"),
        "Check 5 must not emit a hard bad-reference for a non-markdown file: {} {}",
        r.stdout,
        r.stderr
    );
    assert!(
        r.stdout.contains("[bad-reference]"),
        "the unresolved token is still surfaced, just as an advisory: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("[misplaced-reference]"),
        "Check 11 still fires for the same non-markdown ns token: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("[inert-token]"),
        "the generic inert-token net must not re-report the same {{{{ns:}}}} \
         span Check 5 and Check 11 already named, or one broken reference \
         reads as three findings: {}",
        r.stdout
    );
}

/// A resolvable `{{tools:detect}}` token in a `.sh` -- the case `inert-token`
/// exists for (CLI-223): no other check has any reason to mention it, since it
/// resolves fine and is not an `{{ns:}}` token -- draws exactly ONE
/// `inert-token` advisory, not a duplicate. Counts the `--json` advisory array
/// rather than a substring `contains`, so a regression that emitted the same
/// finding twice would be caught even though both copies read identically.
/// spec: CLI-223
#[test]
fn resolvable_tools_token_in_a_script_yields_exactly_one_inert_token_advisory() {
    let sb = fixture();
    write(&sb.source.join("tools/detect/detect"), "#!/bin/sh\n");
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    write(&script, "#!/bin/sh\n{{tools:detect}} --scan\n");

    let target = sb.source_spec();
    let json = sb.mind(&["review", &target, "--json"]);
    assert!(json.success, "{} {}", json.stdout, json.stderr);
    let doc: serde_json::Value =
        serde_json::from_str(&json.stdout).expect("--json must emit one JSON document");
    let inert: Vec<&serde_json::Value> = doc["advisory"]
        .as_array()
        .expect("advisory array present")
        .iter()
        .filter(|f| f["kind"] == "inert-token")
        .collect();
    assert_eq!(
        inert.len(),
        1,
        "a resolvable token that no other check mentions must draw exactly one \
         inert-token advisory: {inert:?}"
    );
}

/// The suppression is per-TOKEN, not per-file: an unresolved path token draws a
/// `bad-reference` (Check 8, which stops at the first miss) and is excluded
/// from `inert-token`, but a second, unrelated, resolvable token in the SAME
/// file is not swept up by that exclusion and still gets its own
/// `inert-token` advisory. Guards against an implementation that suppresses
/// the whole file's `inert-token` finding rather than just the one span
/// another check already reported.
/// spec: CLI-223
#[test]
fn bad_reference_suppression_does_not_swallow_an_unrelated_token_in_the_same_file() {
    let sb = fixture();
    write(&sb.source.join("tools/detect/detect"), "#!/bin/sh\n");
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    // {{tools:nosuch}} does not resolve (Check 8: bad-reference, advisory in a
    // non-markdown file); {{tools:detect}} does resolve and is unrelated.
    write(
        &script,
        "#!/bin/sh\n{{tools:nosuch}}\n{{tools:detect}} --scan\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("[bad-reference]") && r.stdout.contains("{{tools:nosuch}}"),
        "the unresolved token is still reported by Check 8: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("[inert-token]") && r.stdout.contains("{{tools:detect}}"),
        "the unrelated resolvable token in the same file must still be named \
         by inert-token: {}",
        r.stdout
    );
    // The bad token itself must not ALSO show up inside the inert-token
    // finding's own token list -- that would be the duplicate this test guards
    // against.
    let inert_line = r
        .stdout
        .lines()
        .find(|l| l.contains("[inert-token]"))
        .expect("an inert-token line is present");
    assert!(
        !inert_line.contains("{{tools:nosuch}}"),
        "the token Check 8 already reported must not also appear in the \
         inert-token finding's list: {inert_line}"
    );
}

/// P1(c), the `{{ns:}}`-exclusion path (distinct from the check8 path the test
/// above covers): a script holding TWO distinct tokens -- one `{{ns:}}` token
/// that Check 11 already reports as misplaced, and one resolvable `{{tools:}}`
/// token that only the generic net catches -- must report BOTH. The `ns:`
/// exclusion in Check 14 keys on the token's inner text, so a mutation that
/// widened it to drop the whole file (or the sibling tools token) would leave
/// the resolvable token unreported. Guards that the exclusion removes only the
/// ns span, never the unrelated tools span in the same file.
/// spec: CLI-223
#[test]
fn ns_token_and_resolvable_tools_token_in_same_script_are_both_reported() {
    let sb = fixture();
    write(&sb.source.join("tools/detect/detect"), "#!/bin/sh\n");
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    // {{ns:cos-cert-setup}} resolves (a real sibling) but is misplaced in a
    // script -> Check 11. {{tools:detect}} resolves -> only Check 14.
    write(
        &script,
        "#!/bin/sh\n# see {{ns:cos-cert-setup}}\n{{tools:detect}} --scan\n",
    );

    let target = sb.source_spec();
    let json = sb.mind(&["review", &target, "--json"]);
    assert!(json.success, "{} {}", json.stdout, json.stderr);
    let doc: serde_json::Value =
        serde_json::from_str(&json.stdout).expect("--json must emit one JSON document");
    let advisory = doc["advisory"].as_array().expect("advisory array present");

    // Check 11 names the ns token as misplaced.
    let misplaced: Vec<&serde_json::Value> = advisory
        .iter()
        .filter(|f| f["kind"] == "misplaced-reference")
        .collect();
    assert_eq!(
        misplaced.len(),
        1,
        "the ns token draws exactly one misplaced-reference: {advisory:#?}"
    );

    // Check 14 names the tools token exactly once, and its token list must NOT
    // contain the ns token (that one is excluded, reported by Check 11 instead).
    let inert: Vec<&serde_json::Value> = advisory
        .iter()
        .filter(|f| f["kind"] == "inert-token")
        .collect();
    assert_eq!(
        inert.len(),
        1,
        "the resolvable tools token draws exactly one inert-token: {advisory:#?}"
    );
    let inert_msg = inert[0]["message"].as_str().unwrap();
    assert!(
        inert_msg.contains("{{tools:detect}}"),
        "inert-token must name the tools token: {inert_msg}"
    );
    assert!(
        !inert_msg.contains("cos-cert-setup"),
        "inert-token must NOT re-list the ns token Check 11 already named: {inert_msg}"
    );
}

/// Known-divergence pin (P1d): the Check 14 `ns:` exclusion keys on the token's
/// trimmed inner text starting with `ns:`, but Check 11 (`scan_ns_refs`) only
/// recognizes the literal `{{ns:` open delimiter. A token with whitespace
/// BETWEEN the braces and `ns:` -- `{{ ns:foo }}` -- is therefore excluded by
/// Check 14 (its inner trims to `ns:foo`) yet NOT reported by Check 11 (the
/// `{{ns:` scan does not match the space), so it is reported by nobody. It also
/// never expands anywhere (install's `expand` needs the same literal `{{ns:`),
/// so it is genuinely dead text either way -- the divergence is an
/// under-report of an already-broken token, not a mis-expansion. This pins the
/// CURRENT behavior so the divergence is visible and a future change to close
/// it is a deliberate, test-observed decision rather than a silent drift.
/// spec: CLI-223
#[test]
fn spaced_ns_token_in_a_script_falls_through_both_checks_current_behavior() {
    let sb = fixture();
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    // Note the space between `{{` and `ns:`.
    write(&script, "#!/bin/sh\n# see {{ ns:cos-cert-setup }}\n");

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    // Current behavior: neither Check 11 nor Check 14 reports this token.
    assert!(
        !r.stdout.contains("[misplaced-reference]"),
        "Check 11 does not recognize a spaced `{{{{ ns:` token: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("[inert-token]"),
        "the `ns:` exclusion drops the spaced token even though Check 11 does \
         not report it -- a known under-report divergence pinned here: {}",
        r.stdout
    );
}

/// The same unresolvable `{{ns:}}` token in a MARKDOWN item file is unchanged:
/// install WILL try to expand it there, so an unresolved token is a genuine
/// install-blocking defect and Check 5 still hard-fails.
/// spec: CLI-132
#[test]
fn unresolvable_ns_token_in_markdown_still_hard_fails() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-spec/SKILL.md");
    write(
        &skill,
        "---\nname: cos-spec\ndescription: EARS patterns\n---\n\
         # spec\n\nSee {{ns:nosuchsibling}} for details.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(
        !r.success,
        "an unresolved ns token in a markdown file must still hard-fail review: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("[bad-reference]"),
        "Check 5 must still emit a hard bad-reference for a markdown file: {} {}",
        r.stdout,
        r.stderr
    );
}

/// The sanitize boundary must strip only ANSI/control/bidi, never legitimate
/// printable non-ASCII. A sibling-token name carrying an accented letter
/// (U+00E9, not a bidi/control code point) must survive verbatim in the finding
/// message, in both text and `--json`. Guards against the boundary regressing
/// to an over-aggressive ASCII-only filter that would silently corrupt an
/// international curator's name or a non-English token.
/// spec: CLI-224
#[test]
fn finding_message_preserves_legitimate_non_ascii() {
    let sb = fixture();
    // The token names a real sibling tool, so it resolves and Check 8 leaves
    // it to `inert-token` alone (CLI-223's suppression only excludes a token
    // another check already reported).
    write(
        &sb.source.join("tools/caf\u{00e9}/caf\u{00e9}"),
        "#!/bin/sh\n",
    );
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    // An accented letter inside the token; backticks/braces are ordinary
    // printable ASCII and must survive too.
    write(&script, "#!/bin/sh\n{{tools:caf\u{00e9}}} --scan\n");

    let target = sb.source_spec();
    let text = sb.mind(&["review", &target]);
    assert!(text.success, "{} {}", text.stdout, text.stderr);
    assert!(
        text.stdout.contains("{{tools:caf\u{00e9}}}"),
        "the accented token must survive verbatim in the text finding: {}",
        text.stdout
    );

    let json = sb.mind(&["review", &target, "--json"]);
    assert!(json.success, "{} {}", json.stdout, json.stderr);
    let doc: serde_json::Value =
        serde_json::from_str(&json.stdout).expect("--json must emit one JSON document");
    let msg = doc["advisory"]
        .as_array()
        .expect("advisory array present")
        .iter()
        .find(|f| f["kind"] == "inert-token")
        .expect("an inert-token advisory is present")["message"]
        .as_str()
        .expect("message is a string");
    assert!(
        msg.contains("caf\u{00e9}"),
        "the accented letter must survive the sanitize boundary in --json: {msg}"
    );
}
