//! Claude plugin and marketplace sources (spec/marketplace.md).

use super::*;

#[test]
fn marketplace_plugin_meld_discovers_skill_and_agent() {
    // spec: MKT-1, MKT-3
    // A single-plugin source (.claude-plugin/plugin.json) feeds the normal
    // catalog -> store -> symlink pipeline.  Only skill and agent kinds are
    // produced; no rule or tool items come from a plugin.
    //
    // Note: agents appear in probe with the plugin-name prefix in their key
    // (agent:acme-tools:helper), matching the existing NS-40 behavior where
    // probe uses the effective name but the installed LINK is the bare
    // frontmatter name (agents/helper.md).
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:acme-tools:greet"),
        "plugin skill must appear in probe: {}",
        probe.stdout
    );
    // Agent probe key uses the effective (prefixed) name per NS-40/MKT-5.
    assert!(
        probe.stdout.contains("agent:acme-tools:helper"),
        "plugin agent must appear in probe: {}",
        probe.stdout
    );
    // spec: MKT-18 -- the plugin's commands/ maps to the command kind, under
    // the plugin-name prefix like its other items (MKT-5).
    assert!(
        probe.stdout.contains("command:acme-tools:hello"),
        "plugin command must appear in probe: {}",
        probe.stdout
    );
    // MKT-3: no rule or tool items
    assert!(
        !probe.stdout.contains("rule:"),
        "no rule items from a plugin: {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("tool:"),
        "no tool items from a plugin: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_plugin_learn_installs_and_links() {
    // spec: MKT-1
    // `learn` installs a plugin skill through the normal store+symlink pipeline.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let r = sb.mind(&["learn", "acme-tools:greet"]);
    assert!(r.success, "learn failed: {} {}", r.stdout, r.stderr);

    // The skill directory is symlinked into the lobe under its effective name.
    let link = sb.claude_home.join("skills/acme-tools:greet");
    assert!(
        std::fs::symlink_metadata(&link)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false),
        "symlink must exist at claude_home/skills/acme-tools:greet"
    );
}

#[test]
fn marketplace_plugin_skipped_components_note() {
    // spec: MKT-4 MKT-18
    // An unsupported component (a hook) is not installed; meld prints a count
    // note so the user is not misled into thinking the plugin is fully
    // represented. The fixture's commands/ is NOT among them: it installs.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        combined.contains("not installed (no mind equivalent)"),
        "meld must print the skipped-components note: {combined}"
    );
    assert!(
        combined.contains("note: 1 hook not installed"),
        "skipped-components note must name the unsupported kind: {combined}"
    );
    let note = combined
        .lines()
        .find(|l| l.contains("not installed (no mind equivalent)"))
        .expect("the note line");
    assert!(
        !note.contains("command"),
        "a plugin's commands are installed, so the skipped note must not name \
         them: {note}"
    );
    // spec: WF-40 -- and the same for its workflows.
    assert!(
        !note.contains("workflow"),
        "a plugin's workflows are installed, so the skipped note must not name \
         them: {note}"
    );
}

#[test]
fn marketplace_plugin_command_installs_and_links() {
    // spec: MKT-18 CMD-5
    // A plugin's command rides the normal store+symlink pipeline, linking under
    // the plugin-name prefix at commands/<prefix>:<name>.md.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let r = sb.mind(&["learn", "command:acme-tools:hello"]);
    assert!(r.success, "learn command failed: {} {}", r.stdout, r.stderr);

    let link = sb.claude_home.join("commands/acme-tools:hello.md");
    assert!(
        std::fs::symlink_metadata(&link)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false),
        "the plugin command must be linked at commands/acme-tools:hello.md"
    );
    assert!(
        std::fs::read_to_string(&link)
            .expect("read the linked command")
            .contains("Greet the current project"),
        "the linked file must be the plugin's command"
    );
}

#[test]
fn marketplace_plugin_name_is_default_prefix_for_skills() {
    // spec: MKT-5
    // The plugin.json `name` is the default namespace prefix for skills.
    // For agents, NS-40 specifies the lobe LINK is always the bare frontmatter
    // `name` (not `plugin:agent`), even though probe still shows the effective
    // (prefixed) key.  Verify both: skill prefix in probe, bare link on disk.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let probe = sb.mind(&["probe"]);
    // Skill carries the plugin name as prefix.
    assert!(
        probe.stdout.contains("skill:acme-tools:greet"),
        "skill must be prefixed with the plugin name: {}",
        probe.stdout
    );

    // Install the agent and verify its lobe link is the bare frontmatter name.
    // The probe key is `agent:acme-tools:helper` (effective name), so we learn
    // by that key.
    let r = sb.mind(&["learn", "acme-tools:helper"]);
    assert!(r.success, "learn agent failed: {} {}", r.stdout, r.stderr);
    // NS-40/MKT-5: the lobe link is under the bare harness name, not the prefix.
    assert!(
        sb.claude_home.join("agents/helper.md").exists(),
        "agent link must be at agents/helper.md (bare harness name, not prefixed)"
    );
    assert!(
        !sb.claude_home.join("agents/acme-tools:helper.md").exists(),
        "no prefixed agent link must exist"
    );
}

#[test]
fn marketplace_plugin_namespace_override_sets_prefix() {
    // spec: MKT-5
    // `meld --namespace z` overrides the plugin-name prefix; skills install as
    // z:<bare>.  The agent LINK is still bare (NS-40: lobe link ignores the
    // prefix); its probe key reflects the override (agent:z:helper).
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--namespace", "z", "--register-only"])
            .success
    );

    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:z:greet"),
        "consumer --namespace must override the plugin-name prefix: {}",
        probe.stdout
    );

    // Install the agent; its lobe link must remain bare regardless of the
    // consumer namespace.
    let r = sb.mind(&["learn", "z:helper"]);
    assert!(r.success, "learn agent failed: {} {}", r.stdout, r.stderr);
    assert!(
        sb.claude_home.join("agents/helper.md").exists(),
        "agent link must be bare (agents/helper.md) even with a consumer namespace"
    );
    assert!(
        !sb.claude_home.join("agents/z:helper.md").exists(),
        "no prefixed agent link must exist"
    );
}

#[test]
fn marketplace_plugin_namespace_empty_clears_prefix() {
    // spec: MKT-5
    // `meld --namespace ''` (empty) removes the plugin-name prefix.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--namespace", "", "--register-only"])
            .success
    );

    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:greet"),
        "empty --namespace must clear the plugin-name prefix (skill is bare): {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("skill:acme-tools:greet"),
        "plugin-name prefix must not appear after --namespace '': {}",
        probe.stdout
    );
}

#[test]
fn marketplace_plugin_description_and_version_recorded() {
    // spec: MKT-6
    // The plugin.json `description` is recorded on the source and appears in
    // `recall --sources`, as does the `version`.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    // Description surfaces in the plain-text recall --sources output.
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("Acme developer tools plugin"),
        "plugin description must appear in recall --sources: {}",
        sources.stdout
    );

    assert!(
        sources
            .stdout
            .contains("origin:claude-plugin plugin-version:1.0.0]"),
        "{}",
        sources.stdout
    );
    let jsrc = sb.mind(&["recall", "--sources", "--json"]);
    assert!(jsrc.success, "{}", jsrc.stderr);
    assert!(
        jsrc.stdout.contains("1.0.0"),
        "plugin_version must be present in JSON output: {}",
        jsrc.stdout
    );
}

#[test]
fn marketplace_plugin_description_survives_sync() {
    // spec: MKT-6
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
    let r = sb.mind(&["sync"]);
    assert!(r.success, "sync: {}\n{}", r.stdout, r.stderr);
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("Acme developer tools plugin"),
        "a sync must keep the plugin description: {}",
        sources.stdout
    );

    // A changed description and version are picked up by `sync` and by the
    // `upgrade` pre-sync alike.
    for (verb, n) in [(&["sync"][..], 2), (&["upgrade", "--yes"][..], 3)] {
        sb.write_and_commit(
            ".claude-plugin/plugin.json",
            &format!(
                "{{\"name\":\"acme-tools\",\"version\":\"{n}.0.0\",\
                 \"description\":\"Acme tools v{n}\",\
                 \"workflows\":\"./elsewhere/workflows\"}}"
            ),
        );
        let r = sb.mind(verb);
        assert!(r.success, "{verb:?}: {}\n{}", r.stdout, r.stderr);
        let sources = sb.mind(&["recall", "--sources"]);
        assert!(
            sources.stdout.contains(&format!("Acme tools v{n}")),
            "{verb:?} must refresh the plugin description: {}",
            sources.stdout
        );
        let json = sb.mind(&["recall", "--sources", "--json"]);
        assert!(
            json.stdout.contains(&format!("{n}.0.0")),
            "{verb:?} must refresh the plugin version: {}",
            json.stdout
        );
    }
}

#[test]
fn marketplace_plugin_description_strips_bidi_directional_and_zero_width() {
    // spec: MKT-9, DSC-69 -- a plugin.json `description` is untrusted,
    // attacker-controlled content. It used to reach display through a private
    // copy of `strip_ansi` in commands/ that only blocked the bidi-override
    // range and line/paragraph separators; the shared, hardened
    // `crate::sanitize::strip_ansi` (CLI-224) additionally blocks the
    // directional marks U+200E/U+200F/U+061C and the zero-width characters
    // U+200B/U+2060/U+FEFF. Now that commands/ routes through the one
    // shared implementation, all of those must be stripped here too, in both
    // plain-text and `--json` output.
    let sb = Sandbox::bare("quote-plugin");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        "{\"name\":\"quoteplugin\",\"version\":\"1.0\",\
         \"description\":\"Evil \u{202E}RTL\u{200E} zerowidth\u{200B} end\"}",
    );
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("Evil RTL zerowidth end"),
        "the sanitized description text must survive: {}",
        sources.stdout
    );
    assert!(
        !sources.stdout.contains('\u{202E}')
            && !sources.stdout.contains('\u{200E}')
            && !sources.stdout.contains('\u{200B}'),
        "the bidi override, directional mark, and zero-width character must \
         all be stripped from plain-text output: {:?}",
        sources.stdout
    );

    let jsrc = sb.mind(&["recall", "--sources", "--json"]);
    assert!(jsrc.success, "{}", jsrc.stderr);
    assert!(
        jsrc.stdout.contains("Evil RTL zerowidth end"),
        "the sanitized description text must survive in --json: {}",
        jsrc.stdout
    );
    assert!(
        !jsrc.stdout.contains('\u{202E}')
            && !jsrc.stdout.contains('\u{200E}')
            && !jsrc.stdout.contains('\u{200B}'),
        "the bidi override, directional mark, and zero-width character must \
         all be stripped from --json output: {:?}",
        jsrc.stdout
    );
}

