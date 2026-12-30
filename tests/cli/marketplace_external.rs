//! The external plugins of a marketplace: what their entries give the
//! sub-source, and plugins in a subdirectory of their repo.

use crate::marketplace::source_named;
use crate::*;

/// A skill that needs no more than its name.
fn skill(name: &str) -> String {
    format!("---\nname: {name}\ndescription: the {name} skill\n---\n# {name}\n")
}

/// Write a marketplace to `catalog` with one entry `ext`: `keys` are JSON
/// members beside its `name`.
fn list_ext(catalog: &Sandbox, keys: &str) {
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(r#"{{"name":"m","plugins":[{{"name":"ext",{keys}}}]}}"#),
    );
}

/// The `source` member of an entry for the plugin at `path` in `repo`.
fn subdir_source(repo: &Sandbox, path: &str) -> String {
    format!(
        r#""source":{{"source":"git-subdir","url":"file://{}","path":"{path}"}}"#,
        repo.source_spec()
    )
}

/// The `source` member of an entry for the whole of `repo`.
fn repo_source(repo: &Sandbox) -> String {
    format!(r#""source":"file://{}""#, repo.source_spec())
}

/// Give `catalog` a plugin of its own, so that it has an item without `ext`.
fn offer_own(catalog: &Sandbox) {
    catalog.write_and_commit(".claude-plugin/plugin.json", r#"{"name":"cat"}"#);
    catalog.write_and_commit("skills/own/SKILL.md", &skill("own"));
}

fn ok(run: Run) -> Run {
    assert!(run.success, "{} {}", run.stdout, run.stderr);
    run
}

/// The names of the registered sources.
fn source_names(sb: &Sandbox) -> Vec<String> {
    parse_json(&read_sources_json(sb))["sources"]
        .as_array()
        .expect("sources array")
        .iter()
        .map(|s| s["name"].as_str().expect("a name").to_string())
        .collect()
}

/// A repo with a plugin of its own, whose `plugin.json` describes it.
fn described_plugin(name: &str) -> Sandbox {
    let ext = Sandbox::bare(name);
    ext.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"own","version":"1.0","description":"its own words"}"#,
    );
    ext.write_and_commit("skills/inside/SKILL.md", &skill("inside"));
    ext
}

/// A repo with a plugin in `tools/plug`, and a root that offers, curates, and
/// describes something else in every way a repo can.
fn monorepo(name: &str) -> Sandbox {
    let ext = Sandbox::bare(name);
    let other = Sandbox::bare("other");
    ext.write_and_commit(
        "mind.toml",
        &format!(
            "[source]\ndescription = \"the whole monorepo\"\n\
             [discover]\nskills = {{ include = [\"skills/*/SKILL.md\"] }}\n\
             sources = [{{ source = \"{}\" }}]\n\
             [profiles]\ndefault = [\"skill:elsewhere\"]\n",
            other.source_spec()
        ),
    );
    ext.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"inner","plugins":[{{"name":"inner","source":"file://{}"}}]}}"#,
            other.source_spec()
        ),
    );
    ext.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"root","version":"7.7","description":"the root plugin"}"#,
    );
    ext.write_and_commit("skills/elsewhere/SKILL.md", &skill("elsewhere"));
    ext.write_and_commit(
        "tools/plug/.claude-plugin/plugin.json",
        r#"{"name":"plug","version":"1.2","description":"the plugin itself"}"#,
    );
    ext.write_and_commit("tools/plug/skills/inside/SKILL.md", &skill("inside"));
    ext
}

