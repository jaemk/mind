use super::*;

/// NS-52 through `review`'s own output. `Cell::LinkSyntax` deliberately has no
/// `NsContext` of its own -- it maps onto `Path`, so the advisory reads "in a
/// path" -- and nothing but this asserts that the mapping reaches the user.
/// Every token here sits in a different part of a link (destination, reference
/// label, definition label, definition title), and `--fix` must take all four
/// back out without the wrapping pass putting any of them back.
/// spec: NS-52 NS-24
#[test]
fn review_reports_a_token_in_link_syntax_as_a_path_and_fix_removes_it() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    write(
        &skill,
        "---\nname: cos-http\ndescription: http client\n---\n\
         Read [the notes]({{ns:cos-spec}}.md) and [more][{{ns:cos-spec}}].\n\n\
         [{{ns:cos-spec}}]: https://example.com/x \"{{ns:cos-cert-setup}} notes\"\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(r.success, "review must exit 0: {} {}", r.stdout, r.stderr);
    assert_eq!(
        r.stdout.matches("in a path").count(),
        4,
        "every part of a link but its text reports as a path: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("{{ns:cos-spec}} in a path"),
        "the destination and the labels: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("{{ns:cos-cert-setup}} in a path"),
        "the definition's title too: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("in a code span") && !r.stdout.contains("in a code block"),
        "link syntax is not code: {}",
        r.stdout
    );

    let f = sb.mind(&["review", &target, "--fix"]);
    assert!(f.success, "{} {}", f.stdout, f.stderr);
    let fixed = "---\nname: cos-http\ndescription: http client\n---\n\
                 Read [the notes](cos-spec.md) and [more][cos-spec].\n\n\
                 [cos-spec]: https://example.com/x \"cos-cert-setup notes\"\n";
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        fixed,
        "--fix un-wraps link syntax and wrapping must not put it back"
    );
    let f2 = sb.mind(&["review", &target, "--fix"]);
    assert!(f2.success, "{} {}", f2.stdout, f2.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        fixed,
        "--fix must settle after one pass"
    );
}

/// The wrapping direction of NS-52 over one document carrying every link
/// spelling at once, pinned byte for byte. A link's visible text is the prose
/// wrapping is meant to reach; everything else it is made of is syntax, and a
/// rewrite there breaks the link in the author's working tree. The shapes the
/// unit tests could not compose -- a link in a table cell, a link in a
/// blockquote, an angle-bracket destination, an image, a code span inside link
/// text -- are all here together, so an interaction between them fails this.
/// spec: NS-52 INIT-5
#[test]
fn fix_wraps_only_the_visible_text_of_every_link_spelling() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    write(
        &skill,
        "---\nname: cos-http\ndescription: http client\n---\n\
         See [the cos-spec notes](cos-spec.md) and ![a shot](<a cos-spec shot.png>).\n\n\
         | step | link |\n\
         |---|---|\n\
         | one | [the cos-spec guide](cos-spec.md) |\n\n\
         > Quoted [cos-spec] shortcut, and [the cos-spec page][cos-spec].\n\n\
         Mail <cos-spec@example.com> or read [the `cos-spec` command](x.md).\n\n\
         [cos-spec]: https://example.com/x \"the cos-cert-setup notes\"\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let expected = "---\nname: cos-http\ndescription: http client\n---\n\
         See [the {{ns:cos-spec}} notes](cos-spec.md) and ![a shot](<a cos-spec shot.png>).\n\n\
         | step | link |\n\
         |---|---|\n\
         | one | [the {{ns:cos-spec}} guide](cos-spec.md) |\n\n\
         > Quoted [cos-spec] shortcut, and [the {{ns:cos-spec}} page][cos-spec].\n\n\
         Mail <cos-spec@example.com> or read [the `cos-spec` command](x.md).\n\n\
         [cos-spec]: https://example.com/x \"the cos-cert-setup notes\"\n";
    assert_eq!(std::fs::read_to_string(&skill).unwrap(), expected);
    let r2 = sb.mind(&["review", &target, "--fix"]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        expected,
        "--fix must not re-dirty the file"
    );
}

