#![cfg(test)]

use super::*;

// -------------------------------------------------------------------------
// plugin_name — INIT-11
// -------------------------------------------------------------------------

#[test]
fn plugin_name_namespace_flag_wins() {
    assert_eq!(
        plugin_name("dirname", Some("prefix"), Some("ns-flag")),
        "ns-flag"
    );
}

#[test]
fn plugin_name_mindfile_prefix_without_flag() {
    assert_eq!(plugin_name("dirname", Some("mypkg"), None), "mypkg");
}

#[test]
fn plugin_name_falls_back_to_dirname() {
    assert_eq!(plugin_name("myrepo", None, None), "myrepo");
}

#[test]
fn plugin_name_namespace_flag_overrides_prefix() {
    assert_eq!(
        plugin_name("dir", Some("pkg"), Some("override")),
        "override"
    );
}

// -------------------------------------------------------------------------
// render_marketplace_json — INIT-10
// -------------------------------------------------------------------------

#[test]
fn render_marketplace_json_no_skills_key() {
    let out = render_marketplace_json("myplugin", "A plugin", None);
    let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    assert_eq!(v["name"], "myplugin");
    let plugin = &v["plugins"][0];
    assert_eq!(plugin["name"], "myplugin");
    assert_eq!(plugin["source"], ".");
    assert_eq!(plugin["description"], "A plugin");
    assert!(
        plugin.get("skills").is_none(),
        "skills key must be absent when None"
    );
}

#[test]
fn render_marketplace_json_with_skills() {
    let skills = vec!["review".to_string(), "build".to_string()];
    let out = render_marketplace_json("pkg", "desc", Some(&skills));
    let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    let s = v["plugins"][0]["skills"].as_array().expect("skills array");
    assert_eq!(s.len(), 2);
    assert_eq!(s[0], "review");
    assert_eq!(s[1], "build");
}

#[test]
fn render_marketplace_json_with_empty_skills() {
    let skills: Vec<String> = vec![];
    let out = render_marketplace_json("p", "d", Some(&skills));
    let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    let s = v["plugins"][0]["skills"]
        .as_array()
        .expect("skills key present even if empty");
    assert!(s.is_empty());
}

#[test]
fn render_marketplace_json_name_in_both_top_and_entry() {
    let out = render_marketplace_json("foo", "bar", None);
    let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
    assert_eq!(v["name"], "foo", "top-level name");
    assert_eq!(v["plugins"][0]["name"], "foo", "entry name");
}

#[test]
fn render_marketplace_json_ends_with_newline() {
    let out = render_marketplace_json("n", "d", None);
    assert!(out.ends_with('\n'), "output must end with newline");
}

// -------------------------------------------------------------------------
// patch_source_meta — INIT-12
// -------------------------------------------------------------------------

#[test]
fn patch_source_meta_inserts_flat_skills_into_scaffold() {
    // No existing file: starts from scaffold. flat-skills is absent in the
    // scaffold, so it is inserted right after [source].
    let out = patch_source_meta(None, true, None);
    assert!(
        out.contains("flat-skills = true"),
        "must insert flat-skills: {out}"
    );
    // The rest of the scaffold content is preserved.
    assert!(out.contains("[source]"), "must keep [source] header: {out}");
    assert!(
        out.contains("description = \"\""),
        "must keep description line: {out}"
    );
}

#[test]
fn patch_source_meta_inserts_namespace_into_scaffold() {
    // spec: DSC-82 / INIT-11 -- patch_source_meta must write `namespace =` as
    // the active key (`prefix` is the deprecated read alias).
    let out = patch_source_meta(None, false, Some("mypkg"));
    assert!(
        out.contains("namespace = \"mypkg\""),
        "must insert namespace key: {out}"
    );
    // Must not emit `prefix =` as an active line (only `namespace =` is written).
    let active_prefix = out
        .lines()
        .any(|l| !l.trim_start().starts_with('#') && l.trim_start().starts_with("prefix ="));
    assert!(
        !active_prefix,
        "active key must be `namespace`, not `prefix`: {out}"
    );
}

#[test]
fn patch_source_meta_replaces_existing_flat_skills_false() {
    let existing = "[source]\nflat-skills = false\ndescription = \"\"\n";
    let out = patch_source_meta(Some(existing), true, None);
    assert!(
        out.contains("flat-skills = true"),
        "must replace false with true: {out}"
    );
    assert!(
        !out.contains("flat-skills = false"),
        "old value must be gone: {out}"
    );
}

