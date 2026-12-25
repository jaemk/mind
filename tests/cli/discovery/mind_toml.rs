use super::*;

#[test]
fn an_unprefixed_source_shipping_a_colon_name_is_warned_about() {
    // spec: DSC-99
    // `:` is legal in an item name (CMD-2/CMD-6 recommend it for a command
    // group) but illegal in a prefix (NS-72), so an unprefixed source can spell
    // a name that is indistinguishable from a prefixed source's item. Naming it
    // at scan is the only detection available.
    let sb = Sandbox::bare("forged-namespace");
    sb.write_and_commit(
        "commands/acme:deploy.md",
        "---\ndescription: deploy the thing\n---\n# deploy\n",
    );
    let meld = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(meld.success, "the item is still offered: {}", meld.stderr);
    assert!(
        meld.stderr.contains("acme:deploy") && meld.stderr.contains("no namespace prefix"),
        "meld must warn that an unprefixed source spelled a namespace: {}",
        meld.stderr
    );

    let learn = sb.mind(&["learn", "command:acme:deploy", "--dry-run"]);
    assert!(learn.success, "{}", learn.stderr);
    assert!(
        learn.stderr.contains("no namespace prefix"),
        "learn must warn over the closure it would install: {}",
        learn.stderr
    );

    let probe = sb.mind(&["probe"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(
        probe.stdout.contains("command:acme:deploy"),
        "the name installs as written, warning or not: {}",
        probe.stdout
    );
    // spec: DSC-101 -- the scan never writes the warning: `probe` re-scans on
    // its ~1s TUI poll tick, so a scan-time stderr line would repeat forever
    // and land in the alternate screen.
    assert!(
        !probe.stderr.contains("no namespace prefix"),
        "a read-only surface must not warn: {}",
        probe.stderr
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        !recall.stderr.contains("no namespace prefix"),
        "a read-only surface must not warn: {}",
        recall.stderr
    );

    // A source that IS prefixed produces the same shape legitimately, and must
    // not be warned about.
    let prefixed = Sandbox::bare("real-namespace");
    prefixed.write_and_commit("mind.toml", "[source]\nnamespace = \"acme\"\n");
    prefixed.write_and_commit(
        "commands/deploy.md",
        "---\ndescription: deploy the thing\n---\n# deploy\n",
    );
    let sb2 = Sandbox::bare("consumer");
    assert!(
        sb2.mind(&["meld", &prefixed.source_spec(), "--register-only"])
            .success
    );
    let probe2 = sb2.mind(&["probe"]);
    assert!(
        probe2.stdout.contains("command:acme:deploy"),
        "the prefixed source produces the same effective name: {}",
        probe2.stdout
    );
    assert!(
        !probe2.stderr.contains("no namespace prefix"),
        "a real prefix must not be warned about: {}",
        probe2.stderr
    );
}

#[test]
fn dsc93_does_not_soften_a_top_level_meld_of_a_missing_sources_tree_path() {
    // spec: DSC-93 CLI-213
    // DSC-93's predicate is "a non-existent path inside mind's own sources
    // tree", which is a shape a user can also type at the top level -- pasting
    // a clone path out of a `recall`/`introspect` message, say. The skip is
    // deliberately scoped to `[discover].sources` entries, where the path was
    // MISRESOLVED by DSC-92 rather than chosen. At the top level the same path
    // must still be the hard error CLI-213 promises, not a warning: the user
    // named this source, so "it isn't there" is the answer they asked for, and
    // a warn-and-continue would exit 0 having registered nothing.
    let sb = Sandbox::bare("dsc93-toplevel");
    let inside = sb
        .mind_home
        .join("sources/local/someone/never-cloned")
        .to_string_lossy()
        .into_owned();
    let r = sb.mind(&["meld", &inside, "--register-only"]);
    assert!(
        !r.success,
        "a top-level meld of a missing path inside the sources tree must still \
         hard-fail: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("not a directory"),
        "the failure must name the missing path: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains("resolves inside mind's own sources tree"),
        "the DSC-93 skip rationale must not be applied to a path the user named \
         directly: {}",
        r.stderr
    );
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains("never-cloned"),
        "nothing may be registered: {}",
        sources.stdout
    );
}

#[test]
fn meld_resolves_a_curated_relative_nested_source_against_the_curator_not_the_cwd() {
    // spec: DSC-92 -- the only coverage was a direct `MindToml::load` unit
    // test; nothing proved the rewrite reaches the real `meld` walk. The
    // curator declares `source = "../explicit"` (the shape
    // examples/super-source ships) and the meld runs from a cwd that is NOT the
    // curator's parent, so a cwd-relative resolution finds nothing and the
    // nested source is silently never registered.
    let sb = Sandbox::bare("curator");
    nested_repo(&sb.base.join("explicit"), "greet");
    sb.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"../explicit\"\n",
    );

    // Stand somewhere whose PARENT is not the curator's parent, so a
    // cwd-relative reading of `../explicit` cannot accidentally land on the
    // right directory. (A cwd of `<base>/anything` would: `../explicit` from
    // there is `<base>/explicit` by coincidence.)
    let elsewhere = sb.base.join("far/away");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(
        !elsewhere.join("../explicit").is_dir(),
        "the decoy cwd must not resolve '../explicit' to anything"
    );
    let spec = sb.source_spec();
    let r = sb.mind_cwd(&["meld", &spec, "--register-only"], &elsewhere);
    assert!(
        r.success,
        "melding the curator must succeed: {} {}",
        r.stdout, r.stderr
    );

    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("explicit"),
        "the relative nested source must be registered even though the consumer stood elsewhere: \
         {}\nmeld stderr: {}",
        sources.stdout,
        r.stderr
    );
    // ...and it is the curator's real sibling, so its item is discoverable.
    let recall = sb.mind(&["recall"]);
    assert!(
        recall.stdout.contains("greet"),
        "the nested source's item must be offered: {}",
        recall.stdout
    );
}

