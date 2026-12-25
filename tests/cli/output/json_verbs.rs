use super::*;

#[test]
fn help_lists_upgrade_evolve_and_self_update_alias() {
    // Confirm clap renders both subcommands. `self-update` is now a visible alias
    // for `evolve` (CLI-172) and must appear in --help.
    let sb = Sandbox::new();
    let r = sb.mind(&["--help"]);
    assert!(
        r.success,
        "mind --help should succeed: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("upgrade"),
        "help must list the 'upgrade' subcommand: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("evolve"),
        "help must list the 'evolve' subcommand: {}",
        r.stdout
    );
    // spec: CLI-172 - self-update is now a visible alias for evolve.
    assert!(
        r.stdout.contains("self-update"),
        "help must list the 'self-update' visible alias: {}",
        r.stdout
    );
}

// ---- evolve policy control tests (POL-51..54) --------------------------------
//
// Policy is injected via $MIND_POLICY_FILE. evolve --check --to <X> is
// fully offline (no network); that property is exploited here so tests run
// without a live GitHub connection.

#[test]
fn json_learn_emits_result_object_and_no_prose() {
    // spec: CLI-153, CLI-150
    let sb = melded();

    // --json before the verb.
    let pre = sb.mind(&["--json", "learn", "skill:review"]);
    assert!(pre.success, "learn --json failed: {}", pre.stderr);
    let v = parse_json(&pre.stdout);
    assert_eq!(v["action"], "learn", "{}", pre.stdout);
    assert_eq!(v["target"], "skill:review", "{}", pre.stdout);
    assert_eq!(v["outcome"], "installed", "{}", pre.stdout);
    // The `installed` array names the effective key actually installed.
    assert_eq!(
        v["installed"],
        serde_json::json!(["skill:review"]),
        "{}",
        pre.stdout
    );
    // CLI-153: nothing else on stdout. The non-json path prints "learned ...";
    // that prose must be absent under --json.
    assert!(
        !pre.stdout.contains("learned"),
        "human prose `learned` must not appear under --json: {}",
        pre.stdout
    );
    // The JSON-only stdout has no ANSI escapes (also CLI-151).
    assert!(!has_ansi_escape(&pre.stdout), "json stdout: {}", pre.stdout);

    // --json AFTER the verb yields an equivalent object (CLI-150: position-free).
    let sb2 = melded();
    let post = sb2.mind(&["learn", "skill:review", "--json"]);
    assert!(
        post.success,
        "learn --json (suffix) failed: {}",
        post.stderr
    );
    assert_eq!(
        parse_json(&post.stdout),
        v,
        "flag position must not change the JSON: pre={} post={}",
        pre.stdout,
        post.stdout
    );
}

#[test]
fn json_forget_emits_removed_object_and_no_prose() {
    // spec: CLI-153
    let sb = melded();
    assert!(sb.mind(&["learn", "skill:review"]).success);

    let r = sb.mind(&["forget", "skill:review", "--json"]);
    assert!(r.success, "forget --json failed: {}", r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "forget", "{}", r.stdout);
    assert_eq!(v["target"], "skill:review", "{}", r.stdout);
    assert_eq!(v["outcome"], "removed", "{}", r.stdout);
    assert_eq!(
        v["removed"],
        serde_json::json!(["skill:review"]),
        "{}",
        r.stdout
    );
    // The non-json path prints "forgot <key>"; that prose must be absent.
    assert!(
        !r.stdout.contains("forgot"),
        "human prose `forgot` must not appear under --json: {}",
        r.stdout
    );
    assert!(!has_ansi_escape(&r.stdout), "json stdout: {}", r.stdout);
}

#[test]
fn json_meld_emits_result_object_and_no_prose() {
    // spec: CLI-153
    // `--register-only` registers the source (and installs nothing); under
    // --json it emits a single meld object with outcome "melded".
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    let r = sb.mind(&["--json", "meld", &spec, "--register-only"]);
    assert!(r.success, "meld --json failed: {} {}", r.stdout, r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "meld", "{}", r.stdout);
    assert_eq!(v["outcome"], "melded", "{}", r.stdout);
    assert!(
        v["target"].is_string() && !v["target"].as_str().unwrap().is_empty(),
        "meld target must name the source: {}",
        r.stdout
    );
    // The non-json default-meld path prints how to "learn" items later; under
    // --json that prose is suppressed.
    assert!(
        !r.stdout.contains("learn") && !r.stdout.contains("melded source"),
        "default-meld prose must not appear under --json: {}",
        r.stdout
    );
    assert!(!has_ansi_escape(&r.stdout), "json stdout: {}", r.stdout);
}

