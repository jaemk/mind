use super::*;

// ---------------------------------------------------------------------------
// hooks list -- source target (HOOK-104 / CLI-196)
// ---------------------------------------------------------------------------

/// `hooks list <source>` displays declared hooks without running any.
#[test]
fn hooks_list_source_shows_declared_hooks() {
    // spec: HOOK-104 CLI-196
    let sb = Sandbox::new("hooks-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"build helper\"\n",
            "run = \"echo build\"\n",
            "event = \"install\"\n",
            "\n",
            "[[hooks]]\n",
            "name = \"cleanup\"\n",
            "run = \"echo clean\"\n",
            "event = \"uninstall\"\n",
        ),
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["hooks", "list", "hooks-src"]);
    assert!(r.success, "hooks list failed: {}\n{}", r.stdout, r.stderr);

    let out = r.stdout;
    assert!(
        out.contains("echo build"),
        "install hook label should appear: {out}"
    );
    assert!(
        out.contains("echo clean"),
        "uninstall hook label should appear: {out}"
    );
    assert!(
        out.contains("[install]"),
        "install event tag should appear: {out}"
    );
    assert!(
        out.contains("[uninstall]"),
        "uninstall event tag should appear: {out}"
    );
}

/// `hooks list --json` serialized `ItemHooksJson.item` from the RAW installed
/// key, so a source-controlled item name reached a machine-readable envelope
/// unsanitized. The compiler found this when `key()` became `ItemKey` (no
/// `Display`), and it is the reason that refactor was worth doing: every
/// sibling `--json` assembly in the codebase already sanitized, and this one
/// silently did not.
///
/// Driven through an injected manifest entry rather than `meld`/`learn`,
/// because DSC-96 now rejects a name carrying control/bidi code points at
/// scan, so such an item can no longer be created through the normal path.
/// The case that remains real is a LEGACY install: a manifest written by a
/// pre-DSC-96 `mind`, which DSC-95's display-side guarantee is exactly what
/// protects. Selected with a glob, since a sanitized name does not round-trip
/// as a typed ref (the DSC-95 caveat).
///
/// The fixture declares an item-level install hook, so the JSON path this
/// proves is the SAME one that actually carries hook data (a `hooks` array
/// element, not an item with nothing declared either way). Every assertion is
/// on parsed field values, not a substring search over the whole document:
/// `listed.contains("vie") && listed.contains("review")` (the original form
/// of this test) is satisfied by the CLEAN `skill:review` entry ALONE --
/// "review" contains "vie" -- and `strip_ansi` maps the hostile name to
/// exactly "review", indistinguishable from the clean entry by content. The
/// only assertion that can prove the hostile entry was not DROPPED is a count.
#[test]
fn hooks_list_json_sanitizes_a_hostile_item_name() {
    // spec: DSC-95 CLI-220
    let sb = Sandbox::new("hooks-list-hostile");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"review\"\n",
            "path = \"skills/review\"\n",
            "install = \"echo review-installed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: reviewer\n---\n# review\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&[
            "learn",
            "skill:review",
            "--accept-hooks=install,update,uninstall"
        ])
        .success
    );

    // Clone the installed entry under a hostile key. BEL + a bidi override,
    // avoiding '[' so the ref does not read as a glob metacharacter.
    let manifest_path = sb.mind_home.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path).unwrap();
    let mut doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let entry = doc["items"]["skill:review"].clone();
    assert!(!entry.is_null(), "the review entry must exist: {doc}");
    let hostile_name = format!("re{}vie\u{202E}w", '\x07');
    let mut hostile = entry.clone();
    hostile["name"] = serde_json::Value::String(hostile_name.clone());
    hostile["bare_name"] = serde_json::Value::String(hostile_name.clone());
    hostile["store"] = serde_json::Value::String(format!("store/skill/{hostile_name}"));
    doc["items"][format!("skill:{hostile_name}")] = hostile;
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    let json = sb.mind(&["--json", "hooks", "list", "hooks-list-hostile#skill:*"]);
    assert!(
        json.success,
        "hooks list --json: {} {}",
        json.stdout, json.stderr
    );
    // L2: of the two clauses below, only the U+202E one is load-bearing.
    // serde_json escapes a C0 control byte (BEL, `\x07`) as `` in its
    // string output REGARDLESS of whether the DSC-95 fix is applied, so
    // `!json.stdout.contains('\x07')` can never fail either way -- it stays
    // for documentation/readability only. Do not "simplify" this assertion by
    // dropping the bidi clause: that is the ONLY half that actually proves
    // the fix, because serde emits non-ASCII (including U+202E) unescaped by
    // default.
    assert!(
        !json.stdout.contains('\x07') && !json.stdout.contains('\u{202E}'),
        "no raw control or bidi byte may reach the --json envelope: {:?}",
        json.stdout
    );
    let doc: serde_json::Value = serde_json::from_str(json.stdout.trim()).unwrap();
    // L1: the only way to prove the hostile entry was listed rather than
    // dropped is a count -- both entries render identically once sanitized.
    let items = doc["items"]
        .as_array()
        .unwrap_or_else(|| panic!("items must be an array: {doc}"));
    assert_eq!(
        items.len(),
        2,
        "both the hostile (sanitized) and the clean item must be listed, \
         neither dropped by the fix: {doc}"
    );

    // L3: assert on the parsed per-item fields of the REAL entry, proving the
    // hook data (not just the bare `item`/`source` strings) survives through
    // the same JSON path the hostile entry exercises. Both entries sanitize to
    // the SAME `item` value ("skill:review"), so `item` alone cannot pick out
    // the real one -- it is the one with a non-empty `hooks` array (the
    // hostile clone, injected straight into the manifest, carries none).
    let real = items
        .iter()
        .find(|it| it["item"] == "skill:review" && !it["hooks"].as_array().unwrap().is_empty())
        .unwrap_or_else(|| panic!("the clean review entry (with its hook) must be present: {doc}"));
    assert!(
        real["source"]
            .as_str()
            .is_some_and(|s| s.ends_with("hooks-list-hostile")),
        "{doc}"
    );
    let hooks = real["hooks"]
        .as_array()
        .unwrap_or_else(|| panic!("hooks must be an array: {doc}"));
    assert_eq!(hooks.len(), 1, "{doc}");
    assert_eq!(hooks[0]["command"], "echo review-installed", "{doc}");

    // Text mode carries the same guarantee.
    let plain = sb.mind(&["hooks", "list", "hooks-list-hostile#skill:*"]);
    assert!(plain.success, "{} {}", plain.stdout, plain.stderr);
    assert!(
        !plain.stdout.contains('\x07') && !plain.stdout.contains('\u{202E}'),
        "no raw control or bidi byte may reach the text listing: {:?}",
        plain.stdout
    );
}

