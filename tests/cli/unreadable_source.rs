//! One melded source that cannot be scanned leaves the others usable
//! (spec/cli.md, CLI-283 and CLI-284).

use super::*;

/// The healthy `agents` source, and `broken`, whose `ghost` skill is installed
/// and whose `mind.toml` then stopped parsing.
fn one_broken() -> (Sandbox, Sandbox) {
    let sb = melded();
    let broken = Sandbox::bare("broken-src");
    broken.write_and_commit(
        "skills/ghost/SKILL.md",
        "---\nname: ghost\ndescription: ghost skill\n---\n# ghost\n",
    );
    let r = sb.mind(&["meld", &broken.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    broken.write_and_commit("mind.toml", "broken\n");
    (sb, broken)
}

const WARNING: &str = "warning: could not scan source '";

fn json(r: &Run) -> serde_json::Value {
    serde_json::from_str(&r.stdout).unwrap_or_else(|e| panic!("{e}: {} {}", r.stdout, r.stderr))
}

/// The `recall --json` entry of the source whose name ends in `name`.
fn entry<'a>(doc: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    doc["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"].as_str().unwrap().ends_with(name))
        .unwrap_or_else(|| panic!("no {name}: {doc}"))
}

fn warned_once(r: &Run) {
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(r.stderr.matches(WARNING).count(), 1, "{}", r.stderr);
    // spec: CLI-279
    assert!(r.stderr.contains("\n1 | broken\n"), "{}", r.stderr);
}

#[test]
fn recall_lists_the_other_sources_and_marks_the_broken_one() {
    // spec: CLI-283
    let (sb, _broken) = one_broken();
    let r = sb.mind(&["recall"]);
    warned_once(&r);
    assert!(r.stdout.contains("skill:review"), "{}", r.stdout);
    assert!(r.stdout.contains("[could not be scanned]"), "{}", r.stdout);
    let ghost = r
        .stdout
        .lines()
        .find(|l| l.contains("skill:ghost"))
        .unwrap_or_else(|| panic!("the installed item is listed: {}", r.stdout));
    assert!(ghost.contains("installed @"), "{ghost}");
    assert!(!r.stdout.contains("removed upstream"), "{}", r.stdout);

    // The filter applies before the scan.
    let r = sb.mind(&["recall", "--source", "agents"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(!r.stderr.contains(WARNING), "{}", r.stderr);
}

#[test]
fn recall_json_carries_the_error_on_the_source() {
    // spec: CLI-284
    let (sb, broken) = one_broken();
    let r = sb.mind(&["recall", "--json"]);
    warned_once(&r);
    let doc = json(&r);
    let bad = entry(&doc, "/broken-src");
    assert_eq!(bad["error"]["kind"], "toml", "{doc}");
    assert!(
        bad["error"]["message"]
            .as_str()
            .unwrap()
            .contains("mind.toml"),
        "{doc}"
    );
    assert_eq!(bad["items"][0]["key"], "skill:ghost", "{doc}");
    assert_eq!(bad["items"][0]["installed"], true, "{doc}");
    assert!(bad["items"][0].get("orphaned").is_none(), "{doc}");

    broken.write_and_commit("mind.toml", "");
    let r = sb.mind(&["recall", "--json"]);
    assert!(!r.stderr.contains(WARNING), "{}", r.stderr);
    assert!(!r.stdout.contains("\"error\""), "{}", r.stdout);
}

#[test]
fn recall_of_one_item_reads_only_its_own_source() {
    // spec: CLI-283
    let (sb, _broken) = one_broken();
    assert!(sb.mind(&["learn", "review"]).success);
    let r = sb.mind(&["recall", "review"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(!r.stderr.contains(WARNING), "{}", r.stderr);
    warned_once(&sb.mind(&["recall", "ghost"]));
}

#[test]
fn probe_and_the_forest_list_the_failures_beside_the_rows() {
    // spec: CLI-283 CLI-284
    let (sb, broken) = one_broken();
    let r = sb.mind(&["probe", "--no-tui", "review"]);
    warned_once(&r);
    assert!(r.stdout.contains("skill:review"), "{}", r.stdout);

    for args in [&["probe", "--json"][..], &["recall", "--tree", "--json"]] {
        let r = sb.mind(args);
        warned_once(&r);
        let doc = json(&r);
        assert_eq!(doc["errors"].as_array().unwrap().len(), 1, "{doc}");
        assert_eq!(doc["errors"][0]["kind"], "toml", "{doc}");
        assert!(
            doc["errors"][0]["source"]
                .as_str()
                .unwrap()
                .ends_with("/broken-src"),
            "{doc}"
        );
        assert!(!doc["items"].as_array().unwrap().is_empty(), "{doc}");
    }

    broken.write_and_commit("mind.toml", "");
    for args in [&["probe", "--json"][..], &["recall", "--tree", "--json"]] {
        let doc = json(&sb.mind(args));
        assert!(doc.get("errors").is_none(), "{doc}");
    }
}

#[test]
fn learn_installs_from_the_other_sources() {
    // spec: CLI-283
    let (sb, _broken) = one_broken();
    warned_once(&sb.mind(&["learn", "review"]));
    assert!(sb.claude_home.join("skills/review/SKILL.md").exists());

    // Not found anywhere it could look: the warning says where it could not.
    let r = sb.mind(&["learn", "nope", "--json"]);
    assert!(!r.success);
    assert_eq!(json(&r)["error"]["kind"], "item-not-found", "{}", r.stdout);
    assert!(r.stderr.contains(WARNING), "{}", r.stderr);
}

#[test]
fn learn_from_the_broken_source_fails_with_its_error() {
    // spec: CLI-283
    let (sb, broken) = one_broken();
    let name = format!("{}/broken-src", broken.base_name());
    for args in [
        &["learn", &format!("{name}#other"), "--json"][..],
        &["learn", &format!("{name}#*"), "--json"],
        &["learn", &name, "--all", "--json"],
    ] {
        let r = sb.mind(args);
        assert!(!r.success, "{args:?}: {}", r.stdout);
        assert_eq!(json(&r)["error"]["kind"], "toml", "{args:?}: {}", r.stdout);
        assert!(!r.stderr.contains(WARNING), "{args:?}: {}", r.stderr);
    }
}

#[test]
fn meld_installs_a_new_source_beside_a_broken_one() {
    // spec: CLI-283
    let (sb, _broken) = one_broken();
    let new = Sandbox::bare("new-src");
    new.write_and_commit(
        "skills/fresh/SKILL.md",
        "---\nname: fresh\ndescription: fresh skill\n---\n# fresh\n",
    );
    new.write_and_commit(
        "skills/spare/SKILL.md",
        "---\nname: spare\ndescription: spare skill\n---\n# spare\n",
    );
    let spec = new.source_spec();
    let r = sb.mind(&["meld", &spec, "--learn", "fresh", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(sb.claude_home.join("skills/fresh/SKILL.md").exists());
    assert!(!sb.claude_home.join("skills/spare").exists());

    let name = format!("{}/new-src", new.base_name());
    let r = sb.mind(&["unmeld", &name, "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&["meld", &spec, "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(sb.claude_home.join("skills/spare/SKILL.md").exists());
}

#[test]
fn prune_keeps_the_items_of_a_source_it_cannot_scan() {
    // spec: CLI-283 CLI-245
    let (sb, broken) = one_broken();
    assert!(sb.mind(&["learn", "review"]).success);
    std::fs::remove_dir_all(sb.source.join("skills/review")).unwrap();

    // Naming the broken source asks about it.
    let name = format!("{}/broken-src", broken.base_name());
    let r = sb.mind(&["prune", &name, "--yes", "--json"]);
    assert!(!r.success, "{}", r.stdout);
    assert_eq!(json(&r)["error"]["kind"], "toml", "{}", r.stdout);

    warned_once(&sb.mind(&["prune", "--yes"]));
    assert!(!sb.claude_home.join("skills/review").exists());
    assert!(sb.claude_home.join("skills/ghost/SKILL.md").exists());

    let r = sb.mind(&["forget", "--dropped", "*", "--yes"]);
    warned_once(&r);
    assert!(sb.claude_home.join("skills/ghost/SKILL.md").exists());
}

#[test]
fn introspect_keeps_the_line_breaks_of_a_toml_error() {
    // spec: CLI-279
    let sb = Sandbox::new();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    sb.write_and_commit("mind.toml", "[source]\ndescription = oops\n");
    let r = sb.mind(&["introspect"]);
    assert!(r.success, "{}", r.stderr);
    assert!(
        r.stdout
            .lines()
            .any(|l| l.trim_start().starts_with("2 | description = oops")),
        "{}",
        r.stdout
    );
}
