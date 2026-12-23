//! Links in a directory that is no longer a configured lobe: `upgrade` keeps
//! them (HARN-28) and `introspect` names them (HARN-29).

use super::*;

/// `review` installed into the Claude home and a second lobe, which is then
/// taken out of the config. Returns that lobe.
fn setup_removed_lobe(sb: &Sandbox) -> PathBuf {
    let lobe = sb.base.join("old lobe");
    std::fs::create_dir_all(&lobe).unwrap();
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        lobe.display()
    ));
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    assert!(lobe.join("skills/review/SKILL.md").exists());
    let r = sb.mind(&["config", "lobes", "remove", &lobe.to_string_lossy()]);
    assert!(r.success, "lobes remove: {} {}", r.stdout, r.stderr);
    lobe
}

fn commit(sb: &Sandbox, rel: &str, body: &str) {
    write(&sb.source.join(rel), body);
    git(&sb.source, &["add", "-A"]);
    git(&sb.source, &["commit", "-qm", "edit"]);
}

fn edit_review(sb: &Sandbox) {
    commit(
        sb,
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: Review the diff for bugs\n---\n# review v2\n",
    );
}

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

#[test]
fn upgrade_keeps_the_links_of_a_removed_lobe() {
    // spec: HARN-28 -- `lobes remove` leaves its links in place, and so does
    // the next upgrade: the link shows the new version and stays recorded, so
    // `forget` removes it.
    let sb = Sandbox::new();
    let lobe = setup_removed_lobe(&sb);
    edit_review(&sb);

    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "upgrade: {} {}", up.stdout, up.stderr);
    let link = lobe.join("skills/review");
    assert!(
        std::fs::read_to_string(link.join("SKILL.md")).is_ok_and(|b| b.contains("v2")),
        "the link must stay and show the new version: {} {}",
        up.stdout,
        up.stderr
    );
    assert!(
        recorded_links(&sb, "skill:review").contains(&link.to_string_lossy().into_owned()),
        "the kept link must stay recorded"
    );

    let forget = sb.mind(&["forget", "skill:review"]);
    assert!(
        forget.success,
        "forget: {} {}",
        forget.stdout, forget.stderr
    );
    assert!(
        std::fs::symlink_metadata(&link).is_err(),
        "forget must remove the kept link"
    );
}

#[test]
fn upgrade_under_an_agent_homes_override_keeps_the_configured_lobes_links() {
    // spec: HARN-28 -- `$MIND_AGENT_HOMES` replaces the lobes for one command;
    // the links in the lobes it leaves out are not that command's to remove.
    let sb = Sandbox::new();
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    edit_review(&sb);

    let other = sb.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let up = sb.mind_env(
        &["upgrade", "--yes"],
        &[("MIND_AGENT_HOMES", &other.to_string_lossy())],
    );
    assert!(up.success, "upgrade: {} {}", up.stdout, up.stderr);
    for home in [&other, &sb.claude_home] {
        assert!(
            std::fs::read_to_string(home.join("skills/review/SKILL.md"))
                .is_ok_and(|b| b.contains("v2")),
            "{} must hold the new version: {} {}",
            home.display(),
            up.stdout,
            up.stderr
        );
    }
}

#[test]
fn upgrade_says_when_a_rename_drops_a_removed_lobes_link() {
    // spec: HARN-28 -- a rename moves the store copy, so the old link would
    // dangle: it is removed, and the output names the directory it left.
    let sb = Sandbox::new();
    let lobe = setup_removed_lobe(&sb);
    commit(&sb, "mind.toml", "[source]\nnamespace = \"jk\"\n");

    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "upgrade: {} {}", up.stdout, up.stderr);
    assert!(sb.claude_home.join("skills/jk:review").exists());
    assert!(
        std::fs::symlink_metadata(lobe.join("skills/review")).is_err(),
        "the old name's link must not be left dangling"
    );
    assert!(
        up.stdout.contains(&format!(
            "removed its link in '{}', which is not a configured lobe",
            lobe.join("skills").display()
        )),
        "the dropped link must be named: {}",
        up.stdout
    );
}

