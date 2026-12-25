use super::*;

// ---------------------------------------------------------------------------
// CLI-225: printed-remedy shell-quoting at commands/ and install.rs sites
// (the error.rs remedies were already covered by HOOK-106's tests).
// ---------------------------------------------------------------------------

#[test]
fn remeld_ignored_flags_note_shell_quotes_a_metachar_alias() {
    // spec: CLI-225 -- the re-meld ignored-flags note's `mind unmeld <name>`
    // remedy embeds the source-influenced `--namespace` alias. `validate_prefix`
    // rejects only path traversal, not shell metacharacters, so a `'`/`;`/
    // `$(...)` alias must be shell-quoted rather than spliced raw. Proven as a
    // real round trip: the printed command, tokenized as a shell would, must
    // unmeld exactly the aliased instance.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let alias = "it's; touch pwned; echo $(whoami)";
    let first = sb.mind(&["meld", &spec, "--namespace", alias, "--register-only"]);
    assert!(
        first.success,
        "first meld failed: {} {}",
        first.stdout, first.stderr
    );

    let again = sb.mind(&[
        "meld",
        &spec,
        "--namespace",
        alias,
        "--register-only",
        "--add-root",
        ".claude",
    ]);
    assert!(
        again.success,
        "a re-meld is not an error: {} {}",
        again.stdout, again.stderr
    );

    // The registered identity is `local/<base>/<repo>@<alias>` (STO-58): the
    // alias is a suffix, not the whole name, so the quoted form covers the
    // whole identity string.
    let source_name = format!("local/{}/agents@{alias}", sb.base_name());
    let quoted = shell_quote(&source_name);
    assert!(
        again.stdout.contains(&format!("mind unmeld {quoted}")),
        "the remedy must shell-quote the source identity: {}",
        again.stdout
    );
    assert!(
        !again.stdout.contains(&format!("mind unmeld {source_name}")),
        "the raw identity must never be spliced in unquoted: {}",
        again.stdout
    );

    let argv = remedy_argv(&again.stdout);
    let mut args: Vec<&str> = argv.iter().map(String::as_str).collect();
    // A piped run confirms the removal with `--yes` (CLI-259).
    args.push("--yes");
    let r = sb.mind(&args);
    assert!(
        r.success,
        "the round-tripped remedy must succeed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        sb.mind(&["recall", "--sources"])
            .stdout
            .contains("no sources melded"),
        "the round-tripped `mind unmeld` must have removed exactly the aliased instance"
    );
}

#[test]
fn learn_not_found_hint_shell_quotes_a_metachar_query() {
    // spec: CLI-225, CLI-179 -- the `mind probe <query>` hint on a `learn`
    // ItemNotFound echoes the user's own argument verbatim; shell-quote it
    // before printing so the pasteable remedy cannot inject.
    let sb = melded();
    let query = "a'; touch pwned; echo $(whoami)";
    let r = sb.mind(&["learn", query]);
    assert!(
        !r.success,
        "learn must fail for an unknown item: {}",
        r.stdout
    );

    let quoted = shell_quote(query);
    assert!(
        r.stderr.contains(&format!("mind probe {quoted}")),
        "the hint must shell-quote the query: {}",
        r.stderr
    );
    assert!(
        !r.stderr.contains(&format!("mind probe {query}")),
        "the raw query must never be spliced in unquoted: {}",
        r.stderr
    );
}

#[test]
fn unmeld_unlink_only_remaining_items_hint_shell_quotes_a_metachar_alias() {
    // spec: CLI-225, CLI-22 -- `unmeld --keep-items`'s "N item(s) remain
    // installed" note prints `mind forget '<source>#*'`; the source identity
    // must be shell-quoted, not framed in bare single quotes (a `'` in the
    // identity would otherwise break out of that frame). Proven as a real
    // round trip: the printed command actually forgets the leftover item.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let alias = "it's a source";
    assert!(
        sb.mind(&["meld", &spec, "--namespace", alias, "--register-only"])
            .success
    );
    // `--namespace` selects the instance by suffix match (CLI-5), but the note prints
    // the full registered identity `local/<base>/<repo>@<alias>` (STO-58).
    let source_name = format!("local/{}/agents@{alias}", sb.base_name());
    // `--namespace` also sets the effective namespace prefix, so `review`'s effective
    // name is `<alias>:review`, not the bare name; `*` installs every item
    // from the one melded source regardless of its prefix.
    let learn_all = sb.mind(&["learn", "*"]);
    assert!(
        learn_all.success,
        "learn * failed: {} {}",
        learn_all.stdout, learn_all.stderr
    );

    let r = sb.mind(&["unmeld", &source_name, "--keep-items", "--yes"]);
    assert!(r.success, "unmeld failed: {} {}", r.stdout, r.stderr);

    let quoted = shell_quote(&format!("{source_name}#*"));
    assert!(
        r.stdout.contains(&format!("mind forget {quoted}")),
        "the remedy must shell-quote the source identity: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains(&format!("mind forget '{source_name}#*'")),
        "the identity must never be framed in bare single quotes: {}",
        r.stdout
    );

    let argv = remedy_argv(&r.stdout);
    // The remedy names 3 items via a glob; append --yes so this round trip
    // can run non-interactively (unrelated to what CLI-225 proves: that the
    // glob/source identity itself parses back to exactly the intended items).
    let mut args: Vec<&str> = argv.iter().map(String::as_str).collect();
    args.push("--yes");
    let forget = sb.mind(&args);
    assert!(
        forget.success,
        "the round-tripped remedy must succeed: {} {}",
        forget.stdout, forget.stderr
    );
    assert!(
        !sb.mind(&["recall"]).stdout.contains("installed @"),
        "the round-tripped `mind forget` must have removed every item"
    );
}

