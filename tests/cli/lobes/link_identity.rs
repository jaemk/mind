//! Links compared by the directory entry they name (HARN-32), and snapshots
//! that change nothing when they cannot finish (HARN-33).

use super::*;

fn recorded_links(sb: &Sandbox, key: &str) -> Vec<String> {
    let raw = std::fs::read_to_string(sb.mind_home.join("manifest.json")).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
    doc["items"][key]["links"]
        .as_array()
        .unwrap_or_else(|| panic!("no {key}: {doc}"))
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect()
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Everything installed into the Claude home, whose config entry then names it
/// through a symlink. Returns that symlink.
fn setup_respelled_lobe(sb: &Sandbox) -> PathBuf {
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    let alias = sb.base.join("alias");
    std::os::unix::fs::symlink(&sb.claude_home, &alias).unwrap();
    sb.write_config(&format!("lobes = [\"{}\"]\n", alias.display()));
    alias
}

/// Everything installed into the Claude home and a second lobe whose `skills`
/// directory is a symlink to the first one's. Returns the second lobe.
fn setup_shared_skills(sb: &Sandbox) -> PathBuf {
    let other = sb.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(sb.claude_home.join("skills")).unwrap();
    std::os::unix::fs::symlink(sb.claude_home.join("skills"), other.join("skills")).unwrap();
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        other.display()
    ));
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    assert!(is_link(&sb.claude_home.join("skills/review")));
    other
}

#[test]
fn a_respelled_lobes_links_are_not_unmanaged() {
    // spec: HARN-32 UNM-1 -- `forget --unmanaged` removes what the scan finds,
    // so finding mind's own links there would uninstall them.
    let sb = Sandbox::new();
    setup_respelled_lobe(&sb);

    let recall = sb.mind(&["recall"]);
    assert!(recall.success, "{}", recall.stderr);
    assert!(!recall.stdout.contains("unmanaged"), "{}", recall.stdout);

    let forget = sb.mind(&["forget", "--unmanaged", "--yes"]);
    assert!(!forget.success, "nothing to forget: {}", forget.stdout);
    assert!(sb.claude_home.join("skills/review/SKILL.md").exists());
}

#[test]
fn a_respelled_lobes_links_are_not_missing() {
    // spec: HARN-32 HARN-8
    let sb = Sandbox::new();
    setup_respelled_lobe(&sb);
    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
    assert!(json.get("notes").is_none(), "{json}");

    let before = recorded_links(&sb, "skill:review");
    assert!(sb.mind(&["introspect", "--fix"]).success);
    assert_eq!(recorded_links(&sb, "skill:review"), before);
}

#[test]
fn a_respelled_lobes_custom_link_path_is_kept() {
    // spec: HARN-32 HARN-8 -- where the item links is read back from its
    // recorded link, not guessed from its kind and name.
    let sb = Sandbox::new();
    write(
        &sb.source.join("mind.toml"),
        "[[items]]\nkind = \"rule\"\nname = \"style\"\npath = \"rules/style.md\"\nlink = \"rules/house.md\"\n",
    );
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "custom link"]);
    setup_respelled_lobe(&sb);
    assert!(is_link(&sb.claude_home.join("rules/house.md")));
    let fixed = sb.mind(&["introspect", "--fix", "--json"]);
    let json = parse_json(&fixed.stdout);
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
    assert!(!is_link(&sb.claude_home.join("rules/style.md")));
}