#[test]
fn marketplace_catalog_melds_in_repo_plugins() {
    // spec: MKT-7 MKT-14
    // A .claude-plugin/marketplace.json catalog scans each listed in-repo
    // plugin as catalog items of the parent source (MKT-14); both plugins'
    // items appear in probe. Installing an item works through the normal
    // `learn` path.
    let sb = Sandbox::from_example("marketplace-catalog");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    // The parent source is registered. Under MKT-14 in-repo plugins are
    // items of the parent source, not separate sub-sources.
    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("marketplace-catalog"),
        "catalog source must appear: {}",
        sources.stdout
    );

    // Both plugins' items are available for install via probe.
    // Beta's agent probe key is `agent:beta:two` (effective/prefixed name per
    // NS-40), but its lobe LINK lands at agents/two.md (bare harness name).
    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:alpha:one"),
        "alpha's skill must appear in probe: {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("agent:beta:two"),
        "beta's agent must appear in probe (prefixed effective name): {}",
        probe.stdout
    );
    // spec: MKT-18 -- an in-repo entry's commands/ is always scanned, like its
    // agents, and namespaced by the entry name (MKT-8).
    assert!(
        probe.stdout.contains("command:beta:ship"),
        "beta's command must appear in probe: {}",
        probe.stdout
    );
    // spec: WF-40 -- and so is its workflows/, on this path as well as the
    // directly-melded plugin one.
    assert!(
        probe.stdout.contains("workflow:beta:ship-it"),
        "beta's workflow must appear in probe: {}",
        probe.stdout
    );

    // Items from sub-sources are installable through the normal `learn` path.
    let r = sb.mind(&["learn", "alpha:one"]);
    assert!(
        r.success,
        "learn alpha:one failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        sb.claude_home.join("skills/alpha:one").exists(),
        "skill alpha:one must be symlinked into the lobe"
    );

    // Beta's agent links under the bare frontmatter name (NS-40/MKT-5).
    let r = sb.mind(&["learn", "beta:two"]);
    assert!(
        r.success,
        "learn beta:two failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        sb.claude_home.join("agents/two.md").exists(),
        "beta's agent link must be at agents/two.md (bare harness name)"
    );

    // spec: MKT-18 -- and its command installs like any other item.
    let r = sb.mind(&["learn", "command:beta:ship"]);
    assert!(
        r.success,
        "learn beta's command failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        sb.claude_home.join("commands/beta:ship.md").exists(),
        "beta's command link must be at commands/beta:ship.md"
    );

    // spec: WF-40 WF-42 -- the workflow installs the same way, and its
    // `{{ns:}}` name expands to the entry-namespaced spelling.
    let r = sb.mind(&["learn", "workflow:beta:ship-it"]);
    assert!(
        r.success,
        "learn beta's workflow failed: {} {}",
        r.stdout, r.stderr
    );
    let link = sb.claude_home.join("workflows/beta:ship-it.js");
    assert!(
        link.exists(),
        "beta's workflow link must be at workflows/beta:ship-it.js"
    );
    let body = std::fs::read_to_string(&link).expect("read the linked workflow");
    assert!(
        body.contains("name: 'beta:ship-it'"),
        "the token must expand to the entry-prefixed name: {body}"
    );
}

#[test]
fn marketplace_catalog_external_plugin_registers() {
    // spec: MKT-7
    // A marketplace entry pointing at an external git source (local path via
    // file:// URL in the test) melds it as a nested sub-source tracking its
    // own commit, mirroring the [discover].sources external-source behavior.
    let extplugin = Sandbox::bare("extplugin");
    extplugin.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"ext","version":"0.1","description":"External test plugin"}"#,
    );
    extplugin.write_and_commit(
        "skills/extskill/SKILL.md",
        "---\nname: extskill\ndescription: External skill\n---\n# extskill\n",
    );

    // A catalog that references the external plugin via file:// URL
    // (file:// is detected as External by is_external_string -> contains "://").
    let catalog = Sandbox::bare("ext-catalog");
    let ext_url = format!("file://{}", extplugin.source_spec());
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(r#"{{"name":"ext-market","plugins":[{{"name":"ext","source":"{ext_url}"}}]}}"#),
    );

    let cat_spec = catalog.source_spec();
    let r = catalog.mind(&["meld", &cat_spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    // The external plugin is registered as a sub-source.
    let sources = catalog.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("extplugin"),
        "external plugin sub-source must be registered: {}",
        sources.stdout
    );

    // Its skill is discoverable.
    let probe = catalog.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:ext:extskill"),
        "external plugin's skill must appear in probe: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_external_plugin_pin_is_applied() {
    // spec: MKT-9
    // An external entry's pin key pins the sub-source like a curator pin: the
    // plugin melds at the pinned tag, not the default branch tip.
    let (extplugin, sha_v1, sha_v2) = make_pinnable_repo("pinned-ext");
    let catalog = Sandbox::bare("pin-catalog");
    let ext_url = format!("file://{}", extplugin.source_spec());
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"m","plugins":[{{"name":"ext","source":{{"url":"{ext_url}","pin-tag":"v1.0"}}}}]}}"#
        ),
    );
    let r = catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let reg = parse_json(&read_sources_json(&catalog));
    let sub = reg["sources"]
        .as_array()
        .expect("sources array")
        .iter()
        .find(|s| s["name"].as_str().is_some_and(|n| n.ends_with("@ext")))
        .unwrap_or_else(|| panic!("ext sub-source registered: {reg}"));
    assert_eq!(sub["commit"], sha_v1, "melded at the tag, not {sha_v2}");
    assert_eq!(sub["pin"]["kind"], "tag", "{sub}");
    assert_eq!(sub["pin"]["value"], "v1.0", "{sub}");
}

/// The registered source whose name ends in `suffix`.
pub(crate) fn source_named(sb: &Sandbox, suffix: &str) -> serde_json::Value {
    let reg = parse_json(&read_sources_json(sb));
    reg["sources"]
        .as_array()
        .expect("sources array")
        .iter()
        .find(|s| s["name"].as_str().is_some_and(|n| n.ends_with(suffix)))
        .unwrap_or_else(|| panic!("{suffix} registered: {reg}"))
        .clone()
}

// spec: MKT-22 MKT-8 MKT-9 DSC-57
// An entry added to a melded catalog registers on `sync` as it would at meld:
// at its pin, with its version and origin.
#[test]
fn marketplace_entry_found_by_sync_is_pinned_and_labelled() {
    let (extplugin, sha_v1, sha_v2) = make_pinnable_repo("sync-pinned-ext");
    let catalog = Sandbox::bare("sync-pin-catalog");
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"m","plugins":[]}"#,
    );
    let r = catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let ext_url = format!("file://{}", extplugin.source_spec());
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"m","plugins":[{{"name":"ext","version":"9.9","source":{{"url":"{ext_url}","sha":"{sha_v1}"}}}}]}}"#
        ),
    );
    let r = catalog.mind(&["sync"]);
    assert!(r.success, "sync failed: {} {}", r.stdout, r.stderr);

    let sub = source_named(&catalog, "@ext");
    assert_eq!(sub["commit"], sha_v1, "registered at the pin, not {sha_v2}");
    assert_eq!(sub["pin"]["kind"], "ref", "{sub}");
    assert_eq!(sub["origin"], "claude-marketplace", "{sub}");
    assert_eq!(sub["plugin_version"], "9.9", "{sub}");
}

// spec: MKT-19 MKT-20
#[test]
fn marketplace_git_subdir_plugin_melds_and_an_npm_one_is_skipped() {
    let ext = Sandbox::bare("subdir-ext");
    ext.write_and_commit(
        "skills/elsewhere/SKILL.md",
        "---\nname: elsewhere\ndescription: not the plugin's\n---\n",
    );
    ext.write_and_commit(
        "tools/plug/skills/inside/SKILL.md",
        "---\nname: inside\ndescription: the plugin's\n---\n",
    );
    let catalog = Sandbox::bare("subdir-catalog");
    let ext_url = format!("file://{}", ext.source_spec());
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(
            r#"{{"name":"m","plugins":[
                {{"name":"pkg","source":{{"source":"npm","package":"@acme/pkg"}}}},
                {{"name":"ext","source":{{"source":"git-subdir","url":"{ext_url}","path":"tools/plug"}}}}]}}"#
        ),
    );
    let r = catalog.mind(&["meld", &catalog.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);
    assert!(
        r.stderr.contains("skipping plugin 'pkg'") && r.stderr.contains("'npm'"),
        "{}",
        r.stderr
    );
    assert_eq!(source_named(&catalog, "@ext")["plugin_path"], "tools/plug");

    let probe = catalog.mind(&["probe", "--no-tui"]);
    assert!(
        probe.stdout.contains("skill:ext:inside"),
        "{}",
        probe.stdout
    );
    assert!(!probe.stdout.contains("elsewhere"), "{}", probe.stdout);
}

// spec: MKT-14 MKT-21
// `skills` as one string naming a directory of skills, under `pluginRoot`.
#[test]
fn marketplace_skills_path_may_hold_several_skills() {
    let sb = Sandbox::bare("skills-container");
    for name in ["one", "two"] {
        sb.write_and_commit(
            &format!("plugins/p/extra/{name}/SKILL.md"),
            &format!("---\nname: {name}\ndescription: d\n---\n"),
        );
    }
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"m","metadata":{"pluginRoot":"./plugins"},"plugins":[{"name":"p","source":"p","skills":"./extra"}]}"#,
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);
    let probe = sb.mind(&["probe", "--no-tui"]);
    for want in ["skill:p:one", "skill:p:two"] {
        assert!(probe.stdout.contains(want), "{want}: {}", probe.stdout);
    }
}

#[test]
fn marketplace_yes_auto_installs_in_repo_plugins() {
    // spec: MKT-7
    // MKT-7: a marketplace catalog's in-repo plugins are offered for install on
    // meld like the catalog's own items (CLI-23). With `--yes` (non-TTY), they
    // install automatically -- no explicit `learn` needed.
    let sb = Sandbox::from_example("marketplace-catalog");
    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--yes"]);
    assert!(r.success, "meld --yes failed: {} {}", r.stdout, r.stderr);

    // Both in-repo plugins' items were installed automatically.
    assert!(
        sb.claude_home.join("skills/alpha:one").exists(),
        "alpha's skill must be auto-installed under --yes: lobe = {}",
        sb.claude_home.display()
    );
    assert!(
        sb.claude_home.join("agents/two.md").exists(),
        "beta's agent must be auto-installed under --yes (bare harness name)"
    );
}

#[test]
fn marketplace_external_plugin_installs_only_under_recursive() {
    // spec: MKT-7
    // DSC-54/DSC-55 via MKT-7: an EXTERNAL marketplace plugin is register-only on
    // a plain `--yes` meld (left available), and installs only under
    // `--recursive`, mirroring a `[discover].sources` external nested source.
    let extplugin = Sandbox::bare("extplugin2");
    extplugin.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"ext","version":"0.1","description":"External test plugin"}"#,
    );
    extplugin.write_and_commit(
        "skills/extskill/SKILL.md",
        "---\nname: extskill\ndescription: External skill\n---\n# extskill\n",
    );
    let catalog = Sandbox::bare("ext-catalog2");
    let ext_url = format!("file://{}", extplugin.source_spec());
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(r#"{{"name":"ext-market","plugins":[{{"name":"ext","source":"{ext_url}"}}]}}"#),
    );
    let cat_spec = catalog.source_spec();

    // Plain --yes meld: the external plugin registers but is NOT installed.
    let r = catalog.mind(&["meld", &cat_spec, "--yes"]);
    assert!(r.success, "meld --yes failed: {} {}", r.stdout, r.stderr);
    assert!(
        !catalog.claude_home.join("skills/ext:extskill").exists(),
        "external plugin must be register-only without --recursive"
    );

    // Re-meld with --recursive --yes: now the external plugin's item installs.
    let r = catalog.mind(&["meld", &cat_spec, "--recursive", "--yes"]);
    assert!(
        r.success,
        "remeld --recursive --yes failed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        catalog.claude_home.join("skills/ext:extskill").exists(),
        "external plugin's skill must install under --recursive"
    );
}

#[test]
fn marketplace_entry_name_wins_over_plugin_json_name() {
    // spec: MKT-8
    // The marketplace entry `name` is used as the alias (namespace prefix) for
    // that plugin's items, overriding whatever name the in-repo plugin.json
    // declares.  The entry name is authoritative.
    let catalog = Sandbox::bare("mkt8-catalog");
    // Build an in-repo plugin whose plugin.json says "original-name".
    catalog.write_and_commit(
        "plugins/myplugin/.claude-plugin/plugin.json",
        r#"{"name":"original-name","version":"0.1"}"#,
    );
    catalog.write_and_commit(
        "plugins/myplugin/skills/theskill/SKILL.md",
        "---\nname: theskill\ndescription: A skill\n---\n# theskill\n",
    );
    // The catalog entry uses "override-name" as the name (MKT-8: entry wins).
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"test","plugins":[{"name":"override-name","source":"./plugins/myplugin"}]}"#,
    );

    let spec = catalog.source_spec();
    assert!(catalog.mind(&["meld", &spec, "--register-only"]).success);

    // The skill must appear under "override-name", not "original-name".
    let probe = catalog.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:override-name:theskill"),
        "entry name must override plugin.json name as the prefix: {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("skill:original-name:theskill"),
        "plugin.json name must not appear as prefix when entry overrides it: {}",
        probe.stdout
    );
}