#[test]
fn recall_not_installed_hint_shell_quotes_an_item_name_with_a_quote() {
    // spec: CLI-225 -- a re-meld's per-item listing (`source_status`, reached
    // via `meld <already-melded-source> --register-only`) prints `mind learn
    // '<kind:name>'` for each not-yet-installed item; the item's own name is
    // source content (only restricted against path separators/NUL,
    // `is_safe_item_name`), so a `'` in it must be shell-quoted before it
    // lands in the pasteable remedy.
    let sb = Sandbox::bare("quoteitems");
    sb.write_and_commit(
        "skills/rev'iew/SKILL.md",
        "---\ndescription: a quote-carrying item\n---\n# skill\n",
    );
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
    // Re-meld the already-registered source to reach `source_status`'s
    // per-item listing.
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "re-meld failed: {} {}", r.stdout, r.stderr);

    let quoted = shell_quote("skill:rev'iew");
    assert!(
        r.stdout.contains(&format!("mind learn {quoted}")),
        "the hint must shell-quote the item key: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains("mind learn 'skill:rev'iew'"),
        "the raw item key must never be framed in bare single quotes: {}",
        r.stdout
    );
}

#[test]
fn meld_declined_install_note_shell_quotes_a_metachar_alias() {
    // spec: CLI-225 -- the "skipped" note of a declined install prints `mind
    // learn '<source>#*'`; same rule as the unlink-only remaining-items hint,
    // at the `install_source_items` call site. Proven as a real round trip:
    // the printed command actually installs the item.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let alias = "it's; touch pwned";
    let r = sb.mind_tty(&["meld", &spec, "--namespace", alias], "n\n");
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("skipped; run"),
        "must note that nothing was installed: {}",
        r.stdout
    );

    let source_name = format!("local/{}/agents@{alias}", sb.base_name());
    let quoted = shell_quote(&format!("{source_name}#*"));
    assert!(
        r.stdout.contains(&format!("mind learn {quoted}")),
        "the note must shell-quote the source identity: {}",
        r.stdout
    );
    assert!(
        !r.stdout.contains(&format!("mind learn '{source_name}#*'")),
        "the identity must never be framed in bare single quotes: {}",
        r.stdout
    );

    let argv = remedy_argv(&r.stdout);
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    let learn = sb.mind(&args);
    assert!(
        learn.success,
        "the round-tripped remedy must succeed: {} {}",
        learn.stdout, learn.stderr
    );
    assert!(
        sb.mind(&["recall"]).stdout.contains("installed @"),
        "the round-tripped `mind learn` must have installed the item(s)"
    );
}

#[test]
fn curator_add_roots_warning_shell_quotes_a_metachar_nested_source_name() {
    // spec: CLI-225, DSC-60 -- the DSC-60 "apply add-roots yourself" hint
    // prints commands holding the nested source's identity and URL, which are
    // source-influenced (its local path's own basename) and must be
    // shell-quoted. Run as printed, they reach the added root's item.
    let nested = Sandbox::bare("it's a nested source");
    nested.write_and_commit(
        "skills/base/SKILL.md",
        "---\nname: base\ndescription: base skill\n---\n# base\n",
    );
    nested.write_and_commit(
        "contrib/skills/addon/SKILL.md",
        "---\nname: addon\ndescription: add-root contributed skill\n---\n# addon\n",
    );
    nested.write_and_commit(
        "mind.toml",
        "[source]\ndescription = \"onboarded\"\nroots = [\".\"]\n",
    );

    let registry = Sandbox::bare("addroot-registry-quote-test");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = \"{}\"\nadd-roots = [\"contrib\"]\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // The nested source's identity is `local/<base>/<name>` (see `link_name`
    // in tests/cli/item_link.rs for the same pattern); locate it from the
    // warning text itself rather than reconstructing it, since only the
    // fixture's own temp-dir basename is not under our control.
    assert!(
        r.stderr.contains("mind meld") && r.stderr.contains("--add-root"),
        "the DSC-60 warning must offer the consumer-side add-root remedy: {}",
        r.stderr
    );
    // Whatever identity the remedy names, it must appear shell-quoted:
    // extract the `mind meld <id> --add-root` command and confirm the
    // fixture's raw quote-carrying basename is not spliced in bare.
    let start = r.stderr.find("`mind unmeld ").expect("remedy present") + 1;
    let rest = &r.stderr[start..];
    let end = rest.find('`').unwrap_or(rest.len());
    let cmd = &rest[..end];
    assert!(
        cmd.contains(r"'\''"),
        "the nested source's quote-carrying name must be shell-quoted \
         (the '\\'' idiom must appear) in: {cmd:?}"
    );
    for part in cmd.replace("<dir>", "contrib").split("&&") {
        let argv = crate::shell_split(part.trim());
        let mut args: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
        // A piped `meld` needs an answer (CLI-306).
        if args[0] == "meld" {
            args.push("--register-only");
        }
        let r = registry.mind(&args);
        assert!(r.success, "{part}: {} {}", r.stdout, r.stderr);
    }
    let probe = registry.mind(&["probe"]).stdout;
    assert!(probe.contains("skill:addon"), "{probe}");
}
