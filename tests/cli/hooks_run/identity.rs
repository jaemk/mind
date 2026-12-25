use super::*;

// ---------------------------------------------------------------------------
// HOOK-105: exact-source-identity precedence over the `#`-split heuristic --
// reaches an item-link instance's source-level hooks by its own `#<path>`
// identity, and leaves ordinary item-ref resolution (including the triple-`#`
// form for an item inside a link instance) unregressed.
// ---------------------------------------------------------------------------

/// `hooks list <link-instance-identity>` -- where the identity itself carries
/// a `#<path>` suffix (LNK-4) -- reaches the instance's SOURCE-level hooks
/// declared in the linked repo's root `mind.toml`, instead of being misread as
/// an item ref (`source=local/.../repo`, `name=<path>`) that matches nothing.
#[test]
fn hooks_list_link_instance_identity_reaches_source_hooks() {
    // spec: HOOK-105
    let sb = Sandbox::new("link-repo");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"link setup\"\n",
            "run = \"echo link-setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: review skill\n---\n# review\n",
    );

    // Register the item-link instance (LNK-6): `learn <url>` registers and
    // installs the single linked skill; the instance's own identity is
    // `local/<base>/<repo>#skills/review` (LNK-4).
    let r = sb.mind(&["learn", &sb.link("tree/main/skills/review")]);
    assert!(r.success, "learn <url> failed: {}\n{}", r.stdout, r.stderr);

    let identity = sb.link_identity("skills/review");

    // Before HOOK-105, this target would be misparsed as an item ref
    // (source="local/base/repo", name="skills/review") matching no installed
    // item, and error NotInstalled.
    let r = sb.mind(&["hooks", "list", &identity]);
    assert!(
        r.success,
        "hooks list <link-identity> should reach the source target: {}\n{}",
        r.stdout, r.stderr
    );
    let out = r.stdout;
    assert!(
        out.contains("source:"),
        "should be read as a source target, not an item ref: {out}"
    );
    assert!(
        out.contains("echo link-setup-ran"),
        "the instance's declared source hook must be listed: {out}"
    );
}

/// A plain `<source>#<item>` target that does NOT exactly match any
/// registered source identity still resolves as an item ref: the HOOK-105
/// exact-match check must not swallow ordinary item targets.
#[test]
fn hooks_list_plain_source_hash_item_still_resolves_as_item() {
    // spec: HOOK-105
    let sb = Sandbox::new("plain-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"widget\"\n",
            "path = \"skills/widget\"\n",
            "install = \"echo widget-installed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/widget/SKILL.md",
        "---\ndescription: widget\n---\n# widget\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "widget", "--accept-hooks=install,update,uninstall"]);
    assert!(r.success, "learn: {}", r.stderr);

    // "plain-src#widget" is not itself a registered source identity (the
    // registered source's identity is just "plain-src"), so it must resolve
    // as an item ref, exactly as before HOOK-105.
    let r = sb.mind(&["hooks", "list", "plain-src#widget"]);
    assert!(
        r.success,
        "hooks list <source>#<item> must still resolve as an item ref: {}\n{}",
        r.stdout, r.stderr
    );
    let out = r.stdout;
    assert!(
        out.contains("item:"),
        "should be read as an item target, not a source: {out}"
    );
    assert!(
        out.contains("echo widget-installed"),
        "the item's install hook should be listed: {out}"
    );
}

/// The triple-`#` form `<link-identity>#<item>` (the link instance's own
/// `#<path>` identity plus the item-ref separator) still resolves as an item
/// ref for that item, not as the source: HOOK-105's exact-match check only
/// fires when the WHOLE target matches a registered source identity, so
/// appending `#<item>` to it must fall through to ordinary item-ref parsing.
#[test]
fn hooks_list_item_inside_link_instance_still_resolves_as_item() {
    // spec: HOOK-105
    let sb = Sandbox::new("link-item-repo");
    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: review skill\n---\n# review\n",
    );
    let r = sb.mind(&["learn", &sb.link("tree/main/skills/review")]);
    assert!(r.success, "learn <url> failed: {}\n{}", r.stdout, r.stderr);

    let identity = sb.link_identity("skills/review");
    let target = format!("{identity}#review");

    let r = sb.mind(&["hooks", "list", &target]);
    assert!(
        r.success,
        "hooks list <link-identity>#<item> should resolve as an item ref: {}\n{}",
        r.stdout, r.stderr
    );
    let out = r.stdout;
    assert!(
        out.contains("item:"),
        "should be read as an item target, not a source: {out}"
    );
}