/// M4/M17 (DSC-95): a hostile SOURCE name -- a melded local path whose
/// directory name carries a bidi override, exactly as attacker-controlled as
/// an item name (a local-path meld derives the source identity from
/// directory names, `local/<parent>/<dir>`) -- must not reach `hooks list`
/// output in EITHER mode (`--json` or text), and in EITHER resolution branch:
/// the source-target listing (`list_source_hooks`, whose `SourceHooksJson.source`
/// and `source: {}` header line are M4's other two leak sites) and the
/// item-target listing (`list_item_hooks`, whose `ItemHooksJson.source` and
/// `item: ... (source ...)` line are the other two). The fixture declares
/// BOTH a source-level hook and an item-level one, so `list_source_hooks`'s
/// item-nesting branch (only reached when the item actually declares a hook)
/// is exercised too, not just the source-level one.
///
/// A plain ASCII control byte (e.g. ESC) cannot reach a source's identity
/// this way: `source::bad_repo_spec` already rejects a repo-spec path
/// component containing one (`c.is_control()`) before `meld` gets anywhere
/// near a catalog scan, independent of DSC-95. That leaves the bidi/invisible
/// Unicode class (`Cf`, [`is_blocked_unicode`] in `sanitize.rs`) as the
/// surface that actually reaches a source identity through a real `meld` --
/// exactly what this fixture uses.
#[test]
fn a_mind_started_by_a_hook_fails_instead_of_waiting_on_the_lock() {
    // spec: HOOK-144 -- the hook's `mind` would wait forever on the lock the
    // `mind` running the hook holds; it fails at once, failing the hook.
    let sb = Sandbox::new("nested-mind");
    let bin = env!("CARGO_BIN_EXE_mind");
    sb.write_and_commit(
        "mind.toml",
        &format!(
            "[[items]]\nkind = \"skill\"\nname = \"widget\"\npath = \"skills/widget\"\n\
             install = \"'{bin}' recall\"\n"
        ),
    );
    sb.write_and_commit("skills/widget/SKILL.md", "---\ndescription: w\n---\n# w\n");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let (r, timed_out) =
        sb.mind_env_stdin_bounded(&["learn", "widget", "--accept-hooks=install"], &[], "", 60);
    assert!(!timed_out, "the nested mind waited on the lock");
    assert!(!r.success, "{}\n{}", r.stdout, r.stderr);
    assert_eq!(r.code, Some(3), "a failed hook: {}", r.stderr);
    let all = format!("{}{}", r.stdout, r.stderr);
    assert!(all.contains("cannot run inside a hook"), "{all}");

    // With the lock free, `MIND_IN_HOOK` changes nothing.
    let r = sb.mind_env_stdin(&["recall"], &[("MIND_IN_HOOK", "1")], "");
    assert!(r.success, "{}", r.stderr);
}

