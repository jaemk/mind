use super::*;

// ---------------------------------------------------------------------------
// INIT-5: the other consumer of the same structure map
// ---------------------------------------------------------------------------

/// `init-source --template` wraps through the same `templatize`, so the two
/// structural defects were reachable from it too, in the opposite direction:
/// line-local backtick parity made it *skip* a prose mention that followed a
/// code span closing on a continuation line, and the naive fence toggle made it
/// *wrap* a name inside a nested example fence, corrupting the fenced sample.
/// Both are file rewrites in the author's working tree.
/// spec: INIT-5 NS-46 NS-47
#[test]
fn init_source_template_reads_the_document_structure() {
    let sb = Sandbox::new("kit");
    write(
        &sb.source.join("mind.toml"),
        "[source]\nnamespace = \"kit\"\n",
    );
    write(
        &sb.source.join("skills/beta/SKILL.md"),
        "---\nname: beta\ndescription: beta\n---\n# beta\n",
    );
    let alpha = sb.source.join("skills/alpha/SKILL.md");
    write(
        &alpha,
        "---\nname: alpha\ndescription: alpha\n---\n\
         # Alpha\n\n\
         Read it with `gh auth\n\
         token --hostname github.com` then hand off to beta.\n\n\
         Quote the reply like this:\n\n\
         ````markdown\n\
         ```\n\
         hand off to beta\n\
         ```\n\
         ````\n\n\
         - run `gh auth\n\
         \x20 token` then beta\n\
         - and `beta` inline\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["init-source", &target, "--template"]);
    assert!(
        r.success,
        "init-source must exit 0: {} {}",
        r.stdout, r.stderr
    );

    let out = std::fs::read_to_string(&alpha).unwrap();
    assert!(
        out.contains("then hand off to {{ns:beta}}."),
        "a prose mention after a code span that closed on the next line must be \
         wrapped: {out}"
    );
    assert!(
        out.contains("```\nhand off to beta\n```\n"),
        "a mention inside a nested example fence must stay bare: {out}"
    );
    assert!(
        out.contains("token` then {{ns:beta}}\n"),
        "a span may cross a line break inside one list item: {out}"
    );
    assert!(
        out.contains("- and `beta` inline\n"),
        "a mention inside a single-line span must stay bare: {out}"
    );
    assert!(
        out.contains("name: alpha"),
        "frontmatter is never rewritten: {out}"
    );

    // Idempotent: a second --template finds nothing left to wrap.
    let r2 = sb.mind(&["init-source", &target, "--template"]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert!(
        r2.stdout.contains("no bare references to template"),
        "the second run must find nothing: {}",
        r2.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&alpha).unwrap(),
        out,
        "the second run must not change the file"
    );
}

// ---------------------------------------------------------------------------
// Outside-in: the whole rewrite, pinned byte for byte over a mixed document
// ---------------------------------------------------------------------------

/// One file carrying every structural shape the classifier decides between, with
/// the post-`--fix` bytes written out in full. The per-shape tests assert one
/// property each and would each survive a change that broke a different shape;
/// this one fails on any change to any of them, including one that only moves a
/// byte. It is also the only assertion that covers the three passes composed in
/// their real order (`rewrite_hardcoded_paths`, then un-wrap, then wrap).
/// spec: NS-46 NS-47 NS-49 NS-50
#[test]
fn fix_rewrites_a_mixed_document_exactly() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    write(
        &skill,
        "---\nname: cos-run\ndescription: runner\n---\n\
         # Runner\n\n\
         Read it with `gh auth\n\
         token --hostname github.com` and see cos-spec.\n\n\
         ````md\n\
         ```sh\n\
         mind learn cos-spec\n\
         ```\n\
         ````\n\n\
         1.  Install:\n\n\
         \x20   ```sh\n\
         \x20   mind learn {{ns:cos-spec}}\n\
         \x20   ```\n\n\
         \x20   Then see the {{ns:cos-cert-setup}} skill.\n\n\
         Escape a backtick as \\` then see cos-cert-setup.\n\n\
         Show a bare delimiter with:\n\n\
         \x20   ```\n\n\
         Wrap up with {{ns:cos-spec}}, ~/{{ns:cos-spec}}, and `{{ns:cos-spec}}`.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);

    let expected = "---\nname: cos-run\ndescription: runner\n---\n\
         # Runner\n\n\
         Read it with `gh auth\n\
         token --hostname github.com` and see {{ns:cos-spec}}.\n\n\
         ````md\n\
         ```sh\n\
         mind learn cos-spec\n\
         ```\n\
         ````\n\n\
         1.  Install:\n\n\
         \x20   ```sh\n\
         \x20   mind learn cos-spec\n\
         \x20   ```\n\n\
         \x20   Then see the {{ns:cos-cert-setup}} skill.\n\n\
         Escape a backtick as \\` then see {{ns:cos-cert-setup}}.\n\n\
         Show a bare delimiter with:\n\n\
         \x20   ```\n\n\
         Wrap up with {{ns:cos-spec}}, ~/cos-spec, and `cos-spec`.\n";
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), expected);

    // And it settles: a second run finds nothing to change.
    let r2 = sb.mind(&["review", &target, "--fix"]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        expected,
        "--fix must not re-dirty the file"
    );
}