// spec: MKT-6 MKT-8 MKT-10
// As in Claude, the entry's description wins, and the plugin's own version.
#[test]
fn an_entrys_metadata_outlives_every_reread() {
    let ext = described_plugin("described-ext");
    let own = |version: &str| {
        ext.write_and_commit(
            ".claude-plugin/plugin.json",
            &format!(r#"{{"name":"own"{version},"description":"its own words"}}"#),
        );
    };
    let catalog = Sandbox::bare("described-catalog");
    let source = repo_source(&ext);
    list_ext(
        &catalog,
        &format!(r#"{source},"version":"2.0","description":"the entry's words""#),
    );
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]));
    let expect = |version: &str, description: &str, after: &str| {
        let sub = source_named(&catalog, "@ext");
        assert_eq!(sub["description"], description, "{after}: {sub}");
        assert_eq!(sub["plugin_version"], version, "{after}: {sub}");
        assert_eq!(sub["origin"], "claude-marketplace", "{after}: {sub}");
    };
    expect("1.0", "the entry's words", "meld");
    own(r#","version":"1.1""#);
    ok(catalog.mind(&["sync"]));
    expect("1.1", "the entry's words", "sync");
    own("");
    ok(catalog.mind(&["upgrade", "--yes"]));
    expect("2.0", "the entry's words", "upgrade");

    // What the entry says now applies, and what it no longer says is the
    // plugin's own again.
    list_ext(&catalog, &format!(r#"{source},"version":"3.0""#));
    ok(catalog.mind(&["sync"]));
    expect("3.0", "its own words", "a changed entry");
    let name = source_named(&catalog, "@ext")["name"].clone();
    ok(catalog.mind(&[
        "meld",
        &format!("file://{}", ext.source_spec()),
        "--namespace",
        "ext",
        "--pin",
        "HEAD",
        "--register-only",
    ]));
    let sub = source_named(&catalog, "@ext");
    assert_eq!(sub["name"], name, "re-pinned, not melded again");
    assert_eq!(sub["pin"]["kind"], "ref", "{sub}");
    expect("3.0", "its own words", "a re-pin");
}

// spec: DSC-56 MKT-7
#[test]
fn the_probe_hint_is_for_a_marketplace_that_lists_other_repos() {
    let hint = "this source curates other sources; run `mind probe`";
    let own = Sandbox::from_example("marketplace-catalog");
    let r = ok(own.mind(&["meld", &own.source_spec(), "--yes"]));
    assert!(!r.stdout.contains(hint), "{}", r.stdout);

    let ext = described_plugin("hinted-ext");
    let catalog = Sandbox::bare("hinted-catalog");
    list_ext(&catalog, &repo_source(&ext));
    let r = ok(catalog.mind(&["meld", &catalog.source_spec(), "--yes"]));
    assert!(r.stdout.contains(hint), "{}", r.stdout);
}

// spec: MKT-10 MKT-6
#[test]
fn a_plugin_manifest_added_later_is_read_at_the_next_sync() {
    let sb = Sandbox::bare("late-plugin");
    sb.write_and_commit("skills/inside/SKILL.md", &skill("inside"));
    ok(sb.mind(&["meld", &sb.source_spec(), "--register-only"]));
    assert_eq!(
        source_named(&sb, "late-plugin")["origin"],
        serde_json::Value::Null
    );
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"own","version":"1.0","description":"its own words"}"#,
    );
    ok(sb.mind(&["sync"]));
    let source = source_named(&sb, "late-plugin");
    assert_eq!(source["origin"], "claude-plugin", "{source}");
    assert_eq!(source["plugin_version"], "1.0", "{source}");
    assert_eq!(source["description"], "its own words", "{source}");

    sb.remove_and_commit(".claude-plugin/plugin.json");
    ok(sb.mind(&["sync"]));
    let source = source_named(&sb, "late-plugin");
    assert_eq!(source["origin"], serde_json::Value::Null, "{source}");
    assert_eq!(
        source["plugin_version"],
        serde_json::Value::Null,
        "{source}"
    );
}

// spec: MKT-19 STO-102
#[test]
fn a_plugin_directory_is_all_a_sub_source_offers() {
    let ext = monorepo("mono-ext");
    let catalog = Sandbox::bare("mono-catalog");
    list_ext(&catalog, &subdir_source(&ext, "tools/plug"));
    let meld = ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));

    let mut names = source_names(&catalog);
    names.sort();
    assert_eq!(names.len(), 2, "the catalog and the plugin: {names:?}");
    assert!(
        !meld.stdout.contains("manifest"),
        "nothing of the plugin is ignored: {}",
        meld.stdout
    );
    assert_eq!(installed_keys(&catalog), ["skill:ext:inside"]);
    let sub = source_named(&catalog, "@ext");
    assert_eq!(sub["plugin_path"], "tools/plug", "{sub}");
    assert_eq!(sub["roots"], serde_json::Value::Null, "{sub}");
    assert_eq!(sub["description"], "the plugin itself", "{sub}");
    assert_eq!(sub["plugin_version"], "1.2", "{sub}");

    // The re-walk of `sync` and the plan of `curate` read no more of the repo.
    ok(catalog.mind(&["sync"]));
    let curate = ok(catalog.mind(&["curate", "--yes"]));
    let mut after = source_names(&catalog);
    after.sort();
    assert_eq!(after, names, "{} {}", curate.stdout, curate.stderr);
    ok(catalog.mind(&["upgrade", "--yes"]));
    assert_eq!(installed_keys(&catalog), ["skill:ext:inside"]);
}