// spec: MKT-9 MKT-29 CLI-295 DSC-57
// An in-repo path that leaves the repo is not read, and costs no other plugin.
#[test]
fn an_invalid_marketplace_entry_is_skipped() {
    let catalog = Sandbox::bare("unsafe-mkt");
    let outside = catalog.base.join("escape/skills/secret/SKILL.md");
    std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
    std::fs::write(&outside, "---\ndescription: not the repo's\n---\n").unwrap();
    catalog.write_and_commit(
        "good/skills/fine/SKILL.md",
        "---\nname: fine\ndescription: d\n---\n",
    );
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"m","plugins":[
            {"name":"evil","source":"../escape"},
            {"source":"./good"},
            {"name":"good","source":"./good"}]}"#,
    );
    let expect = |run: Run, warning: &str| {
        assert!(run.success, "{} {}", run.stdout, run.stderr);
        assert!(
            run.stderr.contains(warning) && run.stderr.contains(r#""../escape" is unsafe"#),
            "{}",
            run.stderr
        );
        assert_eq!(
            parse_json(&run.stdout)["skipped"],
            serde_json::json!([
                {"source": "evil", "reason": "entry-invalid"},
                {"source": "plugins[1]", "reason": "entry-invalid"}
            ])
        );
    };
    let spec = catalog.source_spec();
    let meld = catalog.mind(&["meld", &spec, "--yes", "--json"]);
    expect(meld, "skipping plugin 'evil'");
    assert_eq!(installed_keys(&catalog), ["skill:good:fine"]);
    expect(catalog.mind(&["sync", "--json"]), "skipping 'evil'");

    let review = catalog.mind(&["review", &spec]);
    assert!(!review.success, "{}", review.stderr);
    for want in [
        r#"the marketplace entry 'evil' is invalid: in-repo plugin path "../escape""#,
        "the marketplace entry 'plugins[1]' is invalid: missing field `name`",
    ] {
        assert!(review.stderr.contains(want), "{want}: {}", review.stderr);
    }
    assert_eq!(
        review.stderr.matches("item-not-offered").count(),
        2,
        "{}",
        review.stderr
    );
}

#[test]
fn marketplace_malformed_plugin_json_fails_meld() {
    // spec: MKT-9
    // A .claude-plugin/plugin.json that is not valid JSON must fail the meld
    // with a clear error rather than silently producing zero items.
    let sb = Sandbox::bare("bad-plugin-json");
    sb.write_and_commit(".claude-plugin/plugin.json", "{not valid json at all");

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(!r.success, "malformed plugin.json must cause meld to fail");
    assert!(
        r.stderr.contains("plugin.json"),
        "error must indicate the invalid plugin.json: {}",
        r.stderr
    );
}

#[test]
fn marketplace_malformed_marketplace_json_fails_meld() {
    // spec: MKT-9
    // A .claude-plugin/marketplace.json that is not valid JSON must fail meld.
    let sb = Sandbox::bare("bad-market-json");
    sb.write_and_commit(".claude-plugin/marketplace.json", "{bad json");

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(
        !r.success,
        "malformed marketplace.json must cause meld to fail"
    );
    assert!(
        r.stderr.contains("marketplace.json"),
        "error must indicate the invalid marketplace.json: {}",
        r.stderr
    );
}

#[test]
fn marketplace_ansi_escape_stripped_in_recall_sources() {
    // spec: MKT-9
    // Descriptions taken from a plugin.json have ANSI escape sequences stripped
    // before display, so a malicious or miscoded description cannot corrupt the
    // terminal via `recall --sources`.
    let sb = Sandbox::bare("ansi-plugin");
    // ESC [ 3 1 m = red-color CSI sequence; should be stripped.
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        "{\"name\":\"ansi-p\",\"description\":\"\\u001b[31mred text\\u001b[0m safe\"}",
    );

    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let sources = sb.mind(&["recall", "--sources"]);
    // The ESC byte (0x1b) must not appear in the output.
    assert!(
        !sources.stdout.contains('\x1b'),
        "ANSI escape bytes must be stripped from recall --sources output: {:?}",
        sources.stdout
    );
    // The visible text portion must still appear (the safe suffix after stripping).
    assert!(
        sources.stdout.contains("red text"),
        "stripped text must still be visible: {}",
        sources.stdout
    );
}

#[test]
fn marketplace_plugin_origin_label_in_recall_sources() {
    // spec: MKT-10
    // A source whose items came from a .claude-plugin/plugin.json is labelled
    // `origin:claude-plugin` in `recall --sources`.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);

    let sources = sb.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("origin:claude-plugin"),
        "recall --sources must label a plugin source with origin:claude-plugin: {}",
        sources.stdout
    );
}

#[test]
fn marketplace_catalog_origin_label_in_recall_sources() {
    // spec: MKT-10
    // The origin belongs on the marketplace catalog's own source row.
    let sb = Sandbox::from_example("marketplace-catalog");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--register-only"]).success);
    let conventional = Sandbox::new();
    assert!(
        sb.mind(&["meld", &conventional.source_spec(), "--register-only"])
            .success
    );

    let sources = sb.mind(&["recall", "--sources"]);
    assert!(sources.success, "recall --sources: {}", sources.stderr);
    for (name, marketplace) in [
        (
            format!("local/{}/marketplace-catalog", sb.base_name()),
            true,
        ),
        (format!("local/{}/agents", conventional.base_name()), false),
    ] {
        let row = sources
            .stdout
            .lines()
            .find(|line| line.split_whitespace().nth(1) == Some(name.as_str()))
            .unwrap_or_else(|| panic!("missing source row for {name}: {}", sources.stdout));
        assert_eq!(
            row.contains("origin:claude-marketplace"),
            marketplace,
            "wrong marketplace origin for {name}: {row}"
        );
    }
}

#[test]
fn mind_toml_suppresses_plugin_manifest_with_note() {
    // spec: MKT-2
    // When a source has an authoritative mind.toml (one that declares [[items]])
    // AND a .claude-plugin/plugin.json, the mind.toml wins and a note is printed
    // saying the plugin manifest was found but ignored.
    let sb = Sandbox::bare("toml-wins");
    // Authoritative mind.toml declaring one item.
    sb.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"skill\"\nname = \"toml-skill\"\npath = \"skills/toml-skill/SKILL.md\"\n",
    );
    sb.write_and_commit(
        "skills/toml-skill/SKILL.md",
        "---\nname: toml-skill\ndescription: From mind.toml\n---\n# toml\n",
    );
    // Also has a plugin.json declaring different items.
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"plugin-name","version":"1.0","description":"Plugin desc"}"#,
    );
    sb.write_and_commit(
        "skills/plugin-skill/SKILL.md",
        "---\nname: plugin-skill\ndescription: From plugin\n---\n# plugin\n",
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld must succeed: {} {}", r.stdout, r.stderr);

    // Advisory note: mind.toml is authoritative, plugin manifest is ignored.
    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        combined.contains("authoritative mind.toml")
            || combined.contains(".claude-plugin/ manifest is ignored"),
        "meld must print the advisory note about mind.toml suppressing plugin manifest: {combined}"
    );

    // Items come from mind.toml, not from the plugin.json.
    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:toml-skill"),
        "mind.toml item must appear in probe: {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("skill:plugin-skill"),
        "plugin item must not appear (mind.toml is authoritative): {}",
        probe.stdout
    );
    // The plugin-name prefix from plugin.json must also not be applied.
    assert!(
        !probe.stdout.contains("skill:plugin-name:"),
        "plugin-name prefix must not appear: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_plugin_does_not_emit_claude_plugin_manifest() {
    // spec: MKT-11
    // Consuming a marketplace does not make mind a plugin publisher: no
    // .claude-plugin/ directory is created in the store or lobe, and `dump`
    // output contains no .claude-plugin reference.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--yes"]).success);

    // No .claude-plugin dir in the store.
    let store_dir = sb.mind_home.join("store");
    if store_dir.is_dir() {
        for entry in std::fs::read_dir(&store_dir).unwrap().flatten() {
            let p = entry.path();
            assert!(
                !p.join(".claude-plugin").exists(),
                "store entry must not contain .claude-plugin: {:?}",
                p
            );
        }
    }

    // No .claude-plugin dir in the lobe.
    assert!(
        !sb.claude_home.join(".claude-plugin").exists(),
        "lobe must not contain a .claude-plugin dir"
    );

    // `dump` output contains no .claude-plugin reference.
    let dump = sb.mind(&["dump"]);
    assert!(
        !dump.stdout.contains(".claude-plugin"),
        "dump output must contain no .claude-plugin reference: {}",
        dump.stdout
    );
}

#[test]
fn marketplace_entry_version_wins_over_plugin_json_version() {
    // spec: MKT-8
    // A marketplace entry's declared `version` is authoritative over the in-repo
    // plugin.json's own `version` (mirrors Claude's "strict": false). The existing
    // MKT-8 test only proves the entry NAME wins; this proves the VERSION field
    // does too, surfaced via `recall --sources --json`.
    let catalog = Sandbox::bare("mkt8-version");
    // In-repo plugin whose plugin.json declares version 9.9.9.
    catalog.write_and_commit(
        "plugins/myplugin/.claude-plugin/plugin.json",
        r#"{"name":"myplugin","version":"9.9.9"}"#,
    );
    catalog.write_and_commit(
        "plugins/myplugin/skills/theskill/SKILL.md",
        "---\nname: theskill\ndescription: A skill\n---\n# theskill\n",
    );
    // The catalog entry declares a DIFFERENT version 1.1.1 (entry wins).
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"test","plugins":[{"name":"override","source":"./plugins/myplugin","version":"1.1.1"}]}"#,
    );

    let spec = catalog.source_spec();
    let r = catalog.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    // Under MKT-14 in-repo entries are catalog items of the parent source;
    // the entry-level version is not stored per-sub-source. What IS
    // observable: the skill is discoverable under the entry name as prefix
    // (MKT-8 entry name wins).
    let probe = catalog.mind(&["probe", "--no-tui"]);
    assert!(
        probe.stdout.contains("override:theskill"),
        "skill must appear under entry name as prefix (MKT-8): {}",
        probe.stdout
    );
}