#[test]
fn upgrade_keeps_a_link_whose_lobe_is_respelled_through_a_symlink() {
    // spec: HARN-28 -- the old and the new spelling name one directory entry,
    // so removing the old link would remove the new one.
    let sb = Sandbox::new();
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    let alias = sb.base.join("alias");
    std::os::unix::fs::symlink(&sb.claude_home, &alias).unwrap();
    sb.write_config(&format!("lobes = [\"{}\"]\n", alias.display()));
    edit_review(&sb);

    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "upgrade: {} {}", up.stdout, up.stderr);
    assert!(
        sb.claude_home.join("skills/review/SKILL.md").exists(),
        "the link must survive: {} {}",
        up.stdout,
        up.stderr
    );
    assert_eq!(
        recorded_links(&sb, "skill:review"),
        vec![alias.join("skills/review").to_string_lossy().into_owned()],
        "one entry on disk is recorded once"
    );
}

#[test]
fn introspect_notes_links_outside_every_configured_lobe() {
    // spec: HARN-29
    let sb = Sandbox::new();
    let lobe = setup_removed_lobe(&sb);
    let lobe_str = lobe.to_string_lossy().into_owned();

    let human = sb.mind(&["introspect"]);
    assert!(human.success, "{}", human.stderr);
    assert!(
        human.stdout.contains(&format!(
            "note: 2 installed items are linked in '{lobe_str}', which is not a configured lobe"
        )),
        "{}",
        human.stdout
    );
    // The path holds a space: the printed command must still paste.
    assert!(
        human
            .stdout
            .contains(&format!("`mind config lobes add '{lobe_str}'`")),
        "{}",
        human.stdout
    );
    assert!(
        human.stdout.contains("all good"),
        "a note is not an issue: {}",
        human.stdout
    );

    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
    let notes = json["notes"].as_array().expect("notes array");
    assert_eq!(notes.len(), 1, "one note per directory: {json}");
    assert_eq!(notes[0]["kind"], "unconfigured-lobe");
    assert_eq!(notes[0]["target"], lobe_str.as_str());

    // Following the note settles it.
    let add = sb.mind(&["config", "lobes", "add", &lobe_str]);
    assert!(add.success, "{} {}", add.stdout, add.stderr);
    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert!(json.get("notes").is_none(), "{json}");
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
}

#[test]
fn lobes_remove_unlink_removes_minds_links_only() {
    // spec: HARN-30
    let sb = Sandbox::new();
    let lobe = sb.base.join("old lobe");
    std::fs::create_dir_all(&lobe).unwrap();
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        lobe.display()
    ));
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    // The user's own skill, and a directory of theirs where mind's link was.
    write(&lobe.join("skills/mine/SKILL.md"), "mine");
    std::fs::remove_file(lobe.join("rules/style.md")).unwrap();
    write(&lobe.join("rules/style.md"), "mine too");

    let lobe_str = lobe.to_string_lossy().into_owned();
    let r = sb.mind(&["config", "lobes", "remove", &lobe_str, "--unlink", "--json"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["outcome"], "unlinked", "{v}");
    assert_eq!(v["count"], 1, "{v}");
    assert!(std::fs::symlink_metadata(lobe.join("skills/review")).is_err());
    assert!(lobe.join("skills/mine/SKILL.md").exists());
    assert_eq!(
        std::fs::read_to_string(lobe.join("rules/style.md")).unwrap(),
        "mine too"
    );
    assert!(sb.claude_home.join("skills/review/SKILL.md").exists());

    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
    assert!(json.get("notes").is_none(), "{json}");
}