#[test]
fn hooks_list_sanitizes_a_hostile_source_name_in_every_form() {
    // spec: DSC-95 CLI-220 HOOK-104
    let hostile_dir = format!("hostsrc{}elmrc", '\u{202E}');
    let sb = Sandbox::new(&hostile_dir);
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup\"\n",
            "event = \"install\"\n",
            "\n",
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"widget\"\n",
            "path = \"skills/widget\"\n",
            "install = \"echo widget-installed\"\n",
        ),
    );
    sb.write_and_commit("skills/widget/SKILL.md", "---\ndescription: w\n---\n# w\n");

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["learn", "widget", "--accept-hooks=install,update,uninstall"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    // The registered source identity, `local/<base-name>/<hostile_dir>`
    // (mirrors `hooks_run_source_install_skips_in_non_tty`'s `identity`),
    // used below for the item-ref target: `installed_matches_glob`'s source
    // filter (`resolve.rs`) matches by exact/suffix equality, NOT as a glob,
    // so a bare `*` cannot stand in for the source half of a `<source>#<item>`
    // ref the way it can for a plain source selector.
    let identity = format!(
        "local/{}/{hostile_dir}",
        sb.base.file_name().unwrap().to_string_lossy()
    );

    // A `*` selector reaches the hostile source without ever having to spell
    // its identity out on the command line.
    let json = sb.mind(&["--json", "hooks", "list", "*"]);
    assert!(json.success, "{} {}", json.stdout, json.stderr);
    assert!(
        !json.stdout.contains('\u{202E}'),
        "no raw bidi byte may reach the --json envelope: {:?}",
        json.stdout
    );
    let doc: serde_json::Value = serde_json::from_str(json.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", json.stdout));
    let sources = doc["sources"]
        .as_array()
        .unwrap_or_else(|| panic!("sources must be an array: {doc}"));
    assert_eq!(sources.len(), 1, "{doc}");
    let source_field = sources[0]["source"]
        .as_str()
        .unwrap_or_else(|| panic!("source must be a string: {doc}"));
    // `.contains("hostsrc")`/`.contains("elmrc")` alone would pass on the RAW
    // (unsanitized) value too -- "elmrc" is a contiguous substring of
    // "hostsrc\u{202E}elmrc" regardless of whether the bidi override in the
    // middle was stripped. The `!contains('\u{202E}')` clause is the one that
    // actually proves sanitization; the other two prove the identity was not
    // simply dropped/blanked.
    assert!(
        !source_field.contains('\u{202E}')
            && source_field.contains("hostsrc")
            && source_field.contains("elmrc"),
        "the source field must be sanitized (no raw bidi byte) but not dropped: {source_field:?}"
    );
    // `list_source_hooks`'s item-nesting branch: the installed widget's own
    // hooks, reached only because it declares one (:841's guard).
    let nested = &sources[0]["items"][0];
    assert_eq!(nested["item"], "skill:widget", "{doc}");
    assert!(
        nested.get("source").is_none(),
        "a nested item's source is the enclosing object: {doc}"
    );
    assert_eq!(
        nested["hooks"][0]["command"], "echo widget-installed",
        "{doc}"
    );

    // Text mode: the `source: {}` header line and the nested `item: {}` line.
    let plain = sb.mind(&["hooks", "list", "*"]);
    assert!(plain.success, "{} {}", plain.stdout, plain.stderr);
    assert!(
        !plain.stdout.contains('\u{202E}'),
        "no raw bidi byte may reach the text listing: {:?}",
        plain.stdout
    );

    // The item-target listing path (`list_item_hooks`): its own `source: Some(...)`
    // field and its `item: ... (source ...)` text line.
    //
    // Unlike the `*` source-selector queries above, this query's OWN target
    // string must spell out the hostile identity verbatim (an item ref's
    // source half matches by exact/suffix equality, not a glob -- see the
    // `identity` comment above), and `HooksListResult.target` echoes back
    // whatever the caller typed verbatim (by design; not one of M4's leak
    // sites -- it is not source/item DATA, it is the query itself, the same
    // way `HooksNotRun.target` is left unsanitized in `error.rs`). So the
    // whole-document raw-bidi-byte check used elsewhere in this test does not
    // apply here; only the `source`/`item` DISPLAY fields are asserted on.
    let item_target = format!("{identity}#widget");
    let item_json = sb.mind(&["--json", "hooks", "list", &item_target]);
    assert!(
        item_json.success,
        "{} {}",
        item_json.stdout, item_json.stderr
    );
    let idoc: serde_json::Value = serde_json::from_str(item_json.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", item_json.stdout));
    let items = idoc["items"]
        .as_array()
        .unwrap_or_else(|| panic!("items must be an array: {idoc}"));
    assert_eq!(items.len(), 1, "{idoc}");
    let item_source = items[0]["source"]
        .as_str()
        .unwrap_or_else(|| panic!("source must be a string: {idoc}"));
    assert!(
        !item_source.contains('\u{202E}')
            && item_source.contains("hostsrc")
            && item_source.contains("elmrc"),
        "the `source` field must be sanitized (no raw bidi byte) but not dropped: {item_source:?}"
    );

    let item_plain = sb.mind(&["hooks", "list", &item_target]);
    assert!(
        item_plain.success,
        "{} {}",
        item_plain.stdout, item_plain.stderr
    );
    assert!(
        !item_plain.stdout.contains('\u{202E}'),
        "no raw bidi byte may reach the item text listing: {:?}",
        item_plain.stdout
    );
}

/// M17 (DSC-95): `item_hook_target`'s `<source>#<kind>:<name>` composition
/// feeds the `HooksNotRun` remedy (HOOK-106/107/108) that `main.rs` prints on
/// stderr -- a hand-built `format!` the compiler cannot flag the way it flags
/// a raw `ItemKey`. `installed.source` is exactly as attacker-controlled as an
/// item name (a melded local path's directory name); prove the printed
/// remedy carries the SANITIZED identity, not the raw bidi byte. As in
/// `hooks_list_sanitizes_a_hostile_source_name_in_every_form`, only the
/// bidi/invisible Unicode class reaches a source identity through a real
/// `meld` -- a plain ASCII control byte is rejected earlier by
/// `source::bad_repo_spec`, independent of DSC-95.
#[test]
fn hooks_run_hooks_not_run_remedy_sanitizes_a_hostile_item_hook_target() {
    // spec: DSC-95 HOOK-106 HOOK-108
    let hostile_dir = format!("m17{}srcend", '\u{202E}');
    let sb = Sandbox::new(&hostile_dir);
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"gadget\"\n",
            "path = \"skills/gadget\"\n",
            "uninstall = \"echo gadget-removed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/gadget/SKILL.md",
        "---\ndescription: gadget\n---\n# gadget\n",
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}\n{}", r.stdout, r.stderr);
    let r = sb.mind(&["learn", "gadget"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    // The registered source identity (see the sibling `hooks list` test's
    // `identity` for why `*` cannot stand in for the source half of a
    // `<source>#<item>` ref). The NAME half is a glob (`gad*`) rather than
    // the exact `gadget`: `run_item_hooks`'s `resolved` only substitutes the
    // sanitized `item_hook_target` identity when the WHOLE typed target
    // carries a glob metacharacter (`is_glob(target)`) -- an exact,
    // already-concrete target is echoed back verbatim instead (deliberately,
    // HOOK-106/107: it already resolves deterministically), which would
    // reflect the raw typed identity rather than exercising the sanitized
    // composition this test targets.
    let identity = format!(
        "local/{}/{hostile_dir}",
        sb.base.file_name().unwrap().to_string_lossy()
    );
    let target = format!("{identity}#gad*");

    // In non-TTY the uninstall hook is skipped for want of consent; the
    // `HooksNotRun` remedy names the resolved item via `item_hook_target`.
    let r = sb.mind(&["hooks", "run", "--event", "uninstall", &target]);
    assert!(
        !r.success,
        "a skip with a hook that existed must be a non-zero exit: {}\n{}",
        r.stdout, r.stderr
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        !combined.contains('\u{202E}'),
        "no raw bidi byte from the source name may reach the printed remedy: {combined:?}"
    );
    assert!(
        combined.contains("srcend") && combined.contains("gadget"),
        "the sanitized identity must still be present, not dropped: {combined:?}"
    );
}

/// `hooks list --json` answers with the CLI-220 document instead of the plain
/// text listing: text mode is unaffected (byte for byte what it always
/// printed), but `--json` now yields exactly one JSON document naming the
/// source, its hooks (as objects, with `status` on the recorded install
/// hook), and its installed items (also objects, per item-hook entry list).
/// This used to be a documented gap (CLI-217 excluded `hooks list` from
/// `--json` support entirely); CLI-218/CLI-220 close it.
#[test]
fn hooks_list_json_answers_with_the_cli_220_document() {
    // spec: CLI-218 CLI-220 HOOK-104 CLI-196
    let sb = Sandbox::new("hooks-list-json");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"setup\"\n",
            "run = \"echo setup\"\n",
            "event = \"install\"\n",
        ),
    );
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let plain = sb.mind(&["hooks", "list", "hooks-list-json"]);
    let json = sb.mind(&["--json", "hooks", "list", "hooks-list-json"]);
    assert!(
        plain.success && json.success,
        "{} {}",
        plain.stderr,
        json.stderr
    );
    // Text mode is unaffected by the JSON support added alongside it.
    assert!(
        plain.stdout.contains("[install]") && plain.stdout.contains("setup"),
        "text mode must be unchanged: {:?}",
        plain.stdout
    );

    let doc: serde_json::Value = serde_json::from_str(json.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "hooks list --json stdout must parse as one JSON document ({e}): {:?}",
            json.stdout
        )
    });
    assert_eq!(doc["schema"], 1, "{doc}");
    assert_eq!(doc["action"], "hooks-list", "{doc}");
    assert_eq!(doc["target"], "hooks-list-json", "{doc}");
    let sources = doc["sources"]
        .as_array()
        .unwrap_or_else(|| panic!("sources must be an array: {doc}"));
    assert_eq!(sources.len(), 1, "{doc}");
    assert!(
        sources[0]["source"]
            .as_str()
            .is_some_and(|s| s.ends_with("hooks-list-json")),
        "{doc}"
    );
    let hooks = sources[0]["hooks"]
        .as_array()
        .unwrap_or_else(|| panic!("sources[0].hooks must be an array: {doc}"));
    assert_eq!(hooks.len(), 1, "{doc}");
    assert_eq!(hooks[0]["event"], "install", "{doc}");
    assert_eq!(hooks[0]["required"], true, "{doc}");
    assert_eq!(hooks[0]["command"], "echo setup", "{doc}");
    assert_eq!(hooks[0]["status"], "pending (never ran)", "{doc}");
    // The top-level `items` field (for an item-ref target) is absent here,
    // since this target resolved as a source.
    assert!(doc.get("items").is_none(), "{doc}");
}

