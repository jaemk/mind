use super::*;

#[test]
fn upgrade_reports_the_version_delta_of_a_compatible_move() {
    // spec: VER-60
    let (sb, [_a, _b, _c]) = released("ver-delta", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert_eq!(installed_version(&sb).as_deref(), Some("1.1.0"));

    let d = sb.commit("one-two", RELEASE_TAGS);
    sb.tag("v1.2.0", &d);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(
        r.stdout.contains("version 1.1.0 -> 1.2.0"),
        "the version delta sits next to the commit delta: {}",
        r.stdout
    );
    assert!(r.stdout.contains("commit "), "{}", r.stdout);
    assert!(sb.installed_agent().contains("one-two"));
    assert_eq!(installed_version(&sb).as_deref(), Some("1.2.0"));
}

#[test]
fn an_item_from_a_non_version_pin_records_no_version() {
    // spec: VER-60
    let (sb, _) = released("ver-delta-none", RELEASE_TAGS);
    let r = sb.mind(&["meld", &sb.spec(), "--pin", "tag=v1.0.0", "--yes"]);
    assert!(r.success, "meld: {}", r.stderr);
    assert!(sb.installed_agent().contains("one-zero"));
    assert_eq!(installed_version(&sb), None);
}

pub(super) fn agent(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {name}\n---\n{body}\n")
}

/// Commit the tree as it stands and tag it.
pub(super) fn release(sb: &Sandbox, msg: &str, tag: &str) -> String {
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", msg]);
    let sha = sb.head();
    sb.tag(tag, &sha);
    sha
}

#[test]
fn a_compatible_move_that_drops_or_rekinds_an_item_is_warned_about() {
    // spec: VER-65
    let sb = Sandbox::new("ver-looks-breaking");
    write(&sb.source.join("mind.toml"), RELEASE_TAGS);
    write(&sb.source.join("agents/dev.md"), &agent("dev", "one"));
    write(&sb.source.join("agents/gone.md"), &agent("gone", "x"));
    write(&sb.source.join("agents/shift.md"), &agent("shift", "x"));
    release(&sb, "one-zero", "v1.0.0");
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );

    write(&sb.source.join("agents/dev.md"), &agent("dev", "two"));
    std::fs::remove_file(sb.source.join("agents/gone.md")).unwrap();
    std::fs::remove_file(sb.source.join("agents/shift.md")).unwrap();
    write(
        &sb.source.join("rules/shift.md"),
        "---\ndescription: s\n---\n",
    );
    release(&sb, "one-one", "v1.1.0");

    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "advisory only: {}", r.stderr);
    let head = format!("{} 1.0.0 -> 1.1.0 looks breaking:", sb.identity());
    assert!(
        r.stdout.contains(&format!("{head} drops agent:gone")),
        "{}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains(&format!("{head} changes shift from agent to rule")),
        "{}",
        r.stdout
    );
    assert!(
        sb.installed_agent().contains("two"),
        "the upgrade went ahead"
    );
    // spec: CLI-245 CLI-261 -- a drop points at the command that clears it.
    assert!(r.stderr.contains("mind prune"), "{}", r.stderr);
    let f = sb.mind(&["prune", "--yes"]);
    assert!(f.success, "{}", f.stderr);
    assert!(f.stdout.contains("pruned agent:gone"), "{}", f.stdout);
    let again = sb.mind(&["upgrade", "--yes"]);
    assert!(
        !again.stdout.contains("drops agent:gone"),
        "{}",
        again.stdout
    );
}

#[test]
fn a_release_that_breaks_an_item_manifest_is_not_warned_as_a_drop() {
    // spec: DSC-123 -- a skill skipped for an unreadable mind.toml is still
    // shipped, so the compatible move does not "drop" it or hint at prune.
    let sb = Sandbox::new("ver-unreadable");
    write(&sb.source.join("mind.toml"), RELEASE_TAGS);
    write(&sb.source.join("agents/dev.md"), &agent("dev", "one"));
    write(
        &sb.source.join("skills/helper/SKILL.md"),
        "---\nname: helper\ndescription: h\n---\n",
    );
    release(&sb, "one-zero", "v1.0.0");
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    assert!(sb.claude_home.join("skills/helper").exists());

    write(&sb.source.join("agents/dev.md"), &agent("dev", "two"));
    write(&sb.source.join("skills/helper/mind.toml"), "bogus = 1\n");
    release(&sb, "one-one", "v1.1.0");

    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stderr.contains("skipping skill 'helper'"), "{}", r.stderr);
    assert!(!r.stdout.contains("looks breaking"), "{}", r.stdout);
    assert!(!r.stderr.contains("mind prune"), "{}", r.stderr);
    assert!(
        sb.installed_agent().contains("two"),
        "the upgrade went ahead"
    );
    assert!(sb.claude_home.join("skills/helper").exists());
}