#[test]
fn sync_rewalk_resolves_a_newly_curated_relative_nested_source_against_the_curator() {
    // spec: DSC-92 DSC-57 -- the second of the three call sites the statement
    // says the read-site fix covers "with no per-caller change needed": a
    // nested entry added to the curator AFTER the initial meld is picked up by
    // `sync`'s re-walk, and must resolve against the curator too.
    let sb = Sandbox::bare("curator-sync");
    nested_repo(&sb.base.join("first"), "alpha");
    sb.write_and_commit("mind.toml", "[[discover.sources]]\nsource = \"../first\"\n");

    // See the meld test above: the cwd's parent must not be the curator's
    // parent, or a cwd-relative reading of `../second` would land correctly by
    // coincidence and the test would pass with the DSC-92 rewrite removed.
    let elsewhere = sb.base.join("far/away");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let spec = sb.source_spec();
    assert!(
        sb.mind_cwd(&["meld", &spec, "--register-only"], &elsewhere)
            .success
    );

    // Curator gains a second relative nested source.
    nested_repo(&sb.base.join("second"), "beta");
    sb.write_and_commit(
        "mind.toml",
        "[[discover.sources]]\nsource = \"../first\"\n[[discover.sources]]\nsource = \"../second\"\n",
    );

    let s = sb.mind_cwd(&["sync"], &elsewhere);
    assert!(s.success, "sync must succeed: {} {}", s.stdout, s.stderr);

    let sources = sb.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("second"),
        "sync's re-walk must register the newly curated relative nested source: {sources}\n\
         sync stdout: {}",
        s.stdout
    );
}

#[test]
fn init_source_oversized_pre_existing_mind_toml_is_refused() {
    // spec: DSC-91 -- `init-source` refuses a pre-existing mind.toml over the
    // metadata cap, end to end. Proven with a lowered cap rather than an 8 MiB
    // fixture: a 1-byte cap must refuse even a tiny mind.toml. This does NOT
    // isolate init-source's own pre-read (the catalog scan's load of the same
    // file would refuse it too); that read is pinned by the unit test
    // `commands::tests::init_source_pre_read_of_mind_toml_is_capped`.
    let sb = Sandbox::new();
    let repo = sb.base.join("authoring");
    write(
        &repo.join("mind.toml"),
        "[source]\ndescription = \"small\"\n",
    );
    let dir = repo.to_str().unwrap();

    let r = sb.mind(&["init-source", dir, "--max-metadata-size", "1"]);
    assert!(
        !r.success,
        "a 1-byte cap must refuse init-source's read of an existing mind.toml: {} {}",
        r.stdout, r.stderr
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("mind.toml"),
        "error must name mind.toml: {combined}"
    );
}