/// CRLF, end to end through the binary. Every line ending has to survive the
/// three passes byte for byte, and the carriage return must not break fence
/// matching (the delimiter run is followed by `\r`, not by end of line) or the
/// span match that crosses the line break.
/// spec: NS-46 NS-47
#[test]
fn fix_preserves_crlf_line_endings() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    write(
        &skill,
        "---\r\nname: cos-run\r\ndescription: runner\r\n---\r\n\
         ````md\r\n\
         ```sh\r\n\
         mind learn cos-spec\r\n\
         ```\r\n\
         ````\r\n\r\n\
         Read it with `gh auth\r\n\
         token` then see cos-spec and {{ns:cos-cert-setup}}.\r\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        "---\r\nname: cos-run\r\ndescription: runner\r\n---\r\n\
         ````md\r\n\
         ```sh\r\n\
         mind learn cos-spec\r\n\
         ```\r\n\
         ````\r\n\r\n\
         Read it with `gh auth\r\n\
         token` then see {{ns:cos-spec}} and {{ns:cos-cert-setup}}.\r\n",
        "CRLF must round-trip and the fenced sample must stay bare"
    );
}

/// A fence left unclosed inside a list item ends with the item, end to end. An
/// author who forgets the closing delimiter of a nested fence would otherwise
/// hand `--fix` a code block covering the entire rest of the file, and every
/// token below it -- the whole document, in a file where the mistake is near the
/// top -- gets un-wrapped in one run. The dedent bound is what keeps the damage
/// inside the item, so it is asserted through the binary and not only in a unit.
/// spec: NS-49
#[test]
fn fix_confines_an_unclosed_nested_fence_to_its_list_item() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    let original = "---\nname: cos-run\ndescription: runner\n---\n\
                    Steps:\n\n\
                    - Install it:\n\n\
                    \x20 ```sh\n\
                    \x20 mind sync\n\n\
                    Then see the {{ns:cos-cert-setup}} skill, and the cos-spec skill.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original.replace("the cos-spec skill", "the {{ns:cos-spec}} skill"),
        "the dedent ends the item and its fence, so the paragraph below is prose"
    );
}

/// The other half of NS-49, end to end: an indented code block cannot interrupt
/// a paragraph, so an over-indented continuation of a wrapped prose line is
/// prose. Reading it as code is the same destructive rewrite as a false fence
/// opener, pointed the other way -- the token on the continuation line is what
/// `--fix` deletes. Asserted in both directions, since a classifier that called
/// the line code would also decline to wrap the bare mention on it.
/// spec: NS-49
#[test]
fn fix_treats_an_over_indented_continuation_line_as_prose() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    let original = "---\nname: cos-run\ndescription: runner\n---\n\
                    The certificate bundle callback is documented at length in\n\
                    \x20       the {{ns:cos-cert-setup}} skill, which also covers renewal.\n\n\
                    Rotation is covered in\n\
                    \x20       the cos-spec skill instead.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original.replace("the cos-spec skill", "the {{ns:cos-spec}} skill"),
        "the token on the continuation line must survive and the bare mention \
         on the other one must be wrapped"
    );
}

/// A `.markdown` file inside an item is markdown ([`namespace::is_markdown`],
/// NS-53), and `install` expands `{{ns:}}` tokens in every markdown file it
/// copies, so those tokens are live references there too. `--fix` recognizes
/// the extension through the same predicate `install` uses (rather than an
/// exact `.md` test), so it treats the file as prose and leaves the token
/// alone instead of stripping it into a bare name that no longer resolves
/// under a prefix.
/// spec: NS-24 NS-48 NS-53
#[test]
fn fix_keeps_prose_tokens_in_a_markdown_file_that_is_not_dot_md() {
    let sb = fixture();
    let doc = sb.source.join("skills/cos-run/REFERENCE.markdown");
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let original = "# Reference\n\nHand off to {{ns:cos-spec}} when done.\n";
    write(&doc, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&doc).unwrap(),
        original,
        "a prose token in a markdown file must survive whatever the extension"
    );
}