// spec: MKT-19 MKT-22
#[test]
fn a_moved_plugin_directory_is_followed() {
    let ext = Sandbox::bare("moved-ext");
    ext.write_and_commit("old/skills/inside/SKILL.md", &skill("inside"));
    let catalog = Sandbox::bare("moved-catalog");
    list_ext(&catalog, &subdir_source(&ext, "old"));
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));

    // The marketplace names a directory the plugin's repo does not have yet.
    list_ext(&catalog, &subdir_source(&ext, "new/place"));
    ok(catalog.mind(&["sync"]));
    assert_eq!(source_named(&catalog, "@ext")["plugin_path"], "old");

    ext.write_and_commit("new/place/skills/inside/SKILL.md", &skill("inside"));
    ext.remove_and_commit("old/skills/inside/SKILL.md");
    ok(catalog.mind(&["upgrade", "--yes"]));
    assert_eq!(source_named(&catalog, "@ext")["plugin_path"], "new/place");
    assert_eq!(installed_keys(&catalog), ["skill:ext:inside"]);

    // The plugin became the whole repo.
    list_ext(&catalog, &repo_source(&ext));
    ext.write_and_commit("skills/whole/SKILL.md", &skill("whole"));
    ok(catalog.mind(&["sync"]));
    let sub = source_named(&catalog, "@ext");
    assert_eq!(sub["plugin_path"], serde_json::Value::Null, "{sub}");
    let probe = ok(catalog.mind(&["probe", "--no-tui"]));
    assert!(probe.stdout.contains("skill:ext:whole"), "{}", probe.stdout);
}

// spec: MKT-19 DSC-79
#[test]
fn a_plugin_directory_that_is_not_there_is_named() {
    let ext = Sandbox::bare("absent-ext");
    ext.write_and_commit("skills/inside/SKILL.md", &skill("inside"));
    let catalog = Sandbox::bare("absent-catalog");
    list_ext(&catalog, &subdir_source(&ext, "tools/plug"));
    offer_own(&catalog);
    let r = ok(catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]));
    assert!(
        r.stderr.contains("'tools/plug'") && r.stderr.contains("not a directory"),
        "{}",
        r.stderr
    );
    assert!(!r.stderr.contains("clone failed"), "{}", r.stderr);
    assert_eq!(source_names(&catalog).len(), 1);
}

// spec: MKT-19 -- like every path a manifest gives (MKT-9).
#[cfg(unix)]
#[test]
fn a_plugin_directory_outside_its_clone_is_refused() {
    let outside = Sandbox::bare("outside");
    outside.write_and_commit("skills/secret/SKILL.md", &skill("secret"));
    let ext = Sandbox::bare("linked-ext");
    std::os::unix::fs::symlink(&outside.source, ext.source.join("plug")).unwrap();
    ext.write_and_commit("README.md", "a link\n");
    let catalog = Sandbox::bare("linked-catalog");
    list_ext(&catalog, &subdir_source(&ext, "plug"));
    offer_own(&catalog);
    let r = ok(catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]));
    assert!(r.stderr.contains("not a directory"), "{}", r.stderr);
    assert_eq!(source_names(&catalog).len(), 1);
}

// spec: MKT-4
#[test]
fn what_an_external_plugin_declares_is_counted() {
    let hooks = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"true"}]}]}}"#;
    let entry_keys = r#""mcpServers":{"db":{"command":"db"}}"#;
    let note = "1 hook, 1 mcp server not installed (no mind equivalent)";

    let ext = monorepo("counted-ext");
    ext.write_and_commit("tools/plug/hooks/hooks.json", hooks);
    ext.write_and_commit(".mcp.json", r#"{"mcpServers":{"root":{"command":"r"}}}"#);
    let catalog = Sandbox::bare("counted-catalog");
    list_ext(
        &catalog,
        &format!("{},{entry_keys}", subdir_source(&ext, "tools/plug")),
    );
    let r = ok(catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]));
    assert!(r.stdout.contains(note), "{}", r.stdout);

    // A repo that is a plugin only because a marketplace lists it.
    let ext = Sandbox::bare("counted-whole");
    ext.write_and_commit("skills/inside/SKILL.md", &skill("inside"));
    ext.write_and_commit("hooks/hooks.json", hooks);
    let catalog = Sandbox::bare("counted-whole-catalog");
    list_ext(&catalog, &format!("{},{entry_keys}", repo_source(&ext)));
    let r = ok(catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]));
    assert!(r.stdout.contains(note), "{}", r.stdout);
}