/// `hooks list <source>` on a source with no hooks prints a note, not an error.
#[test]
fn hooks_list_source_no_hooks_prints_note() {
    // spec: HOOK-104 CLI-196
    let sb = Sandbox::new("no-hooks");
    // No mind.toml -> no hooks declared.
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {}", r.stderr);

    let r = sb.mind(&["hooks", "list", "no-hooks"]);
    assert!(
        r.success,
        "hooks list should succeed even with no hooks: {}",
        r.stderr
    );
    assert!(
        r.stdout.contains("no source-level hooks"),
        "should note absence of hooks: {}",
        r.stdout
    );
}

/// The CLI-220 document for a source with NO hooks declared: the shape must
/// still be complete, with `hooks` present as an empty array rather than the
/// member vanishing. `sources` itself is `skip_serializing_if = "Vec::is_empty"`
/// so a reader could reasonably fear the same treatment one level down; this
/// pins that only the top-level `sources`/`items` pair is elided, and only when
/// the OTHER one is the populated branch.
#[test]
fn hooks_list_json_source_without_hooks_still_has_an_empty_hooks_array() {
    // spec: CLI-220 HOOK-104
    let sb = Sandbox::new("no-hooks-json");
    // No mind.toml -> no hooks declared, and no items installed.
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {}", r.stderr);

    let r = sb.mind(&["--json", "hooks", "list", "no-hooks-json"]);
    assert!(r.success, "hooks list --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", r.stdout));
    let sources = doc["sources"]
        .as_array()
        .unwrap_or_else(|| panic!("sources must be present even with no hooks: {doc}"));
    assert_eq!(sources.len(), 1, "{doc}");
    assert_eq!(
        sources[0]["hooks"],
        serde_json::json!([]),
        "an empty `hooks` array, not an absent member: {doc}"
    );
    assert_eq!(
        sources[0]["items"],
        serde_json::json!([]),
        "an empty `items` array, not an absent member: {doc}"
    );
    // The "(no source-level hooks declared)" text still reaches the user, on
    // stderr, because CLI-217 redirects fd 1 rather than dropping the line.
    assert!(
        r.stderr.contains("no source-level hooks"),
        "the text note must survive the redirect: {:?}",
        r.stderr
    );
}

