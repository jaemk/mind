use super::*;

// --- managed policy enforcement (POL-*) ------------------------------------
//
// The policy is injected via $MIND_POLICY_FILE, which `Policy::load` honors only
// when no system policy file exists at the fixed per-OS path (POL-2). The test
// environment has no such system file, so the env var is authoritative here.
// Non-policy tests above never set MIND_POLICY_FILE, so they stay unmanaged
// (POL-4 inert). A local path-melded source's identity is `local/<base>/<name>`
// (see source.rs make_source / Sandbox::base_name), where <base> is the dynamic
// temp-dir name; the allow patterns below use `local/*/<name>` so the single
// segment wildcard matches that base deterministically without hardcoding it.

/// Build an un-onboarded nested source (no mind.toml) whose items live under a
/// `pkg/` subdir, so default convention discovery (repo root) finds nothing but a
/// curator-supplied `roots = ["pkg"]` does. It carries a `stable` branch (for a
/// curator follow-branch pin) holding the same content. Returns the sandbox.
fn make_unonboarded_nested(name: &str) -> Sandbox {
    let sb = Sandbox::bare(name);
    // An item under pkg/ only: the repo root holds no skills/agents/rules dir, so
    // a root-only scan discovers nothing.
    write(
        &sb.source.join("pkg/skills/widget/SKILL.md"),
        "---\nname: widget\ndescription: A curated widget skill\n---\n# widget\n",
    );
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "pkg layout"]);
    // A stable branch at this same content, so a follow-branch pin resolves.
    git(&sb.source, &["branch", "stable"]);
    sb
}

#[test]
fn curator_applies_follow_branch_roots_and_hook_when_nested_has_no_mind_toml() {
    // spec: DSC-59 DSC-60 DSC-61
    // A super-source curates an un-onboarded nested source (no mind.toml of its
    // own), supplying follow-branch, roots, and a hook. All three apply: the
    // nested source's pin is recorded as follow-branch, roots govern discovery
    // (the pkg-only item is found), and the hook runs.
    let nested = make_unonboarded_nested("widgets");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             roots = [\"pkg\"]\n\n\
             [[discover.sources.hooks]]\n\
             run = \"touch curated-hookran\"\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&[
        "meld",
        &spec,
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // DSC-61: roots applied -> the pkg-only item is discovered.
    let probe = registry.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:widget"),
        "curator roots must govern discovery so the pkg-only item is found: {}",
        probe.stdout
    );

    // DSC-61: follow-branch applied -> the nested source's recorded pin is
    // follow-branch=stable. (The registry super-source itself has no pin
    // directive, so a follow-branch/stable pin can only be the nested source's.)
    let json = read_sources_json(&registry);
    assert!(
        json.contains("follow-branch") && json.contains("stable"),
        "the nested source's pin must be recorded as follow-branch=stable: {json}"
    );

    // DSC-61: the hook ran in the nested source's clone (a follow-branch pin
    // snapshots a local source under the sources tree).
    let nested_clone = registry
        .mind_home
        .join("sources/local")
        .join(nested.base_name())
        .join("widgets");
    let marker = nested_clone.join("curated-hookran");
    assert!(
        marker.exists(),
        "the curator-supplied hook must have run in the nested clone: {} missing",
        marker.display()
    );
    // The hook command is recorded against the nested source.
    assert!(
        json.contains("touch curated-hookran"),
        "the curator hook command must be recorded on the nested source: {json}"
    );
}