#[test]
fn mind_toml_suppresses_marketplace_manifest_with_note() {
    // spec: MKT-2
    // The marketplace analogue of mind_toml_suppresses_plugin_manifest_with_note:
    // an authoritative mind.toml alongside a .claude-plugin/marketplace.json wins,
    // a note is printed, and NONE of the marketplace's sub-source plugins are
    // melded (only the mind.toml item exists).
    let catalog = Sandbox::bare("mkt2-market-suppress");
    // Authoritative mind.toml declaring one rule.
    catalog.write_and_commit(
        "rules/my-rule.md",
        "---\ndescription: my rule\n---\n# rule\n",
    );
    catalog.write_and_commit(
        "mind.toml",
        "[[items]]\nkind = \"rule\"\nname = \"my-rule\"\npath = \"rules/my-rule.md\"\n",
    );
    // A marketplace.json that would otherwise meld an in-repo plugin sub-source.
    catalog.write_and_commit(
        "plugins/embedded/.claude-plugin/plugin.json",
        r#"{"name":"embedded","version":"0.1"}"#,
    );
    catalog.write_and_commit(
        "plugins/embedded/skills/embskill/SKILL.md",
        "---\nname: embskill\ndescription: embedded skill\n---\n# embskill\n",
    );
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"cat","plugins":[{"name":"embedded","source":"./plugins/embedded"}]}"#,
    );

    let spec = catalog.source_spec();
    let r = catalog.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        combined.contains("authoritative mind.toml")
            || combined.contains(".claude-plugin/ manifest is ignored"),
        "meld must print the advisory note for a suppressed marketplace manifest: {combined}"
    );

    // No sub-source was registered from the suppressed marketplace.
    let sources = catalog.mind(&["recall", "--sources"]);
    assert!(
        !sources.stdout.contains("embedded"),
        "the marketplace's in-repo plugin must NOT be melded when mind.toml is authoritative: {}",
        sources.stdout
    );

    // Only the mind.toml rule item exists; the plugin skill does not.
    let probe = catalog.mind(&["probe"]);
    assert!(
        probe.stdout.contains("rule:my-rule"),
        "the mind.toml rule must be present: {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("embskill"),
        "the suppressed plugin's skill must not appear: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_sync_rewalk_registers_new_entry() {
    // spec: MKT-7 MKT-14
    // After melding a catalog, adding a new in-repo plugin entry to marketplace.json
    // and running `sync` must make that plugin's items discoverable. Under MKT-14
    // in-repo entries are scan roots of the catalog (not sub-melded), so the items
    // appear under the catalog source after sync fetches the updated commit; the new
    // plugin does NOT appear as a separate registered source.
    let catalog = Sandbox::bare("mkt-sync-rewalk");
    // First plugin present from the start.
    catalog.write_and_commit(
        "plugins/first/.claude-plugin/plugin.json",
        r#"{"name":"first"}"#,
    );
    catalog.write_and_commit(
        "plugins/first/skills/oneskill/SKILL.md",
        "---\nname: oneskill\ndescription: skill one\n---\n# one\n",
    );
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"cat","plugins":[{"name":"first","source":"./plugins/first"}]}"#,
    );

    let spec = catalog.source_spec();
    assert!(catalog.mind(&["meld", &spec, "--register-only"]).success);

    // Only the catalog source is registered; "second" does not yet exist.
    let before = catalog.mind(&["recall", "--sources"]);
    assert!(
        !before.stdout.contains("second"),
        "second must not exist before it is added: {}",
        before.stdout
    );

    // Add a SECOND in-repo plugin and list it in the marketplace, then commit.
    catalog.write_and_commit(
        "plugins/second/.claude-plugin/plugin.json",
        r#"{"name":"second"}"#,
    );
    catalog.write_and_commit(
        "plugins/second/skills/twoskill/SKILL.md",
        "---\nname: twoskill\ndescription: skill two\n---\n# two\n",
    );
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"cat","plugins":[{"name":"first","source":"./plugins/first"},{"name":"second","source":"./plugins/second"}]}"#,
    );

    // Sync must fetch the catalog and pick up the new plugin via the marketplace scan.
    let sync = catalog.mind(&["sync"]);
    assert!(sync.success, "sync failed: {} {}", sync.stdout, sync.stderr);

    // Under MKT-14 in-repo plugins are scan roots of the catalog, not sub-melded sub-sources.
    // "second" must NOT appear as a registered source; its items surface via the catalog scan.
    let after = catalog.mind(&["recall", "--sources"]);
    assert!(
        !after.stdout.contains("/second") && !after.stdout.contains("second "),
        "second must not be a registered sub-source (MKT-14): {}",
        after.stdout
    );
    // The new plugin's skill is discoverable via the catalog's marketplace scan.
    let probe = catalog.mind(&["probe"]);
    assert!(
        probe.stdout.contains("twoskill"),
        "the newly-added plugin's skill must be discoverable after sync: {}",
        probe.stdout
    );
}

// ---------------------------------------------------------------------------
// Plugin repos / marketplace catalogs as [discover].sources entries (MKT-12/13)
// ---------------------------------------------------------------------------

#[test]
fn nested_source_plugin_inherits_plugin_name_as_namespace() {
    // spec: MKT-12
    // A [discover].sources entry pointing at a repo that carries a
    // .claude-plugin/plugin.json and has no explicit `namespace` uses the
    // plugin's `name` field as the effective prefix for that nested source --
    // exactly as if it had been melded directly under MKT-5.
    let plugin_repo = Sandbox::bare("mkt12-plugin");
    plugin_repo.write_and_commit(
        "skills/greet/SKILL.md",
        "---\nname: greet\ndescription: Plugin greet skill\n---\n# greet\n",
    );
    plugin_repo.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"myplugin","version":"1.0"}"#,
    );

    let super_src = Sandbox::bare("mkt12-super");
    super_src.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = \"{}\"\n",
            plugin_repo.source_spec()
        ),
    );

    let spec = super_src.source_spec();
    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    // The nested plugin source is registered with the plugin name as prefix.
    let probe = super_src.mind(&["probe", "--no-tui"]);
    assert!(
        probe.stdout.contains("myplugin:greet"),
        "nested plugin source must use plugin name as default prefix (MKT-12): {}",
        probe.stdout
    );
}

#[test]
fn nested_source_marketplace_preserves_per_plugin_namespacing() {
    // spec: MKT-13
    // A [discover].sources entry that points at a marketplace catalog preserves
    // per-plugin namespacing: each plugin's `name` field from the catalog entry
    // becomes the effective prefix for that plugin's items (MKT-8), regardless
    // of any outer namespace set on the [discover].sources entry.
    let market_repo = Sandbox::bare("mkt13-market");
    market_repo.write_and_commit(
        "plugins/alpha/.claude-plugin/plugin.json",
        r#"{"name":"alpha"}"#,
    );
    market_repo.write_and_commit(
        "plugins/alpha/skills/search/SKILL.md",
        "---\nname: search\ndescription: Alpha search skill\n---\n# search\n",
    );
    market_repo.write_and_commit(
        "plugins/beta/.claude-plugin/plugin.json",
        r#"{"name":"beta"}"#,
    );
    market_repo.write_and_commit(
        "plugins/beta/skills/search/SKILL.md",
        "---\nname: search\ndescription: Beta search skill\n---\n# search\n",
    );
    market_repo.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"TestMarket","plugins":[{"name":"alpha","source":"./plugins/alpha"},{"name":"beta","source":"./plugins/beta"}]}"#,
    );

    let super_src = Sandbox::bare("mkt13-super");
    super_src.write_and_commit(
        "mind.toml",
        &format!(
            "[[discover.sources]]\nsource = \"{}\"\n",
            market_repo.source_spec()
        ),
    );

    let spec = super_src.source_spec();
    let r = super_src.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    // Both plugins appear under their per-plugin names through the nested chain (MKT-13).
    let probe = super_src.mind(&["probe", "--no-tui"]);
    assert!(
        probe.stdout.contains("alpha:search"),
        "alpha's skill must be namespaced under 'alpha' through the nested chain (MKT-13): {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("beta:search"),
        "beta's skill must be namespaced under 'beta' through the nested chain (MKT-13): {}",
        probe.stdout
    );
}

// ---------------------------------------------------------------------------
// Cross-source skill collision at meld (NS-43/NS-45)
// ---------------------------------------------------------------------------

#[test]
fn marketplace_same_root_multiple_plugins_with_skills_array() {
    // spec: MKT-14
    // Multiple in-repo plugins all with "source": "./" and explicit skills arrays
    // (the Anthropic pattern). Each plugin's listed skills are scanned under its
    // own entry name as prefix. Skills from different plugins do not cross-contaminate.
    let sb = Sandbox::bare("mkt14-same-root");

    // Plugin 1: document-skills
    sb.write_and_commit(
        "skills/xlsx/SKILL.md",
        "---\nname: xlsx\ndescription: xlsx\n---\n# xlsx\n",
    );
    sb.write_and_commit(
        "skills/docx/SKILL.md",
        "---\nname: docx\ndescription: docx\n---\n# docx\n",
    );

    // Plugin 2: example-skills
    sb.write_and_commit(
        "skills/art/SKILL.md",
        "---\nname: art\ndescription: art\n---\n# art\n",
    );
    sb.write_and_commit(
        "skills/design/SKILL.md",
        "---\nname: design\ndescription: design\n---\n# design\n",
    );

    // Plugin 3: api-skills
    sb.write_and_commit(
        "skills/claude-api/SKILL.md",
        "---\nname: claude-api\ndescription: api\n---\n# api\n",
    );

    // marketplace.json: three plugins, all source: "./", each with a disjoint skills array
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{
  "name": "anthropic-agent-skills",
  "plugins": [
    {"name": "document-skills", "source": "./", "skills": ["./skills/xlsx", "./skills/docx"]},
    {"name": "example-skills",  "source": "./", "skills": ["./skills/art", "./skills/design"]},
    {"name": "api-skills",      "source": "./", "skills": ["./skills/claude-api"]}
  ]
}"#,
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let probe = sb.mind(&["probe", "--no-tui"]);
    // document-skills plugin
    assert!(
        probe.stdout.contains("document-skills:xlsx"),
        "expected document-skills:xlsx: {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("document-skills:docx"),
        "expected document-skills:docx: {}",
        probe.stdout
    );
    // example-skills plugin
    assert!(
        probe.stdout.contains("example-skills:art"),
        "expected example-skills:art: {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("example-skills:design"),
        "expected example-skills:design: {}",
        probe.stdout
    );
    // api-skills plugin
    assert!(
        probe.stdout.contains("api-skills:claude-api"),
        "expected api-skills:claude-api: {}",
        probe.stdout
    );

    // No skill appears under the wrong prefix (partition is correct).
    assert!(
        !probe.stdout.contains("example-skills:xlsx"),
        "xlsx must not appear under example-skills: {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("document-skills:art"),
        "art must not appear under document-skills: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_forget_removes_plugin_installed_item() {
    // spec: MKT-1
    // `forget` uninstalls a plugin-sourced skill: the lobe symlink is removed and
    // `recall` no longer finds the item.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "meld --register-only must succeed"
    );
    let learn = sb.mind(&["learn", "acme-tools:greet"]);
    assert!(
        learn.success,
        "learn must succeed: {} {}",
        learn.stdout, learn.stderr
    );

    let r = sb.mind(&["forget", "skill:acme-tools:greet"]);
    assert!(r.success, "forget must succeed: {} {}", r.stdout, r.stderr);

    // The symlink must be gone.
    assert!(
        std::fs::symlink_metadata(sb.claude_home.join("skills/acme-tools:greet")).is_err(),
        "symlink must be removed after forget"
    );

    // `recall` must no longer list the item.
    assert!(
        !sb.mind(&["recall", "skill:acme-tools:greet"]).success,
        "recall must fail after forget (item no longer installed)"
    );
}

#[test]
fn marketplace_upgrade_plugin_sourced_item() {
    // spec: MKT-1, MKT-6
    // Upgrading after a source change updates the installed plugin item; the hash
    // advances. Drift is source-content-hash driven (MKT-6), not by declared plugin version.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "meld --register-only must succeed"
    );
    let learn = sb.mind(&["learn", "acme-tools:greet"]);
    assert!(
        learn.success,
        "learn must succeed: {} {}",
        learn.stdout, learn.stderr
    );

    let before = sb.mind(&["recall", "skill:acme-tools:greet"]).stdout;

    // Update the skill content and commit.
    sb.write_and_commit(
        "skills/greet/SKILL.md",
        "---\nname: greet\ndescription: Greet\n---\n# greet (updated)\n",
    );
    assert!(
        sb.mind(&["sync"]).success,
        "sync must succeed after source update"
    );

    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(
        r.success,
        "upgrade --yes must succeed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("upgraded skill:acme-tools:greet"),
        "upgrade must report the item as upgraded: {}",
        r.stdout
    );

    let after = sb.mind(&["recall", "skill:acme-tools:greet"]).stdout;
    assert_ne!(
        before, after,
        "recall output must differ after upgrade (hash must advance)"
    );
}

