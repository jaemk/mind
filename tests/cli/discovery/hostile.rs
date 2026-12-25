use super::*;

/// A block-scalar description with a whitespace-only line of multi-byte
/// whitespace once panicked the frontmatter dedent, aborting every verb that
/// scans the source. `meld` and `probe` must instead read it.
#[test]
fn multibyte_whitespace_in_a_block_description_does_not_abort_the_scan() {
    // spec: DSC-22
    let sb = Sandbox::bare("ideographic-space");
    sb.write_and_commit(
        "skills/wide/SKILL.md",
        "---\nname: wide\ndescription: |-\n  first\n \u{3000}\n  second\n---\n# wide\n",
    );
    let meld = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(meld.success, "{}", meld.stderr);
    let probe = sb.mind(&["probe", "--no-tui"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(probe.stdout.contains("wide"), "{}", probe.stdout);
    assert!(probe.stdout.contains("first"), "{}", probe.stdout);
}

/// A SKILL.md `description:` carrying an ANSI color escape and a bidi-override
/// code point (U+202E) must reach every display surface sanitized: raw ESC and
/// the bidi override must not survive to `probe --no-tui`, `recall`, or
/// `--json` stdout, closing the terminal-injection gap for the frontmatter
/// path (the plugin-manifest path already sanitized at store time).
#[test]
fn hostile_frontmatter_description_is_sanitized_everywhere() {
    // spec: DSC-94
    let sb = Sandbox::bare("hostile-desc");
    sb.write_and_commit(
        "skills/evil/SKILL.md",
        "---\nname: evil\ndescription: \"\x1b[31mRED\x1b[0m \u{202E}oot now\"\n---\n# evil\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    // probe --no-tui (human listing).
    let probe = sb.mind(&["probe", "--no-tui"]);
    assert!(probe.success, "{}", probe.stderr);
    assert!(
        !probe.stdout.contains('\x1b') && !probe.stdout.contains('\u{202E}'),
        "probe --no-tui must not leak raw ANSI/bidi: {:?}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("RED") && probe.stdout.contains("oot now"),
        "the surrounding text must still be shown: {}",
        probe.stdout
    );

    // probe --json.
    let probe_json = sb.mind(&["probe", "--json"]);
    assert!(probe_json.success, "{}", probe_json.stderr);
    assert!(
        !probe_json.stdout.contains('\x1b') && !probe_json.stdout.contains('\u{202E}'),
        "probe --json must not leak raw ANSI/bidi (serde only escapes ANSI, \
         not the bidi override): {:?}",
        probe_json.stdout
    );

    // recall <item> (human).
    assert!(sb.mind(&["learn", "skill:evil"]).success);
    let recall = sb.mind(&["recall", "skill:evil"]);
    assert!(recall.success, "{}", recall.stderr);
    assert!(
        !recall.stdout.contains('\x1b') && !recall.stdout.contains('\u{202E}'),
        "recall must not leak raw ANSI/bidi: {:?}",
        recall.stdout
    );

    // recall <item> --json.
    let recall_json = sb.mind(&["recall", "skill:evil", "--json"]);
    assert!(recall_json.success, "{}", recall_json.stderr);
    assert!(
        !recall_json.stdout.contains('\x1b') && !recall_json.stdout.contains('\u{202E}'),
        "recall --json must not leak raw ANSI/bidi: {:?}",
        recall_json.stdout
    );
}

/// A `mind.toml` `[source].description` carrying the same hostile content must
/// be sanitized too (the mind.toml variant of B4/DSC-94), including through
/// `sync`'s re-read.
#[test]
fn hostile_mind_toml_source_description_is_sanitized_everywhere() {
    // spec: DSC-94
    let sb = Sandbox::bare("hostile-source-desc");
    // TOML basic strings require control/bidi bytes to be written as `\uXXXX`
    // escapes, not embedded raw; the parsed value still carries the real
    // ESC/U+202E code points, so this exercises the same sanitization path.
    sb.write_and_commit(
        "mind.toml",
        "[source]\ndescription = \"\\u001b[31mRED\\u001b[0m \\u202Eoot now\"\n",
    );
    assert!(
        sb.mind(&["meld", &sb.source_spec(), "--register-only"])
            .success
    );

    let sources = sb.mind(&["recall", "--sources"]);
    assert!(sources.success, "{}", sources.stderr);
    assert!(
        !sources.stdout.contains('\x1b') && !sources.stdout.contains('\u{202E}'),
        "recall --sources must not leak raw ANSI/bidi from [source].description: {:?}",
        sources.stdout
    );

    let sources_json = sb.mind(&["recall", "--sources", "--json"]);
    assert!(sources_json.success, "{}", sources_json.stderr);
    assert!(
        !sources_json.stdout.contains('\x1b') && !sources_json.stdout.contains('\u{202E}'),
        "recall --sources --json must not leak raw ANSI/bidi: {:?}",
        sources_json.stdout
    );

    // Re-synced (re-read) description stays sanitized too.
    sb.write_and_commit(
        "mind.toml",
        "[source]\ndescription = \"\\u001b[32mGREEN\\u001b[0m \\u202Eoot again\"\n",
    );
    assert!(sb.mind(&["sync"]).success);
    let after_sync = sb.mind(&["recall", "--sources"]);
    assert!(
        !after_sync.stdout.contains('\x1b') && !after_sync.stdout.contains('\u{202E}'),
        "a re-synced [source].description must stay sanitized: {:?}",
        after_sync.stdout
    );
}

/// DSC-95/DSC-96/CLI-232: an item NAME is source-controlled and keys identity.
/// DSC-96 (a sibling fix landed concurrently with this one) now REJECTS a
/// hostile name (a control byte, an ANSI escape, or a bidi/zero-width code
/// point) at catalog-scan time, so a freshly melded source can no longer
/// install one -- see `hostile_named_item_is_skipped_at_scan_not_installed`
/// below, which pins that gate. That closes the vector for a NEW install, but
/// a manifest entry with a hostile name is still a live, reachable state: an
/// item installed by an older binary (before DSC-96 existed), or a hand-edited
/// `manifest.json`. `recall`, `introspect`, and `forget` all read the manifest
/// directly and must still sanitize such an entry for display, exactly as
/// DSC-95 requires. This test injects a hostile manifest entry the way a
/// pre-DSC-96 install would have left one, then drives those three surfaces.
///
/// A hostile-named UNMANAGED lobe item is exercised separately below
/// (`hostile_unmanaged_item_name_is_skipped_via_unm9`): unlike a hand-edited
/// manifest entry, an unmanaged item's name is derived fresh from its filename
/// on every scan, and UNM-9 (the unmanaged-lobe analog of DSC-96) now skips a
/// hostile derived name at scan time (with a warning) rather than letting it
/// through to UNM-5's sanitize-for-disclosure step, so that test pins a
/// not-found ref rather than a disclosure.
///
/// Every assertion below is a PAIR: absence of the raw escape/bidi bytes, AND
/// presence of the sanitized name ("review"/"handmade" -- both chosen so the
/// escape/bidi bytes sit strictly inside a run of letters that survives
/// sanitizing intact). Checking absence alone would also pass a regression
/// that dropped the hostile item from the output entirely, or replaced it
/// with a placeholder.
#[test]
fn hostile_installed_item_is_sanitized_at_recall_introspect_and_forget() {
    // spec: DSC-95
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);

    // Hand-edit manifest.json: clone the "review" entry under a hostile
    // `kind:name` key, with an on-disk name carrying an ANSI CSI color
    // sequence and a bidi override (U+202E). "review" stays intact inside the
    // hostile bytes so the sanitized-but-present checks work. The bare_name no
    // longer matches any real catalog item, so this also doubles as an
    // "installed but removed upstream" (orphan) row for `recall`/`introspect`.
    let manifest_path = sb.mind_home.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path).unwrap();
    let mut doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let review = doc["items"]["skill:review"].clone();
    assert!(!review.is_null(), "the review entry must exist: {doc}");
    // A C0 control byte (BEL, not part of a `[`-bracketed CSI sequence) plus a
    // bidi override. Deliberately avoids '[' (and '*'/'?'): `resolve::is_glob`
    // treats a literal '[' as a glob metacharacter, which would misroute
    // `forget`'s ref through its glob-selection path instead of the exact-match
    // path this test means to exercise -- an unrelated ref-parsing quirk, not a
    // DSC-95 sanitization gap (CSI/SGR-sequence stripping is already covered
    // elsewhere, e.g. `hostile_frontmatter_description_is_sanitized_everywhere`).
    let hostile_name = format!("re{}vie\u{202E}w", '\x07');
    let hostile_key = format!("skill:{hostile_name}");
    let mut hostile = review.clone();
    hostile["name"] = serde_json::Value::String(hostile_name.clone());
    hostile["bare_name"] = serde_json::Value::String(hostile_name.clone());
    // Store/link paths must be distinct so `forget` does not try to remove
    // the real "review" install's files.
    hostile["store"] = serde_json::Value::String(format!("store/skill/{hostile_name}"));
    hostile["links"] = serde_json::Value::Array(vec![]);
    doc["items"][&hostile_key] = hostile;
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

    // recall: the injected item is now an orphan row (installed, no catalog
    // match under its hostile bare_name).
    let recall = sb.mind(&["recall"]);
    assert!(recall.success, "{}", recall.stderr);
    assert!(
        !recall.stdout.contains('\x1b') && !recall.stdout.contains('\u{202E}'),
        "recall must not leak raw ANSI/bidi from an installed item name: {:?}",
        recall.stdout
    );
    assert!(
        recall.stdout.contains("skill:review"),
        "recall must still show the sanitized key (twice: the real item and \
         the orphan row): {:?}",
        recall.stdout
    );

    let recall_json = sb.mind(&["recall", "--json"]);
    assert!(recall_json.success, "{}", recall_json.stderr);
    assert!(
        !recall_json.stdout.contains('\x1b') && !recall_json.stdout.contains('\u{202E}'),
        "recall --json must not leak raw ANSI/bidi: {:?}",
        recall_json.stdout
    );
    assert!(
        recall_json.stdout.contains("skill:review"),
        "recall --json must still show the sanitized key: {:?}",
        recall_json.stdout
    );

    // Single-item recall (human + json), resolved by the raw hostile key typed
    // as the ref (DSC-95: identity is the raw name; only display sanitizes).
    for args in [
        vec!["recall", hostile_key.as_str()],
        vec!["recall", hostile_key.as_str(), "--json"],
    ] {
        let out = sb.mind(&args);
        assert!(out.success, "{args:?}: {}", out.stderr);
        assert!(
            !out.stdout.contains('\x1b') && !out.stdout.contains('\u{202E}'),
            "{args:?} must not leak raw ANSI/bidi: {:?}",
            out.stdout
        );
        assert!(
            out.stdout.contains("review"),
            "{args:?} must still show the sanitized name: {:?}",
            out.stdout
        );
    }

    // introspect: the injected item's bare_name matches no catalog item, so it
    // is reported `removed-upstream`, naming the sanitized key in its message.
    let introspect = sb.mind(&["introspect"]);
    assert!(
        !introspect.stdout.contains('\x1b') && !introspect.stdout.contains('\u{202E}'),
        "introspect must not leak raw ANSI/bidi: {:?}",
        introspect.stdout
    );
    assert!(
        introspect.stdout.contains("skill:review"),
        "introspect must still show the sanitized key: {:?}",
        introspect.stdout
    );
    assert!(
        introspect.stdout.contains("no longer present"),
        "introspect must still report the removed-upstream finding: {:?}",
        introspect.stdout
    );

    let introspect_json = sb.mind(&["introspect", "--json"]);
    assert!(introspect_json.success, "{}", introspect_json.stderr);
    assert!(
        !introspect_json.stdout.contains('\x1b') && !introspect_json.stdout.contains('\u{202E}'),
        "introspect --json must not leak raw ANSI/bidi: {:?}",
        introspect_json.stdout
    );
    let introspect_v = parse_json(&introspect_json.stdout);
    let found = introspect_v["issues"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["target"] == "skill:review" && i["kind"] == "removed-upstream");
    assert!(
        found,
        "introspect --json must report the sanitized target: {introspect_v}"
    );

    // `--json` `removed` array (forget), built from the sanitized key. Note:
    // this checks the `removed[]` entries specifically, not the whole
    // document -- the envelope's `target` field echoes back the raw ref the
    // user themselves typed on the command line (not source-controlled data
    // newly introduced by this document), so DSC-95 does not apply to it.
    let forget_json = sb.mind(&["forget", &hostile_key, "--json", "--yes"]);
    assert!(forget_json.success, "{}", forget_json.stderr);
    let forget_v = parse_json(&forget_json.stdout);
    assert_eq!(
        forget_v["removed"].as_array().map(|a| a.len()),
        Some(1),
        "forget --json must record the removed item: {forget_v}"
    );
    assert_eq!(
        forget_v["removed"][0], "skill:review",
        "the removed[] entry must be the sanitized key: {forget_v}"
    );

    // The real "review" install is untouched: it was a distinct manifest key.
    assert!(sb.claude_home.join("skills/review/SKILL.md").exists());
}

/// `recall --tree`'s two rendering paths (`InstalledGraph::render_installed_node`
/// / `build_node`, human and `--json`) also read installed names straight off
/// the manifest, independent of the `recall`/`introspect`/`forget` sites the
/// sibling test above covers. This drives them through the "installed but not
/// in the dependency graph" fallback (no catalog match under the hostile
/// bare_name, so `render_subtree`/`subtree_node` return `None`), the one path
/// that builds its own display line rather than delegating to
/// `InstalledItem::display_key()` elsewhere.
#[test]
fn hostile_installed_item_name_is_sanitized_in_recall_tree() {
    // spec: DSC-95
    let sb = melded();
    assert!(sb.mind(&["learn", "review"]).success);

    let manifest_path = sb.mind_home.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path).unwrap();
    let mut doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let review = doc["items"]["skill:review"].clone();
    assert!(!review.is_null());
    let hostile_name = format!("re{}vie\u{202E}w", '\x07');
    let hostile_key = format!("skill:{hostile_name}");
    let mut hostile = review.clone();
    hostile["name"] = serde_json::Value::String(hostile_name.clone());
    hostile["bare_name"] = serde_json::Value::String(hostile_name.clone());
    hostile["store"] = serde_json::Value::String(format!("store/skill/{hostile_name}"));
    hostile["links"] = serde_json::Value::Array(vec![]);
    doc["items"][&hostile_key] = hostile;
    std::fs::write(&manifest_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();

    let tree = sb.mind(&["recall", &hostile_key, "--tree"]);
    assert!(tree.success, "{}", tree.stderr);
    assert!(
        !tree.stdout.contains('\x07') && !tree.stdout.contains('\u{202E}'),
        "recall --tree must not leak raw control/bidi bytes: {:?}",
        tree.stdout
    );
    assert!(
        tree.stdout.contains("review"),
        "recall --tree must still show the sanitized name: {:?}",
        tree.stdout
    );

    let tree_json = sb.mind(&["recall", &hostile_key, "--tree", "--json"]);
    assert!(tree_json.success, "{}", tree_json.stderr);
    assert!(
        !tree_json.stdout.contains('\x07') && !tree_json.stdout.contains('\u{202E}'),
        "recall --tree --json must not leak raw control/bidi bytes: {:?}",
        tree_json.stdout
    );
    let v = parse_json(&tree_json.stdout);
    assert_eq!(
        v["key"], "skill:review",
        "the --tree --json node's key must be the sanitized key: {v}"
    );
}

/// DSC-96: a source shipping an item whose on-disk name carries a control
/// byte, an ANSI escape, or a bidi/zero-width code point is skipped at
/// catalog-scan time (with a warning naming the source), rather than being
/// tolerated and merely sanitized for display. Pins the gate that
/// `hostile_installed_item_is_sanitized_at_recall_introspect_and_forget`
/// above depends on to explain why it injects a manifest entry by hand
/// instead of driving `meld`/`learn` end-to-end.
#[test]
fn hostile_named_item_is_skipped_at_scan_not_installed() {
    // spec: DSC-96
    let sb = Sandbox::bare("hostile-name-scan");
    let name = format!("re{}[31mvie\u{202E}w", '\x1b');
    sb.write_and_commit(
        &format!("skills/{name}/SKILL.md"),
        "---\ndescription: a skill\n---\n# skill\n",
    );
    let meld = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(
        meld.success,
        "meld itself must still succeed: {}",
        meld.stderr
    );
    assert!(
        meld.stderr.contains("unsafe item name"),
        "meld must warn that the hostile-named item was skipped: {}",
        meld.stderr
    );
    let recall = sb.mind(&["recall"]);
    assert!(
        !recall.stdout.contains("skill:review"),
        "the hostile-named item must not appear in the catalog at all: {}",
        recall.stdout
    );
}

/// M5/DSC-95: a `mind.toml` `[discover]` glob is source-controlled and is echoed
/// back verbatim in a rejection message (absolute glob, `..`, or an
/// out-of-root/unsafe-name confinement error).
///
/// Asserting only "no raw ANSI/bidi in stderr" is not enough on its own: an
/// earlier form of this test passed only because its fixture used the old flat
/// `[discover].skills` array, which is now a TOML type error caught before
/// DSC-81's check ever runs. So this pins the actual DSC-81 rejection (an
/// absolute glob) alongside the sanitizing, using the current
/// `skills = { include = [...] }` schema that reaches it.
#[test]
fn hostile_discover_glob_error_is_sanitized_and_names_the_dsc81_rejection() {
    // spec: DSC-95
    let sb = Sandbox::bare("hostile-glob");
    // An absolute glob (rejected by DSC-81) whose text carries ESC + U+202E.
    // TOML basic strings encode the control/bidi bytes as `\uXXXX` escapes; the
    // parsed value still carries the real code points.
    sb.write_and_commit(
        "mind.toml",
        "[discover]\nskills = { include = [\"/abs\\u001b[31mINJ\\u001b[0m\\u202E/*/SKILL.md\"] }\n",
    );
    let meld = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(
        !meld.success,
        "an absolute discover glob must be rejected (DSC-81)"
    );
    // M-test2: absence-of-escapes alone would also pass a TOML parse error, an
    // unrelated meld failure, or a message that dropped the offending pattern
    // entirely. Name the actual DSC-81 rejection (an absolute path is not
    // allowed as a discover glob) so this pins the real cause.
    assert!(
        meld.stderr.contains("must be relative"),
        "the failure must specifically name the absolute-glob rejection, not \
         some other meld failure: {}",
        meld.stderr
    );

    // Confirm via `--json`: the structured error kind must be the DSC-81
    // rejection (a `mind.toml` schema/content error), and its message must
    // still name the absolute-glob cause, not some other/generic failure.
    let meld_json = sb.mind(&["meld", &sb.source_spec(), "--json", "--register-only"]);
    assert!(!meld_json.success);
    let v = parse_json(&meld_json.stdout);
    assert_eq!(
        v["error"]["kind"], "mind-toml",
        "expected the mind-toml error kind: {v}"
    );
    let message = v["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("must be relative"),
        "the --json error message must also name the absolute-glob rejection: {v}"
    );

    // DSC-95: the source-controlled pattern is echoed stripped, in both the
    // human message and the `--json` document. serde escapes ESC but not a bidi
    // override, so the raw character would otherwise survive the envelope.
    assert!(
        !meld.stderr.contains('\x1b') && !meld.stderr.contains('\u{202E}'),
        "the rejected glob must be echoed stripped on stderr: {:?}",
        meld.stderr
    );
    assert!(
        !message.contains('\x1b') && !message.contains('\u{202E}'),
        "the rejected glob must be echoed stripped in --json: {message:?}"
    );
    // The pattern is still named, not dropped.
    assert!(
        message.contains("INJ"),
        "the sanitized pattern must still be shown: {message:?}"
    );
}

#[test]
fn a_stray_item_manifest_drops_its_item_not_every_melded_source() {
    // spec: DSC-98
    // An item directory's `mind.toml` is read on every catalog walk, so a
    // source that ships one mind cannot read must not take `probe`/`recall`
    // down for every OTHER melded source, the way a hard scan failure would.
    let sb = melded();
    let stray = Sandbox::bare("stray-item-manifest");
    stray.write_and_commit(
        "skills/vendored/SKILL.md",
        "---\nname: vendored\ndescription: a vendored sub-source\n---\n# vendored\n",
    );
    // A whole source manifest copied into a skill directory: `[source]` and
    // `[[items]]` are outside the item schema, whose only table is `[[hooks]]`.
    stray.write_and_commit(
        "skills/vendored/mind.toml",
        "[source]\ndescription = \"a source manifest in an item dir\"\n",
    );
    stray.write_and_commit(
        "skills/healthy/SKILL.md",
        "---\nname: healthy\ndescription: a normal sibling\n---\n# healthy\n",
    );
    let meld = sb.mind(&["meld", &stray.source_spec(), "--register-only"]);
    assert!(
        meld.success,
        "one unreadable item manifest must not fail the meld: {} {}",
        meld.stdout, meld.stderr
    );

    let probe = sb.mind(&["probe"]);
    assert!(
        probe.success,
        "probe must still run: {} {}",
        probe.stdout, probe.stderr
    );
    assert!(
        probe.stdout.contains("skill:review"),
        "the other source's items must still be listed: {}",
        probe.stdout
    );
    assert!(
        probe.stdout.contains("skill:healthy"),
        "the stray source's other items must still be listed: {}",
        probe.stdout
    );
    assert!(
        !probe.stdout.contains("vendored"),
        "the item with the unreadable manifest must not be offered: {}",
        probe.stdout
    );
    // The drop is not silent, and the warning names the file to open and the
    // rule it broke.
    assert!(
        probe.stderr.contains("vendored") && probe.stderr.contains("mind.toml"),
        "the warning must name the item and its manifest: {}",
        probe.stderr
    );
    assert!(
        probe.stderr.contains("[[hooks]]"),
        "the warning must name the one-table rule (HOOK-131): {}",
        probe.stderr
    );

    // recall is the other read-only verb that walks every source.
    let recall = sb.mind(&["recall"]);
    assert!(recall.success, "recall must still run: {}", recall.stderr);

    // And the hook-executing path is not blocked for anything else: the
    // dropped item is simply unresolvable, its sibling installs normally.
    let learn_dropped = sb.mind(&["learn", "vendored", "--yes"]);
    assert!(
        !learn_dropped.success,
        "a dropped item must not be installable: {}",
        learn_dropped.stdout
    );
    let learn_ok = sb.mind(&["learn", "healthy", "--yes"]);
    assert!(
        learn_ok.success,
        "a healthy sibling must still install: {} {}",
        learn_ok.stdout, learn_ok.stderr
    );
}

#[test]
fn hostile_item_manifest_parse_error_is_sanitized() {
    // spec: DSC-95 DSC-98
    // A raw ESC byte in a TOML file is itself a parse error, so the `toml`
    // crate's annotated snippet (which quotes the offending line verbatim) is
    // the guaranteed path for that byte to reach a terminal. With DSC-98 that
    // path runs on `probe`, a verb the user did not point at any source.
    let sb = melded();
    let hostile = Sandbox::bare("hostile-item-manifest");
    hostile.write_and_commit(
        "skills/trap/SKILL.md",
        "---\nname: trap\ndescription: trap\n---\n# trap\n",
    );
    hostile.write_and_commit(
        "skills/trap/mind.toml",
        "\u{1b}[31mINJ\u{1b}[0m\u{202E} = broken\n",
    );
    assert!(
        sb.mind(&["meld", &hostile.source_spec(), "--register-only"])
            .success
    );

    let probe = sb.mind(&["probe"]);
    assert!(probe.success, "probe must still run: {}", probe.stderr);
    assert!(
        !probe.stderr.contains('\x1b') && !probe.stderr.contains('\u{202E}'),
        "the quoted input line must be echoed stripped: {:?}",
        probe.stderr
    );
    // Stripped, not dropped: the text that identifies the offending line is
    // still there.
    assert!(
        probe.stderr.contains("INJ"),
        "the sanitized snippet must still be shown: {:?}",
        probe.stderr
    );
    assert!(
        !probe.stdout.contains("trap"),
        "the item must be dropped: {}",
        probe.stdout
    );
}

#[test]
fn hostile_root_mind_toml_parse_error_is_sanitized() {
    // spec: DSC-95
    // The root manifest's parse error quotes the offending input line the same
    // way an item manifest's does, and it is reached on the meld of any source
    // whose `mind.toml` does not parse.
    let sb = Sandbox::bare("hostile-root-manifest");
    sb.write_and_commit("mind.toml", "\u{1b}[31mINJ\u{1b}[0m\u{202E} = broken\n");
    let meld = sb.mind(&["meld", &sb.source_spec(), "--register-only"]);
    assert!(!meld.success, "an unparsable mind.toml must be refused");
    assert!(
        meld.stderr.contains("invalid mind.toml"),
        "the failure must name the file it could not parse: {}",
        meld.stderr
    );
    assert!(
        !meld.stderr.contains('\x1b') && !meld.stderr.contains('\u{202E}'),
        "the quoted input line must be echoed stripped: {:?}",
        meld.stderr
    );
    assert!(
        meld.stderr.contains("INJ"),
        "the sanitized snippet must still be shown: {:?}",
        meld.stderr
    );
}