/// The BOM fix in the combination a Windows editor actually produces: a BOM and
/// CRLF together. The frontmatter read has to strip three bytes and then track
/// one extra byte per line, and the field it protects is the `name:` NS-24 calls
/// untouchable; `description:` is not, so its sibling mention is wrapped too
/// (NS-56). Driven through the binary, so discovery reading the item and the
/// classifier reading the same file have to agree about where its frontmatter
/// is, and so the display-vs-store ordering (NS-56) is proven end to end:
/// `--fix` wraps `description:`, `probe` still shows the flattened bare name
/// (`namespace::flatten_display`), and the installed store copy has the fully
/// expanded (prefixed) name.
/// spec: NS-47 NS-24 NS-56
#[test]
fn fix_keeps_the_frontmatter_of_a_bom_prefixed_crlf_file() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-spec/SKILL.md");
    write(
        &skill,
        "\u{feff}---\r\nname: cos-spec\r\ndescription: hands off to cos-cert-setup\r\n\
         ---\r\n# spec\r\n\r\nSee the cos-cert-setup skill.\r\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(
        std::fs::read_to_string(&skill).unwrap(),
        "\u{feff}---\r\nname: cos-spec\r\ndescription: hands off to {{ns:cos-cert-setup}}\r\n\
         ---\r\n# spec\r\n\r\nSee the {{ns:cos-cert-setup}} skill.\r\n",
        "name: survives the BOM; description: and the body mention are both wrapped"
    );
    // The premise of the fix, asserted rather than assumed: `frontmatter.rs`
    // strips the same BOM (DSC-23), so this file really is an item mind
    // discovers, describes and installs. If it were not, protecting its
    // frontmatter would be protecting nothing.
    let m = sb.mind(&["meld", &target, "--yes"]);
    assert!(m.success, "meld must succeed: {} {}", m.stdout, m.stderr);
    let p = sb.mind(&["probe", "cos-spec", "--no-tui"]);
    assert!(p.success, "{} {}", p.stdout, p.stderr);
    assert!(
        p.stdout.contains("hands off to cos-cert-setup"),
        "discovery reads the BOM-prefixed frontmatter, and the token `--fix` \
         wrapped it into is flattened back to the bare name for display: {}",
        p.stdout
    );
    assert!(
        !p.stdout.contains("{{ns:"),
        "the raw token must never leak into the catalog display: {}",
        p.stdout
    );
    let l = sb.mind(&["learn", "cos:cos-spec", "--yes"]);
    assert!(l.success, "learn must succeed: {} {}", l.stdout, l.stderr);
    let installed = std::fs::read_to_string(sb.mind_home.join("store/skill/cos:cos-spec/SKILL.md"))
        .expect("installed skill");
    assert!(
        installed.contains("name: cos-spec\r\n"),
        "the declared name is installed unprefixed and untouched: {installed}"
    );
    assert!(
        installed.contains("description: hands off to cos:cos-cert-setup\r\n"),
        "the description token expands fully (prefixed) in the installed copy: {installed}"
    );
    assert!(
        installed.contains("See the cos:cos-cert-setup skill."),
        "and the body token the fix created expands: {installed}"
    );
    // `probe` above is one display surface; `recall` is the other. It reads the
    // description back out of the manifest (recorded at install from the
    // catalog) rather than out of the file, so it is a second, independent read
    // that would leak the raw token if the flatten sat only on the path `probe`
    // happens to take. (`dump` emits no item description at all, so it is not a
    // third surface however NS-56 once read it.)
    let rc = sb.mind(&["recall", "cos:cos-spec"]);
    assert!(rc.success, "{} {}", rc.stdout, rc.stderr);
    assert!(
        rc.stdout.contains("hands off to cos-cert-setup") && !rc.stdout.contains("{{ns:"),
        "recall must show the flattened description: {}",
        rc.stdout
    );
}