#[test]
fn patch_source_meta_replaces_existing_prefix_key() {
    // spec: DSC-82 -- when the existing mind.toml uses the deprecated
    // `prefix = "old"`, patch_source_meta must normalize it to
    // `namespace = "new"` (single key, no duplication).
    let existing = "[source]\nprefix = \"old\"\ndescription = \"\"\n";
    let out = patch_source_meta(Some(existing), false, Some("new"));
    assert!(
        out.contains("namespace = \"new\""),
        "must write namespace = new: {out}"
    );
    // The old prefix key must be gone (replaced, not left alongside).
    assert!(
        !out.contains("prefix = \"old\""),
        "old prefix = old must be gone: {out}"
    );
    // No stray active `prefix =` line.
    let active_prefix = out
        .lines()
        .any(|l| !l.trim_start().starts_with('#') && l.trim_start().starts_with("prefix ="));
    assert!(!active_prefix, "no active prefix key must remain: {out}");
}

#[test]
fn patch_source_meta_inserts_after_source_header() {
    let existing = "[source]\ndescription = \"\"\n";
    let out = patch_source_meta(Some(existing), true, None);
    // flat-skills must appear before description (inserted right after [source]).
    let flat_pos = out.find("flat-skills").unwrap();
    let desc_pos = out.find("description").unwrap();
    assert!(
        flat_pos < desc_pos,
        "flat-skills must appear before description: {out}"
    );
}

#[test]
fn patch_source_meta_comment_lines_not_treated_as_active() {
    // A commented prefix line is not treated as an active key; the new
    // namespace is inserted as an active line (INIT-11 write key is
    // `namespace`).
    let existing = "[source]\n# prefix = \"old\"\ndescription = \"\"\n";
    let out = patch_source_meta(Some(existing), false, Some("real"));
    assert!(
        out.contains("namespace = \"real\""),
        "must insert active namespace key: {out}"
    );
    assert!(
        out.contains("# prefix = \"old\""),
        "must keep comment line: {out}"
    );
}

#[test]
fn patch_source_meta_both_flags() {
    // Both flags: flat-skills and namespace (INIT-11/INIT-12 write behavior).
    let out = patch_source_meta(None, true, Some("mypkg"));
    assert!(
        out.contains("flat-skills = true"),
        "must have flat-skills: {out}"
    );
    assert!(
        out.contains("namespace = \"mypkg\""),
        "must emit namespace key: {out}"
    );
}

#[test]
fn patch_source_meta_no_flags_returns_scaffold() {
    // Neither flag set: content is unchanged (just the scaffold).
    let out = patch_source_meta(None, false, None);
    assert_eq!(out, scaffold(), "no-op must return the scaffold unchanged");
}

