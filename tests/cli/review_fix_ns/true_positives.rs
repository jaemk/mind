use super::*;

// ---------------------------------------------------------------------------
// NS-46 / NS-47: the true positives still fire
// ---------------------------------------------------------------------------

/// A token genuinely inside a fenced block, inside a code span that wraps across
/// a line break, and adjacent to a path is still misplaced: `--fix` un-wraps all
/// three. The prose token in the same file is left alone.
/// spec: NS-46 NS-47
#[test]
fn fix_still_unwraps_tokens_that_really_are_in_code() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    let original = "---\nname: cos-run\ndescription: runner\n---\n\
                    ```sh\n\
                    mind learn {{ns:cos-spec}}\n\
                    ```\n\n\
                    Run `mind learn\n\
                    {{ns:cos-spec}}` from ~/{{ns:cos-spec}} first.\n\n\
                    Then read the {{ns:cos-spec}} skill.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);

    let fixed = std::fs::read_to_string(&skill).unwrap();
    assert!(
        fixed.contains("mind learn cos-spec\n```"),
        "the fenced token must be un-wrapped: {fixed}"
    );
    assert!(
        fixed.contains("Run `mind learn\ncos-spec` from ~/cos-spec first."),
        "the multi-line span and path tokens must be un-wrapped: {fixed}"
    );
    assert!(
        fixed.contains("Then read the {{ns:cos-spec}} skill."),
        "the prose token must survive: {fixed}"
    );
}

// ---------------------------------------------------------------------------
// NS-48: the class-level guard over the fixed corpus
// ---------------------------------------------------------------------------

/// After `--fix`, no item file carries a bare sibling name in prose: whatever
/// `--fix` un-wraps or leaves bare must not be something mind's own
/// unguarded-reference check would then flag. A bare prose mention after a
/// multi-line code span is wrapped rather than left bare.
/// spec: NS-48
#[test]
fn fix_leaves_no_unguarded_reference_in_prose() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    write(
        &skill,
        "---\nname: cos-http\ndescription: http client\n---\n\
         Read the token with `gh auth\n\
         token --hostname github.com` then see the cos-spec skill.\n\n\
         Set up certs with {{ns:cos-cert-setup}}.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);

    let fixed = std::fs::read_to_string(&skill).unwrap();
    assert!(
        fixed.contains("see the {{ns:cos-spec}} skill"),
        "the bare prose mention must be templatized, not left unguarded: {fixed}"
    );
    assert!(
        fixed.contains("{{ns:cos-cert-setup}}"),
        "the prose token must survive: {fixed}"
    );
    // The guard: re-reviewing the fixed source reports no unguarded reference
    // and no misplaced reference, so the fix is a fixed point.
    let r2 = sb.mind(&["review", &target]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert!(
        !r2.stdout.contains("misplaced-reference"),
        "the fixed source must be clean: {}",
        r2.stdout
    );
}

// ---------------------------------------------------------------------------
// Idempotence of the rewrite itself, in both directions
// ---------------------------------------------------------------------------

/// `--fix` must be a fixed point on a file whose tokens are all in code, not
/// only on the prose case. Un-wrapping leaves bare sibling names sitting inside
/// a fence, inside a code span, and after a `~/`; if wrapping disagreed with
/// un-wrapping about any of those, the second run would put the tokens back and
/// the file would flip forever. The second run must change nothing and must not
/// report the file as fixed.
/// spec: NS-46 NS-47
#[test]
fn fix_is_idempotent_on_a_file_whose_tokens_are_all_in_code() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    write(
        &skill,
        "---\nname: cos-run\ndescription: runner\n---\n\
         ````md\n\
         ```sh\n\
         mind learn {{ns:cos-spec}}\n\
         ```\n\
         ````\n\n\
         Run `mind learn\n\
         {{ns:cos-spec}}` from ~/{{ns:cos-spec}} first.\n\n\
         Then read the {{ns:cos-spec}} skill.\n",
    );

    let target = sb.source_spec();
    let r1 = sb.mind(&["review", &target, "--fix"]);
    assert!(r1.success, "{} {}", r1.stdout, r1.stderr);
    assert!(
        r1.stdout.contains("fixed"),
        "the first run rewrites the file: {}",
        r1.stdout
    );
    let after_first = std::fs::read_to_string(&skill).unwrap();

    let r2 = sb.mind(&["review", &target, "--fix"]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        after_first,
        "--fix must not re-dirty a file whose bare names all sit in code"
    );
    assert!(
        !r2.stdout.contains("fixed"),
        "the second run must report nothing to fix: {}",
        r2.stdout
    );
}

/// The other direction: a run that really does rewrite (wrapping a bare prose
/// mention) must also settle after one pass.
/// spec: NS-46 NS-48
#[test]
fn fix_settles_after_one_pass_when_it_wraps_a_bare_prose_mention() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    write(
        &skill,
        "---\nname: cos-http\ndescription: http client\n---\n\
         Read it with `gh auth\n\
         token --hostname github.com` then see the cos-spec skill.\n",
    );

    let target = sb.source_spec();
    let r1 = sb.mind(&["review", &target, "--fix"]);
    assert!(r1.success, "{} {}", r1.stdout, r1.stderr);
    let after_first = std::fs::read_to_string(&skill).unwrap();
    assert!(
        after_first.contains("see the {{ns:cos-spec}} skill"),
        "the bare mention after a multi-line span must be wrapped: {after_first}"
    );

    let r2 = sb.mind(&["review", &target, "--fix"]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        after_first,
        "--fix must settle after one pass"
    );
    assert!(
        !r2.stdout.contains("fixed"),
        "the second run must report nothing to fix: {}",
        r2.stdout
    );
}

/// The third fence shape that desynchronized the old toggle: a tilde fence
/// quoting a backtick delimiter. One line-initial triple backtick is an odd
/// count, so the old toggle read the rest of the file as a code block and
/// `--fix` deleted the prose token; the run-length-and-character rule keeps the
/// inner delimiter as content.
/// spec: NS-47
#[test]
fn fix_survives_a_tilde_fence_quoting_a_backtick_delimiter() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-handoff/SKILL.md");
    let original = "---\nname: cos-handoff\ndescription: handoff\n---\n\
                    Reply with a fenced block opened by:\n\n\
                    ~~~text\n\
                    ```\n\
                    ~~~\n\n\
                    Then see the {{ns:cos-spec}} skill.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("misplaced-reference"),
        "a prose token after a tilde fence must not be flagged: {}",
        r.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must leave the file byte for byte identical"
    );
}