/// `hooks run` (not just `hooks list`) against a link-instance identity also
/// reaches and executes the instance's SOURCE-level hooks. `resolve_hook_target`
/// (HOOK-105) is shared by both entry points, but only `list` was exercised
/// above; this confirms `run` actually resolves AND runs the hook rather than
/// just resolving to the right branch.
#[test]
fn hooks_run_link_instance_identity_reaches_and_runs_source_hooks() {
    // spec: HOOK-105
    let sb = Sandbox::new("link-run-repo");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"link setup\"\n",
            "run = \"touch link-setup.sentinel\"\n",
            "event = \"install\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: review skill\n---\n# review\n",
    );

    let r = sb.mind(&["learn", &sb.link("tree/main/skills/review")]);
    assert!(r.success, "learn <url> failed: {}\n{}", r.stdout, r.stderr);

    let identity = sb.link_identity("skills/review");

    // Before HOOK-105, this would be misparsed as an item ref
    // (source="local/.../repo", name="skills/review") and error NotInstalled,
    // never reaching the source-level hook runner.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        &identity,
    ]);
    assert!(
        r.success,
        "hooks run <link-identity> should run the source's install hook: {}\n{}",
        r.stdout, r.stderr
    );

    // A link instance is always a cloned snapshot (never a linked working
    // tree, per LNK-4), so the hook ran in the source's clone under
    // mind_home/sources/, not sb.source itself.
    let sentinel = find_sentinel(&sb.mind_home, "link-setup.sentinel");
    assert!(
        sentinel.is_some(),
        "the instance's install hook should have run in its clone dir: {}\n{}",
        r.stdout,
        r.stderr
    );
}

/// The triple-`#` composed form also resolves correctly through `hooks run`,
/// not just `hooks list`: it must run against the ITEM (using its installed
/// store location, HOOK-102), not be misread as the link instance's source.
#[test]
fn hooks_run_item_inside_link_instance_resolves_as_item_not_source() {
    // spec: HOOK-105
    let sb = Sandbox::new("link-item-run-repo");
    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: review skill\n---\n# review\n",
    );
    let r = sb.mind(&["learn", &sb.link("tree/main/skills/review")]);
    assert!(r.success, "learn <url> failed: {}\n{}", r.stdout, r.stderr);

    let identity = sb.link_identity("skills/review");
    let target = format!("{identity}#review");

    let r = sb.mind(&["hooks", "run", "--event", "install", &target]);
    assert!(
        r.success,
        "hooks run <link-identity>#<item> should resolve and run as an item ref: {}\n{}",
        r.stdout, r.stderr
    );
    let out = r.stdout;
    // The item declares no install hooks, so the item-hook runner's "no hooks
    // declared" note names the ITEM key, confirming item resolution (not a
    // source run, which would print "running install hook ... for <source>"
    // or "no install hooks declared for source ...").
    assert!(
        out.contains("no install hooks declared for skill:review"),
        "should resolve to the installed item skill:review, not the source: {out}"
    );
    assert!(
        !out.contains("no install hooks declared for source"),
        "must not be misread as a source target: {out}"
    );
}

