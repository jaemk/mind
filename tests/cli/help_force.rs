//! `--force`'s `--help` text must name both of its effects: overwriting a
//! colliding target in snapshot mode, and overriding the managed backfill's
//! `ensure_unoccupied` guard (HARN-17). Regression test so the two doc
//! comments in src/cli.rs cannot silently drift back to naming only one.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;

use crate::COUNTER;

struct Sandbox {
    base: PathBuf,
    mind_home: PathBuf,
    claude_home: PathBuf,
}

/// The result of running the real `mind` binary once.
struct Run {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Sandbox {
    fn new() -> Sandbox {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("mind-help-force-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        Sandbox {
            mind_home: base.join("mind"),
            claude_home: base.join("claude"),
            base,
        }
    }

    fn help(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(args)
            .env("MIND_HOME", &self.mind_home)
            .env("CLAUDE_HOME", &self.claude_home)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .output()
            .expect("run mind");
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
    }

    /// Run `mind <args>` against this sandbox and capture the outcome.
    fn mind(&self, args: &[&str]) -> Run {
        let out = Command::new(env!("CARGO_BIN_EXE_mind"))
            .args(args)
            .env("MIND_HOME", &self.mind_home)
            .env("CLAUDE_HOME", &self.claude_home)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .output()
            .expect("run mind");
        Run {
            success: out.status.success(),
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

/// True when `text` carries a clap parse-error signature (an unrecognized
/// flag or subcommand), as opposed to an ordinary `MindError` surfaced after
/// successful parsing. Used to prove a renamed/aliased flag or subcommand was
/// actually accepted by the parser, not merely tolerated because the rest of
/// the command happened to fail first for an unrelated reason.
fn looks_like_a_clap_parse_error(text: &str) -> bool {
    text.contains("unexpected argument")
        || text.contains("unrecognized subcommand")
        || text.contains("error: unrecognized")
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn link_project_help_names_both_force_effects() {
    // spec: HARN-17 - --force overwrites a colliding snapshot target and also
    // overrides the backfill's ensure_unoccupied guard; --help must name both.
    let sb = Sandbox::new();
    let out = sb.help(&["link-project", "--help"]);
    assert!(
        out.contains("snapshot"),
        "link-project --help must still mention snapshot mode for --force: {out}"
    );
    assert!(
        out.contains("backfill"),
        "link-project --help must mention the backfill guard override for --force: {out}"
    );
}

#[test]
fn config_lobes_add_help_names_both_force_effects() {
    // spec: HARN-17 - same requirement for `config lobes add --force`.
    let sb = Sandbox::new();
    let out = sb.help(&["config", "lobes", "add", "--help"]);
    assert!(
        out.contains("snapshot"),
        "config lobes add --help must still mention snapshot mode for --force: {out}"
    );
    assert!(
        out.contains("backfill"),
        "config lobes add --help must mention the backfill guard override for --force: {out}"
    );
}

// ---- CLI-250: `--accept-hooks` --------------------------------------------

#[test]
fn hook_verbs_help_shows_accept_hooks() {
    // spec: CLI-250
    let sb = Sandbox::new();
    for verb in [
        &["meld", "--help"][..],
        &["learn", "--help"],
        &["forget", "--help"],
        &["unmeld", "--help"],
        &["upgrade", "--help"],
        &["sync", "--help"],
        &["curate", "--help"],
        &["hooks", "run", "--help"],
    ] {
        let out = sb.help(verb);
        assert!(
            out.contains("--accept-hooks"),
            "{verb:?} must show --accept-hooks: {out}"
        );
    }
}

#[test]
fn unmeld_accepts_accept_hooks() {
    // spec: CLI-250 - a run against a nonexistent source must fail with the
    // ordinary SourceNotFound error, never a clap parse error.
    let sb = Sandbox::new();
    for flag in ["--accept-hooks", "--accept-hooks=uninstall"] {
        let r = sb.mind(&["unmeld", "no-such-source", flag]);
        assert!(!r.success, "{}", r.stderr);
        assert!(
            !looks_like_a_clap_parse_error(&r.stderr),
            "{flag} must parse: {}",
            r.stderr
        );
        assert!(
            r.stderr.contains("no melded source matches"),
            "{flag} must fail with SourceNotFound, not a parse error: {}",
            r.stderr
        );
    }
}

#[test]
fn forget_accepts_accept_hooks() {
    // spec: CLI-250
    let sb = Sandbox::new();
    for flag in ["--accept-hooks", "--accept-hooks=uninstall"] {
        let r = sb.mind(&["forget", "skill:no-such-item", flag]);
        assert!(!r.success, "{}", r.stderr);
        assert!(
            !looks_like_a_clap_parse_error(&r.stderr),
            "{flag} must parse: {}",
            r.stderr
        );
        assert!(
            r.stderr
                .contains("'skill:no-such-item' is not installed; run `mind recall`"),
            "{flag} must fail with NotInstalled, not a parse error: {}",
            r.stderr
        );
    }
}

// ---- CLI-281: removed flags name their replacement -------------------------

#[test]
fn removed_flags_are_usage_errors_naming_the_replacement() {
    // spec: CLI-281 CLI-202 CLI-227 CLI-229 CLI-251
    let sb = Sandbox::new();
    let lifecycle = "--accept-hooks=install,update,uninstall";
    for (args, tip) in [
        (&["meld", "./x", "--as", "jk"][..], "--namespace <prefix>"),
        (&["review", "./x", "--as=jk"], "--namespace <prefix>"),
        (&["meld", "./x", "--link-only"], "--register-only"),
        (&["add", "./x", "--link-only"], "--register-only"),
        (&["unmeld", "x", "--unlink-only"], "--keep-items"),
        (
            &["meld", "./x", "--follow-branch", "b"],
            "--pin branch=<name>",
        ),
        (&["meld", "./x", "--pin-tag=v1"], "--pin tag=<name>"),
        (&["meld", "./x", "--pin-ref", "abc"], "--pin <commit>"),
        (
            &["evolve", "--check", "--version", "9.9.9"],
            "--to <version>",
        ),
        (&["unmeld", "x", "--dangerously-skip-hook-check"], lifecycle),
        (
            &["forget", "x", "--dangerously-skip-install-hook-check"],
            lifecycle,
        ),
        (
            &["hooks", "run", "x", "--dangerously-skip-build-hook-check"],
            "--accept-hooks=build",
        ),
    ] {
        let r = sb.mind(args);
        assert_eq!(r.code, Some(2), "{args:?}: {} {}", r.stdout, r.stderr);
        assert!(
            r.stderr.contains("unexpected argument")
                && r.stderr.contains(&format!("tip: use '{tip}' instead")),
            "{args:?} must name `{tip}`: {}",
            r.stderr
        );
        // clap's own guess (`--ascii` for `--as`) would contradict the tip.
        assert!(
            !r.stderr.contains("a similar argument"),
            "{args:?}: {}",
            r.stderr
        );
    }
}

#[test]
fn a_removed_flag_on_a_verb_without_the_replacement_gets_no_tip() {
    // spec: CLI-281 - `learn` never took `--as` and takes no `--namespace`.
    let sb = Sandbox::new();
    let r = sb.mind(&["learn", "x", "--as", "jk"]);
    assert_eq!(r.code, Some(2), "{}", r.stderr);
    assert!(!r.stderr.contains("--namespace"), "{}", r.stderr);
}

// ---- CLI-230: `unmeld` gains `remove`/`rm` visible aliases ----------------

#[test]
fn unmeld_remove_and_rm_aliases_route_to_unmeld() {
    // spec: CLI-230
    let sb = Sandbox::new();
    for verb in ["remove", "rm", "unmeld"] {
        let r = sb.mind(&[verb, "no-such-source"]);
        assert!(!r.success, "[{verb}] {}", r.stderr);
        assert!(
            !looks_like_a_clap_parse_error(&r.stderr),
            "[{verb}] must be a recognized subcommand: {}",
            r.stderr
        );
        assert!(
            r.stderr.contains("no melded source matches"),
            "[{verb}] must route to unmeld's SourceNotFound: {}",
            r.stderr
        );
    }
}

// ---- CLI-228: `hooks run --rerun` is a visible alias for `--force` -------

#[test]
fn hooks_run_rerun_is_an_alias_for_force() {
    // spec: CLI-228
    let sb = Sandbox::new();
    let force = sb.mind(&["hooks", "run", "no-such-target", "--force"]);
    let rerun = sb.mind(&["hooks", "run", "no-such-target", "--rerun"]);
    assert!(
        !looks_like_a_clap_parse_error(&force.stderr),
        "--force must parse: {}",
        force.stderr
    );
    assert!(
        !looks_like_a_clap_parse_error(&rerun.stderr),
        "--rerun must parse: {}",
        rerun.stderr
    );
    assert_eq!(
        force.success, rerun.success,
        "--force and --rerun must behave identically: force={:?} rerun={:?}",
        force.stderr, rerun.stderr
    );
    assert_eq!(
        force.stderr, rerun.stderr,
        "--force and --rerun must produce byte-identical output (same field)"
    );
}

#[test]
fn hooks_run_help_mentions_rerun_alias() {
    // spec: CLI-228
    let sb = Sandbox::new();
    let out = sb.help(&["hooks", "run", "--help"]);
    assert!(
        out.contains("--rerun"),
        "hooks run --help must mention the --rerun alias: {out}"
    );
}

// ---- CLI-229: `evolve`'s pin-a-version flag is `--to`, not `--version` ---

#[test]
fn evolve_help_shows_to_flag() {
    // spec: CLI-229
    let sb = Sandbox::new();
    let out = sb.help(&["evolve", "--help"]);
    assert!(
        out.contains("--to"),
        "evolve --help must show the --to flag: {out}"
    );
}

#[test]
fn evolve_check_accepts_to() {
    // spec: CLI-229 - an explicit target bypasses the GitHub API, so this
    // makes no network call.
    let sb = Sandbox::new();
    let to_flag = sb.mind(&["evolve", "--check", "--to", "9.9.9"]);
    assert!(
        to_flag.success,
        "evolve --check --to 9.9.9 should succeed: {} {}",
        to_flag.stdout, to_flag.stderr
    );
    assert!(
        to_flag.stdout.contains("9.9.9") && to_flag.stdout.contains("available"),
        "expected the pinned version to be reported as available: {}",
        to_flag.stdout
    );
}

// ---- M10 / M-test7: no bare spec IDs or Rust enum names leak into --help --
//
// This used to hardcode three commands (`meld`, `config lobes add`, `recall`)
// and three literal IDs (`CLI-209`, `CLI-206`, `DEP-61`), so it passed both
// before and after a batch that dropped `(CLI-50)`/`(CLI-169)` from `sync`'s
// doc comments -- nothing was actually gating that drift. Instead, walk the
// real subcommand tree (discovered from each level's own `--help` output, not
// a hardcoded list) and scan every page's full text for anything shaped like
// a bare spec ID (`[A-Z]{2,4}-\d+`, e.g. `CLI-209`), plus the one known enum
// leak. A future verb or nesting level is covered automatically because the
// tree is walked structurally, not enumerated by name.

/// Whether `token` (already isolated on non-alnum/non-hyphen boundaries) has
/// the shape of a bare spec ID: 2-4 uppercase ASCII letters, one hyphen, then
/// one or more ASCII digits, and nothing else (anchored, not a substring
/// match) -- e.g. `CLI-209`, `HARN-20`, `DEP-61`.
fn looks_like_a_spec_id(token: &str) -> bool {
    let Some(dash) = token.find('-') else {
        return false;
    };
    // Exactly one hyphen: reject anything with a second one so a compound
    // token (there are none among current false positives, but this keeps
    // the shape strict) does not slip through.
    if token[dash + 1..].contains('-') {
        return false;
    }
    let (letters, rest) = token.split_at(dash);
    let digits = &rest[1..];
    (2..=4).contains(&letters.len())
        && !letters.is_empty()
        && letters.chars().all(|c| c.is_ascii_uppercase())
        && !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
}

/// Known legitimate strings that match [`looks_like_a_spec_id`]'s shape by
/// coincidence (e.g. a standards name). None appear in `--help` text today
/// (verified by walking the full command tree while writing this test), but
/// if one is ever added deliberately, name it here explicitly rather than
/// loosening `looks_like_a_spec_id`'s letter/digit rule to make room for it.
const KNOWN_NON_SPEC_ID_TOKENS: &[&str] = &[];

/// Every maximal run of ASCII alphanumerics/hyphens in `text` that looks like
/// a bare spec ID and is not an explicitly known false positive.
fn leaked_spec_id_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            current.push(c);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
        .into_iter()
        .filter(|t| looks_like_a_spec_id(t) && !KNOWN_NON_SPEC_ID_TOKENS.contains(&t.as_str()))
        .collect()
}

/// The direct child subcommand names listed under a `Commands:` heading in a
/// `--help` page (e.g. `mind config --help` lists `show`, `lobes`, `help`).
/// `help` itself is excluded -- it is clap's built-in help-of-subcommand
/// pseudo-command, not part of the surface under test.
fn direct_subcommand_names(help_text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_commands = false;
    for line in help_text.lines() {
        if line.trim_end() == "Commands:" {
            in_commands = true;
            continue;
        }
        if !in_commands {
            continue;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some(name) = line.split_whitespace().next()
            && name != "help"
        {
            names.push(name.to_string());
        }
    }
    names
}

/// Walk the whole `mind` subcommand tree, starting at the root, following
/// every nested `Commands:` listing (e.g. `config` -> `lobes` -> `add`).
/// Returns each command path (e.g. `["config", "lobes", "add"]`, empty for
/// the root) paired with its full `--help` text.
fn collect_all_help_pages(sb: &Sandbox) -> Vec<(Vec<String>, String)> {
    let mut pages = Vec::new();
    let mut queue: Vec<Vec<String>> = vec![Vec::new()];
    while let Some(path) = queue.pop() {
        let mut args: Vec<&str> = path.iter().map(String::as_str).collect();
        args.push("--help");
        let text = sb.help(&args);
        for name in direct_subcommand_names(&text) {
            let mut child = path.clone();
            child.push(name);
            queue.push(child);
        }
        pages.push((path, text));
    }
    pages
}

#[test]
fn help_text_does_not_leak_spec_ids_or_enum_names() {
    // spec: CLI-206 CLI-209
    let sb = Sandbox::new();
    let pages = collect_all_help_pages(&sb);
    // Sanity: the walk must actually have discovered the real tree (top-level
    // verbs plus nested `config lobes ...` / `hooks ...`), not just the root,
    // or this test would vacuously pass by scanning nothing.
    assert!(
        pages.len() > 20,
        "expected to discover the full command tree (>20 pages), found {}: {:?}",
        pages.len(),
        pages.iter().map(|(p, _)| p.join(" ")).collect::<Vec<_>>()
    );
    for (path, text) in &pages {
        let label = if path.is_empty() {
            "mind".to_string()
        } else {
            format!("mind {}", path.join(" "))
        };
        let leaked = leaked_spec_id_tokens(text);
        assert!(
            leaked.is_empty(),
            "[{label}] --help text must not leak a bare spec ID, found {leaked:?}: {text}"
        );
        assert!(
            !text.contains("LobeTargetRequired"),
            "[{label}] --help text must not leak a Rust enum name: {text}"
        );
    }
}

#[test]
fn looks_like_a_spec_id_matches_real_ids_and_rejects_lookalikes() {
    // spec: CLI-206 CLI-209 -- unit-level guard on the matcher itself: proves
    // the recursive scan above would actually catch a real ID (it fails on
    // unfixed code that reintroduces one) and does not false-positive on
    // ordinary hyphenated tokens that show up in --help prose.
    for real in ["CLI-209", "CLI-206", "DEP-61", "HARN-20", "TUI-1", "NS-40"] {
        assert!(looks_like_a_spec_id(real), "{real} should match");
    }
    for not_id in [
        "self-update",
        "dry-run",
        "owner-repo",
        "9-9",
        "TOOLONGPREFIX-1",
        "A-1",
        "CLI-",
        "CLI",
        "CLI-20-30",
    ] {
        assert!(!looks_like_a_spec_id(not_id), "{not_id} should not match");
    }
}

// ---- M4: meld's --force doc mentions the hook-rerun behavior -------------

#[test]
fn meld_force_help_mentions_hook_rerun() {
    // spec: HOOK-60
    let sb = Sandbox::new();
    let out = sb.help(&["meld", "--help"]);
    assert!(
        out.contains("install hook"),
        "meld --help's --force doc must mention re-running install hooks: {out}"
    );
}

// ---- Item 11: EXAMPLES block on meld/learn/forget ------------------------

#[test]
fn meld_learn_forget_help_include_examples_block() {
    let sb = Sandbox::new();
    for verb in ["meld", "learn", "forget"] {
        let out = sb.help(&[verb, "--help"]);
        assert!(
            out.contains("EXAMPLES"),
            "[{verb}] --help must include an EXAMPLES block: {out}"
        );
    }
}

#[test]
fn forget_help_examples_show_source_qualified_refs() {
    // spec: CLI-40 CLI-41
    let sb = Sandbox::new();
    let out = sb.help(&["forget", "--help"]);
    for example in [
        "mind forget 'local/projects/agents#review'",
        "mind forget 'local/projects/agents#*' --yes",
        "mind forget 'local/projects/agents#skill:*'",
        "mind forget 'owner/repo#*' --yes",
        "mind recall --sources",
    ] {
        assert!(
            out.contains(example),
            "forget --help must show `{example}`: {out}"
        );
    }
}

// ---- M16: `sync`'s about-line and `[source]` selector doc drift -----------

#[test]
fn sync_about_line_mentions_the_source_selector() {
    // spec: CLI-172 CLI-231 -- M16(a): the about-line shown both in `mind
    // --help` and as `mind sync --help`'s header must not contradict the
    // `[source]` selector declared directly beneath it. A user scanning
    // `mind --help` for "sync one source" must find a hint here.
    let sb = Sandbox::new();
    let top = sb.help(&["--help"]);
    let sync_line = top
        .lines()
        .find(|l| l.trim_start().starts_with("sync "))
        .unwrap_or_else(|| panic!("mind --help must list sync: {top}"));
    assert!(
        sync_line.contains("source") || sync_line.contains("[source]"),
        "sync's about-line in `mind --help` must mention the selector it takes: {sync_line}"
    );

    let sync_help = sb.help(&["sync", "--help"]);
    let about = sync_help
        .lines()
        .next()
        .expect("sync --help must have a first line");
    assert!(
        about.contains("source"),
        "`mind sync --help`'s header must not contradict the [source] selector \
         declared beneath it: {about}"
    );
}

#[test]
fn sync_source_selector_help_does_not_claim_ambiguity_is_rejected() {
    // spec: CLI-231 -- M16(b): unlike `unmeld`/`upgrade`, `sync` has no
    // `AmbiguousSource` check -- it syncs EVERY source a selector matches
    // (`source_matches_glob`, applied with no uniqueness requirement). The
    // selector's help text must not borrow unmeld's "unambiguous trailing
    // suffix" wording, which describes a hard-error semantics `sync` does not
    // have.
    let sb = Sandbox::new();
    let out = sb.help(&["sync", "--help"]);
    assert!(
        !out.contains("unambiguous"),
        "sync --help must not claim its selector requires an unambiguous match \
         (sync has no AmbiguousSource check, unlike unmeld/upgrade): {out}"
    );
    assert!(
        out.contains("trailing suffix"),
        "sync --help should still describe the trailing-suffix selector form: {out}"
    );
}

#[test]
fn sync_source_selector_help_notes_the_skipped_whole_set_steps() {
    // spec: CLI-231 -- M16(c): CLI-231 states that a `[source]` selector
    // skips the whole-set-only operations (managed-policy auto-meld
    // provisioning, the nested-source re-walk). Nothing user-visible said so
    // before this fix; an admin scoping `mind sync corp-skills` in a runbook
    // must be told provisioning is skipped, not left to discover it silently.
    let sb = Sandbox::new();
    let out = sb.help(&["sync", "--help"]);
    assert!(
        out.contains("skip") && out.contains("provisioning"),
        "sync --help's [source] selector doc must note that a selector skips \
         managed-policy auto-meld provisioning: {out}"
    );
}

#[test]
fn sync_upgrade_help_notes_the_pass_is_scoped_to_the_selector() {
    // spec: CLI-169 -- H2: `--upgrade`'s help must describe the pass as
    // scoped to the source(s) the `[source]` selector matched, matching the
    // fixed (scoped) behavior rather than the old unscoped one.
    let sb = Sandbox::new();
    let out = sb.help(&["sync", "--help"]);
    let upgrade_block = out
        .split("--upgrade")
        .nth(1)
        .expect("sync --help must document --upgrade");
    assert!(
        upgrade_block.contains("scoped"),
        "sync --help's --upgrade doc must say the pass is scoped to the \
         selected source(s): {out}"
    );
    assert!(
        out.contains("prefer"),
        "sync --help's --upgrade doc must keep the existing deprecation note \
         (CLI-169): {out}"
    );
}

#[test]
fn upgrade_help_documents_source_filter() {
    // spec: CLI-244 -- `upgrade --help` documents `--source` as a sync and
    // upgrade scope, and `sync --upgrade`'s deprecation points at it.
    let sb = Sandbox::new();
    let out = sb.help(&["upgrade", "--help"]);
    let block = out
        .split("--source")
        .nth(1)
        .expect("upgrade --help must document --source");
    assert!(
        block.contains("sync and upgrade") && block.contains("filter"),
        "upgrade --help's --source doc must describe the scoped sync: {out}"
    );
    let sync = sb.help(&["sync", "--help"]);
    assert!(
        sync.contains("upgrade --source"),
        "sync --help's --upgrade deprecation must point at `upgrade --source`: {sync}"
    );
}

// ---- L20: `evolve --check`'s help must cover the prerelease rule ----------

#[test]
fn evolve_help_mentions_prerelease_offered_its_matching_release() {
    // spec: CLI-140 -- after CLI-140, a prerelease/dev build is offered its
    // own base release even though the numeric version matches (e.g. `mind
    // 0.23.1-dev -> 0.23.1 available`), which otherwise reads like a bug.
    // `evolve --help` must say so.
    let sb = Sandbox::new();
    let out = sb.help(&["evolve", "--help"]);
    assert!(
        out.to_lowercase().contains("prerelease"),
        "evolve --help must mention that a prerelease/dev build is offered \
         its matching release: {out}"
    );
}

// ---- H2: `upgrade`'s `owner/repo#` source qualifier is a filter, not a ref,
// and `evolve --to`'s prerelease form is now documented -------------------

#[test]
fn upgrade_help_does_not_claim_the_qualifier_resolves_to_one_source() {
    // spec: CLI-63 -- `upgrade`'s embedded `owner/repo#` source qualifier is
    // matched by `resolve::source_matches` (a per-item trailing-suffix test,
    // same as `sync`'s filter) with no uniqueness check; it is NOT a ref like
    // `unmeld`'s source name. The old help text claimed the opposite -- that
    // it "must resolve to exactly one source (erroring rather than matching
    // several)" -- which is false (a suffix shared by several sources matches
    // and upgrades all of them, re-running each one's install hook) and must
    // not reappear.
    let sb = Sandbox::new();
    let out = sb.help(&["upgrade", "--help"]);
    assert!(
        !out.contains("must resolve to exactly one source"),
        "upgrade --help must not claim the owner/repo# qualifier resolves to \
         exactly one source (it has no ambiguity check): {out}"
    );
    assert!(
        out.contains("filter"),
        "upgrade --help must describe the owner/repo# qualifier as a filter: {out}"
    );
}

#[test]
fn evolve_help_mentions_the_to_flag_can_pin_a_prerelease() {
    // spec: CLI-229 -- `--to` is the only way to reach a prerelease, since
    // the latest-release lookup (`releases/latest`) never surfaces one;
    // `evolve --help` must say so, and note the accepted leading-`v` form.
    let sb = Sandbox::new();
    let out = sb.help(&["evolve", "--help"]);
    assert!(
        out.to_lowercase().contains("prerelease"),
        "evolve --help must mention the --to flag's prerelease form: {out}"
    );
    assert!(
        out.contains("leading `v`") || out.contains("leading v"),
        "evolve --help should note that a single leading v is accepted/stripped: {out}"
    );
}

// ---- M14: `hooks run <target>` is a filter, not a ref ---------------------

#[test]
fn hooks_run_help_calls_target_a_filter_not_a_ref() {
    // spec: CLI-194 -- `hooks run <target>`'s source form is matched via
    // `source_matches_glob` with no uniqueness check (a filter), and an item
    // ref may itself match several items too, running the hook for each. The
    // old help text called this "A ref that matches several sources or items
    // runs each in turn" -- the exact inversion of the ref/filter vocabulary,
    // on the highest-consequence filter on the surface (it runs arbitrary
    // shell for every match).
    let sb = Sandbox::new();
    let out = sb.help(&["hooks", "run", "--help"]);
    assert!(
        !out.contains("A ref that matches several"),
        "hooks run --help must not call its multi-match target a ref: {out}"
    );
    assert!(
        out.to_lowercase().contains("filter"),
        "hooks run --help must call its source target a filter: {out}"
    );
}

// ---- H2: `sync --upgrade`'s disclosure is not suppressed by --yes --------

#[test]
fn sync_upgrade_help_notes_disclosure_not_suppressed_by_yes() {
    // spec: CLI-233 -- the multi-source disclosure printed before the
    // `--upgrade` pass's install-hook re-run is NOT suppressed by `--yes`
    // (only the `[Y/n]` confirmation itself is). The old help text said
    // nothing about `--yes` here, reading as if `--yes` silenced this too.
    let sb = Sandbox::new();
    let out = sb.help(&["sync", "--help"]);
    let upgrade_block = out
        .split("--upgrade")
        .nth(1)
        .expect("sync --help must document --upgrade");
    assert!(
        upgrade_block.contains("--yes"),
        "sync --help's --upgrade doc must carry the --yes caveat: {out}"
    );
}