/// A glob selector matching SEVERAL sources still answers with exactly ONE
/// CLI-220 document, carrying one `sources` entry per match. The implementor
/// only ever exercised a single-match target, and a per-source emit would look
/// identical in that case while producing two concatenated documents here.
#[test]
fn hooks_list_json_glob_matching_two_sources_is_one_document() {
    // spec: CLI-217 CLI-220 HOOK-104
    let sb = Sandbox::new("globa");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[hooks]]\n",
            "name = \"a-setup\"\n",
            "run = \"echo a\"\n",
            "event = \"install\"\n",
        ),
    );
    let other = sb.base.join("globb");
    init_source_repo(
        &other,
        concat!(
            "[[hooks]]\n",
            "name = \"b-setup\"\n",
            "run = \"echo b\"\n",
            "event = \"install\"\n",
        ),
    );

    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&["meld", &other.to_string_lossy(), "--register-only"])
            .success,
        "second meld must succeed"
    );

    let r = sb.mind(&["--json", "hooks", "list", "glob*"]);
    assert!(
        r.success,
        "hooks list --json glob: {} {}",
        r.stdout, r.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "a multi-source glob must still be ONE document ({e}): {:?}",
            r.stdout
        )
    });
    let sources = doc["sources"]
        .as_array()
        .unwrap_or_else(|| panic!("sources must be an array: {doc}"));
    assert_eq!(sources.len(), 2, "both matched sources must appear: {doc}");
    let commands: Vec<&str> = sources
        .iter()
        .filter_map(|s| s["hooks"][0]["command"].as_str())
        .collect();
    assert!(
        commands.contains(&"echo a") && commands.contains(&"echo b"),
        "each source's own hooks must be under its own entry: {doc}"
    );
    assert_eq!(doc["target"], "glob*", "{doc}");
}

