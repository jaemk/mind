//! A recorded link path that no longer holds `mind`'s link: something of the
//! user's took its place (LIFE-69, LIFE-70), or the store moved away under it.

use super::*;

/// Everything installed, then `skills/review` replaced by a directory of the
/// user's own.
fn setup_replaced() -> Sandbox {
    let sb = Sandbox::new();
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    let link = sb.claude_home.join("skills/review");
    std::fs::remove_file(&link).unwrap();
    write(&link.join("SKILL.md"), "my own\n");
    sb
}

fn assert_own_directory_kept(sb: &Sandbox, r: &Run) {
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let own = sb.claude_home.join("skills/review/SKILL.md");
    assert_eq!(
        std::fs::read_to_string(&own).unwrap_or_default(),
        "my own\n"
    );
    let path = sb.claude_home.join("skills/review");
    let said = format!("left '{}' in place", path.display());
    assert!(r.stderr.contains(&said), "{}", r.stderr);
}

fn issues(sb: &Sandbox, args: &[&str]) -> Vec<(String, String)> {
    let doc = parse_json(&sb.mind(args).stdout);
    let issues = doc["issues"].as_array().unwrap();
    let text = |v: &serde_json::Value| v.as_str().unwrap().to_string();
    issues
        .iter()
        .map(|i| (text(&i["kind"]), text(&i["message"])))
        .collect()
}

#[test]
fn forget_keeps_what_replaced_the_link() {
    // spec: LIFE-69
    let sb = setup_replaced();
    let r = sb.mind(&["forget", "review", "--yes"]);
    assert_own_directory_kept(&sb, &r);
    let recall = sb.mind(&["recall"]);
    assert!(recall.stdout.contains("unmanaged"), "{}", recall.stdout);
}

#[test]
fn unmeld_keeps_what_replaced_the_link() {
    // spec: LIFE-69
    let sb = setup_replaced();
    let r = sb.mind(&["unmeld", "agents", "--yes"]);
    assert_own_directory_kept(&sb, &r);
    assert!(!is_present(&sb.claude_home.join("rules/style.md")));
}

#[test]
fn a_renaming_upgrade_keeps_what_replaced_the_link() {
    // spec: LIFE-69
    let sb = setup_replaced();
    write(
        &sb.source.join("mind.toml"),
        "[source]\nnamespace = \"z\"\n",
    );
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "namespace"]);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert_own_directory_kept(&sb, &r);
    assert!(sb.claude_home.join("skills/z:review/SKILL.md").exists());
}

#[test]
fn an_occupied_link_error_names_force_only_where_it_exists() {
    // spec: LIFE-41
    let sb = setup_replaced();
    write(
        &sb.source.join("skills/review/SKILL.md"),
        "---\nname: review\n---\nchanged\n",
    );
    git(&sb.source, &["commit", "-qam", "change"]);
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(r.stderr.contains("is not managed by mind"), "{}", r.stderr);
    assert!(!r.stderr.contains("--force"), "{}", r.stderr);

    // `introspect --fix` has no `--force` either: a new lobe with a file in
    // the way.
    let lobe = sb.base.join("second");
    write(&lobe.join("rules/style.md"), "my own\n");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        lobe.display()
    ));
    let found = issues(&sb, &["introspect", "--fix", "--json"]);
    let occupied = found.iter().find(|(kind, _)| kind == "missing-lobe-link");
    let (_, message) = occupied.unwrap_or_else(|| panic!("{found:?}"));
    assert!(message.contains("is not managed by mind"), "{message}");
    assert!(!message.contains("--force"), "{message}");

    assert!(sb.mind(&["forget", "review", "--yes"]).success);
    let r = sb.mind(&["learn", "review", "--yes"]);
    assert!(r.stderr.contains("`--force`"), "{}", r.stderr);
}

#[test]
fn forget_keeps_a_symlink_to_the_users_own_directory() {
    // spec: LIFE-69
    let sb = setup_replaced();
    let link = sb.claude_home.join("skills/review");
    std::fs::rename(&link, sb.base.join("dev-copy")).unwrap();
    std::os::unix::fs::symlink(sb.base.join("dev-copy"), &link).unwrap();
    let r = sb.mind(&["forget", "review", "--yes"]);
    assert_own_directory_kept(&sb, &r);
}

#[test]
fn introspect_reports_what_replaced_a_link() {
    // spec: LIFE-70
    let sb = setup_replaced();
    for args in [
        &["introspect", "--json"][..],
        &["introspect", "--fix", "--json"][..],
    ] {
        let found = issues(&sb, args);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "replaced-link");
        assert!(found[0].1.contains("mind introspect --fix"), "{found:?}");
    }
    // Its remedy works.
    let link = sb.claude_home.join("skills/review");
    std::fs::rename(&link, sb.base.join("elsewhere")).unwrap();
    assert!(sb.mind(&["introspect", "--fix"]).success);
    assert!(issues(&sb, &["introspect", "--json"]).is_empty());
    assert!(link.join("SKILL.md").exists());
}