#[test]
fn curator_values_ignored_with_warning_when_nested_has_mind_toml() {
    // spec: DSC-59 DSC-60 DSC-65
    // DSC-65: the curator's pin directive is AUTHORITATIVE and applies even when
    // the nested source ships its own mind.toml. DSC-60: the gated fields (roots
    // and hooks) are still suppressed when the source has a mind.toml, and the
    // warning fires only because those gated fields are present.
    let nested = make_unonboarded_nested("onboarded");
    // The nested source onboards with a mind.toml declaring its own roots (the
    // repo root), which closes the gate. It still ships the pkg-only item,
    // which a root scan won't find.
    nested.write_and_commit(
        "mind.toml",
        "[source]\ndescription = \"onboarded\"\nroots = [\".\"]\n",
    );
    // Point stable at the onboarded commit so the curator follow-branch can apply.
    git(&nested.source, &["branch", "-f", "stable"]);

    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             roots = [\"pkg\"]\n\n\
             [[discover.sources.hooks]]\n\
             run = \"touch curated-hookran\"\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&[
        "meld",
        &spec,
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // DSC-60: a warning fires because roots/hooks are gated and suppressed.
    // The warning must mention the source name and "ignored"; it need NOT mention
    // the pin (DSC-65 exempts the pin from the warning).
    assert!(
        r.stderr.contains("declares its own discovery or hooks")
            && r.stderr.contains("ignored")
            && r.stderr.contains("onboarded"),
        "a DSC-60 warning must be emitted naming the onboarded source: {}",
        r.stderr
    );
    // This curator entry has no `add-roots`, so the actionable add-roots hint
    // must not be appended (it would be misleading advice for a suppression
    // caused by `roots`/hooks, not `add-roots`).
    assert!(
        !r.stderr.contains("--add-root"),
        "no add-roots hint should be printed when the curator entry set no \
         add-roots: {}",
        r.stderr
    );

    let json = read_sources_json(&registry);
    // DSC-65: the curator follow-branch IS now applied (authoritative). The nested
    // source's recorded pin must be follow-branch=stable, NOT the default branch.
    assert!(
        json.contains("follow-branch") && json.contains("stable"),
        "the curator follow-branch must apply (authoritative DSC-65), recorded as follow-branch=stable: {json}"
    );
    // The suppressed roots: the pkg-only item is not discovered (a root scan of
    // the onboarded source finds nothing under the repo root). Roots are gated.
    let probe = registry.mind(&["probe"]);
    assert!(
        !probe.stdout.contains("skill:widget"),
        "the curator roots must be suppressed: the pkg-only item must not appear: {}",
        probe.stdout
    );
    // The suppressed hook: it never ran and is not recorded. Hooks are gated.
    let nested_clone = registry
        .mind_home
        .join("sources/local")
        .join(nested.base_name())
        .join("onboarded");
    assert!(
        !nested_clone.join("curated-hookran").exists(),
        "the curator hook must be suppressed (no marker)"
    );
    assert!(
        !json.contains("touch curated-hookran"),
        "the curator hook command must not be recorded when suppressed: {json}"
    );
}

#[test]
fn curator_add_roots_applied_when_nested_has_no_mind_toml() {
    // spec: DSC-88 -- a curator's `add-roots` on a `[discover].sources` entry
    // composes with an un-onboarded nested source's convention discovery,
    // exactly like `roots`/`flat-skills`/hooks (DSC-59/DSC-61), when the nested
    // source ships no mind.toml of its own.
    let nested = Sandbox::bare("addroot-widgets");
    nested.write_and_commit(
        "skills/base/SKILL.md",
        "---\nname: base\ndescription: base skill\n---\n# base\n",
    );
    // Only reachable via the curator's add-roots entry.
    nested.write_and_commit(
        "contrib/skills/addon/SKILL.md",
        "---\nname: addon\ndescription: add-root contributed skill\n---\n# addon\n",
    );
    let registry = Sandbox::bare("addroot-registry");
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

    let probe = registry.mind(&["probe"]).stdout;
    assert!(
        probe.contains("skill:base"),
        "the base item (plain convention scan) must be discovered: {probe}"
    );
    assert!(
        probe.contains("skill:addon"),
        "curator add-roots must apply when the nested source has no mind.toml: {probe}"
    );
}

#[test]
fn curator_add_roots_applied_when_nested_mind_toml_has_only_metadata() {
    // spec: DSC-60 DSC-88 -- a nested mind.toml with only `[source]` metadata
    // declares no discovery or hooks of its own, so the gate stays open: the
    // curator's add-roots composes, with no "ignored" warning.
    let nested = Sandbox::bare("addroot-metadata");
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
        "[source]\ndescription = \"onboarded\"\nnamespace = \"md\"\n",
    );
    let registry = Sandbox::bare("addroot-registry-metadata");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = \"{}\"\nadd-roots = [\"contrib\"]\n",
            nested.source_spec()
        ),
    );
    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);
    assert!(
        !r.stderr.contains("ignored"),
        "no DSC-60 warning: {}",
        r.stderr
    );
    let probe = registry.mind(&["probe"]).stdout;
    assert!(
        probe.contains("base") && probe.contains("addon"),
        "the curator add-roots must apply: {probe}"
    );
}