#[test]
fn json_remeld_already_melded_is_a_single_object() {
    // spec: CLI-153
    // Re-melding a fully-installed source under --json emits exactly one JSON
    // object (outcome "already-melded"), not the human item-status report. The
    // "already-melded" outcome is only reached when nothing remains to install,
    // so the source must be installed first (a default non-TTY meld installs
    // nothing, which would instead route through the install flow).
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--yes"]).success, "meld+install");
    let r = sb.mind(&["meld", &spec, "--json", "--register-only"]);
    assert!(r.success, "re-meld --json failed: {}", r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "meld", "{}", r.stdout);
    assert_eq!(v["outcome"], "already-melded", "{}", r.stdout);
    // The non-json re-meld prints "already melded" prose and "to install ...";
    // none of that may leak onto stdout under --json.
    assert!(
        !r.stdout.contains("already melded") && !r.stdout.contains("to install"),
        "re-meld prose must not appear under --json: {}",
        r.stdout
    );
}

#[test]
fn json_sync_emits_result_object_and_no_prose() {
    // spec: CLI-153
    let sb = melded();
    let r = sb.mind(&["sync", "--json"]);
    assert!(r.success, "sync --json failed: {}", r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "sync", "{}", r.stdout);
    assert_eq!(v["outcome"], "synced", "{}", r.stdout);
    assert!(v["count"].is_number(), "sync count: {}", r.stdout);
    // The non-json path prints "syncing <source> ..."; suppressed under --json.
    assert!(
        !r.stdout.contains("syncing") && !r.stdout.contains("up to date"),
        "sync prose must not appear under --json: {}",
        r.stdout
    );
    assert!(!has_ansi_escape(&r.stdout), "json stdout: {}", r.stdout);
}

#[test]
fn json_sync_no_op_on_empty_registry() {
    // spec: CLI-153
    // With no sources melded, sync changes nothing: the outcome is the explicit
    // "no-op" value, not a human "no sources melded" message.
    let sb = Sandbox::new();
    let r = sb.mind(&["sync", "--json"]);
    assert!(r.success, "sync --json on empty registry: {}", r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "sync", "{}", r.stdout);
    assert_eq!(v["outcome"], "no-op", "{}", r.stdout);
    assert_eq!(v["target"], "*", "{}", r.stdout);
    assert!(
        !r.stdout.contains("no sources"),
        "no-op prose must not appear under --json: {}",
        r.stdout
    );
}

#[test]
fn json_upgrade_up_to_date_is_an_object() {
    // spec: CLI-153
    let sb = melded();
    assert!(sb.mind(&["learn", "skill:review"]).success);
    let r = sb.mind(&["upgrade", "--json"]);
    assert!(r.success, "upgrade --json failed: {}", r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "upgrade", "{}", r.stdout);
    assert_eq!(v["outcome"], "up-to-date", "{}", r.stdout);
    assert!(
        !r.stdout.contains("up to date"),
        "upgrade prose must not appear under --json: {}",
        r.stdout
    );
}

#[test]
fn json_upgrade_applies_and_reports_upgraded() {
    // spec: CLI-153
    // A real delta upgraded under --json emits outcome "upgraded" plus the
    // installed keys, and no "upgraded skill:review" prose.
    let sb = melded();
    assert!(sb.mind(&["learn", "skill:review"]).success);
    sb.edit_source();
    assert!(sb.mind(&["sync"]).success);

    let r = sb.mind(&["upgrade", "--yes", "--json"]);
    assert!(r.success, "upgrade --yes --json failed: {}", r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "upgrade", "{}", r.stdout);
    assert_eq!(v["outcome"], "upgraded", "{}", r.stdout);
    assert_eq!(
        v["installed"],
        serde_json::json!(["skill:review"]),
        "{}",
        r.stdout
    );
    // The "✓ upgraded ..." prose line must be gone.
    assert!(
        !r.stdout.contains("upgraded skill"),
        "upgrade prose must not appear under --json: {}",
        r.stdout
    );
}