// spec: DUMP-4 MKT-19
#[test]
fn a_dumped_plugin_directory_melds_again() {
    let ext = Sandbox::bare("dumped-ext");
    ext.write_and_commit("skills/elsewhere/SKILL.md", &skill("elsewhere"));
    ext.write_and_commit("tools/plug/skills/inside/SKILL.md", &skill("inside"));
    let catalog = Sandbox::bare("dumped-catalog");
    list_ext(&catalog, &subdir_source(&ext, "tools/plug"));
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));
    let dump = ok(catalog.mind(&["dump"]));
    assert!(
        dump.stdout.contains(r#"roots = ["tools/plug"]"#),
        "{}",
        dump.stdout
    );

    let again = Sandbox::bare("again");
    again.write_and_commit("mind.toml", &dump.stdout);
    ok(again.mind(&["meld", &again.source_spec(), "--yes"]));
    assert_eq!(installed_keys(&again), installed_keys(&catalog));
}

// spec: DUMP-12 MKT-19
// A re-meld ignores the emitted roots when the repo declares its own discovery
// (DSC-60), so the plugin's items are not in the dump.
#[test]
fn a_dump_names_the_plugin_items_a_remeld_would_not_offer() {
    let ext = monorepo("gated-ext");
    let catalog = Sandbox::bare("gated-catalog");
    list_ext(&catalog, &subdir_source(&ext, "tools/plug"));
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));
    let dump = ok(catalog.mind(&["dump"]));
    assert!(
        dump.stderr.contains("left out of the dump: skill:inside"),
        "{}",
        dump.stderr
    );
    assert!(dump.stdout.contains("install = false"), "{}", dump.stdout);
}