/// An `@alias`-suffixed source identity (no `#`, STO-58) as a `hooks`/`hooks
/// list` target resolves as a source. `@alias` carries no `#`, so the ordinary
/// no-`#`-is-source heuristic already covers it, but the exact-match check
/// added for HOOK-105 runs unconditionally first: this confirms it still finds
/// the aliased identity and does not regress this pre-existing case.
#[test]
fn hooks_list_alias_suffixed_source_identity_resolves_as_source() {
    // spec: HOOK-105
    let sb = Sandbox::new("alias-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"alias setup\"\n",
            "run = \"echo alias-setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );

    let r = sb.mind(&[
        "meld",
        "--namespace",
        "jk",
        &sb.source_spec(),
        "--register-only",
    ]);
    assert!(r.success, "meld --namespace: {}\n{}", r.stdout, r.stderr);

    let identity = format!(
        "local/{}/{}@jk",
        sb.base.file_name().unwrap().to_string_lossy(),
        sb.source.file_name().unwrap().to_string_lossy(),
    );

    let r = sb.mind(&["hooks", "list", &identity]);
    assert!(
        r.success,
        "hooks list <alias-identity> should resolve as a source: {}\n{}",
        r.stdout, r.stderr
    );
    let out = r.stdout;
    assert!(
        out.contains("source:"),
        "should be read as a source target: {out}"
    );
    assert!(
        out.contains("echo alias-setup-ran"),
        "the aliased source's declared hook must be listed: {out}"
    );
}

/// A target that contains `#` but matches NO registered source (by exact
/// string or by the ordinary split) and names no installed item still takes
/// the ordinary item-ref error path -- a clean `NotInstalled`/`ItemNotFound`
/// failure, not a panic and not a misreported "source not found".
#[test]
fn hooks_list_unknown_hash_target_errors_cleanly_as_item_not_found() {
    // spec: HOOK-105
    let sb = Sandbox::new("unknown-hash-src");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "list", "totally/unknown-repo#ghost-item"]);
    assert!(
        !r.success,
        "an unresolvable #-target must fail, not succeed: {}\n{}",
        r.stdout, r.stderr
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("'totally/unknown-repo#ghost-item' is not installed"),
        "should be the ordinary item-ref error, not a source-not-found misreport: {combined}"
    );
    assert!(!combined.contains("panic"), "must not panic: {combined}");
}

/// An installed item its source has since dropped is not "not installed": the
/// error says what happened and names the command that removes it.
#[test]
fn hooks_run_on_an_item_its_source_dropped_says_so() {
    // spec: HOOK-102
    let sb = Sandbox::new("dropped-item");
    sb.write_and_commit("skills/gone/SKILL.md", "---\ndescription: g\n---\n# gone\n");
    sb.write_and_commit("skills/kept/SKILL.md", "---\ndescription: k\n---\n# kept\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    crate::common::git(&sb.source, &["rm", "-rq", "skills/gone"]);
    crate::common::git(&sb.source, &["commit", "-qm", "drop"]);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}", r.stderr);

    for event in ["install", "build"] {
        let r = sb.mind(&["hooks", "run", "dropped-item#gone", "--event", event]);
        assert!(!r.success, "{event}: {}", r.stdout);
        assert!(
            r.stderr.contains("no longer offers 'skill:gone'")
                && r.stderr.contains("`mind forget 'skill:gone'`")
                && !r.stderr.contains("is not installed"),
            "{event}: {}",
            r.stderr
        );
    }
    let r = sb.mind(&["forget", "skill:gone"]);
    assert!(r.success, "the named command must work: {}", r.stderr);
}

/// Leading/trailing whitespace around a link-instance identity target is
/// trimmed before the exact-match check (HOOK-105 spec: "the whole target
/// string, trimmed"), so it still resolves as a source.
#[test]
fn hooks_list_link_instance_identity_with_surrounding_whitespace_still_matches() {
    // spec: HOOK-105
    let sb = Sandbox::new("ws-link-repo");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"link setup\"\n",
            "run = \"echo link-setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\ndescription: review skill\n---\n# review\n",
    );
    let r = sb.mind(&["learn", &sb.link("tree/main/skills/review")]);
    assert!(r.success, "learn <url> failed: {}\n{}", r.stdout, r.stderr);

    let identity = sb.link_identity("skills/review");
    let padded = format!("  {identity}\t\n");

    let r = sb.mind(&["hooks", "list", &padded]);
    assert!(
        r.success,
        "hooks list <padded link-identity> should still resolve as a source: {}\n{}",
        r.stdout, r.stderr
    );
    let out = r.stdout;
    assert!(
        out.contains("source:"),
        "whitespace-padded exact identity should still be read as a source target: {out}"
    );
    assert!(
        out.contains("echo link-setup-ran"),
        "the instance's declared source hook must be listed: {out}"
    );
}