#[test]
fn curator_add_roots_ignored_with_warning_when_nested_has_mind_toml() {
    // spec: DSC-60 DSC-88 -- a curator-supplied `add-roots` on a nested source
    // that ships its own mind.toml must be GATED exactly like
    // roots/flat-skills/hooks, not composed unconditionally (contrast the
    // direct-consumer `meld --add-root`, DSC-84, which is never gated). Without
    // this gate a curator could reach an item its author deliberately did not
    // export via an authoritative mind.toml (DSC-3): this is the C16 fix. A
    // mind.toml declaring its own `roots` closes the gate; convention scanning
    // of that root still finds `base`.
    let nested = Sandbox::bare("addroot-onboarded");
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

    let registry = Sandbox::bare("addroot-registry-gated");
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

    // DSC-60: a warning fires because add-roots is a gated field and is present.
    assert!(
        r.stderr.contains("declares its own discovery or hooks")
            && r.stderr.contains("ignored")
            && r.stderr.contains("onboarded"),
        "a DSC-60 warning must be emitted naming the onboarded source: {}",
        r.stderr
    );
    // The suppression of a curator's `add-roots` can silently install fewer
    // items than before; the warning must be actionable, not just a notice:
    // it names `add-roots` explicitly and points at the un-gated consumer
    // escape (`meld --add-root`, DSC-84) that reaches the same items.
    assert!(
        r.stderr.contains("add-roots")
            && r.stderr.contains("mind meld")
            && r.stderr.contains("--add-root")
            && r.stderr.contains("not gated"),
        "the DSC-60 warning must tell the consumer they can apply add-roots \
         themselves with `mind meld <source> --add-root <dir>`: {}",
        r.stderr
    );

    let probe = registry.mind(&["probe"]).stdout;
    assert!(
        probe.contains("skill:base"),
        "the base item (plain convention scan) must still be discovered: {probe}"
    );
    assert!(
        !probe.contains("skill:addon"),
        "curator add-roots must be gated (ignored) when the nested source ships \
         its own mind.toml: {probe}"
    );
}

#[test]
fn consumer_pin_flag_overrides_curator_follow_branch() {
    // spec: DSC-61
    // DSC-41 precedence: a consumer `meld` pin flag still wins over a curator
    // follow-branch. The effective pin is `consumer_pin.or(curator_follow_pin)`,
    // so a consumer flag on a direct meld of the (otherwise curator-adopted)
    // un-onboarded source must record the consumer pin, not the curator branch.
    //
    // The un-onboarded source carries a `stable` branch (what a curator would
    // pin via follow-branch) and a `v1` tag (the consumer's explicit choice).
    // Melding it directly with --pin tag=v1 must record the tag pin: the consumer
    // flag wins. (A nested meld passes no consumer pin, so the curator branch is
    // what applies there; the apply test covers that positive path.)
    let nested = make_unonboarded_nested("pinned");
    git(&nested.source, &["tag", "v1"]);
    let spec = nested.source_spec();

    let r = nested.mind(&["meld", &spec, "--pin", "tag=v1", "--register-only"]);
    assert!(r.success, "meld --pin tag= should succeed: {}", r.stderr);
    let json = read_sources_json(&nested);
    assert!(
        json.contains("\"kind\": \"tag\"") && json.contains("v1"),
        "a consumer pin flag must win and record a tag pin: {json}"
    );
    assert!(
        !json.contains("follow-branch"),
        "a consumer pin flag must override any follow-branch (no follow-branch pin recorded): {json}"
    );
}