/// `hooks list <unknown>` fails when no source matches the selector.
#[test]
fn hooks_list_unknown_source_fails() {
    // spec: CLI-196
    let sb = Sandbox::new("src");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {}", r.stderr);

    let r = sb.mind(&["hooks", "list", "does-not-exist"]);
    assert!(!r.success, "should fail for unknown source");
}

// ---------------------------------------------------------------------------
// hooks list -- item target (HOOK-104 / CLI-196)
// ---------------------------------------------------------------------------

/// `hooks list <source>#<item>` shows the item's hooks without running them.
#[test]
fn hooks_list_item_shows_hooks() {
    // spec: HOOK-104 CLI-196
    let sb = Sandbox::new("item-hooks-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"myscan\"\n",
            "path = \"skills/myscan\"\n",
            "install = \"echo scan-installed\"\n",
            "uninstall = \"echo scan-removed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/myscan/SKILL.md",
        "---\ndescription: scan skill\n---\n# scan\n",
    );

    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld failed: {}", r.stderr);
    let r = sb.mind(&["learn", "myscan", "--accept-hooks=install,update,uninstall"]);
    assert!(r.success, "learn failed: {}", r.stderr);

    let r = sb.mind(&["hooks", "list", "item-hooks-src#myscan"]);
    assert!(
        r.success,
        "hooks list item failed: {}\n{}",
        r.stdout, r.stderr
    );

    let out = r.stdout;
    assert!(
        out.contains("[install]"),
        "install hook should be listed: {out}"
    );
    assert!(
        out.contains("echo scan-installed"),
        "install hook command should appear: {out}"
    );
}