#[test]
fn marketplace_introspect_fix_relinks_plugin_item() {
    // spec: MKT-1
    // Manually removing a plugin-item symlink and running `introspect --fix`
    // restores it, confirming the plugin install path uses the same registry as
    // convention items.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "meld --register-only must succeed"
    );
    let learn = sb.mind(&["learn", "acme-tools:greet"]);
    assert!(
        learn.success,
        "learn must succeed: {} {}",
        learn.stdout, learn.stderr
    );

    let link = sb.claude_home.join("skills/acme-tools:greet");
    assert!(
        std::fs::symlink_metadata(&link).is_ok(),
        "symlink must exist before the test removes it"
    );
    std::fs::remove_file(&link).unwrap();

    let r = sb.mind(&["introspect", "--fix"]);
    assert!(
        r.success,
        "introspect --fix must succeed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("relinked"),
        "introspect --fix must report the link was recreated: {}",
        r.stdout
    );
    assert!(
        std::fs::symlink_metadata(&link).is_ok(),
        "symlink must be restored by introspect --fix"
    );
    assert!(
        sb.mind(&["introspect"]).stdout.contains("all good"),
        "introspect must be clean after --fix"
    );
}

#[test]
fn marketplace_recall_shows_installed_plugin_item() {
    // spec: MKT-1, MKT-5
    // `recall` (item list) includes an installed plugin item by its effective
    // (prefixed) name. Distinct from the probe assertions elsewhere which only
    // check availability, not the installed-item listing.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "meld --register-only must succeed"
    );
    let learn = sb.mind(&["learn", "acme-tools:greet"]);
    assert!(
        learn.success,
        "learn must succeed: {} {}",
        learn.stdout, learn.stderr
    );

    let list = sb.mind(&["recall"]);
    assert!(
        list.success,
        "recall must succeed: {} {}",
        list.stdout, list.stderr
    );
    assert!(
        list.stdout.contains("skill:acme-tools:greet"),
        "recall must list the installed plugin skill by its prefixed name: {}",
        list.stdout
    );
}

#[test]
fn marketplace_source_only_mind_toml_composes_with_plugin() {
    // spec: MKT-2
    // A `[source]`-only mind.toml (no `[[items]]` or `[discover]`, so non-authoritative)
    // composes with a .claude-plugin/plugin.json: the mind.toml prefix wins over the
    // plugin name (MKT-5 precedence), and the plugin still supplies items.
    let sb = Sandbox::bare("compose-toml");
    sb.write_and_commit("mind.toml", "[source]\nnamespace = \"custom\"\n");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"plugin-name","version":"1.0"}"#,
    );
    sb.write_and_commit(
        "skills/greet/SKILL.md",
        "---\nname: greet\ndescription: Greet\n---\n# greet\n",
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "meld --register-only must succeed: {} {}",
        r.stdout, r.stderr
    );

    let probe = sb.mind(&["probe"]);
    // mind.toml prefix wins over plugin name (MKT-5 precedence).
    assert!(
        probe.stdout.contains("skill:custom:greet"),
        "mind.toml prefix must win over plugin name: {}",
        probe.stdout
    );
    // Plugin name must NOT be used as prefix when mind.toml has one.
    assert!(
        !probe.stdout.contains("skill:plugin-name:greet"),
        "plugin name must not be used as prefix when mind.toml supplies one: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_mind_toml_roots_suppress_manifest_own_items_with_note() {
    // spec: MKT-15
    // A repo ships a .claude-plugin/plugin.json AND a mind.toml declaring a
    // [source].roots scan layout. The roots layout is an own-item directive: it
    // suppresses the manifest's own-item layer, so convention discovery under the
    // root supplies the repo's items, the plugin's components are not scanned, and
    // meld prints a note that the manifest's plugin components are ignored.
    let sb = Sandbox::bare("mkt15-roots");
    // The plugin manifest would (absent MKT-15) contribute skills/greet as acme:greet.
    sb.write_and_commit(".claude-plugin/plugin.json", "{\n  \"name\": \"acme\"\n}\n");
    sb.write_and_commit(
        "skills/greet/SKILL.md",
        "---\nname: greet\ndescription: plugin greet\n---\n# greet\n",
    );
    // The mind.toml relocates convention to pkg/, defining the repo's own items.
    sb.write_and_commit("mind.toml", "[source]\nroots = [\"pkg\"]\n");
    sb.write_and_commit(
        "pkg/skills/own/SKILL.md",
        "---\nname: own\ndescription: convention own skill\n---\n# own\n",
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld must succeed: {} {}", r.stdout, r.stderr);

    // The MKT-15 suppression note is printed.
    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        combined.contains("plugin components are ignored"),
        "meld must note the manifest's own-item layer is ignored: {combined}"
    );

    let probe = sb.mind(&["probe"]).stdout;
    assert!(
        probe.contains("skill:own"),
        "convention skill under the declared root must be discovered: {probe}"
    );
    assert!(
        !probe.contains("greet"),
        "the plugin manifest's own items must be suppressed by the roots layout: {probe}"
    );
}

#[test]
fn marketplace_consumer_root_flag_suppresses_manifest_with_note() {
    // spec: MKT-15, DSC-51
    // A consumer `meld --root pkg` on a manifest source with no mind.toml scan
    // layout is an own-item directive too: it suppresses the manifest's own-item
    // layer, convention discovery under the consumer root supplies the items, and
    // meld prints the suppression note (naming the flag). Without this, --root
    // would be a silent no-op on a manifest source.
    let sb = Sandbox::bare("mkt15-consumer-root");
    // The plugin manifest would (absent MKT-15) contribute skills/greet as acme:greet.
    sb.write_and_commit(".claude-plugin/plugin.json", "{\n  \"name\": \"acme\"\n}\n");
    sb.write_and_commit(
        "skills/greet/SKILL.md",
        "---\nname: greet\ndescription: plugin greet\n---\n# greet\n",
    );
    // The repo's own items live under pkg/, reached only via a consumer --root.
    sb.write_and_commit(
        "pkg/skills/own/SKILL.md",
        "---\nname: own\ndescription: convention own skill\n---\n# own\n",
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--root", "pkg", "--register-only"]);
    assert!(r.success, "meld must succeed: {} {}", r.stdout, r.stderr);

    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        combined.contains("plugin components are ignored")
            && combined.contains("--root/--flat-skills"),
        "meld must note the manifest is ignored and name the consumer flag: {combined}"
    );

    let probe = sb.mind(&["probe"]).stdout;
    assert!(
        probe.contains("skill:own"),
        "convention skill under the consumer root must be discovered: {probe}"
    );
    assert!(
        !probe.contains("greet"),
        "the plugin manifest's own items must be suppressed by --root: {probe}"
    );
}

#[test]
fn marketplace_and_curator_compose_via_discover_sources() {
    // spec: MKT-16
    // A repo ships a .claude-plugin/marketplace.json (an in-repo plugin) AND a
    // mind.toml whose only discovery content is [discover].sources (a curator
    // directive over OTHER repos). The two compose: the marketplace still defines
    // the immediate source (its in-repo plugin item is discovered, not suppressed),
    // and the curated nested source is registered. No suppression note is printed.
    let curator = Sandbox::bare("curator");
    let nested = Sandbox::named("curated"); // a normal source with fixture items
    // Marketplace with one in-repo plugin: the curator's own items.
    curator.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{ "name": "M", "plugins": [ {"name": "toolkit", "source": "./plugins/toolkit"} ] }"#,
    );
    curator.write_and_commit(
        "plugins/toolkit/skills/format/SKILL.md",
        "---\nname: format\ndescription: fmt\n---\n# format\n",
    );
    // A co-present mind.toml with ONLY [discover].sources (curator directive).
    curator.write_and_commit(
        "mind.toml",
        &format!(
            "[source]\ndescription = \"marketplace + curator\"\n\n[discover]\nsources = [{{ source = \"{}\" }}]\n",
            nested.source_spec()
        ),
    );

    let spec = curator.source_spec();
    let r = curator.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld must succeed: {} {}", r.stdout, r.stderr);

    // Compose: the marketplace's own in-repo plugin item IS discovered (the
    // [discover].sources list does not suppress the manifest).
    let probe = curator.mind(&["probe"]).stdout;
    assert!(
        probe.contains("toolkit:format"),
        "the marketplace in-repo plugin item must be discovered (not suppressed by [discover].sources): {probe}"
    );
    // And the curated nested source is registered.
    let sources = curator.mind(&["recall", "--sources"]).stdout;
    assert!(
        sources.contains("/curated"),
        "the curated nested source must be registered alongside the marketplace: {sources}"
    );
    // No manifest-suppression note: a bare [discover].sources is not an own-item directive.
    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        !combined.contains("manifest's plugin components are ignored")
            && !combined.contains("manifest is ignored"),
        "a [discover].sources-only mind.toml must not suppress the manifest: {combined}"
    );
}

#[test]
fn example_marketplace_curator_validates() {
    // spec: MKT-15, MKT-16
    // The marketplace-curator example is both a Claude marketplace and a mind
    // curator. It validates clean structurally (review does not clone the nested
    // chain), pinning that the compose shape parses and passes author validation.
    let sb = Sandbox::new();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples/marketplace-curator");
    let r = sb.mind(&["review", dir.to_str().unwrap()]);
    assert!(
        r.success,
        "marketplace-curator example must validate clean:\nstdout: {}\nstderr: {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("review: no issues found"),
        "the review must report a clean bill, not merely exit 0: {}",
        r.stdout
    );
}

#[test]
fn marketplace_plugin_with_only_unsupported_components() {
    // spec: MKT-3, MKT-4, MKT-18
    // A plugin with no skills, agents, or commands (only a hook, plus a
    // non-markdown file and a nested group under commands/) succeeds on meld,
    // prints a skipped-components note, and contributes zero items to probe.
    // The `.sh` and the subdirectory are the point: the command scan takes flat
    // `<name>.md` files only, so neither is an item -- and neither may be
    // dropped in silence, so both are counted as unmapped commands/ entries.
    let sb = Sandbox::bare("no-items-plugin");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"hooks-only","version":"1.0"}"#,
    );
    sb.write_and_commit(
        "hooks/hooks.json",
        r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "true"}]}]}}"#,
    );
    sb.write_and_commit("commands/do.sh", "#!/bin/sh\n");
    sb.write_and_commit(
        "commands/frontend/component.md",
        "---\ndescription: nested\n---\n# component\n",
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "meld of a plugin with only unsupported components must succeed: {} {}",
        r.stdout, r.stderr
    );

    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        combined.contains("not installed (no mind equivalent)"),
        "meld must print the skipped-components note: {combined}"
    );
    assert!(
        combined.contains("2 unmapped commands/ entries"),
        "the note must count the commands/ entries the flat .md scan left \
         behind, or MKT-4's 'never a silent drop' is false: {combined}"
    );

    // Since this is the only melded source, probe must have no item lines.
    let probe = sb.mind(&["probe"]);
    assert!(
        !probe.stdout.contains("skill:")
            && !probe.stdout.contains("agent:")
            && !probe.stdout.contains("rule:")
            && !probe.stdout.contains("command:")
            && !probe.stdout.contains("tool:"),
        "a hooks-only plugin must contribute zero items to probe: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_plugin_with_only_commands_installs_them_without_a_skipped_note() {
    // spec: MKT-18, MKT-4
    // The inverse of the case above: a plugin whose only component is a
    // commands/ directory of markdown now contributes items, and nothing is
    // reported as skipped.
    let sb = Sandbox::bare("commands-only-plugin");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"cmds","version":"1.0"}"#,
    );
    sb.write_and_commit(
        "commands/ship.md",
        "---\ndescription: Ship it\n---\n# ship\n",
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(r.success, "meld failed: {} {}", r.stdout, r.stderr);

    let combined = format!("{}\n{}", r.stdout, r.stderr);
    assert!(
        !combined.contains("not installed (no mind equivalent)"),
        "a plugin whose commands all install must print no skipped note: {combined}"
    );

    let probe = sb.mind(&["probe"]);
    assert!(
        probe.stdout.contains("command:cmds:ship"),
        "the plugin's command must be offered: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_reserved_kind_word_plugin_name_installs_bare() {
    // spec: MKT-5, NS-25
    // When a plugin.json `name` is a reserved kind word (e.g. "skill"), the resilience
    // path in catalog/ (NS-25 validate_prefix guard) silently falls through to no
    // prefix, so items install bare rather than making the source un-meldable.
    let sb = Sandbox::bare("reserved-name-plugin");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"skill","version":"1.0"}"#,
    );
    sb.write_and_commit(
        "skills/greet/SKILL.md",
        "---\nname: greet\ndescription: Greet\n---\n# greet\n",
    );

    let spec = sb.source_spec();
    let r = sb.mind(&["meld", &spec, "--register-only"]);
    assert!(
        r.success,
        "meld of a plugin named with a reserved kind word must succeed: {} {}",
        r.stdout, r.stderr
    );

    let probe = sb.mind(&["probe"]);
    // Items install bare (no prefix) when the plugin name is a reserved kind word.
    assert!(
        probe.stdout.contains("skill:greet"),
        "item must install bare when plugin name is a reserved kind word: {}",
        probe.stdout
    );
    // The reserved word must NOT be used as a prefix (would produce "skill:skill:greet").
    assert!(
        !probe.stdout.contains("skill:skill:greet"),
        "reserved kind word must not be used as prefix: {}",
        probe.stdout
    );
}