/// The companion the test above cannot be: "the file came back unchanged" is
/// also what a file `--fix` skipped entirely looks like (NS-54), so it passes
/// just as well if `is_markdown` stops recognizing the extension. This one
/// distinguishes the two by asking for a rewrite that only happens *inside*
/// markdown: a bare prose mention in a `.markdown` / `.mkd` / `.mdown` /
/// uppercase `.MD` file must be wrapped, while the same text in a file the
/// predicate rejects (`.mdx`, `.txt`, no extension at all) must not be.
/// spec: NS-53 NS-54 NS-24
#[test]
fn fix_wraps_a_bare_mention_in_every_markdown_extension_and_no_other() {
    let sb = fixture();
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let bare = "Hand off to cos-spec when done.\n";
    let wrapped = "Hand off to {{ns:cos-spec}} when done.\n";
    for name in ["A.markdown", "B.mkd", "C.mdown", "D.MD", "E.Markdown"] {
        write(&sb.source.join("skills/cos-run").join(name), bare);
    }
    // Rejected by the predicate: a near-miss extension, an unrelated text
    // extension, a bare extensionless name, and a dotfile whose leading dot is
    // not an extension.
    for name in ["F.mdx", "G.txt", "NOTES", ".mkd"] {
        write(&sb.source.join("skills/cos-run").join(name), bare);
    }

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    for name in ["A.markdown", "B.mkd", "C.mdown", "D.MD", "E.Markdown"] {
        assert_eq!(
            std::fs::read_to_string(sb.source.join("skills/cos-run").join(name)).unwrap(),
            wrapped,
            "{name} is markdown, so its bare mention must be wrapped"
        );
    }
    for name in ["F.mdx", "G.txt", "NOTES", ".mkd"] {
        assert_eq!(
            std::fs::read_to_string(sb.source.join("skills/cos-run").join(name)).unwrap(),
            bare,
            "{name} is not markdown, so --fix must not rewrite it (NS-54)"
        );
    }
}

/// A fenced block may open on the same line as a list marker. The hand-rolled
/// classifier only looked for a delimiter at the start of a line, so it read the
/// opener as prose and the real closer as an opener: the rest of the item became
/// a code block and every token below it was un-wrapped, the filed bug's exact
/// symptom. A CommonMark parse sees the block where the marker puts it.
/// spec: NS-47 NS-49
#[test]
fn fix_leaves_a_prose_token_after_a_marker_line_fence_untouched() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    let original = "---\nname: cos-run\ndescription: runner\n---\n\
                    Setup:\n\n\
                    - ```sh\n\
                    \x20 mind sync\n\
                    \x20 ```\n\n\
                    \x20 Then see the {{ns:cos-spec}} skill.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must leave the item's trailing prose token alone"
    );
}

/// A fence inside a blockquote is a fence, end to end. The quoted delimiter used
/// to be invisible, so the whole quoted block read as prose and wrapping
/// rewrote the bare sibling name inside the quoted sample: the sample then reads
/// wrong and expands to a prefixed name at install. Quoted code is code for both
/// passes, so the sample survives while the quoted prose around it is still
/// wrapped.
/// spec: NS-47
#[test]
fn fix_leaves_a_bare_name_inside_a_blockquoted_code_sample_alone() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    write(
        &skill,
        "---\nname: cos-run\ndescription: runner\n---\n\
         Quoting the install step:\n\n\
         > ```sh\n\
         > mind learn cos-spec\n\
         > ```\n\
         >\n\
         > Then read the cos-cert-setup skill.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        "---\nname: cos-run\ndescription: runner\n---\n\
         Quoting the install step:\n\n\
         > ```sh\n\
         > mind learn cos-spec\n\
         > ```\n\
         >\n\
         > Then read the {{ns:cos-cert-setup}} skill.\n",
        "the quoted code sample keeps its bare name; the quoted prose is wrapped"
    );
}

/// A `{{ns:}}` token written across a line break is a live reference at install
/// time (`expand` reads the file as a whole). The line-by-line wrapper swallowed
/// the opening line looking for `}}`, then wrapped the name on the next line
/// *inside* the token, producing `{{ns:\n{{ns:cos-spec}} }}`, which `install`
/// rejects as a bad reference: the source stops installing entirely. Asserted
/// through both binaries' worth of behavior -- the rewrite, and then a `learn`
/// of the rewritten source.
/// spec: NS-51
#[test]
fn fix_does_not_nest_a_token_inside_one_that_spans_a_line_break() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    let original = "---\nname: cos-run\ndescription: runner\n---\n\
                    Hand off to {{ns:\n\
                    cos-spec }} when the run finishes.\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let fixed = std::fs::read_to_string(&skill).unwrap();
    assert_eq!(
        fixed, original,
        "a token that spans a line break is copied verbatim, not wrapped into"
    );

    // The proof that the corruption mattered: the rewritten source still
    // installs, and the token expands to the prefixed name.
    let m = sb.mind(&["meld", &target, "--yes"]);
    assert!(m.success, "meld must succeed: {} {}", m.stdout, m.stderr);
    let l = sb.mind(&["learn", "cos:cos-run", "--yes"]);
    assert!(l.success, "learn must succeed: {} {}", l.stdout, l.stderr);
    let installed = std::fs::read_to_string(sb.mind_home.join("store/skill/cos:cos-run/SKILL.md"))
        .expect("installed skill");
    assert!(
        installed.contains("cos:cos-spec"),
        "the split token must still expand: {installed}"
    );
}