#[test]
fn a_release_that_drops_an_item_of_a_pruning_source_prunes_it_without_a_warning() {
    // spec: LIFE-57 LIFE-58
    let sb = Sandbox::new("ver-prune");
    write(&sb.source.join("mind.toml"), RELEASE_TAGS);
    write(&sb.source.join("agents/dev.md"), &agent("dev", "one"));
    write(&sb.source.join("agents/gone.md"), &agent("gone", "x"));
    release(&sb, "one-zero", "v1.0.0");
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );

    write(
        &sb.source.join("mind.toml"),
        &format!("{RELEASE_TAGS}prune = true\n"),
    );
    write(&sb.source.join("agents/dev.md"), &agent("dev", "two"));
    std::fs::remove_file(sb.source.join("agents/gone.md")).unwrap();
    release(&sb, "one-one", "v1.1.0");

    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("pruned agent:gone"), "{}", r.stdout);
    assert!(!r.stdout.contains("looks breaking"), "{}", r.stdout);
    assert!(!r.stderr.contains("mind prune"), "{}", r.stderr);
    assert!(sb.installed_agent().contains("two"), "{}", r.stdout);
}

#[test]
fn a_breaking_release_not_taken_prunes_nothing() {
    // spec: LIFE-57 VER-63 -- the prune is read from the release the source
    // resolves to, so a breaking release the user has not accepted removes
    // nothing; taking it does.
    let sb = Sandbox::new("ver-prune-breaking");
    write(
        &sb.source.join("mind.toml"),
        &format!("{RELEASE_TAGS}prune = true\n"),
    );
    write(&sb.source.join("agents/dev.md"), &agent("dev", "one"));
    write(&sb.source.join("agents/gone.md"), &agent("gone", "x"));
    release(&sb, "one-zero", "v1.0.0");
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );

    write(&sb.source.join("agents/dev.md"), &agent("dev", "two"));
    std::fs::remove_file(sb.source.join("agents/gone.md")).unwrap();
    release(&sb, "two-zero", "v2.0.0");

    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("breaking"), "{}", r.stdout);
    assert!(!r.stdout.contains("pruned"), "{}", r.stdout);
    assert!(
        sb.claude_home.join("agents/gone.md").exists(),
        "{}",
        r.stdout
    );
    assert!(sb.installed_agent().contains("one"), "{}", r.stdout);

    let r = sb.mind(&["upgrade", "--yes", "--allow-breaking"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("pruned agent:gone"), "{}", r.stdout);
    assert!(!sb.claude_home.join("agents/gone.md").exists());
    assert!(sb.installed_agent().contains("two"), "{}", r.stdout);
}

#[test]
fn a_compatible_move_that_removes_a_token_referent_is_warned_about() {
    // spec: VER-65
    let sb = Sandbox::new("ver-looks-breaking-ref");
    write(&sb.source.join("mind.toml"), RELEASE_TAGS);
    write(
        &sb.source.join("agents/dev.md"),
        &agent("dev", "use {{ns:helper}}"),
    );
    write(&sb.source.join("agents/helper.md"), &agent("helper", "h"));
    release(&sb, "one-zero", "v1.0.0");
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );

    std::fs::remove_file(sb.source.join("agents/helper.md")).unwrap();
    release(&sb, "one-one", "v1.1.0");
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(
        r.stdout.contains(&format!(
            "{} 1.0.0 -> 1.1.0 looks breaking: removes {{{{ns:helper}}}} referenced by agent:dev",
            sb.identity()
        )),
        "{}",
        r.stdout
    );
}

#[test]
fn an_accepted_breaking_release_is_not_warned_as_looking_breaking() {
    // spec: VER-65 -- only a compatible move is checked; a new major is
    // expected to break.
    let sb = Sandbox::new("ver-looks-breaking-major");
    write(&sb.source.join("mind.toml"), RELEASE_TAGS);
    write(&sb.source.join("agents/dev.md"), &agent("dev", "one"));
    write(&sb.source.join("agents/gone.md"), &agent("gone", "x"));
    release(&sb, "one-zero", "v1.0.0");
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    write(&sb.source.join("agents/dev.md"), &agent("dev", "two"));
    std::fs::remove_file(sb.source.join("agents/gone.md")).unwrap();
    release(&sb, "two-zero", "v2.0.0");

    let r = sb.mind(&["upgrade", "--allow-breaking", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(sb.installed_agent().contains("two"), "{}", r.stdout);
    assert!(!r.stdout.contains("looks breaking"), "{}", r.stdout);
    // spec: CLI-245 -- the dropped item still points at its remover.
    assert!(r.stderr.contains("mind prune"), "{}", r.stderr);
}

#[test]
fn a_compatible_move_with_no_break_warns_nothing() {
    // spec: VER-65
    let (sb, _) = released("ver-looks-fine", RELEASE_TAGS);
    assert!(
        sb.mind(&["meld", &sb.spec(), "--pin", "version=^1", "--yes"])
            .success
    );
    let d = sb.commit("one-two", RELEASE_TAGS);
    sb.tag("v1.2.0", &d);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "upgrade: {}", r.stderr);
    assert!(!r.stdout.contains("looks breaking"), "{}", r.stdout);
}

pub(super) const NEEDS_NEWER_MIND: &str =
    "[source]\nrelease-tags = \"v{version}\"\nmin-mind-version = \"99.0\"\n";