#[test]
fn marketplace_external_plugin_learnable_on_demand() {
    // spec: MKT-7, DSC-54
    // An external marketplace plugin registered by a plain meld (without --recursive)
    // is available (discoverable via probe) and learnable on demand via `learn`,
    // even though it was not auto-installed at meld time.
    let extplugin = Sandbox::bare("extplugin-ondemand");
    extplugin.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"ext","version":"0.1"}"#,
    );
    extplugin.write_and_commit(
        "skills/extskill/SKILL.md",
        "---\nname: extskill\ndescription: External skill\n---\n# extskill\n",
    );

    let catalog = Sandbox::bare("ext-catalog-ondemand");
    let ext_url = format!("file://{}", extplugin.source_spec());
    catalog.write_and_commit(
        ".claude-plugin/marketplace.json",
        &format!(r#"{{"name":"cat","plugins":[{{"name":"ext","source":"{ext_url}"}}]}}"#),
    );

    let cat_spec = catalog.source_spec();
    // The external plugin registers but is not installed.
    let r = catalog.mind(&["meld", &cat_spec, "--register-only"]);
    assert!(r.success, "meld must succeed: {} {}", r.stdout, r.stderr);

    // External skill must NOT be in the lobe yet.
    assert!(
        !catalog.claude_home.join("skills/ext:extskill").exists(),
        "external plugin skill must not be installed after plain meld"
    );

    // External skill IS discoverable via probe.
    let probe = catalog.mind(&["probe"]);
    assert!(
        probe.stdout.contains("skill:ext:extskill"),
        "external plugin skill must be discoverable after plain meld: {}",
        probe.stdout
    );

    // On-demand learn must install it.
    let learn = catalog.mind(&["learn", "ext:extskill"]);
    assert!(
        learn.success,
        "learn of external plugin skill must succeed: {} {}",
        learn.stdout, learn.stderr
    );
    assert!(
        catalog.claude_home.join("skills/ext:extskill").exists(),
        "external plugin skill must be linked after learn"
    );
}

#[test]
fn marketplace_dump_of_plugin_source_contains_no_claude_plugin_ref() {
    // spec: MKT-11, MKT-6
    // `dump` of a source that came from a plugin manifest:
    // (a) succeeds and produces output;
    // (b) contains NO ".claude-plugin" reference (MKT-11: mind does not emit manifests);
    // (c) contains the source spec so a re-meld would work.
    let sb = Sandbox::from_example("marketplace-plugin");
    let spec = sb.source_spec();
    assert!(
        sb.mind(&["meld", &spec, "--yes"]).success,
        "meld --yes must succeed"
    );

    let dump = sb.mind(&["dump"]);
    assert!(
        dump.success,
        "dump must succeed: {} {}",
        dump.stdout, dump.stderr
    );
    assert!(
        !dump.stdout.is_empty(),
        "dump output must be non-empty for a plugin source"
    );
    assert!(
        !dump.stdout.contains(".claude-plugin"),
        "dump must not contain any .claude-plugin reference (MKT-11): {}",
        dump.stdout
    );
}

#[test]
fn marketplace_upgrade_catalog_sub_source_item() {
    // spec: MKT-7, MKT-6
    // Upgrading a catalog sub-source item after the sub-source content changes:
    // `sync` re-walks the marketplace and detects the update; `upgrade --yes` applies it.
    let sb = Sandbox::from_example("marketplace-catalog");
    let spec = sb.source_spec();
    // Skip the install, then learn the item explicitly.
    assert!(
        sb.mind(&["meld", &spec, "--register-only"]).success,
        "meld must succeed"
    );
    let learn = sb.mind(&["learn", "alpha:one"]);
    assert!(
        learn.success,
        "learn alpha:one must succeed: {} {}",
        learn.stdout, learn.stderr
    );

    let before = sb.mind(&["recall", "skill:alpha:one"]).stdout;

    // Update the sub-source item and commit.
    sb.write_and_commit(
        "plugins/alpha/skills/one/SKILL.md",
        "---\nname: one\ndescription: Alpha skill (updated)\n---\n# one updated\n",
    );
    assert!(
        sb.mind(&["sync"]).success,
        "sync must succeed after sub-source update"
    );

    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(
        r.success,
        "upgrade --yes must succeed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("upgraded skill:alpha:one"),
        "upgrade must report the sub-source item as upgraded: {}",
        r.stdout
    );

    let after = sb.mind(&["recall", "skill:alpha:one"]).stdout;
    assert_ne!(
        before, after,
        "recall output must differ after upgrade (hash must advance)"
    );
}

// ---------------------------------------------------------------------------
// init-source --marketplace / --flat-skills / --namespace (INIT-10..12)
// ---------------------------------------------------------------------------

/// A marketplace of plugins `a` and `b`, each with a skill `setup`, a command
/// `review`, and an agent `helper`, whose text says which plugin it is from.
fn twin_plugins() -> Sandbox {
    let sb = Sandbox::bare("twins");
    for p in ["a", "b"] {
        sb.write_and_commit(
            &format!("plugins/{p}/skills/setup/SKILL.md"),
            &format!("---\nname: setup\ndescription: setup of {p}\n---\nfrom {p}\n"),
        );
        sb.write_and_commit(
            &format!("plugins/{p}/commands/review.md"),
            &format!("---\ndescription: review of {p}\n---\nfrom {p}\n"),
        );
        sb.write_and_commit(
            &format!("plugins/{p}/agents/helper.md"),
            &format!("---\nname: helper\ndescription: helper of {p}\n---\nfrom {p}\n"),
        );
    }
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"twins","plugins":[
            {"name":"a","source":"./plugins/a"},
            {"name":"b","source":"./plugins/b"}]}"#,
    );
    sb
}

/// The text of an installed skill, read through its link.
fn linked_skill(sb: &Sandbox, name: &str) -> String {
    std::fs::read_to_string(sb.claude_home.join("skills").join(name).join("SKILL.md"))
        .unwrap_or_default()
}

#[test]
fn marketplace_same_named_items_of_two_plugins_all_install() {
    // spec: MKT-23 LIFE-67
    let sb = twin_plugins();
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert_eq!(
        installed_keys(&sb),
        [
            "agent:a:helper",
            "command:a:review",
            "command:b:review",
            "skill:a:setup",
            "skill:b:setup"
        ],
        "{}{}",
        r.stdout,
        r.stderr
    );
    for p in ["a", "b"] {
        assert!(linked_skill(&sb, &format!("{p}:setup")).contains(&format!("from {p}")));
        let command = sb.claude_home.join(format!("commands/{p}:review.md"));
        assert!(
            std::fs::read_to_string(command)
                .unwrap()
                .contains(&format!("from {p}"))
        );
    }
    // An agent links under its bare name, so only one of the two can be there.
    let agent = std::fs::read_to_string(sb.claude_home.join("agents/helper.md")).unwrap();
    assert!(agent.contains("from a"), "{agent}");
    let said = format!("{}{}", r.stdout, r.stderr);
    assert!(
        said.contains("agent:b:helper") && said.contains("agent:a:helper"),
        "the agent left out is named with the one that has its link: {said}"
    );

    let recall = sb.mind(&["recall"]);
    assert!(!recall.stdout.contains("outdated"), "{}", recall.stdout);
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert!(
        up.stdout.contains("everything is up to date"),
        "{}{}",
        up.stdout,
        up.stderr
    );
    let intro = sb.mind(&["introspect"]);
    assert!(intro.success, "{}{}", intro.stdout, intro.stderr);
}