#[test]
fn json_unmeld_emits_result_object() {
    // spec: CLI-153
    // Unmeld with an installed item removes it and the source; under --json this
    // is a single object (outcome "removed"), with the item-removal prose absent.
    let sb = Sandbox::new();
    let spec = sb.source_spec();
    assert!(sb.mind(&["meld", &spec, "--yes"]).success, "meld+install");
    let name = "agents"; // the fixture source's directory name

    let r = sb.mind(&["unmeld", name, "--yes", "--json"]);
    assert!(r.success, "unmeld --json failed: {} {}", r.stdout, r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "unmeld", "{}", r.stdout);
    // `target` is the source's canonical identity (e.g. `local/<base>/agents`),
    // which ends with the source dir name the command was given.
    assert!(
        v["target"]
            .as_str()
            .is_some_and(|t| t.ends_with(&format!("/{name}")) || t == name),
        "unmeld target must name the source: {}",
        r.stdout
    );
    assert_eq!(v["outcome"], "removed", "{}", r.stdout);
    assert!(
        !r.stdout.contains("unmelded"),
        "unmeld prose must not appear under --json: {}",
        r.stdout
    );
}

#[test]
fn json_lobe_add_and_remove_emit_objects() {
    // spec: CLI-153
    let sb = Sandbox::new();
    let extra = sb.base.join("extra-lobe");
    let extra_s = extra.to_string_lossy().into_owned();

    let added = sb.mind(&["config", "lobes", "add", &extra_s, "--json"]);
    assert!(added.success, "lobe add --json failed: {}", added.stderr);
    let v = parse_json(&added.stdout);
    assert_eq!(v["action"], "lobe-add", "{}", added.stdout);
    assert_eq!(v["outcome"], "added", "{}", added.stdout);

    // Re-adding the same lobe is a no-op outcome, not a human message.
    let again = sb.mind(&["config", "lobes", "add", &extra_s, "--json"]);
    assert!(again.success, "{}", again.stderr);
    assert_eq!(
        parse_json(&again.stdout)["outcome"],
        "no-op",
        "{}",
        again.stdout
    );

    let removed = sb.mind(&["config", "lobes", "remove", &extra_s, "--json"]);
    assert!(
        removed.success,
        "lobe remove --json failed: {}",
        removed.stderr
    );
    let rv = parse_json(&removed.stdout);
    assert_eq!(rv["action"], "lobe-remove", "{}", removed.stdout);
    assert_eq!(rv["outcome"], "removed", "{}", removed.stdout);
}

#[test]
fn json_learn_dry_run_lists_nothing_installed_as_prose() {
    // spec: CLI-153
    // A --dry-run under --json reports outcome "dry-run" as an object, and does
    // not print the "would learn N item(s)" prose.
    let sb = melded();
    let r = sb.mind(&["learn", "skill:review", "--dry-run", "--json"]);
    assert!(r.success, "learn --dry-run --json failed: {}", r.stderr);
    let v = parse_json(&r.stdout);
    assert_eq!(v["action"], "learn", "{}", r.stdout);
    assert_eq!(v["outcome"], "dry-run", "{}", r.stdout);
    assert!(
        !r.stdout.contains("would learn"),
        "dry-run prose must not appear under --json: {}",
        r.stdout
    );
    // A dry-run installs nothing.
    assert!(
        !sb.mind(&["recall"]).stdout.contains("installed @"),
        "dry-run must not install anything"
    );
}

#[test]
fn json_target_is_the_ref_or_filter_given_else_a_star() {
    // spec: CLI-153
    let sb = melded();
    assert!(sb.mind(&["learn", "skill:review"]).success);
    let full = format!("local/{}/agents", sb.base_name());
    for (args, target, outcome) in [
        (&["sync"][..], "*", "synced"),
        (&["sync", "agents"], "agents", "synced"),
        (&["sync", "*agents", "--upgrade"], "*agents", "synced"),
        (&["upgrade"], "*", "up-to-date"),
        (&["upgrade", "skill:review"], "skill:review", "up-to-date"),
        (&["upgrade", "--source", "agents"], "agents", "up-to-date"),
        // CLI-262: a positional that names only a source is its filter.
        (&["upgrade", "agents"], "agents", "up-to-date"),
        (
            &["upgrade", "skill:review", "--source", "agents"],
            "skill:review",
            "up-to-date",
        ),
        (&["forget", "--dropped"], "*", "no-op"),
        (&["forget", "--dropped", "skill:*"], "skill:*", "no-op"),
        (&["prune"], "*", "no-op"),
        (&["prune", "agents"], "agents", "no-op"),
        (&["upgrade", "-n"], "*", "dry-run"),
        (&["upgrade", "review", "-n"], "review", "dry-run"),
        (&["upgrade", "agents", "-n"], "agents", "dry-run"),
        (&["forget", "review", "-n"], "review", "dry-run"),
        (&["forget", "--dropped", "-n"], "*", "dry-run"),
        (&["prune", "-n"], "*", "dry-run"),
        (&["prune", "agents", "-n"], "agents", "dry-run"),
        (&["unmeld", "agents", "-n"], full.as_str(), "dry-run"),
    ] {
        let r = sb.mind(&[args, &["--json"]].concat());
        assert!(r.success, "{args:?}: {} {}", r.stdout, r.stderr);
        let v = parse_json(&r.stdout);
        assert_eq!(v["schema"], 1, "{args:?}: {v}");
        assert_eq!(v["action"], args[0], "{args:?}: {v}");
        assert_eq!(v["target"], target, "{args:?}: {v}");
        assert_eq!(v["outcome"], outcome, "{args:?}: {v}");
    }
}