// ---------------------------------------------------------------------------
// HOOK-105: genuine ambiguity between a registered source identity and the
// item-ref reading of the same string, and its two disambiguation escapes.
// ---------------------------------------------------------------------------

/// When a target string exactly matches BOTH a registered source's identity
/// AND, under the ordinary `#`-split heuristic, an installed item, `hooks
/// list` must error naming both disambiguated forms rather than silently
/// picking the source the way the exact-match check alone would.
#[test]
fn hooks_target_exactly_matching_source_and_item_errors_ambiguous() {
    // spec: HOOK-105
    let sb = Sandbox::new("amb-src");
    // A root-level skill directory `dev/SKILL.md`, declared via an explicit
    // mind.toml item so its bare (and effective) name is exactly `dev` --
    // matching the basename a link straight into the same root-level path
    // carries as its own identity suffix.
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"dev\"\n",
            "path = \"dev\"\n",
        ),
    );
    sb.write_and_commit("dev/SKILL.md", "---\ndescription: dev skill\n---\n# dev\n");

    // Register the link instance FIRST (register-only, nothing installed yet),
    // so the NS-43 cross-source collision check has nothing to conflict with:
    // its identity is exactly "local/<base>/amb-src#dev" -- spelled
    // identically to the item-ref reading of that string (source
    // "local/<base>/amb-src", item "dev").
    let r = sb.mind(&["meld", &sb.link("tree/main/dev"), "--register-only"]);
    assert!(r.success, "link meld: {}\n{}", r.stdout, r.stderr);

    // Now plain meld + install: registers source "local/<base>/amb-src" with
    // skill:dev installed under it. No collision yet (the link installed
    // nothing), so this succeeds even non-interactively.
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // The link instance also offers its own catalog item named `dev` (LNK-7),
    // so a bare `learn dev` would itself be ambiguous across the two sources;
    // qualify by source so this installs from the PLAIN source only.
    let r = sb.mind(&[
        "learn",
        "amb-src#dev",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    let ambiguous = sb.link_identity("dev");

    let r = sb.mind(&["hooks", "list", &ambiguous]);
    assert!(
        !r.success,
        "an exact source/item collision must error, not silently resolve: {}\n{}",
        r.stdout, r.stderr
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("ambiguous"),
        "must say ambiguous: {combined}"
    );
    assert!(
        combined.contains(&ambiguous),
        "must name the ambiguous target: {combined}"
    );
    assert!(
        combined.contains(&format!("source:{ambiguous}")),
        "must name the source-targeting escape: {combined}"
    );
    assert!(
        combined.contains("skill:dev"),
        "must name the kind-qualified item escape: {combined}"
    );

    // `hooks run` (not just `hooks list`) must also refuse the ambiguous
    // target rather than picking a winner.
    let r = sb.mind(&[
        "hooks",
        "run",
        "--event",
        "install",
        "--accept-hooks=install,update,uninstall",
        &ambiguous,
    ]);
    assert!(
        !r.success,
        "hooks run must also refuse the ambiguous target: {}\n{}",
        r.stdout, r.stderr
    );
}

/// The same identity-colliding setup as above, but WITHOUT installing the
/// colliding item: the target then matches only the registered source, and
/// resolves as a source exactly as before HOOK-105's ambiguity check existed
/// (the ambiguity check must not fire when there is no actual collision).
#[test]
fn hooks_target_source_only_match_resolves_as_source() {
    // spec: HOOK-105
    let sb = Sandbox::new("src-only");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"root setup\"\n",
            "run = \"echo root-setup-ran\"\n",
            "event = \"install\"\n",
        ),
    );
    sb.write_and_commit("dev/SKILL.md", "---\ndescription: dev skill\n---\n# dev\n");

    // Only the link instance is registered; the repo's plain source is never
    // melded, so no item named `dev` is ever installed anywhere.
    let r = sb.mind(&["learn", &sb.link("tree/main/dev")]);
    assert!(r.success, "learn <url>: {}\n{}", r.stdout, r.stderr);

    let identity = sb.link_identity("dev");
    let r = sb.mind(&["hooks", "list", &identity]);
    assert!(
        r.success,
        "an unambiguous exact source match must still resolve as a source: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("source:"),
        "must be read as a source target: {}",
        r.stdout
    );
}