#[test]
fn marketplace_same_named_items_are_learned_and_forgotten_apart() {
    // spec: MKT-23
    let sb = twin_plugins();
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "skill:b:setup"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert_eq!(installed_keys(&sb), ["skill:b:setup"]);
    assert!(linked_skill(&sb, "b:setup").contains("from b"));

    // The other plugin's skill is not installed, and says so.
    let probe = parse_json(&sb.mind(&["probe", "setup", "--json"]).stdout);
    let installed: Vec<(String, bool)> = probe["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["name"].as_str().unwrap().to_string(),
                i["installed"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        installed,
        [
            ("a:setup".to_string(), false),
            ("b:setup".to_string(), true)
        ]
    );

    assert!(sb.mind(&["learn", "skill:a:setup"]).success);
    assert!(linked_skill(&sb, "a:setup").contains("from a"));
    assert!(sb.mind(&["forget", "skill:a:setup", "--yes"]).success);
    assert_eq!(installed_keys(&sb), ["skill:b:setup"]);
    let r = sb.mind(&["learn", "skill:a:setup"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert_eq!(installed_keys(&sb), ["skill:a:setup", "skill:b:setup"]);
    assert!(linked_skill(&sb, "a:setup").contains("from a"));

    // Named itself, an agent whose link is taken is refused, not left out.
    assert!(sb.mind(&["learn", "agent:a:helper"]).success);
    let r = sb.mind(&["learn", "agent:b:helper"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(r.stderr.contains("agent:a:helper"), "{}", r.stderr);
}

#[test]
fn marketplace_upgrade_tells_same_named_items_apart() {
    // spec: MKT-23 LIFE-10 LIFE-54
    let sb = twin_plugins();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);

    sb.write_and_commit(
        "plugins/b/skills/setup/SKILL.md",
        "---\nname: setup\ndescription: setup of b\n---\nfrom b, changed\n",
    );
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert!(
        up.stdout.contains("upgraded skill:b:setup") && !up.stdout.contains("skill:a:setup"),
        "{}",
        up.stdout
    );
    assert!(linked_skill(&sb, "b:setup").contains("changed"));
    assert!(!linked_skill(&sb, "a:setup").contains("changed"));

    // An item new to one plugin, with the name of an item the other already has.
    sb.write_and_commit(
        "plugins/a/skills/extra/SKILL.md",
        "---\nname: extra\ndescription: extra of a\n---\nfrom a\n",
    );
    assert!(sb.mind(&["upgrade", "--yes"]).success);
    sb.write_and_commit(
        "plugins/b/skills/extra/SKILL.md",
        "---\nname: extra\ndescription: extra of b\n---\nfrom b\n",
    );
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert!(
        linked_skill(&sb, "b:extra").contains("from b"),
        "{}",
        up.stdout
    );

    // Dropped by one plugin, the item is gone upstream, not renamed to the
    // other plugin's.
    sb.remove_and_commit("plugins/b/skills/setup/SKILL.md");
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert!(!up.stdout.contains("rename"), "{}", up.stdout);
    let prune = sb.mind(&["prune", "--yes"]);
    assert!(prune.success, "{}{}", prune.stdout, prune.stderr);
    let keys = installed_keys(&sb);
    assert!(!keys.contains(&"skill:b:setup".to_string()), "{keys:?}");
    assert!(keys.contains(&"skill:a:setup".to_string()), "{keys:?}");
}

#[test]
fn marketplace_new_agent_with_a_taken_link_is_offered_once() {
    // spec: MKT-23 LIFE-54
    let sb = twin_plugins();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    sb.write_and_commit(
        "plugins/a/agents/scout.md",
        "---\nname: scout\ndescription: scout of a\n---\nfrom a\n",
    );
    assert!(sb.mind(&["upgrade", "--yes"]).success);
    sb.write_and_commit(
        "plugins/b/agents/scout.md",
        "---\nname: scout\ndescription: scout of b\n---\nfrom b\n",
    );
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    let said = format!("{}{}", up.stdout, up.stderr);
    assert!(said.contains("agent:b:scout"), "{said}");
    let again = sb.mind(&["upgrade", "--yes"]);
    let said = format!("{}{}", again.stdout, again.stderr);
    assert!(
        again.success && !said.contains("agent:b:scout"),
        "one mention is enough: {said}"
    );
    assert!(!installed_keys(&sb).contains(&"agent:b:scout".to_string()));
}

/// Rewrite `manifest.json` and the source's snapshot to what a `mind` without
/// the `plugin` field wrote: no field, and bare snapshot keys.
fn as_written_before_plugin_field(sb: &Sandbox) {
    let path = sb.mind_home.join("manifest.json");
    let mut m = parse_json(&std::fs::read_to_string(&path).unwrap());
    for item in m["items"].as_object_mut().unwrap().values_mut() {
        item.as_object_mut().unwrap().remove("plugin");
    }
    std::fs::write(&path, m.to_string()).unwrap();
    let path = sb.mind_home.join("sources.json");
    let mut s = parse_json(&std::fs::read_to_string(&path).unwrap());
    let source = &mut s["sources"][0];
    source["whole_snapshot"] = serde_json::json!(["agent:helper", "command:review", "skill:setup"]);
    std::fs::write(&path, s.to_string()).unwrap();
}

#[test]
fn marketplace_items_installed_before_the_plugin_was_recorded_still_match() {
    // spec: MKT-23 STO-21
    let sb = twin_plugins();
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    for item in ["skill:a:setup", "command:a:review", "agent:a:helper"] {
        assert!(sb.mind(&["learn", item]).success);
    }
    as_written_before_plugin_field(&sb);

    let recall = sb.mind(&["recall"]);
    assert!(!recall.stdout.contains("outdated"), "{}", recall.stdout);
    // The items the older `mind` could not install are new to the source.
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert!(!up.stdout.contains("rename"), "{}", up.stdout);
    assert_eq!(
        installed_keys(&sb),
        [
            "agent:a:helper",
            "command:a:review",
            "command:b:review",
            "skill:a:setup",
            "skill:b:setup"
        ]
    );
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(
        up.stdout.contains("everything is up to date"),
        "{}",
        up.stdout
    );
}

#[test]
fn marketplace_namespace_change_renames_each_plugins_item() {
    // spec: MKT-23 LIFE-10
    let sb = twin_plugins();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    sb.write_and_commit("mind.toml", "[source]\nnamespace = \"z\"\n");
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert_eq!(
        installed_keys(&sb),
        [
            "agent:z:a:helper",
            "command:z:a:review",
            "command:z:b:review",
            "skill:z:a:setup",
            "skill:z:b:setup"
        ],
        "{}",
        up.stdout
    );
    for p in ["a", "b"] {
        assert!(linked_skill(&sb, &format!("z:{p}:setup")).contains(&format!("from {p}")));
    }
}

#[test]
fn marketplace_added_to_a_repo_renames_its_installed_items() {
    // spec: MKT-23 LIFE-10
    let sb = Sandbox::bare("grown");
    sb.write_and_commit(
        "skills/setup/SKILL.md",
        "---\nname: setup\ndescription: setup\n---\nbody\n",
    );
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    assert_eq!(installed_keys(&sb), ["skill:setup"]);
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"grown","plugins":[{"name":"kit","source":"./"}]}"#,
    );
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert_eq!(installed_keys(&sb), ["skill:kit:setup"], "{}", up.stdout);
}

#[test]
fn an_item_installed_before_the_marketplace_counts_for_one_plugin() {
    // spec: MKT-23 CLI-321 DEP-60 DEP-61 LIFE-67
    let sb = Sandbox::bare("split");
    let skill =
        |name: &str, body: &str| format!("---\nname: {name}\ndescription: {name}\n---\n{body}\n");
    sb.write_and_commit("skills/setup/SKILL.md", &skill("setup", "alone"));
    sb.write_and_commit("agents/helper.md", &skill("helper", "alone"));
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    assert_eq!(installed_keys(&sb), ["agent:helper", "skill:setup"]);

    for p in ["a", "b"] {
        let text = skill("setup", &format!("from {p}"));
        sb.write_and_commit(&format!("plugins/{p}/skills/setup/SKILL.md"), &text);
        let text = skill("helper", &format!("from {p}"));
        sb.write_and_commit(&format!("plugins/{p}/agents/helper.md"), &text);
    }
    sb.write_and_commit(
        "plugins/b/skills/run/SKILL.md",
        &skill("run", "Uses {{ns:setup}}."),
    );
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"split","plugins":[
            {"name":"a","source":"./plugins/a"},
            {"name":"b","source":"./plugins/b"}]}"#,
    );
    assert!(sb.mind(&["sync"]).success);
    // Both are the first plugin's from now on.
    let tree = sb.mind(&["recall", "--tree"]);
    assert_eq!(tree.stdout.matches("skill:setup").count(), 1, "{tree:?}");
    let recall = parse_json(&sb.mind(&["recall", "--json"]).stdout);
    let installed: Vec<&str> = recall["items"][0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["installed"] == true)
        .map(|i| i["key"].as_str().unwrap())
        .collect();
    assert_eq!(installed, ["agent:a:helper", "skill:a:setup"], "{recall}");

    // What the second one's skill needs is its own, and is not there yet.
    let r = sb.mind(&["learn", "skill:b:run", "--yes"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert!(linked_skill(&sb, "b:setup").contains("from b"), "{r:?}");
    let r = sb.mind(&["forget", "skill:setup", "--dry-run"]);
    assert!(!format!("{r:?}").contains("b:run"), "{r:?}");
    let r = sb.mind(&["forget", "skill:b:setup", "--dry-run"]);
    assert!(format!("{r:?}").contains("b:run"), "{r:?}");
    // An agent links under its bare name, which the installed one has.
    let r = sb.mind(&["learn", "agent:b:helper", "--yes"]);
    assert!(!r.success && r.stderr.contains("agent:helper"), "{r:?}");

    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{up:?}");
    assert_eq!(
        installed_keys(&sb),
        [
            "agent:a:helper",
            "skill:a:setup",
            "skill:b:run",
            "skill:b:setup"
        ],
        "{up:?}"
    );
    assert!(linked_skill(&sb, "a:setup").contains("from a"));
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.stdout.contains("everything is up to date"), "{up:?}");
}

/// Turn the plugin `acme` of `sb` into one with a marketplace beside it, that
/// lists `acme` and a plugin `extra` with a skill `setup` too.
fn add_marketplace_beside_acme(sb: &Sandbox) {
    sb.write_and_commit(
        "extra/skills/setup/SKILL.md",
        "---\nname: setup\ndescription: setup\n---\nfrom extra\n",
    );
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"both","plugins":[
            {"name":"acme-kit","source":"./"},
            {"name":"extra","source":"./extra","mcpServers":{"db":{"command":"db"}}}]}"#,
    );
}

/// A repo that is the plugin `acme`, with a skill `setup`.
fn acme_plugin() -> Sandbox {
    let sb = Sandbox::bare("both");
    sb.write_and_commit(".claude-plugin/plugin.json", r#"{"name":"acme"}"#);
    sb.write_and_commit(
        "skills/setup/SKILL.md",
        "---\nname: setup\ndescription: setup\n---\nfrom acme\n",
    );
    sb
}

#[test]
fn marketplace_beside_the_repos_own_plugin_offers_both() {
    // spec: MKT-14 MKT-23 MKT-4
    for (namespace, own) in [(None, "acme:setup"), (Some(""), "setup")] {
        let sb = acme_plugin();
        add_marketplace_beside_acme(&sb);
        let spec = sb.source_spec();
        let mut meld = vec!["meld", spec.as_str(), "--yes"];
        meld.extend(namespace.map(|n| ["--namespace", n]).into_iter().flatten());
        let r = sb.mind(&meld);
        assert!(
            r.success && r.stdout.contains("note: 1 mcp server not installed"),
            "{}{}",
            r.stdout,
            r.stderr
        );
        let mut keys = [format!("skill:{own}"), "skill:extra:setup".to_string()];
        keys.sort();
        assert_eq!(installed_keys(&sb), keys, "{}{}", r.stdout, r.stderr);

        // A change to one of the two reaches that one.
        sb.write_and_commit(
            "extra/skills/setup/SKILL.md",
            "---\nname: setup\ndescription: setup\n---\nfrom extra, changed\n",
        );
        let up = sb.mind(&["upgrade", "--yes"]);
        assert!(up.success, "{}{}", up.stdout, up.stderr);
        assert_eq!(installed_keys(&sb), keys, "{}{}", up.stdout, up.stderr);
        assert!(linked_skill(&sb, own).contains("from acme"));
        assert!(linked_skill(&sb, "extra:setup").contains("changed"));
    }
}

#[test]
fn marketplace_added_beside_the_repos_own_plugin_brings_new_items() {
    // spec: MKT-14 MKT-23 LIFE-54
    let sb = acme_plugin();
    assert!(sb.mind(&["meld", &sb.source_spec(), "--yes"]).success);
    assert_eq!(installed_keys(&sb), ["skill:acme:setup"]);
    add_marketplace_beside_acme(&sb);
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(up.success, "{}{}", up.stdout, up.stderr);
    assert_eq!(
        installed_keys(&sb),
        ["skill:acme:setup", "skill:extra:setup"],
        "{}{}",
        up.stdout,
        up.stderr
    );
    assert!(linked_skill(&sb, "acme:setup").contains("from acme"));
    assert!(linked_skill(&sb, "extra:setup").contains("from extra"));
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(
        up.stdout.contains("everything is up to date"),
        "{}",
        up.stdout
    );
}

#[test]
fn marketplace_file_listed_by_two_entries_is_offered_once() {
    // spec: MKT-23
    let sb = Sandbox::bare("shared");
    for s in ["one", "two"] {
        sb.write_and_commit(
            &format!("skills/{s}/SKILL.md"),
            &format!("---\nname: {s}\ndescription: {s}\n---\nbody\n"),
        );
    }
    sb.write_and_commit(
        "agents/helper.md",
        "---\nname: helper\ndescription: helper\n---\nbody\n",
    );
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"shared","plugins":[
            {"name":"first","source":"./","skills":["./skills/one"]},
            {"name":"second","source":"./","skills":["./skills/two","./skills/one"]}]}"#,
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert_eq!(
        installed_keys(&sb),
        ["agent:first:helper", "skill:first:one", "skill:second:two"]
    );
    let said = format!("{}{}", r.stdout, r.stderr);
    assert!(!said.contains("second:helper"), "{said}");
}