#[test]
fn curator_empty_roots_list_discovers_nothing() {
    // spec: DSC-59 DSC-61
    // A curator `roots = []` (explicit empty list) is distinct from unset roots:
    // it scans zero roots, mirroring the source-level DSC-50/DSC-53 semantics.
    // The un-onboarded nested source's only item lives under pkg/, so with an
    // empty roots list nothing is discovered -- and crucially this differs from
    // omitting roots entirely (which would fall back to the repo root and still
    // find nothing here, so to make the empty-list behavior load-bearing we put
    // an item at the REPO ROOT too: an unset/repo-root scan would find it, while
    // an explicit empty list must scan nothing and find neither.)
    let nested = make_unonboarded_nested("emptyroots");
    // Add a root-level item. A repo-root scan (unset roots) would find this; an
    // explicit empty roots list must not.
    nested.write_and_commit(
        "skills/toplevel/SKILL.md",
        "---\nname: toplevel\ndescription: A root-level skill\n---\n# toplevel\n",
    );

    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             roots = []\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // An explicit empty roots list scans nothing: neither the pkg item nor the
    // root-level item is discovered.
    let probe = registry.mind(&["probe"]);
    assert!(
        !probe.stdout.contains("skill:widget"),
        "empty curator roots must scan nothing (pkg item must not appear): {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("skill:toplevel"),
        "empty curator roots must scan nothing, not even the repo root (toplevel must not appear): {}",
        probe.stdout
    );
}