#[test]
fn json_error_emits_envelope_on_stdout_not_stderr() {
    // spec: CLI-181, CLI-182
    // Under --json an error emits {"schema":1,"error":{"kind":"...","message":"..."}}
    // to stdout; nothing is written to stderr by the main error handler.
    let sb = melded();
    let r = sb.mind(&["learn", "does-not-exist", "--json"]);
    assert!(!r.success, "unknown item must fail");
    // The envelope must be valid JSON on stdout.
    let v = parse_json(&r.stdout);
    assert_eq!(v["schema"], 1, "schema must be 1: {}", r.stdout);
    let err = &v["error"];
    assert_eq!(
        err["kind"], "item-not-found",
        "kind must be item-not-found: {}",
        r.stdout
    );
    assert!(
        err["message"]
            .as_str()
            .map(|s| s.contains("does-not-exist"))
            .unwrap_or(false),
        "message must contain the query: {}",
        r.stdout
    );
    // No error text on stderr from the main error handler.
    assert!(
        !r.stderr.contains("error:"),
        "main error handler must not write to stderr under --json: {}",
        r.stderr
    );
    // Exit code must be 1 (FAILURE), not 2.
    // (success == false + no clap usage error means exit 1.)
}

#[test]
fn json_error_envelope_schema_and_kind_fields() {
    // spec: CLI-181, CLI-182
    // A second distinct error class (SourceNotFound via `forget`) also produces
    // the envelope, confirming the schema/kind contract is not specific to learn.
    let sb = melded();
    // `forget` on a name that is not installed -> NotInstalled (not SourceNotFound,
    // since forget resolves from the manifest). Use `unmeld` on a nonexistent
    // source name to get SourceNotFound.
    let r = sb.mind(&["--json", "unmeld", "no-such-source"]);
    assert!(!r.success, "unmeld unknown source must fail");
    let v = parse_json(&r.stdout);
    assert_eq!(v["schema"], 1, "schema field must be 1: {}", r.stdout);
    let err = &v["error"];
    // The kind slug must be the stable source-not-found slug.
    assert_eq!(
        err["kind"], "source-not-found",
        "kind must be source-not-found: {}",
        r.stdout
    );
    // message must be non-empty and contain the queried name.
    let msg = err["message"].as_str().unwrap_or("");
    assert!(!msg.is_empty(), "message must be non-empty: {}", r.stdout);
    assert!(
        msg.contains("no-such-source"),
        "message must contain the source name: {}",
        r.stdout
    );
    // Nothing on stderr from the main error handler.
    assert!(
        !r.stderr.contains("error:"),
        "no stderr from main handler under --json: {}",
        r.stderr
    );
}

#[test]
fn clap_usage_error_is_not_json_enveloped() {
    // spec: CLI-183
    // A clap argument-parse failure (unknown flag) exits 2 with plain text on
    // stderr, not a JSON envelope on stdout. The --json envelope only applies to
    // post-parse MindError failures (exit 1).
    let sb = Sandbox::new();
    // An unknown flag causes clap to exit 2 before any command logic runs.
    let r = sb.mind(&["--no-such-flag"]);
    // Exit code 2 is reported by Command::status() as non-success.
    assert!(!r.success, "unknown flag must fail");
    // stdout must NOT contain a JSON envelope; clap writes to stderr.
    assert!(
        r.stdout.trim().is_empty(),
        "clap usage errors must not produce stdout output: {:?}",
        r.stdout
    );
    // stderr must carry clap's plain-text error message.
    assert!(
        !r.stderr.is_empty(),
        "clap must write the usage error to stderr: {:?}",
        r.stderr
    );
}