#[test]
fn introspect_repairs_the_links_after_the_mind_home_moved() {
    // spec: LIFE-70
    let mut sb = Sandbox::new();
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    let moved = sb.base.join("moved");
    std::fs::rename(&sb.mind_home, &moved).unwrap();
    sb.mind_home = moved;

    let found = issues(&sb, &["introspect", "--json"]);
    assert_eq!(found.len(), 2, "{found:?}");
    for (kind, message) in &found {
        assert_eq!(kind, "missing-link");
        assert!(
            message.contains("points to a path that is gone"),
            "{message}"
        );
        assert!(message.contains("mind introspect --fix"), "{message}");
    }
    assert!(sb.mind(&["introspect", "--fix"]).success);
    assert!(issues(&sb, &["introspect", "--json"]).is_empty());
    assert!(sb.claude_home.join("skills/review/SKILL.md").exists());
    assert!(sb.claude_home.join("rules/style.md").exists());
}

#[test]
fn forget_removes_links_left_dangling_by_a_moved_mind_home() {
    // spec: LIFE-69
    let mut sb = Sandbox::new();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    let moved = sb.base.join("moved");
    std::fs::rename(&sb.mind_home, &moved).unwrap();
    sb.mind_home = moved;
    let r = sb.mind(&["forget", "review", "--yes"]);
    assert!(r.success, "{}", r.stderr);
    assert!(!is_present(&sb.claude_home.join("skills/review")));
}

#[test]
fn links_through_another_spelling_of_the_mind_home_are_minds() {
    // spec: LIFE-69 LIFE-70
    let mut sb = Sandbox::new();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    let real = sb.base.join("real");
    std::fs::rename(&sb.mind_home, &real).unwrap();
    std::os::unix::fs::symlink(&real, &sb.mind_home).unwrap();
    sb.mind_home = real;
    assert!(issues(&sb, &["introspect", "--json"]).is_empty());
    let r = sb.mind(&["forget", "review", "--yes"]);
    assert!(r.success, "{}", r.stderr);
    assert!(!is_present(&sb.claude_home.join("skills/review")));
}

#[test]
fn a_symlink_of_the_users_stays_while_its_target_is_away() {
    // spec: LIFE-69 LIFE-70 -- e.g. into a volume that is not mounted.
    let sb = setup_replaced();
    let link = sb.claude_home.join("skills/review");
    std::fs::remove_dir_all(&link).unwrap();
    let away = sb.base.join("volume/review");
    std::os::unix::fs::symlink(&away, &link).unwrap();
    let found = issues(&sb, &["introspect", "--fix", "--json"]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "replaced-link");
    assert!(sb.mind(&["forget", "review", "--yes"]).success);
    assert_eq!(std::fs::read_link(&link).unwrap(), away);
}

/// Everything installed into the Claude home and a second lobe, then the mind
/// home moved, with the old path left as a symlink to it when `respelled`.
/// Returns the second lobe.
fn setup_moved_home(respelled: bool) -> (Sandbox, String) {
    let mut sb = Sandbox::new();
    let lobe = sb.base.join("second");
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        lobe.display()
    ));
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    let moved = sb.base.join("moved");
    std::fs::rename(&sb.mind_home, &moved).unwrap();
    if respelled {
        std::os::unix::fs::symlink(&moved, &sb.mind_home).unwrap();
    }
    sb.mind_home = moved;
    (sb, lobe.display().to_string())
}

#[test]
fn lobes_remove_finds_the_links_made_before_the_mind_home_moved() {
    // spec: HARN-12 HARN-30
    for respelled in [true, false] {
        let (sb, lobe) = setup_moved_home(respelled);
        let r = sb.mind(&["config", "lobes", "remove", &lobe, "--unlink"]);
        assert!(r.stdout.contains("removed 2 link(s)"), "{}", r.stdout);
        assert!(!is_present(&Path::new(&lobe).join("skills/review")));

        let (sb, lobe) = setup_moved_home(respelled);
        let r = sb.mind(&["config", "lobes", "remove", &lobe, "--snapshot"]);
        assert!(r.stdout.contains("frozen 2 link(s)"), "{}", r.stdout);
        let copy = Path::new(&lobe).join("skills/review");
        assert!(!copy.is_symlink() && copy.join("SKILL.md").is_file());
    }
}

#[test]
fn introspect_finds_a_leftover_link_through_another_spelling_of_the_home() {
    // spec: LIFE-71
    let (sb, lobe) = setup_moved_home(true);
    let link = Path::new(&lobe).join("skills/ghost");
    let old_home = sb.base.join("mind");
    assert!(old_home.is_symlink());
    std::os::unix::fs::symlink(old_home.join("store/skill/ghost"), &link).unwrap();
    let found = issues(&sb, &["introspect", "--json"]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, "leftover-link");
    assert!(sb.mind(&["introspect", "--fix"]).success);
    assert!(!is_present(&link));
}

fn is_present(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}