#[test]
fn curator_hooks_do_not_leak_across_nested_entries() {
    // spec: DSC-59 DSC-61
    // Two un-onboarded nested sources, each with its own
    // `[[discover.sources.hooks]]`. Each entry's CuratedConfig is independent, so
    // a given nested source must run ONLY its own hook -- never the sibling
    // entry's. A leak would run both hooks in one clone.
    let first = make_unonboarded_nested("alpha");
    let second = make_unonboarded_nested("beta");

    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             roots = [\"pkg\"]\n\n\
             [[discover.sources.hooks]]\n\
             run = \"touch alpha-marker\"\n\n\
             [[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             roots = [\"pkg\"]\n\n\
             [[discover.sources.hooks]]\n\
             run = \"touch beta-marker\"\n",
            first.source_spec(),
            second.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&[
        "meld",
        &spec,
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    let alpha_clone = registry
        .mind_home
        .join("sources/local")
        .join(first.base_name())
        .join("alpha");
    let beta_clone = registry
        .mind_home
        .join("sources/local")
        .join(second.base_name())
        .join("beta");

    // Each entry ran exactly its own hook in its own clone.
    assert!(
        alpha_clone.join("alpha-marker").exists(),
        "alpha's own hook must run in alpha's clone"
    );
    assert!(
        beta_clone.join("beta-marker").exists(),
        "beta's own hook must run in beta's clone"
    );
    // No leak: a sibling entry's hook must not have run in the other's clone.
    assert!(
        !alpha_clone.join("beta-marker").exists(),
        "beta's hook leaked into alpha's clone"
    );
    assert!(
        !beta_clone.join("alpha-marker").exists(),
        "alpha's hook leaked into beta's clone"
    );

    // And the recorded hook on each nested source is only its own command.
    let json = read_sources_json(&registry);
    assert!(
        json.contains("touch alpha-marker") && json.contains("touch beta-marker"),
        "each nested source records its own hook command: {json}"
    );
}

#[test]
fn curator_values_suppressed_when_nested_declares_own_pin_roots_hooks() {
    // spec: DSC-59 DSC-60 DSC-65
    // DSC-60 gate with a nested mind.toml that DECLARES its OWN pin/roots/hooks.
    // Under DSC-65: the CURATOR pin now wins over the source's own pin. Roots and
    // hooks remain gated: the source's own roots/hooks still govern (the curator's
    // roots/hooks are suppressed). The warning fires because gated values are present.
    let nested = make_unonboarded_nested("selfdeclared");
    // The nested source onboards declaring its OWN pin (follow-branch = own), its
    // own roots (pkg, where its item lives), and its own hook.
    nested.write_and_commit(
        "mind.toml",
        "[source]\n\
         description = \"self-declared\"\n\
         follow-branch = \"own\"\n\
         roots = [\"pkg\"]\n\n\
         [[hooks]]\n\
         run = \"touch source-own-hook\"\n",
    );
    git(&nested.source, &["branch", "own"]);
    git(&nested.source, &["branch", "-f", "stable"]);

    let registry = Sandbox::bare("registry");
    // The curator supplies a DIFFERENT follow-branch (stable), bogus roots, and a
    // curator hook. Under DSC-65: curator pin (stable) overrides source pin (own).
    // Roots and hooks are still gated: source's own roots/hooks govern.
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             roots = [\"nonexistent\"]\n\n\
             [[discover.sources.hooks]]\n\
             run = \"touch curator-hook\"\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&[
        "meld",
        &spec,
        "--accept-hooks=install,update,uninstall",
        "--register-only",
    ]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // DSC-60: the warning fires because roots/hooks are present and gated.
    assert!(
        r.stderr.contains("declares its own discovery or hooks")
            && r.stderr.contains("ignored")
            && r.stderr.contains("selfdeclared"),
        "a DSC-60 warning must name the onboarded source: {}",
        r.stderr
    );

    let json = read_sources_json(&registry);
    // The source's OWN roots win (roots are gated): its pkg item is discovered.
    let probe = registry.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:widget"),
        "the source's own roots = [pkg] must govern, finding its item: {}",
        probe.stdout
    );
    // DSC-65: the CURATOR follow-branch=stable now wins over the source's own
    // follow-branch=own. The recorded pin must be stable, NOT own.
    assert!(
        json.contains("follow-branch") && json.contains("\"stable\""),
        "the curator follow-branch=stable must win (DSC-65 authoritative): {json}"
    );
    assert!(
        !json.contains("\"own\""),
        "the source's own follow-branch=own must be overridden by the curator pin: {json}"
    );
    // The source's own hook ran; the curator's did not. Hooks are gated.
    let nested_clone = registry
        .mind_home
        .join("sources/local")
        .join(nested.base_name())
        .join("selfdeclared");
    assert!(
        nested_clone.join("source-own-hook").exists(),
        "the source's own declared hook must run"
    );
    assert!(
        !nested_clone.join("curator-hook").exists(),
        "the curator hook must be suppressed"
    );
    assert!(
        json.contains("touch source-own-hook") && !json.contains("touch curator-hook"),
        "only the source's own hook command is recorded: {json}"
    );
}

#[test]
fn curator_pin_ref_authoritative_overrides_source_own_pin() {
    // spec: DSC-59 DSC-65
    // A curator entry with `pin-ref = <sha>` on a nested source that has its own
    // mind.toml (with its own `follow-branch = "own"`) must record the curator's
    // pin-ref as the nested source's effective pin (DSC-65: curator pin is
    // authoritative, regardless of the source's own mind.toml). Roots and hooks
    // from the curator are absent here so no DSC-60 warning fires.
    let nested = make_unonboarded_nested("pinref-target");
    // The nested source onboards with its own follow-branch pin pointing to "own".
    nested.write_and_commit(
        "mind.toml",
        "[source]\ndescription = \"onboarded\"\nfollow-branch = \"own\"\n",
    );
    git(&nested.source, &["branch", "own"]);

    // Capture the nested source's HEAD commit sha (the onboarded content commit).
    let sha_output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&nested.source)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("git rev-parse HEAD");
    let sha = String::from_utf8_lossy(&sha_output.stdout)
        .trim()
        .to_string();
    assert!(!sha.is_empty(), "could not capture HEAD commit sha");

    // The curator supplies pin-ref pointing at the onboarded commit.
    let registry = Sandbox::bare("pinref-registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             pin-ref = \"{sha}\"\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // DSC-65: the curator pin-ref must apply even though the source has its own
    // mind.toml with its own follow-branch=own. No warning fires: no gated
    // fields (roots/hooks) are present.
    assert!(
        !r.stderr.contains("ignored"),
        "no DSC-60 warning should fire for a pin-only curator entry (no gated fields): {}",
        r.stderr
    );

    let json = read_sources_json(&registry);
    // The recorded pin must be the ref variant with the curator-supplied sha.
    assert!(
        json.contains("\"kind\": \"ref\"") && json.contains(&sha),
        "the curator pin-ref must be recorded as the ref pin: {json}"
    );
    assert!(
        !json.contains("follow-branch"),
        "the source's own follow-branch must be overridden by the curator pin-ref: {json}"
    );
}

#[test]
fn curator_hook_skipped_under_non_tty_without_skip_flag() {
    // spec: DSC-61
    // The curator hook runs through the same disclosure/safety path as a source's
    // own hooks, INCLUDING the non-TTY skip (HOOK-22). The integration harness is
    // non-TTY (piped stdin), so a meld WITHOUT
    // `--accept-hooks=install,update,uninstall` must SKIP the curator hook (its
    // marker is never created) rather than run it silently, while the meld itself
    // still succeeds and the source is registered.
    let nested = make_unonboarded_nested("skiphook");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             roots = [\"pkg\"]\n\n\
             [[discover.sources.hooks]]\n\
             run = \"touch curated-hookran\"\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    // No --accept-hooks=install,update,uninstall: non-TTY must take the skip path.
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "meld should still succeed: {} {}",
        r.stdout, r.stderr
    );

    // The hook was skipped, not run: no marker.
    let nested_clone = registry
        .mind_home
        .join("sources/local")
        .join(nested.base_name())
        .join("skiphook");
    assert!(
        !nested_clone.join("curated-hookran").exists(),
        "a non-TTY meld without the skip flag must NOT run the curator hook"
    );
    // The skip is announced (HOOK-22 disclosure path), not silent.
    assert!(
        r.stdout.contains("skipped install hook") || r.stderr.contains("skipped install hook"),
        "the skip must be announced: {} {}",
        r.stdout,
        r.stderr
    );
    // The source is still registered (skip != abort), and the follow-branch pin
    // still applies (the gate is about hook execution, not pin/roots).
    let json = read_sources_json(&registry);
    assert!(
        json.contains("follow-branch") && json.contains("stable"),
        "roots/follow-branch still apply even when the hook is skipped: {json}"
    );
}

#[test]
fn sync_rewalk_applies_curator_follow_branch_to_new_nested() {
    // spec: DSC-59 DSC-61
    // The DSC-57 sync re-walk threads CuratedConfig: a nested source newly added
    // to a super-source's [discover].sources, carrying a curator follow-branch,
    // is melded by `sync` with the same gate/apply behavior as a fresh meld. Its
    // recorded pin must be follow-branch=stable.
    let registry = Sandbox::bare("registry");
    let first = make_unonboarded_nested("present"); // listed from the start
    let later = make_unonboarded_nested("arriving"); // added before sync

    // Initially the super-source curates only `first`.
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             roots = [\"pkg\"]\n",
            first.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "initial meld should succeed: {} {}",
        r.stdout, r.stderr
    );

    // `arriving` is not yet registered.
    let before = registry.mind(&["recall", "--sources"]).stdout;
    assert!(
        !before.contains("/arriving"),
        "the new nested source must not be registered before sync: {before}"
    );

    // Add `arriving` with a curator follow-branch to the super-source's list.
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             roots = [\"pkg\"]\n\n\
             [[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             roots = [\"pkg\"]\n",
            first.source_spec(),
            later.source_spec()
        ),
    );

    // sync re-walks and melds `arriving`, applying the curator follow-branch.
    let r = registry.mind(&["sync"]);
    assert!(r.success, "sync should succeed: {} {}", r.stdout, r.stderr);
    assert!(
        registry
            .mind(&["recall", "--sources"])
            .stdout
            .contains("/arriving"),
        "sync must register the newly-listed nested source"
    );

    // DSC-61 end-to-end through sync: the curator follow-branch is recorded as the
    // newly discovered source's pin. The registry super-source declares no pin and
    // `first` has none, so a follow-branch=stable pin can only be `arriving`'s.
    let json = read_sources_json(&registry);
    assert!(
        json.contains("arriving") && json.contains("follow-branch") && json.contains("stable"),
        "sync's re-walk must apply the curator follow-branch to the new nested source: {json}"
    );
    // Curator roots also applied through sync: the pkg-only item is discovered.
    let probe = registry.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:widget"),
        "curator roots must govern discovery for a sync-discovered nested source: {}",
        probe.stdout
    );
}

