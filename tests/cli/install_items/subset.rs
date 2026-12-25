use super::*;

#[test]
fn install_items_subset_is_offered_not_others() {
    // spec: DSC-62 — melding a super-source with install-items = ["skill:review"]
    // offers only the named item for install (via --yes auto-install); the other
    // items of the nested source are registered but not installed.
    let nested = Sandbox::new("nested");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = {:?}, install-items = [\"skill:review\"] }}]\n",
            nested.source_spec()
        ),
    );

    // Meld with --yes: the listed subset should install.
    let r = registry.mind(&["meld", &registry.source_spec(), "--yes"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    // The named item is installed.
    assert!(
        registry.claude_home.join("skills/review").exists(),
        "skill:review (in install-items) must be installed: {:?}",
        registry.claude_home
    );

    // The non-listed items are NOT installed.
    assert!(
        !registry.claude_home.join("agents/dev.md").exists(),
        "agent:dev (not in install-items) must NOT be installed"
    );
    assert!(
        !registry.claude_home.join("rules/style.md").exists(),
        "rule:style (not in install-items) must NOT be installed"
    );

    // But the non-listed items are still available (can be learned explicitly).
    let probe = registry.mind(&["probe"]);
    assert!(
        probe.stdout.contains("agent:dev"),
        "agent:dev must still be available via probe: {}",
        probe.stdout
    );
}

#[test]
fn install_items_other_items_remain_available_and_learnable() {
    // spec: DSC-62 — the source's non-listed items stay registered and available;
    // they can be learned explicitly after the super-source is melded.
    let nested = Sandbox::new("nested");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = {:?}, install-items = [\"skill:review\"] }}]\n",
            nested.source_spec()
        ),
    );

    let r = registry.mind(&["meld", &registry.source_spec(), "--yes"]);
    assert!(r.success, "meld failed: {}", r.stderr);

    // Explicitly learn a non-listed item.
    let learn = registry.mind(&["learn", "agent:dev"]);
    assert!(
        learn.success,
        "explicitly learning a non-listed item must succeed: {} {}",
        learn.stdout, learn.stderr
    );
    assert!(
        registry.claude_home.join("agents/dev.md").exists(),
        "agent:dev must be installed after explicit `learn`"
    );
}

#[test]
fn install_items_ref_without_a_kind_installs_the_named_item() {
    // spec: DSC-63 -- a ref without a kind passed the check at meld, then
    // installed nothing.
    let nested = Sandbox::new("nested");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = {:?}, install-items = [\"review\"] }}]\n",
            nested.source_spec()
        ),
    );
    let r = registry.mind(&["meld", &registry.source_spec(), "--yes"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);
    assert!(
        registry.claude_home.join("skills/review").exists(),
        "`review` names skill:review: {} {}",
        r.stdout,
        r.stderr
    );
    assert!(!registry.claude_home.join("agents/dev.md").exists());
}

#[test]
fn install_items_ref_with_a_source_qualifier_is_an_error() {
    // spec: DSC-63 -- the check read `x#review` as `review`, and the install
    // then skipped it.
    let nested = Sandbox::new("nested");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = {:?}, install-items = [\"x#review\"] }}]\n",
            nested.source_spec()
        ),
    );
    let r = registry.mind(&["meld", &registry.source_spec(), "--yes"]);
    assert!(!r.success, "meld must refuse the ref: {}", r.stdout);
    assert!(r.stderr.contains("x#review"), "{}", r.stderr);
}

#[test]
fn install_items_ref_installs_the_item_it_names_literally() {
    // spec: DSC-62 CLI-236 -- the installer read `pdf[x]` as a glob and
    // installed `pdfx`.
    let nested = Sandbox::bare("nested");
    for name in ["pdf[x]", "pdfx"] {
        nested.write_and_commit(
            &format!("skills/{name}/SKILL.md"),
            &format!("---\ndescription: The {name} skill\n---\n# {name}\n"),
        );
    }
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = {:?}, install-items = [\"skill:pdf[x]\"] }}]\n",
            nested.source_spec()
        ),
    );
    let r = registry.mind(&["meld", &registry.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let skills = registry.claude_home.join("skills");
    assert!(skills.join("pdf[x]").exists(), "{} {}", r.stdout, r.stderr);
    assert!(!skills.join("pdfx").exists(), "{}", r.stdout);
}

#[test]
fn install_items_subset_declined_names_commands_that_install_the_subset() {
    // spec: DSC-62 CLI-225 -- with more than one item the printed command
    // installed everything the source offers.
    let nested = Sandbox::new("nested");
    let registry = Sandbox::bare("registry");
    registry.write_and_commit(
        "mind.toml",
        &format!(
            "[discover]\nsources = [{{ source = {:?}, install-items = [\"skill:review\", \"agent:dev\"] }}]\n",
            nested.source_spec()
        ),
    );
    let r = registry.mind_env(
        &["meld", &registry.source_spec()],
        &[("MIND_TTY", "1")],
        Some("n\n"),
    );
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let run = run_printed(&registry, &backticked(&r.stdout));
    assert!(run.success, "{} {}", run.stdout, run.stderr);
    let home = &registry.claude_home;
    assert!(home.join("skills/review").exists(), "{}", run.stdout);
    assert!(home.join("agents/dev.md").exists(), "{}", run.stdout);
    assert!(!home.join("rules/style.md").exists(), "{}", run.stdout);
}

// ----- CLI-236: `meld --learn <glob>` installs only the matching subset -----
