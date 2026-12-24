//! What counts as an item: a kind directory that is a file, `[discover]`
//! matches and `[[items]]` paths of the wrong shape, and how `review` reports
//! them.

use super::*;

const SKILL: &str = "---\ndescription: a skill\n---\n# skill\n";
const AGENT: &str = "---\ndescription: an agent\n---\n# agent\n";

fn keys(sb: &Sandbox) -> Vec<String> {
    let mut keys = installed_keys(sb);
    keys.sort();
    keys
}

#[test]
fn a_file_named_like_a_kind_directory_is_no_items() {
    // spec: DSC-13
    let sb = Sandbox::bare("dsc13-file");
    sb.write_and_commit("skills/one/SKILL.md", SKILL);
    for name in ["tools", "agents", "rules", "commands", "workflows"] {
        sb.write_and_commit(name, "a plain file\n");
    }
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(keys(&sb), ["skill:one"]);
}

#[test]
fn a_glob_offers_only_matches_shaped_like_the_kind() {
    // spec: DSC-128 -- a directory for an agent, a file for a tool, and a
    // skill's directory in place of its SKILL.md are not items.
    let sb = Sandbox::bare("dsc128");
    sb.write_and_commit("skills/one/SKILL.md", SKILL);
    sb.write_and_commit("agents/good.md", AGENT);
    sb.write_and_commit("agents/sub/nested.md", AGENT);
    sb.write_and_commit("tools/lint/lint", "#!/bin/sh\n");
    sb.write_and_commit("tools/README.md", "# tools\n");
    sb.write_and_commit(
        "mind.toml",
        "[discover]\nskills = { include = [\"skills/*\"] }\n\
         agents = { include = [\"agents/*\"] }\ntools = { include = [\"tools/*\"] }\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(keys(&sb), ["agent:good", "tool:lint"]);

    // spec: CLI-295 -- the skill pattern matches nothing, and review says what
    // a skill glob matches.
    let r = sb.mind(&["review", &sb.source_spec()]);
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(r.success, "{all}");
    assert_eq!(all.matches("[empty-glob]").count(), 1, "{all}");
    assert!(
        all.contains("[discover].skills pattern 'skills/*' matches no item"),
        "{all}"
    );
    assert!(all.contains("skills/*/SKILL.md"), "{all}");
}

#[test]
fn a_declared_item_a_glob_also_matches_is_offered_once() {
    // spec: DSC-34 DSC-130 -- the declaration wins, so its description shows.
    let sb = Sandbox::bare("dsc130-same");
    sb.write_and_commit("skills/one/SKILL.md", SKILL);
    sb.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"skill\"\nname = \"one\"\npath = \"./skills/one\"\n\
         description = \"declared\"\n\n\
         [discover]\nskills = { include = [\"skills/*/SKILL.md\"] }\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let r = sb.mind(&["probe", "--no-tui"]);
    assert_eq!(r.stdout.matches("skill:one").count(), 1, "{}", r.stdout);
    assert!(r.stdout.contains("declared"), "{}", r.stdout);
}

#[test]
fn two_glob_matches_of_one_name_are_a_duplicate_item() {
    // spec: DSC-130
    let sb = Sandbox::bare("dsc130-dup");
    sb.write_and_commit("a/one/SKILL.md", SKILL);
    sb.write_and_commit("b/one/SKILL.md", SKILL);
    sb.write_and_commit(
        "mind.toml",
        "[discover]\nskills = { include = [\"*/one/SKILL.md\"] }\n",
    );
    let r = sb.mind(&["review", &sb.source_spec()]);
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(!r.success, "{all}");
    assert!(all.contains("offers skill 'one' more than once"), "{all}");
}

#[test]
fn a_declared_path_that_is_not_the_item_is_dropped_and_the_rest_offered() {
    // spec: DSC-129
    let sb = Sandbox::bare("dsc129");
    sb.write_and_commit("skills/one/SKILL.md", SKILL);
    sb.write_and_commit("skills/bare/notes.txt", "no anchor\n");
    sb.write_and_commit("one.md", AGENT);
    let entries = [
        ("skill", "one", "skills/one"),
        ("skill", "gone", "skills/gone"),
        ("skill", "file", "one.md"),
        ("skill", "bare", "skills/bare"),
        ("tool", "afile", "one.md"),
        ("agent", "adir", "skills/one"),
    ];
    let toml: String = entries
        .iter()
        .map(|(k, n, p)| format!("[[items]]\nkind = \"{k}\"\nname = \"{n}\"\npath = \"{p}\"\n\n"))
        .collect();
    sb.write_and_commit("mind.toml", &toml);

    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert_eq!(keys(&sb), ["skill:one"]);
    let problems = [
        ("skill 'gone'", "'skills/gone' does not exist"),
        (
            "skill 'file'",
            "'one.md' is a file, not the skill's directory",
        ),
        ("skill 'bare'", "'skills/bare/SKILL.md' does not exist"),
        (
            "tool 'afile'",
            "'one.md' is a file, not the tool's directory",
        ),
        (
            "agent 'adir'",
            "'skills/one' is a directory, not the agent's file",
        ),
    ];
    for (item, problem) in problems {
        let line = r
            .stderr
            .lines()
            .find(|l| l.contains(&format!("skipping {item}")))
            .unwrap_or_else(|| panic!("no warning for {item}: {}", r.stderr));
        // Once, though the meld scans the source more than once.
        assert_eq!(r.stderr.matches(line).count(), 1, "{}", r.stderr);
        assert!(line.contains(problem), "{line}");
    }

    // spec: CLI-295 -- each is a hard finding, in place of the warning.
    let r = sb.mind(&["review", &sb.source_spec()]);
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(!r.success, "{all}");
    assert_eq!(
        all.matches("[item-not-offered]").count(),
        problems.len(),
        "{all}"
    );
    assert!(!all.contains("warning: skipping"), "{all}");
}

#[test]
fn a_skill_declared_by_its_skill_md_is_the_directory_that_holds_it() {
    // spec: DSC-129
    let sb = Sandbox::bare("dsc129-anchor");
    sb.write_and_commit("lib/one/SKILL.md", SKILL);
    sb.write_and_commit("lib/one/notes.txt", "notes\n");
    sb.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"skill\"\nname = \"one\"\npath = \"lib/one/SKILL.md\"\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let skill = sb.claude_home.join("skills/one");
    assert!(skill.join("SKILL.md").is_file());
    assert!(skill.join("notes.txt").is_file());
}

#[test]
fn review_reports_an_item_dropped_for_its_own_manifest() {
    // spec: CLI-295 DSC-98
    let sb = Sandbox::bare("cli295-manifest");
    sb.write_and_commit("skills/one/SKILL.md", SKILL);
    sb.write_and_commit("skills/one/mind.toml", "[source]\ndescription = \"x\"\n");
    let r = sb.mind(&["review", &sb.source_spec()]);
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(!r.success, "{all}");
    assert!(
        all.contains("[item-not-offered]: skill 'one' is not offered"),
        "{all}"
    );
    assert!(!all.contains("[no-items]"), "{all}");
}

#[test]
fn a_blank_bin_falls_back_to_the_file_named_after_the_tool() {
    // spec: TOOL-5
    let sb = Sandbox::bare("tool5-blank");
    sb.write_and_commit("tools/lint/lint", "#!/bin/sh\n");
    sb.write_and_commit("tools/lint/TOOL.md", "---\nbin: \"\"\nbuild: \"\"\n---\n");
    sb.write_and_commit(
        "skills/one/SKILL.md",
        "---\ndescription: d\n---\nrun `{{tools:lint}}` now\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let text = std::fs::read_to_string(sb.claude_home.join("skills/one/SKILL.md")).unwrap();
    assert!(text.contains("/tool/lint/lint` now"), "{text}");
}