#[test]
fn curator_pin_tag_authoritative_overrides_source_own_pin() {
    // spec: DSC-59 DSC-65
    // A curator entry with `pin-tag = <tag>` on a nested source that ships its
    // own mind.toml (with its own `follow-branch = "own"`) must record the
    // curator's tag pin as the nested source's effective pin (DSC-65: curator pin
    // is authoritative regardless of the source's own mind.toml). This covers the
    // pin-tag kind, complementing the pin-ref and follow-branch cases. No gated
    // fields (roots/hooks) are present, so no DSC-60 warning fires.
    let nested = make_unonboarded_nested("pintag-target");
    // The nested source onboards with its own follow-branch pin pointing to "own".
    nested.write_and_commit(
        "mind.toml",
        "[source]\ndescription = \"onboarded\"\nfollow-branch = \"own\"\n",
    );
    git(&nested.source, &["branch", "own"]);
    // A tag at the onboarded commit, which the curator pins to.
    git(&nested.source, &["tag", "rel-1"]);

    let registry = Sandbox::bare("pintag-registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             pin-tag = \"rel-1\"\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld should succeed: {} {}", r.stdout, r.stderr);

    // No DSC-60 warning: a pin-only curator entry has no gated fields.
    assert!(
        !r.stderr.contains("ignored"),
        "no DSC-60 warning should fire for a pin-only (pin-tag) curator entry: {}",
        r.stderr
    );

    let json = read_sources_json(&registry);
    // The recorded pin must be the tag variant with the curator-supplied tag.
    assert!(
        json.contains("\"kind\": \"tag\"") && json.contains("rel-1"),
        "the curator pin-tag must be recorded as the tag pin: {json}"
    );
    assert!(
        !json.contains("follow-branch"),
        "the source's own follow-branch must be overridden by the curator pin-tag: {json}"
    );
}

#[test]
fn curator_conflicting_pin_directives_is_meld_error() {
    // spec: DSC-59
    // A `[discover.sources]` entry that declares more than one pin directive
    // (here follow-branch AND pin-ref) is a MindToml one-of error. The error must
    // surface at meld (not only as a unit test), and nothing must be registered.
    let nested = make_unonboarded_nested("conflict-target");
    let registry = Sandbox::bare("conflict-registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\n\
             source = \"{}\"\n\
             follow-branch = \"stable\"\n\
             pin-ref = \"deadbeefdeadbeefdeadbeefdeadbeefdeadbeef\"\n",
            nested.source_spec()
        ),
    );
    let spec = registry.source_spec();
    let r = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(
        !r.success,
        "a nested entry with two pin directives must fail at meld: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stderr.contains("conflicting pin"),
        "the meld error must mention conflicting pin directives: {}",
        r.stderr
    );
    // The conflicting nested source must NOT be registered.
    let recall = registry.mind(&["recall", "--sources"]).stdout;
    assert!(
        !recall.contains("/conflict-target"),
        "the conflicting nested source must not be registered: {recall}"
    );
}

// ---- DEP-4, DEP-5, DEP-6: `requires:` frontmatter dependency key ----------