/// CLI-220's OTHER branch, which no existing test drives: an item-ref target
/// populates the top-level `items` array (each entry naming its own `source`)
/// and omits `sources` entirely. Also pins that item-level entries carry NO
/// `status` member -- the spec says the pending/last-ran report is only ever
/// present on a recorded SOURCE install hook.
#[test]
fn hooks_list_json_item_target_answers_with_items_and_no_sources() {
    // spec: CLI-220 HOOK-104 CLI-196
    let sb = Sandbox::new("item-json-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"myscan\"\n",
            "path = \"skills/myscan\"\n",
            "install = \"echo scan-installed\"\n",
            "uninstall = \"echo scan-removed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/myscan/SKILL.md",
        "---\ndescription: scan skill\n---\n# scan\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&["learn", "myscan", "--accept-hooks=install,update,uninstall"])
            .success
    );

    let r = sb.mind(&["--json", "hooks", "list", "item-json-src#myscan"]);
    assert!(r.success, "hooks list --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", r.stdout));
    assert_eq!(doc["action"], "hooks-list", "{doc}");
    assert_eq!(doc["target"], "item-json-src#myscan", "{doc}");
    assert!(
        doc.get("sources").is_none(),
        "an item-ref target must omit `sources`, not send an empty array: {doc}"
    );
    let items = doc["items"]
        .as_array()
        .unwrap_or_else(|| panic!("items must be an array: {doc}"));
    assert_eq!(items.len(), 1, "{doc}");
    assert_eq!(items[0]["item"], "skill:myscan", "{doc}");
    assert!(
        items[0]["source"]
            .as_str()
            .is_some_and(|s| s.ends_with("item-json-src")),
        "a top-level item entry names its own source: {doc}"
    );
    let hooks = items[0]["hooks"]
        .as_array()
        .unwrap_or_else(|| panic!("hooks must be an array: {doc}"));
    assert_eq!(hooks.len(), 2, "install + uninstall: {doc}");
    let install = hooks
        .iter()
        .find(|h| h["event"] == "install")
        .unwrap_or_else(|| panic!("an install entry: {doc}"));
    assert_eq!(install["command"], "echo scan-installed", "{doc}");
    assert_eq!(install["required"], true, "{doc}");
    assert!(
        install.get("status").is_none(),
        "only a recorded SOURCE install hook carries `status`: {doc}"
    );
}

/// The same item's hooks reached through its SOURCE target appear nested under
/// that source's entry, with no `source` member of their own (it is the
/// enclosing object). Pins the two encodings of the same item apart, which the
/// implementor's single source-target test could not.
#[test]
fn hooks_list_json_source_target_nests_item_hooks_without_a_source_member() {
    // spec: CLI-220 HOOK-104
    let sb = Sandbox::new("nest-json-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"skill\"\n",
            "name = \"myscan\"\n",
            "path = \"skills/myscan\"\n",
            "install = \"echo scan-installed\"\n",
        ),
    );
    sb.write_and_commit(
        "skills/myscan/SKILL.md",
        "---\ndescription: scan skill\n---\n# scan\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    assert!(
        sb.mind(&["learn", "myscan", "--accept-hooks=install,update,uninstall"])
            .success
    );

    let r = sb.mind(&["--json", "hooks", "list", "nest-json-src"]);
    assert!(r.success, "hooks list --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", r.stdout));
    let nested = &doc["sources"][0]["items"][0];
    assert_eq!(nested["item"], "skill:myscan", "{doc}");
    assert!(
        nested.get("source").is_none(),
        "a nested item's source is the enclosing object, so it is omitted: {doc}"
    );
    assert_eq!(
        nested["hooks"][0]["command"], "echo scan-installed",
        "{doc}"
    );
    assert!(
        doc.get("items").is_none(),
        "the top-level `items` belongs to the item-ref branch only: {doc}"
    );
}

/// A tool's build hook is in effect like its lifecycle hooks (`hooks run
/// --event build` runs it), so both list forms report it as a required
/// `build` row.
#[test]
fn hooks_list_reports_a_tool_build_hook() {
    // spec: HOOK-104 HOOK-70
    let sb = Sandbox::new("bld-list-src");
    sb.write_and_commit(
        "mind.toml",
        concat!(
            "[[items]]\n",
            "kind = \"tool\"\n",
            "name = \"bt\"\n",
            "path = \"tools/bt\"\n",
            "build = \"touch built.sentinel\"\n",
        ),
    );
    sb.write_and_commit("tools/bt/TOOL.md", "---\ndescription: bt\n---\n# bt\n");
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );
    let r = sb.mind(&["learn", "tool:bt", "--accept-hooks=build"]);
    assert!(r.success, "learn: {}\n{}", r.stdout, r.stderr);

    let r = sb.mind(&["hooks", "list", "bld-list-src#bt"]);
    assert!(r.success, "hooks list item: {}\n{}", r.stdout, r.stderr);
    assert!(
        r.stdout
            .contains("[build] required  \"touch built.sentinel\""),
        "the item form lists the build hook: {}",
        r.stdout
    );

    let r = sb.mind(&["--json", "hooks", "list", "bld-list-src"]);
    assert!(r.success, "hooks list --json: {} {}", r.stdout, r.stderr);
    let doc: serde_json::Value = serde_json::from_str(r.stdout.trim())
        .unwrap_or_else(|e| panic!("one JSON document ({e}): {:?}", r.stdout));
    let hook = &doc["sources"][0]["items"][0]["hooks"][0];
    assert_eq!(hook["event"], "build", "{doc}");
    assert_eq!(hook["required"], true, "{doc}");
    assert_eq!(hook["command"], "touch built.sentinel", "{doc}");
}