// spec: MKT-27 MKT-22 MKT-30 STO-103 DUMP-12
// The component paths an entry declares are the sub-source's, and follow it.
#[test]
fn an_entrys_component_paths_are_recorded_and_followed() {
    let ext = Sandbox::bare("paths-ext");
    ext.write_and_commit("skills/std/SKILL.md", &skill("std"));
    ext.write_and_commit("pack/late/SKILL.md", &skill("late"));
    ext.write_and_commit("other/next/SKILL.md", &skill("next"));
    let catalog = Sandbox::bare("paths-catalog");
    let source = repo_source(&ext);
    list_ext(&catalog, &format!(r#"{source},"skills":"./pack""#));
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));
    assert_eq!(
        installed_keys(&catalog),
        ["skill:ext:late", "skill:ext:std"]
    );
    let recorded = |sb: &Sandbox| source_named(sb, "@ext")["plugin_components"].clone();
    assert_eq!(
        recorded(&catalog),
        serde_json::json!({"skills": [{"path": "./pack"}]})
    );

    // A dump has no key for them, so it leaves out what only they reach.
    let dump = ok(catalog.mind(&["dump"]));
    assert!(
        dump.stderr.contains(
            "@ext: left out of the dump: skill:late; only the component paths of a marketplace \
             entry reach them, and a dump cannot record those"
        ),
        "{}",
        dump.stderr
    );
    assert!(!dump.stdout.contains("late"), "{}", dump.stdout);

    list_ext(&catalog, &format!(r#"{source},"skills":"./other""#));
    let sync = ok(catalog.mind(&["sync"]));
    assert!(
        sync.stdout
            .contains("changes what it offers: removed skill:ext:late; added skill:ext:next\n"),
        "{}",
        sync.stdout
    );
    let again = ok(catalog.mind(&["sync"]));
    assert!(!again.stdout.contains("note:"), "{}", again.stdout);
    assert_eq!(
        recorded(&catalog),
        serde_json::json!({"skills": [{"path": "./other"}]})
    );
    let probe = ok(catalog.mind(&["probe", "--no-tui"]));
    assert!(probe.stdout.contains("skill:ext:next"), "{}", probe.stdout);

    // `upgrade` syncs first.
    list_ext(&catalog, &source);
    let upgrade = ok(catalog.mind(&["upgrade", "--yes", "--json"]));
    parse_json(&upgrade.stdout);
    assert!(
        upgrade
            .stderr
            .contains("changes what it offers: removed skill:ext:next\n"),
        "{}",
        upgrade.stderr
    );
    assert_eq!(recorded(&catalog), serde_json::Value::Null);
}

// spec: MKT-30
// The items a new commit changes are not the entry's doing.
#[test]
fn a_re_pin_names_what_the_entry_changes_and_no_more() {
    let ext = Sandbox::bare("noted-ext");
    ext.write_and_commit("pack/one/SKILL.md", &skill("one"));
    ext.write_and_commit("packs/two/SKILL.md", &skill("two"));
    let before = git_out(&ext.source, &["rev-parse", "HEAD"]);
    ext.write_and_commit("skills/fresh/SKILL.md", &skill("fresh"));
    let after = git_out(&ext.source, &["rev-parse", "HEAD"]);

    let catalog = Sandbox::bare("noted-catalog");
    let list = |sha: &str, skills: &str| {
        let url = ext.source_spec();
        let entry =
            format!(r#""source":{{"url":"file://{url}","sha":"{sha}"}},"skills":"{skills}""#);
        list_ext(&catalog, &entry);
    };
    list(&before, "./pack");
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));
    list(&after, "./packs");
    let sync = ok(catalog.mind(&["sync"]));
    assert!(!sync.stdout.contains("note:"), "{}", sync.stdout);
    let curate = ok(catalog.mind(&["curate", "--yes"]));
    assert!(
        curate
            .stdout
            .contains("changes what it offers: removed skill:ext:one; added skill:ext:two\n"),
        "{}",
        curate.stdout
    );
}

// spec: MKT-22 MKT-27 CUR-5
// What an entry says of a new pin is not true of the checkout at the old one.
#[test]
fn an_entry_with_a_new_pin_describes_the_plugin_once_it_is_re_pinned() {
    let head = |sb: &Sandbox| git_out(&sb.source, &["rev-parse", "HEAD"]);
    let ext = Sandbox::bare("repinned-ext");
    ext.write_and_commit("mind.toml", "[source]\nprune = true\n");
    ext.write_and_commit("old/pack/one/SKILL.md", &skill("one"));
    ext.write_and_commit("new/README.md", "to come\n");
    let before = head(&ext);
    ext.write_and_commit("new/packs/one/SKILL.md", &skill("one"));
    ext.remove_and_commit("old/pack/one/SKILL.md");
    let after = head(&ext);

    let catalog = Sandbox::bare("repinned-catalog");
    let entry = |dir: &str, sha: Option<&str>, skills: &str| {
        let sha = sha.map_or(String::new(), |s| format!(r#","sha":"{s}""#));
        format!(
            r#""source":{{"source":"git-subdir","url":"file://{}","path":"{dir}"{sha}}},"skills":"{skills}""#,
            ext.source_spec()
        )
    };
    list_ext(&catalog, &entry("old", Some(&before), "./pack"));
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));
    assert_eq!(installed_keys(&catalog), ["skill:ext:one"]);
    let plugin = || {
        let sub = source_named(&catalog, "@ext");
        let skills = sub["plugin_components"]["skills"][0]["path"].clone();
        (sub["plugin_path"].clone(), skills)
    };

    list_ext(&catalog, &entry("new", Some(&after), "./packs"));
    for args in [&["sync"][..], &["upgrade", "--yes"]] {
        ok(catalog.mind(args));
        assert_eq!(plugin(), ("old".into(), "./pack".into()), "{args:?}");
        assert_eq!(installed_keys(&catalog), ["skill:ext:one"], "{args:?}");
    }
    ok(catalog.mind(&["curate", "--yes"]));
    assert_eq!(plugin(), ("new".into(), "./packs".into()));
    assert_eq!(installed_keys(&catalog), ["skill:ext:one"]);

    // An entry that has no pin any more leaves the source at its commit.
    ext.write_and_commit("new/more/two/SKILL.md", &skill("two"));
    list_ext(&catalog, &entry("new", None, "./more"));
    ok(catalog.mind(&["upgrade", "--yes"]));
    assert_eq!(plugin(), ("new".into(), "./packs".into()));
    assert_eq!(installed_keys(&catalog), ["skill:ext:one"]);
}

// spec: MKT-8 MKT-12 NS-29
#[test]
fn an_external_plugin_whose_name_is_reserved_has_no_namespace() {
    let plain = Sandbox::bare("reserved-ext");
    plain.write_and_commit("skills/inside/SKILL.md", &skill("inside"));
    let described = described_plugin("reserved-described");
    let catalog = Sandbox::bare("reserved-catalog");
    let list = |plugins: &[(&str, &Sandbox)]| {
        let plugins: Vec<String> = plugins
            .iter()
            .map(|(name, repo)| format!(r#"{{"name":"{name}",{}}}"#, repo_source(repo)))
            .collect();
        catalog.write_and_commit(
            ".claude-plugin/marketplace.json",
            &format!(r#"{{"name":"m","plugins":[{}]}}"#, plugins.join(",")),
        );
    };
    list(&[("prompt", &plain), ("x/y", &described)]);
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));
    // The second one's `plugin.json` has a name that can be a namespace.
    assert_eq!(
        installed_keys(&catalog),
        ["skill:inside", "skill:own:inside"]
    );
    let curate = parse_json(&ok(catalog.mind(&["curate", "--check", "--json"])).stdout);
    assert_eq!(curate["changes"], serde_json::json!([]), "{curate}");

    // Two of them would be one source.
    list(&[("prompt", &plain), ("hook", &plain), ("x/y", &described)]);
    let sync = parse_json(&ok(catalog.mind(&["sync", "--json"])).stdout);
    assert_eq!(
        sync["skipped"],
        serde_json::json!([{"source": "hook", "reason": "entry-invalid"}])
    );
    let review = catalog.mind(&["review", &catalog.source_spec()]);
    assert!(
        review
            .stderr
            .contains("neither 'prompt' nor 'hook' can be a namespace"),
        "{}",
        review.stderr
    );
    list(&[("kit", &plain), ("kit", &plain)]);
    let review = catalog.mind(&["review", &catalog.source_spec()]);
    assert!(
        review.stderr.contains("'kit' is listed twice"),
        "{}",
        review.stderr
    );
}

// spec: MKT-28 HOOK-131
// The `mind.toml` beside a plugin's own `SKILL.md` is that skill's, unless it is
// the one of the repo.
#[test]
fn a_plugin_that_is_a_skill_has_the_hooks_of_its_directory() {
    let hook = |word: &str| format!("[[hooks]]\nrun = \"echo {word}\"\n");
    let ext = Sandbox::bare("hooked-ext");
    ext.write_and_commit("solo/SKILL.md", &skill("solo"));
    ext.write_and_commit("solo/mind.toml", &hook("from-solo"));
    ext.write_and_commit("mind.toml", &hook("from-the-repo"));
    let catalog = Sandbox::bare("hooked-catalog");
    catalog.write_and_commit("own/SKILL.md", &skill("own"));
    catalog.write_and_commit("own/mind.toml", &hook("from-own"));
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"m","plugins":[{{"name":"a","source":"./own"}},{{"name":"ext",{}}}]}}"#,
            subdir_source(&ext, "solo")
        ),
    );
    ok(catalog.mind(&[
        "meld",
        &catalog.source_spec(),
        "--recursive",
        "--yes",
        "--accept-hooks",
    ]));
    let history = parse_json(&ok(catalog.mind(&["--json", "hooks", "history"])).stdout);
    let mut ran: Vec<(String, String)> = history["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|r| {
            let text = |key: &str| r[key].as_str().unwrap_or_default().to_string();
            (text("item"), text("command"))
        })
        .collect();
    ran.sort();
    let row = |item: &str, run: &str| (item.to_string(), format!("echo {run}"));
    assert_eq!(
        ran,
        [
            row("", "from-the-repo"),
            row("skill:a:own", "from-own"),
            row("skill:ext:solo", "from-solo")
        ],
        "{history}"
    );
    let review = ok(catalog.mind(&["review", &catalog.source_spec()]));
    assert!(review.stdout.contains("echo from-own"), "{}", review.stdout);
}