#[test]
fn scaffold_declares_the_running_release_as_min_mind_version() {
    // spec: INIT-13
    let out = scaffold();
    let line = format!(
        "min-mind-version = \"{}\"",
        crate::discovery::mindfile::running_release_version()
    );
    assert!(out.contains(&line), "{out}");
    assert!(!out.contains("{version}"), "{out}");
    // The scaffold must load: the value passes the DSC-40 validator even
    // on a `-dev` build.
    let dir = std::env::temp_dir().join(format!("mind-scaffold-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mind.toml"), &out).unwrap();
    let loaded = crate::discovery::mindfile::MindToml::load(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    let loaded = loaded.expect("scaffold parses").expect("present");
    assert!(crate::discovery::mindfile::unmet_min_version(Some(&loaded)).is_none());
}

#[test]
fn running_release_version_drops_the_prerelease_suffix() {
    // spec: INIT-13
    let v = crate::discovery::mindfile::running_release_version();
    assert!(crate::discovery::mindfile::is_plausible_version(v), "{v}");
    assert!(env!("CARGO_PKG_VERSION").starts_with(v));
}

#[test]
fn patch_source_meta_existing_content_no_flags() {
    let existing = "[source]\ndescription = \"existing\"\n";
    let out = patch_source_meta(Some(existing), false, None);
    assert_eq!(
        out, existing,
        "no-op must return existing content unchanged"
    );
}

#[test]
fn toml_string_escapes_quotes_and_backslashes() {
    assert_eq!(toml_string("foo"), "\"foo\"");
    assert_eq!(toml_string("foo\"bar"), "\"foo\\\"bar\"");
    assert_eq!(toml_string("foo\\bar"), "\"foo\\\\bar\"");
}

// -------------------------------------------------------------------------
// set_key — M7: missing [source] section
// -------------------------------------------------------------------------

/// spec: M7 — when the file has no [source] header, set_key must append
/// one before inserting the key so the value lands in the right TOML scope.
#[test]
fn set_key_creates_source_section_when_absent() {
    // A mind.toml that only has [[items]] and no [source] block.
    let content = "[[items]]\nkind = \"skill\"\nname = \"foo\"\n";
    let out = set_key(content, "prefix", "\"mypkg\"");

    // The [source] header must now be present.
    assert!(
        out.contains("[source]"),
        "must create [source] section: {out}"
    );
    // The key must be present.
    assert!(
        out.contains("prefix = \"mypkg\""),
        "must insert key under [source]: {out}"
    );
    // [source] must precede the key.
    let source_pos = out.find("[source]").unwrap();
    let key_pos = out.find("prefix = \"mypkg\"").unwrap();
    assert!(source_pos < key_pos, "[source] must precede the key: {out}");
    // Original [[items]] content must be preserved.
    assert!(
        out.contains("[[items]]"),
        "must keep [[items]] section: {out}"
    );
    // Output must end with a newline.
    assert!(out.ends_with('\n'), "must end with newline: {out:?}");
}

/// spec: M7 regression — when [source] already exists, set_key inserts the
/// key right after the header (existing happy path must not regress).
#[test]
fn set_key_inserts_after_existing_source_section() {
    let content = "[source]\ndescription = \"\"\n";
    let out = set_key(content, "prefix", "\"mypkg\"");

    assert!(out.contains("prefix = \"mypkg\""), "must insert key: {out}");
    // The key must appear after [source].
    let source_pos = out.find("[source]").unwrap();
    let key_pos = out.find("prefix = \"mypkg\"").unwrap();
    assert!(
        source_pos < key_pos,
        "key must appear after [source]: {out}"
    );
    // description line must still be present.
    assert!(
        out.contains("description = \"\""),
        "must preserve existing lines: {out}"
    );
}

#[test]
fn patch_source_meta_touches_only_the_source_table() {
    // spec: INIT-12 -- a `[[discover.sources]]` entry's own `namespace`,
    // `flat-skills` and `prefix`-like keys are not the `[source]` keys.
    let content = "[source]\ndescription = \"d\"\nprefix = \"old\"\n\n\
                       [[discover.sources]]\nsource = \"a/b\"\nnamespace = \"keep\"\n\
                       flat-skills = false\n";
    let out = patch_source_meta(Some(content), true, Some("new"));
    let doc: toml::Value = toml::from_str(&out).expect(&out);
    assert_eq!(doc["source"]["namespace"].as_str(), Some("new"), "{out}");
    assert_eq!(doc["source"]["flat-skills"].as_bool(), Some(true), "{out}");
    assert!(doc["source"].get("prefix").is_none(), "{out}");
    let entry = &doc["discover"]["sources"][0];
    assert_eq!(entry["namespace"].as_str(), Some("keep"), "{out}");
    assert_eq!(entry["flat-skills"].as_bool(), Some(false), "{out}");
}

#[test]
fn patch_source_meta_finds_a_source_header_with_a_comment() {
    // spec: INIT-12 -- `[source]  # note` is the `[source]` header; no
    // second table is appended.
    let content = "[source]  # metadata\ndescription = \"d\"\n";
    let out = patch_source_meta(Some(content), false, Some("ns"));
    let doc: toml::Value = toml::from_str(&out).expect(&out);
    assert_eq!(doc["source"]["namespace"].as_str(), Some("ns"), "{out}");
    assert_eq!(doc["source"]["description"].as_str(), Some("d"), "{out}");
}

// ---- properties ---------------------------------------------------------

use crate::test_gen::{Gen, cases};

/// A one-line TOML string value holding arbitrary text.
fn gen_toml_string(g: &mut Gen) -> String {
    let s = g.any_string(0, 10).replace(['\n', '\r'], "");
    toml::Value::String(s).to_string()
}

/// The lines of a `key = """..."""` or `key = '''...'''` assignment whose
/// value spells table headers and `[source]` keys on lines of their own.
fn gen_multiline(g: &mut Gen, key: &str) -> Vec<String> {
    let basic = g.one_in(2);
    let q = if basic { "\"\"\"" } else { "'''" };
    let mut lines = vec![format!("{key} = {q}{}", g.pick(&["", "first", "\"x\""]))];
    for _ in 0..g.range(1, 4) {
        let mut decoys = vec![
            "[source]",
            "[ source ]",
            "[[discover.sources]]",
            "prefix = \"decoy\"",
            "namespace = 'decoy'",
            "flat-skills = true",
            "  # not a comment",
            "it's \"quoted\"",
            "",
        ];
        if basic {
            decoys.extend(["escaped \\\"\"\" quotes", "a line break \\"]);
        }
        lines.push(g.pick(&decoys).to_string());
    }
    let tail = if basic { "tail\"\"" } else { "tail''" };
    lines.push(format!(
        "{}{q}{}",
        g.pick(&["", "tail", tail]),
        g.pick(&["", "  # end"])
    ));
    lines
}

/// A `[source]` header in one of the spellings TOML allows.
fn gen_source_header(g: &mut Gen) -> String {
    g.pick(&[
        "[source]",
        "[source]  # metadata",
        "[ source ]",
        "[\"source\"]",
        "  [source]",
        "[source]#x",
    ])
    .to_string()
}

/// The lines of a `[source]` table: any of its keys, active or commented.
fn gen_source_table(g: &mut Gen) -> Vec<String> {
    let mut lines = vec![gen_source_header(g)];
    for key in ["description", "prefix", "namespace", "flat-skills", "lobe"] {
        match g.below(3) {
            0 => {}
            1 => lines.push(format!("# {key} = \"commented\"")),
            _ if key == "flat-skills" => {
                lines.push(format!("{key} = {}", g.pick(&["true", "false"])))
            }
            _ if g.one_in(3) => lines.extend(gen_multiline(g, key)),
            _ => lines.push(format!(
                "{key}{}= {}",
                g.pick(&[" ", "  ", ""]),
                gen_toml_string(g)
            )),
        }
    }
    lines
}

/// Tables other than `[source]`, several of which spell `[source]`'s keys.
/// A plain table (`[discover]`, `[profiles]`) appears at most once; `used`
/// tracks them.
fn gen_other_table(g: &mut Gen, used: &mut Vec<usize>) -> Vec<String> {
    let mut pick = g.below(4);
    if pick >= 2 {
        if used.contains(&pick) {
            pick = g.below(2);
        } else {
            used.push(pick);
        }
    }
    match pick {
        0 => vec![
            "[[discover.sources]]".into(),
            format!("source = {}", gen_toml_string(g)),
            format!("namespace = {}", gen_toml_string(g)),
            format!("prefix = {}", gen_toml_string(g)),
            "flat-skills = false".into(),
        ],
        1 => {
            let mut lines = vec![
                "[[items]]".into(),
                "kind = \"skill\"".into(),
                format!("name = {}", gen_toml_string(g)),
            ];
            if g.one_in(2) {
                lines.extend(gen_multiline(g, "description"));
            }
            lines
        }
        2 => vec![
            "[discover]  # globs".into(),
            format!("skills = [{}]", gen_toml_string(g)),
        ],
        _ => vec![
            "[profiles]".into(),
            format!("core = [{}]", gen_toml_string(g)),
        ],
    }
}

/// A `mind.toml`: a comment preamble, at most one `[source]` table, and
/// any number of other tables, in any order.
fn gen_mind_toml(g: &mut Gen) -> String {
    let mut lines: Vec<String> = Vec::new();
    if g.one_in(2) {
        lines.push("# a mind.toml".into());
    }
    let n = g.below(4);
    let source_at = (!g.one_in(4)).then(|| g.below(n + 1));
    let mut used = Vec::new();
    for i in 0..=n {
        if source_at == Some(i) {
            lines.extend(gen_source_table(g));
        }
        if i < n {
            lines.extend(gen_other_table(g, &mut used));
        }
        if g.one_in(2) {
            lines.push(String::new());
        }
    }
    let mut text = lines.join("\n");
    if !g.one_in(4) {
        text.push('\n');
    }
    text
}

// spec: INIT-12 DSC-82
#[test]
fn patch_source_meta_sets_only_the_source_keys() {
    cases(0x5caf_0001, 5_000, |g| {
        let input = gen_mind_toml(g);
        let before: toml::Table = toml::from_str(&input).unwrap_or_else(|e| panic!("{input}\n{e}"));
        let flat = g.one_in(2);
        let ns = g.one_in(4).then(|| g.any_string(0, 8));
        let out = patch_source_meta(Some(&input), flat, ns.as_deref());
        let after: toml::Table = toml::from_str(&out)
            .unwrap_or_else(|e| panic!("patched output must parse:\n{input}\n---\n{out}\n{e}"));

        let mut want = before.clone();
        let source = want
            .entry("source")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .unwrap();
        if flat {
            source.insert("flat-skills".into(), toml::Value::Boolean(true));
        }
        if let Some(ns) = &ns {
            source.insert("namespace".into(), toml::Value::String(ns.clone()));
            source.remove("prefix");
        }
        if !flat && ns.is_none() {
            want = before;
        }
        assert_eq!(after, want, "\n{input}\n---\n{out}");
        let comments = code_lines(&input)
            .into_iter()
            .filter(|&(l, code)| code && l.trim_start().starts_with('#'));
        for (line, _) in comments {
            assert!(
                out.lines().any(|o| o == line),
                "comment {line:?} kept:\n{out}"
            );
        }
    });
}
