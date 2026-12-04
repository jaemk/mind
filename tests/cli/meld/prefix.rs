use super::*;

#[test]
fn meld_as_prefixes_names_links_and_refs() {
    // spec: CLI-13, NS-1, NS-2
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--as", "jk"]).success);

    let probe = sb.mind(&["probe"]);
    assert!(probe.stdout.contains("skill:jk:review"), "{}", probe.stdout);
    assert!(probe.stdout.contains("agent:jk:dev"), "{}", probe.stdout);
    // The bare names must not appear.
    assert!(!probe.stdout.contains("skill:review"), "{}", probe.stdout);

    // Install under the prefixed name; symlink lands at the prefixed location.
    assert!(sb.mind(&["learn", "jk:review"]).success);
    let link = sb.claude_home.join("skills/jk:review");
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("namespace:jk"),
        "{}",
        sources.stdout
    );
}

#[test]
fn meld_namespace_flag_sets_prefix_and_as_alias_still_works() {
    // spec: CLI-159 - `--namespace` (short `-n`) is the renamed `--as`; both set
    // the source's namespace. `--as` is retained as a hidden deprecated alias.
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    // --namespace sets the prefix; items install under jk:<bare>.
    assert!(sb.mind(&["meld", &spec, "--namespace", "jk"]).success);
    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:jk:review"),
        "--namespace must set prefix: {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("skill:review"),
        "bare name must not appear when prefixed: {}",
        probe.stdout
    );

    // Verify the short form -N also works (a separate sandbox to avoid
    // re-meld collision).
    // spec: CLI-163 - -N is the new short form for --namespace on meld.
    let sb2 = Sandbox::new();
    let spec2 = sb2.source_spec();
    assert!(sb2.mind(&["meld", &spec2, "-N", "zz"]).success);
    let probe2 = sb2.mind(&["probe"]);
    assert!(
        probe2.stdout.contains("skill:zz:review"),
        "-N short form must set prefix: {}",
        probe2.stdout
    );

    // Verify the hidden --as alias still works identically.
    let sb3 = Sandbox::new();
    let spec3 = sb3.source_spec();
    assert!(sb3.mind(&["meld", &spec3, "--as", "qq"]).success);
    let probe3 = sb3.mind(&["probe"]);
    assert!(
        probe3.stdout.contains("skill:qq:review"),
        "--as deprecated alias must still set prefix: {}",
        probe3.stdout
    );
}

#[test]
fn review_namespace_flag_evaluates_under_prefix() {
    // spec: CLI-159, CLI-163 - `review --namespace <prefix>` (short `-N`) evaluates
    // the source under that prospective prefix; `--as` is a hidden deprecated alias.
    let sb = Sandbox::new();
    let spec = sb.source_spec();

    // --namespace accepted (same behavior as former --as).
    let r = sb.mind(&["review", &spec, "--namespace", "jk"]);
    assert!(
        r.success,
        "review --namespace must exit 0 for clean source: {} {}",
        r.stdout, r.stderr
    );

    // Short -N accepted (CLI-163: -n is reserved for --dry-run).
    let r2 = sb.mind(&["review", &spec, "-N", "jk"]);
    assert!(
        r2.success,
        "review -N must exit 0 for clean source: {} {}",
        r2.stdout, r2.stderr
    );
    assert_eq!(
        r.stdout, r2.stdout,
        "-N must be the same flag as --namespace"
    );
    // The prefix is really applied: a bare sibling name in prose is only a
    // hazard once a prefix is in effect, so the same source reviews differently
    // with and without it.
    sb.write_and_commit(
        "agents/dev.md",
        "---\nname: dev\ndescription: dev agent\n---\nAsk review to check the diff.\n",
    );
    let plain = sb.mind(&["review", &spec]);
    let prefixed = sb.mind(&["review", &spec, "--namespace", "jk"]);
    assert!(
        prefixed.stdout.contains("unguarded-reference"),
        "the prefixed review must flag the bare sibling name: {}",
        prefixed.stdout
    );
    assert!(
        !plain.stdout.contains("unguarded-reference"),
        "without a prefix the same prose is not a hazard: {}",
        plain.stdout
    );
}

#[test]
fn meld_with_ssh_config_still_melds_a_local_source() {
    // spec: CLI-19 - `ssh = true` makes meld prefer SSH for https remotes, but a
    // local path is never rewritten, so a local-path meld still works and the
    // recorded URL stays the local path (no git@ rewrite).
    let sb = Sandbox::new();
    write(&sb.mind_home.join("config.toml"), "ssh = true\n");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec]);
    assert!(
        r.success,
        "ssh-config meld of a local source should succeed: {}",
        r.stderr
    );
    let json = std::fs::read_to_string(sb.mind_home.join("sources.json")).unwrap();
    assert!(
        json.contains(&spec),
        "a local source URL must be unchanged under ssh=true: {json}"
    );
    assert!(
        !json.contains("git@"),
        "a local path must not be rewritten to git@: {json}"
    );
}