#[test]
fn probe_surfaces_frontmatter_descriptions() {
    // spec: DSC-2, DSC-20
    let sb = melded();
    let r = sb.mind(&["probe"]);
    assert!(r.success);
    assert!(
        r.stdout.contains("Review the diff for bugs"),
        "expected skill description in probe output: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("Implements a spec with tests"),
        "{}",
        r.stdout
    );
}

#[test]
fn mind_toml_is_authoritative_and_overrides_link_and_description() {
    // spec: DSC-3, DSC-32, STO-2
    let sb = Sandbox::new();
    // A rule in a non-conventional location, declared explicitly with a custom
    // link target and description override.
    sb.write_and_commit(
        "guidelines/style.md",
        "---\ndescription: from frontmatter\n---\n# house style\n",
    );
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[source]\n",
            "description = \"a test library\"\n\n",
            "[[items]]\n",
            "kind = \"rule\"\n",
            "name = \"style\"\n",
            "path = \"guidelines/style.md\"\n",
            "link = \"rules/custom-style.md\"\n",
            "description = \"override wins\"\n",
        ),
    );
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    // Authoritative: only the declared item is visible; convention dirs are not scanned.
    let probe = sb.mind(&["probe"]);
    assert!(probe.stdout.contains("rule:style"), "{}", probe.stdout);
    assert!(!probe.stdout.contains("skill:review"), "{}", probe.stdout);
    // Description override beats frontmatter.
    assert!(probe.stdout.contains("override wins"), "{}", probe.stdout);
    assert!(
        !probe.stdout.contains("from frontmatter"),
        "{}",
        probe.stdout
    );

    // [source].description surfaces in `recall --sources`.
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("a test library"),
        "{}",
        sources.stdout
    );

    // Custom link target is honored.
    assert!(sb.mind(&["learn", "style"]).success);
    let link = sb.claude_home.join("rules/custom-style.md");
    let meta = std::fs::symlink_metadata(&link).expect("custom link should exist");
    assert!(meta.file_type().is_symlink());
}

#[test]
fn mind_toml_discover_globs_find_items() {
    // spec: DSC-33, DSC-3
    let sb = Sandbox::new();
    sb.write_and_commit(
        "packages/foo/SKILL.md",
        "---\ndescription: a glob-found skill\n---\n# foo\n",
    );
    sb.write_and_commit(
        "mind.toml",
        "[discover]\nskills = { include = [\"packages/*/SKILL.md\"] }\n",
    );
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let probe = sb.mind(&["probe"]);
    assert!(probe.stdout.contains("skill:foo"), "{}", probe.stdout);
    assert!(
        probe.stdout.contains("a glob-found skill"),
        "{}",
        probe.stdout
    );
    // Convention scanning is off, so the conventional skill is absent.
    assert!(!probe.stdout.contains("skill:review"), "{}", probe.stdout);
}

#[test]
fn mind_toml_discover_exclude_drops_matches() {
    // spec: DSC-37
    let sb = Sandbox::new();
    sb.write_and_commit(
        "packages/foo/SKILL.md",
        "---\ndescription: foo\n---\n# foo\n",
    );
    sb.write_and_commit(
        "packages/internal-x/SKILL.md",
        "---\ndescription: internal\n---\n# internal\n",
    );
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[discover.skills]\n",
            "include = [\"packages/*/SKILL.md\"]\n",
            "exclude = [\"packages/internal-*/SKILL.md\"]\n",
        ),
    );
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let probe = sb.mind(&["probe"]);
    assert!(probe.stdout.contains("skill:foo"), "{}", probe.stdout);
    assert!(
        !probe.stdout.contains("skill:internal-x"),
        "{}",
        probe.stdout
    );
}