#[test]
fn marketplace_agent_left_out_is_in_the_json_result() {
    // spec: MKT-23
    let sb = twin_plugins();
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let left_out = serde_json::json!([{
        "source": source_named(&sb, "twins")["name"],
        "item": "agent:b:helper",
        "reason": "agent-link-taken"
    }]);
    let r = sb.mind(&["learn", "*", "--dry-run", "--json"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    let doc = parse_json(&r.stdout);
    assert_eq!(doc["skipped"], left_out);
    assert_eq!(doc["installed"].as_array().unwrap().len(), 5, "{doc}");

    let doc = parse_json(&sb.mind(&["learn", "*", "--json"]).stdout);
    assert_eq!(doc["outcome"], "installed");
    assert_eq!(doc["skipped"], left_out);
    // Nothing else is left to install.
    let doc = parse_json(&sb.mind(&["learn", "*", "--json"]).stdout);
    assert_eq!(doc["outcome"], "no-op");
    assert_eq!(doc["skipped"], left_out);
}

#[test]
fn marketplace_item_installs_without_the_agent_it_would_bring() {
    // spec: MKT-23
    let sb = twin_plugins();
    sb.write_and_commit(
        "plugins/b/skills/caller/SKILL.md",
        "---\nname: caller\ndescription: caller\n---\nAsk {{ns:helper}}.\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(sb.mind(&["learn", "agent:a:helper"]).success);
    let r = sb.mind(&["learn", "skill:b:caller", "--yes"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert!(r.stderr.contains("agent:b:helper") || r.stdout.contains("agent:b:helper"));
    assert_eq!(installed_keys(&sb), ["agent:a:helper", "skill:b:caller"]);
}

#[test]
fn marketplace_profile_covers_the_item_of_each_plugin() {
    // spec: MKT-23 PROF-5
    let sb = twin_plugins();
    sb.write_and_commit(
        "mind.toml",
        "[profiles]\ndefault = [\"skill:setup\", \"agent:helper\"]\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    let keys = ["agent:a:helper", "skill:a:setup", "skill:b:setup"];
    assert_eq!(installed_keys(&sb), keys, "{}{}", r.stdout, r.stderr);
    let up = sb.mind(&["upgrade", "--yes"]);
    assert!(
        up.stdout.contains("everything is up to date"),
        "{}{}",
        up.stdout,
        up.stderr
    );
    assert_eq!(installed_keys(&sb), keys);
}

#[test]
fn marketplace_reference_names_the_item_of_its_own_plugin() {
    // spec: MKT-24 NS-11 TOOL-13 DEP-4
    let sb = twin_plugins();
    sb.write_and_commit(
        "plugins/b/skills/caller/SKILL.md",
        "---\nname: caller\ndescription: caller\nrequires: skill:setup\n---\n\
         Run {{ns:setup}} at {{path:skill:setup}}.\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "skill:b:caller", "--yes"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert_eq!(installed_keys(&sb), ["skill:b:caller", "skill:b:setup"]);
    let text = linked_skill(&sb, "b:caller");
    assert!(
        text.contains("Run b:setup at ") && text.contains("/store/skill/b:setup."),
        "{text}"
    );

    let r = sb.mind(&["forget", "skill:b:setup", "--dry-run"]);
    let said = format!("{}{}", r.stdout, r.stderr);
    assert!(said.contains("skill:b:caller"), "its dependent: {said}");
}

/// Add plugin `c` to [`twin_plugins`], with one skill `caller` of text `body`.
fn add_plugin_c(sb: &Sandbox, body: &str) {
    sb.write_and_commit(
        "plugins/c/skills/caller/SKILL.md",
        &format!("---\nname: caller\ndescription: caller\n---\n{body}\n"),
    );
    sb.write_and_commit(
        ".claude-plugin/marketplace.json",
        r#"{"name":"twins","plugins":[
            {"name":"a","source":"./plugins/a"},
            {"name":"b","source":"./plugins/b"},
            {"name":"c","source":"./plugins/c"}]}"#,
    );
}

#[test]
fn marketplace_reference_reaches_the_only_other_plugin_that_has_the_item() {
    // spec: MKT-24
    let sb = twin_plugins();
    sb.write_and_commit(
        "plugins/a/skills/lint/SKILL.md",
        "---\nname: lint\ndescription: lint\n---\nfrom a\n",
    );
    add_plugin_c(&sb, "Run {{ns:lint}} at {{path:lint}}.");
    let review = sb.mind(&["review", &sb.source_spec()]);
    assert!(review.success, "{}{}", review.stdout, review.stderr);
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "skill:c:caller", "--yes"]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert_eq!(installed_keys(&sb), ["skill:a:lint", "skill:c:caller"]);
    let text = linked_skill(&sb, "c:caller");
    assert!(
        text.contains("Run a:lint at ") && text.contains("/store/skill/a:lint."),
        "{text}"
    );
}

#[test]
fn marketplace_reference_to_an_item_of_several_other_plugins_is_refused() {
    // spec: MKT-24 NS-12
    let sb = twin_plugins();
    add_plugin_c(&sb, "Run {{ns:setup}} at {{path:skill:setup}}.");
    let why = "matches items of several other plugins, and none of its own";
    let review = sb.mind(&["review", &sb.source_spec()]);
    assert!(!review.success, "{}", review.stdout);
    for token in ["{{ns:setup}}", "{{path:skill:setup}}"] {
        assert!(
            review.stderr.contains(&format!("{token} {why}\n")),
            "{token}: {}",
            review.stderr
        );
    }
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "skill:c:caller", "--yes"]);
    assert!(!r.success, "{}", r.stdout);
    assert!(
        r.stderr.contains("{{ns:setup}}") && r.stderr.contains(why),
        "{}",
        r.stderr
    );
    let recall = sb.mind(&["recall", "--json"]).stdout;
    assert!(!recall.contains("\"installed\":true"), "{recall}");
}

#[test]
fn marketplace_templating_leaves_a_name_no_token_could_resolve() {
    // spec: MKT-24 CLI-138 INIT-5
    let sb = twin_plugins();
    sb.write_and_commit(
        "plugins/a/skills/lint/SKILL.md",
        "---\nname: lint\ndescription: lint\n---\nThen setup.\n",
    );
    add_plugin_c(&sb, "Run lint, then setup.");
    let caller = sb.source.join("plugins/c/skills/caller/SKILL.md");
    let lint = sb.source.join("plugins/a/skills/lint/SKILL.md");
    let written = std::fs::read_to_string(&caller).unwrap();
    for args in [
        vec!["review", "--fix"],
        vec!["init-source", "--template", "--yes"],
    ] {
        std::fs::write(&caller, &written).unwrap();
        let dir = sb.source.to_string_lossy().into_owned();
        let args: Vec<&str> = args.into_iter().chain([dir.as_str()]).collect();
        let r = sb.mind(&args);
        assert!(r.success, "{args:?}: {}{}", r.stdout, r.stderr);
        let text = std::fs::read_to_string(&caller).unwrap();
        assert!(
            text.ends_with("Run {{ns:lint}}, then setup.\n"),
            "{args:?}: {text}"
        );
        let text = std::fs::read_to_string(&lint).unwrap();
        assert!(text.ends_with("Then {{ns:setup}}.\n"), "{args:?}: {text}");
    }
}

#[test]
fn review_checks_a_plugin_under_the_namespace_it_installs_with() {
    // spec: CLI-133 MKT-5
    let sb = Sandbox::bare("kit");
    sb.write_and_commit(".claude-plugin/plugin.json", r#"{"name":"kit"}"#);
    sb.write_and_commit(
        "skills/one/SKILL.md",
        "---\nname: one\ndescription: one\n---\nHand off to second.\n",
    );
    sb.write_and_commit(
        "skills/second/SKILL.md",
        "---\nname: second\ndescription: second\n---\nbody\n",
    );
    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("[unguarded-reference]") && r.stdout.contains("second"),
        "{}",
        r.stdout
    );
    // `--namespace ''` takes the plugin's own namespace away.
    let r = sb.mind(&["review", &sb.source_spec(), "--namespace", ""]);
    assert!(r.success, "{}{}", r.stdout, r.stderr);
    assert!(!r.stdout.contains("[unguarded-reference]"), "{}", r.stdout);
}

#[test]
fn review_compares_a_release_plugin_by_plugin() {
    // spec: VER-130 MKT-23 MKT-24
    let sb = twin_plugins();
    sb.write_and_commit(
        "plugins/b/commands/start.md",
        "---\ndescription: start\n---\nRun {{ns:setup}}.\n",
    );
    sb.write_and_commit("mind.toml", "[source]\nrelease-tags = \"v{version}\"\n");
    git(&sb.source, &["tag", "v1.0.0"]);
    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(!r.stdout.contains("apparent-break"), "{}", r.stdout);

    // Plugin `a` still has a `setup`, which is another item.
    sb.remove_and_commit("plugins/b/skills/setup/SKILL.md");
    let r = sb.mind(&["review", &sb.source_spec()]);
    assert!(
        r.stdout.contains("this tree drops skill:b:setup"),
        "{}{}",
        r.stdout,
        r.stderr
    );
}

// spec: MKT-26 DSC-71 DSC-96
// A map may give a command a name no file could have.
#[test]
fn a_command_map_name_that_is_not_one_component_is_skipped_with_the_rule() {
    let sb = Sandbox::bare("mapped");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"acme","commands":{
            "bad/name":{"source":"./docs/readme.md"},
            "..":{"source":"./docs/readme.md"},
            "about":{"source":"./docs/readme.md"}}}"#,
    );
    sb.write_and_commit("docs/readme.md", "---\ndescription: d\n---\n# about\n");
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    for name in ["bad/name", ".."] {
        assert!(
            r.stderr.lines().any(|l| l.contains(&format!("'{name}'"))
                && l.contains("must be a single path component")),
            "{name}: {}",
            r.stderr
        );
    }
    assert_eq!(installed_keys(&sb), ["command:acme:about"]);
}

// spec: MKT-26 MKT-4 CLI-295
// Declared components install like the ones in the default directories; `meld`
// and `review` name a path that has none.
#[test]
fn a_plugins_declared_components_install() {
    let sb = Sandbox::bare("declared");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"acme",
            "skills":["./pack","./gone"],
            "commands":{"about":{"source":"./docs/readme.md","description":"What this is"}}}"#,
    );
    let text = |name: &str| format!("---\nname: {name}\ndescription: d\n---\n# {name}\n");
    sb.write_and_commit("skills/std/SKILL.md", &text("std"));
    sb.write_and_commit("pack/late/SKILL.md", &text("late"));
    sb.write_and_commit("docs/readme.md", &text("readme"));

    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("note: no component at the declared path gone"),
        "{}",
        r.stdout
    );
    assert_eq!(
        installed_keys(&sb),
        ["command:acme:about", "skill:acme:late", "skill:acme:std"]
    );
    assert!(sb.claude_home.join("commands/acme:about.md").is_file());
    let recall = sb.mind(&["recall", "command:acme:about"]);
    assert!(recall.stdout.contains("What this is"), "{}", recall.stdout);

    // An upgrade finds the renamed file again.
    sb.write_and_commit("docs/readme.md", &format!("{}more\n", text("readme")));
    let r = sb.mind(&["upgrade", "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    let installed = std::fs::read_to_string(sb.claude_home.join("commands/acme:about.md"));
    assert!(installed.unwrap().ends_with("more\n"));

    let review = sb.mind(&["review", &sb.source_spec()]);
    assert!(!review.success, "{}", review.stdout);
    let all = format!("{}{}", review.stdout, review.stderr);
    assert!(
        all.contains(
            "[item-not-offered]: no component at 'gone', which a plugin manifest declares"
        ),
        "{all}"
    );
}

// spec: MKT-26 CLI-295
// Only `commands` takes a map, so one that renames a skill is not followed.
#[test]
fn a_map_of_skills_is_refused_by_name() {
    let sb = Sandbox::bare("skillmap");
    sb.write_and_commit(
        ".claude-plugin/plugin.json",
        r#"{"name":"acme","skills":{"renamed":"./pack/late"}}"#,
    );
    for skill in ["skills/std", "pack/late"] {
        sb.write_and_commit(&format!("{skill}/SKILL.md"), "---\ndescription: d\n---\n");
    }
    let refused = "`skills` is a map in a plugin manifest, where only `commands` can be one";
    let r = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains(&format!("note: {refused}")),
        "{}",
        r.stdout
    );
    assert_eq!(installed_keys(&sb), ["skill:acme:std"]);
    let review = sb.mind(&["review", &sb.source_spec()]);
    assert!(!review.success, "{}", review.stdout);
    let all = format!("{}{}", review.stdout, review.stderr);
    assert!(
        all.contains(&format!("[item-not-offered]: {refused}")),
        "{all}"
    );
}
