use super::*;

// ---------------------------------------------------------------------------
// What else the same rewrite pass does to prose it decides is prose
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Outside-in third pass: constructs the parser swap did not exercise
// ---------------------------------------------------------------------------

/// One file carrying the constructs no earlier test drove -- an HTML block, a
/// table, an autolink, a nested blockquote, a heading with a closing hash
/// sequence, a hard line break, and a tight list -- each with a prose token
/// beside it. None of them is code, so `--fix` must return the file byte for
/// byte and must flag nothing. A single misread of any one of them deletes the
/// token next to it, which is the filed bug's exact symptom reached through a
/// construct nobody tested.
/// spec: NS-46 NS-47 NS-48 NS-49
#[test]
fn fix_leaves_prose_tokens_beside_untested_constructs_untouched() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    let original = "---\nname: cos-run\ndescription: runner\n---\n\
                    ## Runner ##\n\n\
                    <div align=\"center\">\n\
                    Set up with {{ns:cos-cert-setup}}.\n\
                    </div>\n\n\
                    | step | note |\n\
                    |---|---|\n\
                    | one | see {{ns:cos-spec}} |\n\
                    | two | and `mind sync` |\n\n\
                    Docs live at <https://example.com/docs>, see {{ns:cos-spec}}.\n\n\
                    > > ```sh\n\
                    > > mind learn cos-spec\n\
                    > > ```\n\
                    >\n\
                    > Then read {{ns:cos-cert-setup}}.\n\n\
                    A wrapped line\\\n\
                    continues into {{ns:cos-spec}} here.\n\n\
                    - tight {{ns:cos-spec}}\n\
                    - items {{ns:cos-cert-setup}}\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("misplaced-reference"),
        "no token here is misplaced: {}",
        r.stdout
    );
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "--fix must leave the file byte for byte identical"
    );
}

/// The wrapping direction over the same constructs: a bare sibling name inside
/// a blockquoted fence and inside a table cell's code span stays bare, while the
/// mentions in the surrounding prose are wrapped. Pinned byte for byte, because
/// a wrap in a code sample corrupts the sample and then expands to a prefixed
/// name at install.
/// spec: INIT-5 NS-46 NS-47
#[test]
fn fix_wraps_prose_beside_those_constructs_without_touching_their_code() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    write(
        &skill,
        "---\nname: cos-run\ndescription: runner\n---\n\
         | step | note |\n\
         |---|---|\n\
         | one | see cos-spec |\n\
         | two | run `mind learn cos-spec` |\n\n\
         > > ```sh\n\
         > > mind learn cos-spec\n\
         > > ```\n\
         >\n\
         > Then read cos-cert-setup.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        "---\nname: cos-run\ndescription: runner\n---\n\
         | step | note |\n\
         |---|---|\n\
         | one | see {{ns:cos-spec}} |\n\
         | two | run `mind learn cos-spec` |\n\n\
         > > ```sh\n\
         > > mind learn cos-spec\n\
         > > ```\n\
         >\n\
         > Then read {{ns:cos-cert-setup}}.\n",
        "the cell's prose and the quoted prose are wrapped; both code samples \
         keep their bare names"
    );
}

/// A non-markdown file's tokens never expand (NS-53), so `--fix` reports them
/// rather than rewriting (NS-54) -- the reverse of the old behavior, which
/// treated the file as all code and silently un-wrapped every token in it. The
/// file must come back byte for byte identical, and the token the structure
/// map can see (the one not sitting on what a CommonMark parse reads as a
/// fence-open line -- a pre-existing, unrelated limitation of that map) is
/// reported with the literal "will not expand" wording rather than the
/// misplaced-in-code wording used inside a markdown file.
/// spec: NS-24 NS-47 NS-53 NS-54
#[test]
fn fix_never_rewrites_a_non_markdown_file() {
    let sb = fixture();
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    let original = "#!/bin/sh\n\
                    # hand off to {{ns:cos-spec}}\n\
                    echo cos-cert-setup\n\
                    cat <<'EOF'\n\
                    ```{{ns:cos-spec}}\n\
                    EOF\n";
    write(&script, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        original,
        "--fix must never rewrite a non-markdown file (NS-54)"
    );
    assert!(
        r.stdout
            .contains("will not expand here; tokens expand in markdown only"),
        "the token must be reported, not silently fixed: {}",
        r.stdout
    );
}