#[test]
fn lobes_remove_unlink_clears_a_lobe_removed_earlier() {
    // spec: HARN-30 -- the command `introspect` prints for such a directory.
    let sb = Sandbox::new();
    let lobe = setup_removed_lobe(&sb);
    let lobe_str = lobe.to_string_lossy().into_owned();
    let human = sb.mind(&["introspect"]);
    assert!(
        human
            .stdout
            .contains(&format!("`mind config lobes remove '{lobe_str}' --unlink`")),
        "{}",
        human.stdout
    );

    let r = sb.mind(&["config", "lobes", "remove", &lobe_str, "--unlink"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("removed 2 link(s)"), "{}", r.stdout);
    assert!(std::fs::symlink_metadata(lobe.join("skills/review")).is_err());
    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert!(json.get("notes").is_none(), "{json}");

    // Nothing left there: the path is unknown again.
    let again = sb.mind(&["config", "lobes", "remove", &lobe_str, "--unlink"]);
    assert!(!again.success, "{}", again.stdout);
}

#[test]
fn lobes_remove_unlink_keeps_the_links_of_a_lobe_inside() {
    // spec: HARN-30
    let sb = Sandbox::new();
    let inner = sb.claude_home.join("nested");
    std::fs::create_dir_all(&inner).unwrap();
    sb.write_config(&format!(
        "lobes = [\"{}\", \"{}\"]\n",
        sb.claude_home.display(),
        inner.display()
    ));
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    let outer = sb.claude_home.to_string_lossy().into_owned();
    let r = sb.mind(&["config", "lobes", "remove", &outer, "--unlink"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(std::fs::symlink_metadata(sb.claude_home.join("skills/review")).is_err());
    assert!(inner.join("skills/review/SKILL.md").exists());
    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
}

#[test]
fn removing_the_last_lobe_notes_that_the_default_applies() {
    // spec: CLI-113 -- an empty list means the default home (STO-14), so
    // removing the default itself changes nothing.
    let sb = Sandbox::new();
    let home = sb.claude_home.to_string_lossy().into_owned();
    let other = sb.base.join("other").to_string_lossy().into_owned();
    sb.write_config(&format!("lobes = [\"{home}\", \"{other}\"]\n"));
    let note = format!("no lobe is configured now, so items link into the default one, {home}");
    let first = sb.mind(&["config", "lobes", "remove", &other]);
    assert!(first.success, "{}", first.stderr);
    assert!(!first.stdout.contains("no lobe is"), "{}", first.stdout);
    let last = sb.mind(&["config", "lobes", "remove", &home, "--json"]);
    assert!(last.success, "{}", last.stderr);
    assert!(last.stderr.contains(&note), "{}", last.stderr);
    assert_eq!(parse_json(&last.stdout)["outcome"], "removed");
}

#[test]
fn introspect_passes_over_a_link_deleted_from_a_removed_lobe() {
    // spec: HARN-31 -- `--fix` could not recreate it (CLI-91), so it was
    // reported on every run.
    let sb = Sandbox::new();
    let lobe = setup_removed_lobe(&sb);
    let link = lobe.join("skills/review");
    std::fs::remove_file(&link).unwrap();

    let json = parse_json(&sb.mind(&["introspect", "--json"]).stdout);
    assert_eq!(json["issues"], serde_json::json!([]), "{json}");
    let recorded = link.to_string_lossy().into_owned();
    assert!(recorded_links(&sb, "skill:review").contains(&recorded));

    let fixed = sb.mind(&["introspect", "--fix"]);
    assert!(fixed.success, "{}", fixed.stderr);
    assert!(!recorded_links(&sb, "skill:review").contains(&recorded));
    assert!(std::fs::symlink_metadata(&link).is_err());
}

#[test]
fn introspect_does_not_note_a_configured_lobe_an_override_leaves_out() {
    // spec: HARN-29 -- a lobe in `config.toml` is configured, whatever
    // `$MIND_AGENT_HOMES` says for this one command.
    let sb = Sandbox::new();
    sb.write_config(&format!("lobes = [\"{}\"]\n", sb.claude_home.display()));
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "meld: {} {}", r.stdout, r.stderr);
    let other = sb.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let r = sb.mind_env(
        &["introspect", "--json"],
        &[("MIND_AGENT_HOMES", &other.to_string_lossy())],
    );
    let json = parse_json(&r.stdout);
    assert!(json.get("notes").is_none(), "{json}");
}