/// A target containing `#` that does not exactly name any registered source
/// (so it can never collide) but does resolve to an installed item is read as
/// an item, exactly as before HOOK-105.
#[test]
fn hooks_target_item_only_match_resolves_as_item() {
    // spec: HOOK-105
    let sb = Sandbox::new("item-only");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"widget\"\n",
            "path = \"skills/widget\"\n",
            "install = \"echo widget-installed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/widget/SKILL.md",
        "---\ndescription: widget\n---\n# widget\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    let r = sb.mind(&["learn", "widget", "--accept-hooks=install,update,uninstall"]);
    assert!(r.success, "learn: {}", r.stderr);

    // "item-only#widget" is not the registered source's identity (that is
    // just "item-only"), so it can only resolve as an item ref.
    let r = sb.mind(&["hooks", "list", "item-only#widget"]);
    assert!(
        r.success,
        "must resolve as an item ref: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("item:"),
        "must be read as an item target: {}",
        r.stdout
    );
}

/// The kind-qualified escape (`<source>#<kind>:<name>`) disambiguates toward
/// the item even when the plain form of the same target is ambiguous: it
/// never equals a registered source's exact identity (identities carry no
/// `kind:` segment), so it always falls through to ordinary item-ref parsing.
#[test]
fn hooks_target_kind_qualified_escape_forces_item_resolution() {
    // spec: HOOK-105
    let sb = Sandbox::new("amb-kind-esc");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"dev\"\n",
            "path = \"dev\"\n",
            "install = \"echo dev-installed\"\n",
        ),
    );
    sb.write_and_commit("dev/SKILL.md", "---\ndescription: dev skill\n---\n# dev\n");

    let r = sb.mind(&["meld", &sb.link("tree/main/dev"), "--register-only"]);
    assert!(r.success, "link meld: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // Qualify by source: the link instance also offers a catalog item named
    // `dev` (LNK-7), so a bare `learn dev` would itself be ambiguous.
    let r = sb.mind(&[
        "learn",
        "amb-kind-esc#dev",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    // The plain identity string is ambiguous (as pinned above); the
    // kind-qualified form is not, since it never matches a registered source.
    let source_part = format!(
        "local/{}/{}",
        sb.base.file_name().unwrap().to_string_lossy(),
        sb.source.file_name().unwrap().to_string_lossy(),
    );
    let escaped = format!("{source_part}#skill:dev");

    let r = sb.mind(&["hooks", "list", &escaped]);
    assert!(
        r.success,
        "the kind-qualified escape must resolve unambiguously: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("item:"),
        "must be read as an item target: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("echo dev-installed"),
        "must list the installed item's own hook: {}",
        r.stdout
    );
}

/// The `source:` escape disambiguates toward the source even when the plain
/// form of the same target is ambiguous: it always forces the source reading,
/// bypassing both the exact-match check and the ambiguity check.
#[test]
fn hooks_target_source_prefix_escape_forces_source_resolution() {
    // spec: HOOK-105
    let sb = Sandbox::new("amb-src-esc");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"dev\"\n",
            "path = \"dev\"\n",
        ),
    );
    sb.write_and_commit("dev/SKILL.md", "---\ndescription: dev skill\n---\n# dev\n");

    let r = sb.mind(&["meld", &sb.link("tree/main/dev"), "--register-only"]);
    assert!(r.success, "link meld: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);
    // Qualify by source: the link instance also offers a catalog item named
    // `dev` (LNK-7), so a bare `learn dev` would itself be ambiguous.
    let r = sb.mind(&[
        "learn",
        "amb-src-esc#dev",
        "--accept-hooks=install,update,uninstall",
    ]);
    assert!(r.success, "learn: {}", r.stderr);

    let identity = sb.link_identity("dev");
    let escaped = format!("source:{identity}");

    let r = sb.mind(&["hooks", "list", &escaped]);
    assert!(
        r.success,
        "the source: escape must resolve unambiguously: {}\n{}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("source:"),
        "must be read as a source target: {}",
        r.stdout
    );
}