/// A link reference definition and a reference label are markdown syntax, not
/// prose, but the structure map calls everything that is not a code block or a
/// code span prose, so wrapping rewrites them. The rewritten file no longer
/// resolves the reference and renders a literal `[{{ns:name}}]`, which is a
/// destructive rewrite of the author's working tree.
/// spec: NS-24 NS-52 INIT-5
#[test]
fn fix_leaves_link_reference_syntax_alone() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    let original = "---\nname: cos-http\ndescription: http client\n---\n\
                    Read the [certificate notes][cos-spec] first.\n\n\
                    [cos-spec]: https://example.com/notes\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        original,
        "a link label is syntax, not prose"
    );
}

/// `frontmatter.rs` strips a UTF-8 BOM before its delimiter check (DSC-23), so
/// a BOM-prefixed SKILL.md is a valid item mind reads normally. The `--fix`
/// classifier's own frontmatter pre-pass does not strip it, so the whole file
/// parses as markdown and the frontmatter becomes an ordinary block whose text
/// wrapping rewrites -- including the `name:` field NS-24 names as the one place
/// wrapping must never touch. `description:` is not that field, so its sibling
/// mention IS wrapped (NS-56) -- the BOM strip must still hold up under that.
/// spec: NS-24 NS-47 NS-56
#[test]
fn fix_keeps_the_frontmatter_of_a_bom_prefixed_file() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-spec/SKILL.md");
    let original = "\u{feff}---\nname: cos-spec\ndescription: hands off to cos-cert-setup\n\
                    ---\n# spec\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        "\u{feff}---\nname: cos-spec\ndescription: hands off to {{ns:cos-cert-setup}}\n\
         ---\n# spec\n",
        "name: survives the BOM; description: is wrapped"
    );
}

/// NS-56 makes every frontmatter field other than `name:` wrappable. But
/// `description:` is the only frontmatter field that is free prose; the others
/// mind itself reads are *structured* and are parsed from the SOURCE file, not
/// from the expanded store copy:
///
/// * `requires:` is a list of item refs (DEP-4/DEP-5) `catalog/` reads from
///   the source frontmatter and `install.rs` validates before staging.
/// * `build:`/`install:` are shell commands run verbatim (HOOK/TOOL) taken from
///   the same source frontmatter.
///
/// Wrapping a sibling name inside any of those writes a token into a field
/// nothing ever expands, which is destruction, not templating: the dependency
/// stops resolving and the hook runs a literal `{{ns:...}}`. `--fix` must leave
/// them alone.
/// spec: NS-56 NS-24 DEP-4
#[test]
fn fix_never_wraps_a_structured_frontmatter_field() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-run/SKILL.md");
    let original = "---\nname: cos-run\n\
                    description: runner\n\
                    requires: skill:cos-spec\n\
                    build: make cos-cert-setup\n\
                    ---\n# Runner\n";
    write(&skill, original);

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let after = std::fs::read_to_string(&skill).unwrap();

    // Stated as the consequence first: whatever `--fix` wrote, the source it
    // just rewrote must still install. A token in `requires:` is read straight
    // out of the source frontmatter and never expanded, so wrapping one turns a
    // resolvable dependency into a `BadReference`.
    let m = sb.mind(&["meld", &target, "--yes"]);
    assert!(
        m.success,
        "the source `--fix` just rewrote must still meld: {} {} (file is now:\n{after})",
        m.stdout, m.stderr
    );
    let l = sb.mind(&["learn", "cos:cos-run", "--yes"]);
    assert!(
        l.success,
        "the `requires:` entry must still resolve after --fix: {} {} (file is now:\n{after})",
        l.stdout, l.stderr
    );

    assert!(
        after.contains("requires: skill:cos-spec\n"),
        "a `requires:` entry is an item ref, not prose: {after}"
    );
    assert!(
        after.contains("build: make cos-cert-setup\n"),
        "a `build:` value is a shell command, not prose: {after}"
    );
}