/// `hooks list <source>#<unknown>` fails when the item is not installed.
#[test]
fn hooks_list_item_not_installed_fails() {
    // spec: CLI-196
    let sb = Sandbox::new("item-miss");
    let r = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(r.success, "meld: {}", r.stderr);

    let r = sb.mind(&["hooks", "list", "item-miss#ghost"]);
    assert!(!r.success, "should fail when item not installed");
}

/// A source whose `mind.toml` cannot be read is not one that declares no
/// hooks, so `hooks list` and `hooks run` fail with the file's error.
#[test]
fn hooks_list_and_run_refuse_an_unreadable_manifest() {
    // spec: HOOK-204
    let sb = Sandbox::new("unread");
    let toml = format!("[[hooks]]\nrun = \"{}\"\n", sb.touch("ran"));
    sb.write_and_commit("mind.toml", &toml);
    sb.write_and_commit(
        "skills/one/SKILL.md",
        "---\nname: one\ndescription: d\ninstall: true\n---\n# one\n",
    );
    let meld = sb.mind(&["meld", &sb.source_spec(), "--yes"]);
    assert!(meld.success, "{} {}", meld.stdout, meld.stderr);
    sb.write_and_commit("mind.toml", &format!("{toml}broken\n"));

    for args in [
        &["hooks", "list", "unread"][..],
        &["hooks", "list", "unread#one"][..],
        &["hooks", "run", "unread", "--accept-hooks"][..],
        &["hooks", "run", "unread", "--event", "items"][..],
        &["hooks", "run", "unread#one", "--accept-hooks"][..],
    ] {
        let r = sb.mind(args);
        assert_eq!(r.code, Some(1), "{args:?}: {} {}", r.stdout, r.stderr);
        // spec: CLI-279
        assert!(
            r.stderr.contains("\n3 | broken\n"),
            "{args:?}: {}",
            r.stderr
        );
        assert!(!r.stdout.contains("hooks declared"), "{}", r.stdout);

        let json: Vec<&str> = args.iter().copied().chain(["--json"]).collect();
        let doc = json_envelope(&sb.mind(&json).stdout);
        assert_eq!(doc["error"]["kind"], "toml", "{args:?}: {doc}");
    }
    assert!(!sb.sentinel("ran").exists());
}

/// One source that cannot be read does not hide the hooks of the others a glob
/// matches.
#[test]
fn hooks_list_of_several_sources_skips_an_unreadable_one() {
    // spec: HOOK-204
    let sb = Sandbox::new("several-a");
    let other = Sandbox::new("several-b");
    for s in [&sb, &other] {
        s.write_and_commit("mind.toml", "[[hooks]]\nrun = \"true\"\n");
        s.write_and_commit(
            "skills/one/SKILL.md",
            "---\nname: one\ndescription: d\ninstall: true\n---\n# one\n",
        );
        let meld = sb.mind(&["meld", &s.source_spec(), "--register-only"]);
        assert!(meld.success, "{} {}", meld.stdout, meld.stderr);
    }
    let r = sb.mind(&["learn", "several-a#one", "--accept-hooks"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    other.write_and_commit("mind.toml", "broken\n");

    let r = sb.mind(&["hooks", "list", "*several-*"]);
    assert!(r.success, "{} {}", r.stdout, r.stderr);
    assert!(r.stdout.contains("several-a"), "{}", r.stdout);
    assert!(!r.stdout.contains("several-b"), "{}", r.stdout);
    assert!(r.stdout.contains("item: skill:one"), "{}", r.stdout);
    assert!(
        r.stderr.contains("warning: could not scan source") && r.stderr.contains("several-b"),
        "{}",
        r.stderr
    );
    let doc = json_envelope(&sb.mind(&["hooks", "list", "*several-*", "--json"]).stdout);
    assert_eq!(doc["sources"].as_array().unwrap().len(), 1, "{doc}");
    assert_eq!(doc["errors"][0]["kind"], "toml", "{doc}");
    let name = doc["errors"][0]["source"].as_str().unwrap();
    assert!(name.ends_with("several-b"), "{doc}");

    // Running hooks is still all or nothing.
    let r = sb.mind(&["hooks", "run", "*several-*", "--accept-hooks"]);
    assert_eq!(r.code, Some(1), "{} {}", r.stdout, r.stderr);
}