// spec: CLI-130 MKT-19 MKT-27
// The selector of a melded source names what is melded, not the repo around it.
#[test]
fn a_review_of_a_melded_plugin_is_of_that_plugin() {
    let ext = monorepo("reviewed-ext");
    ext.write_and_commit("skills/elsewhere/SKILL.md", "no description\n");
    ext.write_and_commit("tools/plug/more/extra/SKILL.md", "none here either\n");
    let catalog = Sandbox::bare("reviewed-catalog");
    let source = subdir_source(&ext, "tools/plug");
    list_ext(&catalog, &format!(r#"{source},"skills":"./more""#));
    ok(catalog.mind(&["meld", &catalog.source_spec(), "--recursive", "--yes"]));
    let name = source_named(&catalog, "@ext")["name"]
        .as_str()
        .unwrap()
        .to_string();
    let review = ok(catalog.mind(&["review", &name]));
    assert!(
        review.stdout.contains("extra: no description"),
        "{}",
        review.stdout
    );
    assert!(!review.stdout.contains("elsewhere"), "{}", review.stdout);
    let whole = catalog.mind(&["review", &ext.source_spec()]);
    let all = format!("{}{}", whole.stdout, whole.stderr);
    assert!(all.contains("elsewhere"), "{all}");
}

// spec: MKT-7 DSC-68 DSC-57
// A marketplace has no way to say what happens when a plugin's repo asks for
// credentials, so one private plugin does not keep the others out.
#[test]
fn a_plugin_the_consumer_may_not_read_is_skipped() {
    let ext = described_plugin("public-ext");
    let catalog = Sandbox::bare("private-catalog");
    let path = prepend_path(&fake_git_bin_dir(&catalog.base));
    let envs = [("PATH", path.as_str())];
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"m","plugins":[
                {{"name":"private","source":"https://example.com/o/private"}},
                {{"name":"ext",{}}}]}}"#,
            repo_source(&ext)
        ),
    );
    let expect_skip = |run: Run, after: &str| {
        let run = ok(run);
        assert!(
            run.stderr
                .contains("example.com/o/private@private due to authentication failure (skipping)"),
            "{after}: {}",
            run.stderr
        );
        let doc = parse_json(&run.stdout);
        assert_eq!(
            doc["skipped"][0]["reason"], "auth-failure",
            "{after}: {doc}"
        );
        assert_eq!(source_names(&catalog).len(), 2, "{after}");
        source_named(&catalog, "@ext");
    };
    let spec = catalog.source_spec();
    expect_skip(
        catalog.mind_env(&["meld", &spec, "--json", "--register-only"], &envs),
        "meld",
    );
    expect_skip(catalog.mind_env(&["sync", "--json"], &envs), "sync");
}

