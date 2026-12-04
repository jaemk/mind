use super::*;

// ---------------------------------------------------------------------------
// NS-46 / NS-48: a prose token after a multi-line code span survives --fix
// ---------------------------------------------------------------------------

/// The reported repro: an inline code span opened on one line and closed on the
/// next, then a `{{ns:}}` token in the same paragraph. The token is prose, so
/// `--fix` must leave the file byte for byte identical and must not report a
/// misplaced-reference advisory.
/// spec: NS-46 NS-48
#[test]
fn fix_leaves_a_prose_token_after_a_multiline_code_span_untouched() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    let original = "---\nname: cos-http\ndescription: http client\n---\n\
                    # HTTP\n\n\
                    Read the token with `gh auth\n\
                    token --hostname github.com` and the CA bundle callback \
                    (via {{ns:cos-cert-setup}}).\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("misplaced-reference"),
        "a prose token must not be flagged misplaced: {}",
        r.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must not rewrite a file whose only token is prose"
    );

    // Idempotent: a second --fix still changes nothing.
    let r2 = sb.mind(&["review", &target, "--fix"]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must not re-dirty the file on a second run"
    );
}

/// The other reported repro: a four-backtick fence quoting fence delimiters. A
/// run shorter than the opener is block content, so the outer block ends at its
/// own closer and the prose after it is prose. A toggle that flips on any
/// line-initial triple backtick desynchronizes here (an odd number of flips) and
/// reads the rest of the file as a code block.
/// spec: NS-47 NS-48
#[test]
fn fix_leaves_a_prose_token_after_a_nested_fence_untouched() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-handoff/SKILL.md");
    let original = "---\nname: cos-handoff\ndescription: handoff\n---\n\
                    # Handoff\n\n\
                    Wrap the transcript in a fence, like this:\n\n\
                    ````markdown\n\
                    Reply with a fenced block opened by\n\
                    ```\n\
                    and nothing else on the line.\n\
                    ````\n\n\
                    Verify the stated behaviors. See the {{ns:cos-spec}} skill for the \
                    EARS pattern reference and REQ-ID semantics.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("misplaced-reference"),
        "a prose token after a nested fence must not be flagged: {}",
        r.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must not rewrite a file whose only token is prose"
    );
}

/// A four-space-indented lone fence delimiter. In CommonMark that is an
/// indented code block showing the delimiter as literal text, so it opens no
/// fence; reading it as an opener leaves a block nothing closes and classifies
/// every token below it as code, which `--fix` then de-tokenizes. Same symptom
/// and same destructive path as the filed report.
/// spec: NS-49
#[test]
fn fix_leaves_a_prose_token_after_an_indented_code_block_untouched() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-handoff/SKILL.md");
    let original = "---\nname: cos-handoff\ndescription: handoff\n---\n\
                    # Handoff\n\n\
                    Wrap the reply in a fence, opened by a line holding only:\n\n\
                    \x20   ```\n\n\
                    Verify the stated behaviors. See the {{ns:cos-spec}} skill for the \
                    EARS pattern reference.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("misplaced-reference"),
        "a prose token after an indented code block must not be flagged: {}",
        r.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must leave the file byte for byte identical"
    );
}

/// A backslash-escaped backtick is a literal backtick in CommonMark, never a
/// span delimiter. Counting it as one pairs it with the opener of the next real
/// span, so the prose between them reads as code and `--fix` de-tokenizes it.
/// spec: NS-50
#[test]
fn fix_leaves_a_prose_token_after_an_escaped_backtick_untouched() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    let original = "---\nname: cos-http\ndescription: http client\n---\n\
                    # HTTP\n\n\
                    Escape a backtick as \\` when quoting it in prose. Then read the \
                    {{ns:cos-cert-setup}} skill and run `mind sync`.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("misplaced-reference"),
        "a prose token after an escaped backtick must not be flagged: {}",
        r.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must leave the file byte for byte identical"
    );
}

/// The other side of NS-49: a fence nested in a list item is indented, and is
/// still a fence, so the token inside it is still un-wrapped. This is what rules
/// out closing the indented-code defect by refusing to look past indentation.
/// spec: NS-49
#[test]
fn fix_still_unwraps_a_token_inside_a_fence_nested_in_a_list_item() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    write(
        &skill,
        "---\nname: cos-run\ndescription: runner\n---\n\
         1.  Install it:\n\n\
         \x20   ```sh\n\
         \x20   mind learn {{ns:cos-spec}}\n\
         \x20   ```\n\n\
         \x20   Then read the {{ns:cos-cert-setup}} skill.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);

    let fixed = std::fs::read_to_string(&skill).unwrap();
    assert!(
        fixed.contains("    mind learn cos-spec\n"),
        "the token in the nested fence must be un-wrapped: {fixed}"
    );
    assert!(
        fixed.contains("    Then read the {{ns:cos-cert-setup}} skill."),
        "prose written at the item's own content column is still prose, so its \
         token must survive: {fixed}"
    );
}