/// Characterization, not endorsement: `review --fix` passes the *whole* sibling
/// set to the wrapper, including the item's own name, so an item that names
/// itself in its own prose (a `# name` heading is the common shape) has that
/// mention wrapped. `init-source --template` removes the item's own name first
/// (`commands/`), so the two wrappers disagree about self-mentions. This is
/// pre-existing and not part of the NS-46/NS-47 change, but it is the same file
/// rewrite, so it is pinned here rather than left undetected.
/// spec: NS-24
#[test]
fn fix_wraps_an_items_own_name_in_its_own_prose() {
    let sb = fixture();
    let skill = sb.source.join("skills/cos-http/SKILL.md");
    write(
        &skill,
        "---\nname: cos-http\ndescription: http client\n---\n\
         # cos-http\n\n\
         Body text.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target, "--fix"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let fixed = std::fs::read_to_string(&skill).unwrap();
    assert!(
        fixed.contains("# {{ns:cos-http}}"),
        "the heading is rewritten to a token: {fixed}"
    );
    assert!(
        fixed.contains("name: cos-http"),
        "frontmatter is still untouched: {fixed}"
    );
}

// ---------------------------------------------------------------------------
// CLI-223: a `{{...}}` token that RESOLVES in a non-markdown item file is
// still inert (it never expands there), and review must not stay silent
// about it the way it used to.
// ---------------------------------------------------------------------------

/// A `{{tools:detect}}` token that names a real sibling tool -- i.e. one that
/// `expand_paths` resolves successfully -- but sits in a bundled `.sh` file
/// gets an `inert-token` advisory: the token would resolve if the file were
/// markdown, but no token family expands outside markdown (NS-53), so it is
/// left literal at install and silently breaks the script at runtime. Before
/// this check, review only flagged an UNRESOLVED token here (`bad-reference`)
/// and said nothing about a resolvable one, which is the exact case this
/// advisory exists to catch.
/// spec: CLI-223
#[test]
fn inert_token_in_a_non_markdown_file_is_advisory() {
    let sb = fixture();
    write(&sb.source.join("tools/detect/detect"), "#!/bin/sh\n");
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n# Runner\n",
    );
    let script = sb.source.join("skills/cos-run/run.sh");
    write(&script, "#!/bin/sh\n{{tools:detect}} --scan\n");

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(
        r.success,
        "advisory-only run must exit 0: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("[inert-token]"),
        "a resolvable token in a non-markdown file must still be flagged \
         inert: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("run.sh"),
        "the advisory must name the file: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("{{tools:detect}}"),
        "the advisory must name the token: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("markdown only"),
        "the advisory must say tokens expand in markdown only: {}",
        r.stdout
    );
    // The script itself is never rewritten (NS-54): `--fix` only reports here.
    let r2 = sb.mind(&["review", &target, "--fix"]);
    assert!(r2.success, "{} {}", r2.stdout, r2.stderr);
    assert_eq!(
        std::fs::read_to_string(&script).unwrap(),
        "#!/bin/sh\n{{tools:detect}} --scan\n",
        "--fix must never rewrite a non-markdown file"
    );
}

/// The identical resolvable token, in a markdown file, expands normally and is
/// not flagged `inert-token`: the whole point of the advisory is that the
/// token never reaches install here, so it must not fire where the token
/// actually does expand.
/// spec: CLI-223
#[test]
fn inert_token_in_a_markdown_file_is_not_flagged() {
    let sb = fixture();
    write(&sb.source.join("tools/detect/detect"), "#!/bin/sh\n");
    write(
        &sb.source.join("skills/cos-run/SKILL.md"),
        "---\nname: cos-run\ndescription: runner\n---\n\
         Run {{tools:detect}} --scan.\n",
    );

    let target = sb.source_spec();
    let r = sb.mind(&["review", &target]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        !r.stdout.contains("[inert-token]"),
        "the same token in a markdown file expands there, so it must not be \
         flagged inert: {}",
        r.stdout
    );
}