// spec: MKT-25 DSC-79
// `ref` is a branch or a tag. A branch moves with the plugin's repo.
#[test]
fn a_ref_follows_the_branch_or_the_tag_it_names() {
    let (ext, v1, v2) = make_pinnable_repo("ref-ext");
    let catalog = Sandbox::bare("ref-catalog");
    let plugin = |name: &str| {
        format!(
            r#"{{"name":"{name}","source":{{"url":"file://{}","ref":"{name}"}}}}"#,
            ext.source_spec()
        )
    };
    let plugins = ["main", "stable", "v1.0", "gone"].map(plugin).join(",");
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(r#"{{"name":"m","plugins":[{plugins}]}}"#),
    );
    let r = ok(catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]));
    assert!(
        r.stderr.contains("'gone'") && r.stderr.contains("branch or tag"),
        "{}",
        r.stderr
    );
    assert_eq!(
        source_names(&catalog).len(),
        4,
        "the catalog and three plugins"
    );
    let expect = |name: &str, kind: &str, commit: &str| {
        let sub = source_named(&catalog, &format!("@{name}"));
        assert_eq!(sub["pin"], serde_json::json!({"kind": kind, "value": name}));
        assert_eq!(sub["commit"], *commit, "{sub}");
    };
    expect("main", "follow-branch", &v2);
    expect("stable", "follow-branch", &v1);
    expect("v1.0", "tag", &v1);

    git(&ext.source, &["branch", "-f", "stable", "main"]);
    ok(catalog.mind(&["sync"]));
    expect("stable", "follow-branch", &v2);
    expect("v1.0", "tag", &v1);
}