#[test]
fn lobes_remove_unlink_of_a_parent_directory_keeps_the_default_lobe() {
    // spec: HARN-30 -- with no lobe configured the default one is in effect, so
    // a directory above it holds no links of its own.
    let sb = Sandbox::new();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    sb.write_config("");
    let base = sb.base.to_string_lossy().into_owned();
    let r = sb.mind(&["config", "lobes", "remove", &base, "--unlink"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(is_link(&sb.claude_home.join("skills/review")));
}

#[test]
fn lobes_remove_unlink_finds_links_recorded_under_another_spelling() {
    // spec: HARN-30 HARN-32
    let sb = Sandbox::new();
    let alias = setup_respelled_lobe(&sb);
    let r = sb.mind(&[
        "config",
        "lobes",
        "remove",
        &alias.to_string_lossy(),
        "--unlink",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("removed 2 link(s)"), "{}", r.stdout);
    assert!(!is_link(&sb.claude_home.join("skills/review")));
    assert!(recorded_links(&sb, "skill:review").is_empty());
}

#[test]
fn lobes_remove_unlink_keeps_an_entry_another_lobe_shares() {
    // spec: HARN-30 HARN-32 -- the two lobes reach one `skills` directory, so
    // the entry is still the remaining lobe's link. `rules` is not shared.
    let sb = Sandbox::new();
    let other = setup_shared_skills(&sb);
    let r = sb.mind(&[
        "config",
        "lobes",
        "remove",
        &other.to_string_lossy(),
        "--unlink",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(sb.claude_home.join("skills/review/SKILL.md").exists());
    assert!(!is_link(&other.join("rules/style.md")));
    assert!(r.stdout.contains("removed 1 link(s)"), "{}", r.stdout);
    assert_eq!(
        recorded_links(&sb, "skill:review"),
        vec![
            sb.claude_home
                .join("skills/review")
                .to_string_lossy()
                .into_owned()
        ]
    );
    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
}

#[test]
fn lobes_remove_snapshot_keeps_what_a_remaining_lobe_links() {
    // spec: HARN-12 HARN-32 -- through a shared `skills` directory, and in a
    // lobe inside the removed one.
    let sb = Sandbox::new();
    let other = setup_shared_skills(&sb);
    let r = sb.mind(&[
        "config",
        "lobes",
        "remove",
        &other.to_string_lossy(),
        "--snapshot",
    ]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(is_link(&sb.claude_home.join("skills/review")));
    assert!(!is_link(&other.join("rules/style.md")));
    assert!(other.join("rules/style.md").is_file());

    let sb = Sandbox::new();
    let inner = sb.claude_home.join("nested");
    std::fs::create_dir_all(&inner).unwrap();
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        inner.display()
    ));
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    let outer = sb.claude_home.to_string_lossy().into_owned();
    let r = sb.mind(&["config", "lobes", "remove", &outer, "--snapshot"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(!is_link(&sb.claude_home.join("skills/review")));
    assert!(is_link(&inner.join("skills/review")));
}

#[test]
fn lobes_remove_snapshot_changes_nothing_when_a_copy_fails() {
    // spec: HARN-33 -- `rule:style` can be copied, `skill:review` cannot.
    let sb = Sandbox::new();
    let lobe = sb.base.join("other");
    std::fs::create_dir_all(&lobe).unwrap();
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        lobe.display()
    ));
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    std::fs::remove_dir_all(sb.mind_home.join("store/skill/review")).unwrap();

    let lobe_str = lobe.to_string_lossy().into_owned();
    let r = sb.mind(&["config", "lobes", "remove", &lobe_str, "--snapshot"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(is_link(&lobe.join("skills/review")), "{}", r.stderr);
    assert!(is_link(&lobe.join("rules/style.md")), "{}", r.stderr);
    for dir in ["skills", "rules"] {
        let entries = std::fs::read_dir(lobe.join(dir)).unwrap().count();
        assert_eq!(entries, 1, "no partial copy left in {dir}");
    }
    let list = sb.mind(&["config", "lobes", "list"]);
    assert!(list.stdout.contains(&lobe_str), "{}", list.stdout);
}

#[test]
fn a_refused_snapshot_copies_nothing() {
    // spec: HARN-33 -- the collision is on the item copied last.
    let sb = Sandbox::new();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    let snap = sb.base.join("snap");
    std::fs::create_dir_all(&snap).unwrap();
    write(&snap.join("skills/review/SKILL.md"), "mine");
    let r = sb.mind(&[
        "config",
        "lobes",
        "add",
        &snap.to_string_lossy(),
        "--snapshot",
    ]);
    assert!(!r.success, "{}", r.stdout);
    assert_eq!(
        std::fs::read_to_string(snap.join("skills/review/SKILL.md")).unwrap(),
        "mine"
    );
    assert!(
        std::fs::symlink_metadata(snap.join("rules")).is_err(),
        "the rule was copied before the refusal"
    );
}
