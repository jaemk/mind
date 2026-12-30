#![cfg(test)]

use super::*;
use clap::Parser;

/// Parse a CLI line the way the binary would, then classify its lock mode.
fn mode_of(args: &[&str]) -> LockMode {
    let cli = Cli::try_parse_from(args).expect("args should parse");
    lock_mode(&cli.command, cli.json, cli.ascii)
}

#[test]
fn mutating_commands_take_the_exclusive_lock() {
    // Every mutating verb must hold the exclusive lock so its
    // read-modify-write cycle is never interleaved with another process.
    // spec: STO-41
    assert_eq!(
        mode_of(&["mind", "meld", "owner/repo"]),
        LockMode::Exclusive
    );
    assert_eq!(mode_of(&["mind", "unmeld", "src"]), LockMode::Exclusive);
    assert_eq!(mode_of(&["mind", "learn", "review"]), LockMode::Exclusive);
    assert_eq!(mode_of(&["mind", "forget", "review"]), LockMode::Exclusive);
    assert_eq!(mode_of(&["mind", "prune"]), LockMode::Exclusive);
    assert_eq!(mode_of(&["mind", "sync"]), LockMode::Exclusive);
    assert_eq!(mode_of(&["mind", "sync", "--upgrade"]), LockMode::Exclusive);
    assert_eq!(mode_of(&["mind", "upgrade"]), LockMode::Exclusive);
    assert_eq!(mode_of(&["mind", "upgrade", "--yes"]), LockMode::Exclusive);
    // introspect --fix is mutating (it recreates links) and MUST be exclusive,
    // not shared. This is the easy-to-get-wrong case.
    assert_eq!(
        mode_of(&["mind", "introspect", "--fix"]),
        LockMode::Exclusive,
        "introspect --fix repairs state and must take the exclusive lock"
    );
    assert_eq!(
        mode_of(&["mind", "config", "lobes", "add", "/some/home"]),
        LockMode::Exclusive
    );
    assert_eq!(
        mode_of(&["mind", "config", "lobes", "remove", "/some/home"]),
        LockMode::Exclusive,
        "config lobes remove mutates config and must take the exclusive lock"
    );
    // detect may add lobes and mutates config when --yes / global -y is set.
    assert_eq!(
        mode_of(&["mind", "config", "lobes", "detect"]),
        LockMode::Exclusive,
        "config lobes detect must take the exclusive lock"
    );
    // Global -y and --yes are both accepted for detect (CLI-150).
    assert_eq!(
        mode_of(&["mind", "-y", "config", "lobes", "detect"]),
        LockMode::Exclusive,
        "mind -y config lobes detect must parse and take the exclusive lock"
    );
    assert_eq!(
        mode_of(&["mind", "--yes", "config", "lobes", "detect"]),
        LockMode::Exclusive,
        "mind --yes config lobes detect must parse and take the exclusive lock"
    );
    // absorb mutates the manifest, the lobe, and optionally the config.
    assert_eq!(
        mode_of(&["mind", "absorb", "skill:review"]),
        LockMode::Exclusive,
        "absorb mutates state and must take the exclusive lock"
    );
    assert_eq!(
        mode_of(&["mind", "absorb", "skill:review", "--to", "/tmp/dest"]),
        LockMode::Exclusive
    );
    assert_eq!(
        mode_of(&["mind", "absorb", "--force", "agent:dev"]),
        LockMode::Exclusive
    );
}

#[test]
fn read_only_commands_take_the_shared_lock() {
    // Read-only verbs take the shared lock so concurrent readers proceed but
    // never observe a writer mid-update.
    // spec: STO-41
    assert_eq!(mode_of(&["mind", "recall"]), LockMode::Shared);
    assert_eq!(mode_of(&["mind", "recall", "--sources"]), LockMode::Shared);
    // dump is read-only: registry + manifest + catalog only.
    // spec: DUMP-1
    assert_eq!(mode_of(&["mind", "dump"]), LockMode::Shared);
    assert_eq!(
        mode_of(&["mind", "dump", "--whole-sources"]),
        LockMode::Shared
    );
    assert_eq!(mode_of(&["mind", "probe"]), LockMode::Shared);
    assert_eq!(mode_of(&["mind", "probe", "rev"]), LockMode::Shared);
    // review is read-only: it installs nothing and changes no disk state.
    assert_eq!(mode_of(&["mind", "review", "/some/path"]), LockMode::Shared);
    assert_eq!(
        mode_of(&["mind", "review", "/some/path", "--namespace", "jk"]),
        LockMode::Shared
    );
    // review --policy is also read-only (POL-50).
    assert_eq!(
        mode_of(&["mind", "review", "--policy", "/etc/mind/policy.toml"]),
        LockMode::Shared
    );
    // introspect WITHOUT --fix is a read-only diagnosis -> shared.
    assert_eq!(mode_of(&["mind", "introspect"]), LockMode::Shared);
    assert_eq!(mode_of(&["mind", "config", "show"]), LockMode::Shared);
    assert_eq!(
        mode_of(&["mind", "config", "lobes", "list"]),
        LockMode::Shared
    );
    // A dry run changes nothing, whichever verb it is.
    for verb in ["learn", "forget", "unmeld", "upgrade", "prune"] {
        assert_eq!(
            mode_of(&["mind", verb, "agents", "--dry-run"]),
            LockMode::Shared,
            "{verb}"
        );
    }
}

/// Under `--json`, stdout is reserved for the one result document (CLI-217)
/// for every verb that answers with one, and NOT for the verbs whose stdout
/// carries something else. Classified at the parse layer so both halves are
/// visible in one place: an end-to-end test can only ever cover the verbs
/// someone thought to list, and the reservation's failure mode for an
/// excluded verb is silent (its output goes to stderr and stdout is empty).
/// CLI-218's closed exclusion list is exactly the second group below;
/// `review` and `hooks list` moved OUT of it (they answer `--json` with a
/// document now, CLI-219/CLI-220) and `config show` moved out too (it
/// always had a JSON branch; CLI-217's prior classification of it was
/// simply wrong, see `config_show_json_emits_one_document` in tests/cli/output.rs).
// spec: CLI-217 CLI-218
#[test]
fn json_reservation_covers_result_verbs_and_spares_payload_verbs() {
    fn reserves(args: &[&str]) -> bool {
        let cli = Cli::try_parse_from(args).expect("args should parse");
        json_reserves_stdout(&cli.command)
    }

    // Answers `--json` with a CLI-153 result object (or, for `hooks run`,
    // with the CLI-181 error envelope and nothing else).
    for args in [
        &["mind", "meld", "owner/repo"][..],
        &["mind", "unmeld", "src"],
        &["mind", "learn", "review"],
        &["mind", "forget", "review"],
        &["mind", "prune"],
        &["mind", "sync"],
        &["mind", "sync", "--upgrade"],
        &["mind", "upgrade"],
        &["mind", "absorb", "skill:review"],
        &["mind", "recall"],
        &["mind", "probe"],
        &["mind", "introspect"],
        &["mind", "config", "lobes", "add", "/some/home"],
        &["mind", "config", "lobes", "list"],
        &["mind", "config", "show"],
        &["mind", "link-project"],
        &["mind", "hooks", "run", "agents"],
        &["mind", "hooks", "list", "agents"],
        &["mind", "hooks", "history"],
        &["mind", "review", "/some/path"],
        &["mind", "review", "--policy", "/etc/mind/policy.toml"],
    ] {
        assert!(
            reserves(args),
            "{args:?} answers --json with a document, so stdout must be reserved"
        );
    }

    // stdout is a non-JSON product, or (init-source) the verb has no
    // `--json` output at all. Reserving would redirect what they print
    // into stderr. This is CLI-218's closed exclusion list.
    for args in [
        &["mind", "dump"][..],
        &["mind", "completions", "bash"],
        &["mind", "man"],
        &["mind", "evolve", "--check"],
        &["mind", "init-source"],
    ] {
        assert!(
            !reserves(args),
            "{args:?} writes something other than a JSON document to stdout"
        );
    }
}

/// One representative argv per INVOCABLE command, i.e. per leaf of clap's
/// command tree (`config lobes add`, not just `config`). Keyed by the
/// subcommand path so the CLI-218 gate below can cross-check the table
/// against clap's own tree in BOTH directions.
///
/// `json_reserves_stdout` matches on nested variants
/// (`Command::Hooks { action: HooksCmd::List }` was an exclusion until
/// CLI-220), so the classification has to be made at leaf granularity or a
/// new `config`/`hooks` child could opt out unnoticed.
const VERB_SAMPLES: &[(&[&str], &[&str])] = &[
    (&["meld"], &["mind", "meld", "owner/repo"]),
    (&["unmeld"], &["mind", "unmeld", "src"]),
    (&["learn"], &["mind", "learn", "review"]),
    (&["forget"], &["mind", "forget", "review"]),
    (&["prune"], &["mind", "prune"]),
    (&["sync"], &["mind", "sync"]),
    (&["upgrade"], &["mind", "upgrade"]),
    (&["recall"], &["mind", "recall"]),
    (&["probe"], &["mind", "probe"]),
    (&["introspect"], &["mind", "introspect"]),
    (&["absorb"], &["mind", "absorb", "skill:review"]),
    (&["link-project"], &["mind", "link-project"]),
    (&["review"], &["mind", "review", "/some/path"]),
    (
        &["review"],
        &["mind", "review", "--policy", "/etc/mind/policy.toml"],
    ),
    (&["config", "show"], &["mind", "config", "show"]),
    (
        &["config", "lobes", "add"],
        &["mind", "config", "lobes", "add", "/some/home"],
    ),
    (
        &["config", "lobes", "list"],
        &["mind", "config", "lobes", "list"],
    ),
    (
        &["config", "lobes", "detect"],
        &["mind", "config", "lobes", "detect"],
    ),
    (
        &["config", "lobes", "remove"],
        &["mind", "config", "lobes", "remove", "/some/home"],
    ),
    (
        &["config", "auto-update"],
        &["mind", "config", "auto-update", "on"],
    ),
    (&["auto-update", "run"], &["mind", "auto-update", "run"]),
    (&["curate"], &["mind", "curate", "--check"]),
    (&["hooks", "run"], &["mind", "hooks", "run", "agents"]),
    (&["hooks", "list"], &["mind", "hooks", "list", "agents"]),
    (&["hooks", "history"], &["mind", "hooks", "history"]),
    // The CLI-218 exclusions.
    (&["dump"], &["mind", "dump"]),
    (&["completions"], &["mind", "completions", "bash"]),
    (&["man"], &["mind", "man"]),
    (&["evolve"], &["mind", "evolve", "--check"]),
    (&["init-source"], &["mind", "init-source"]),
];

/// CLI-218's exclusion list, spelled by subcommand path. Everything else
/// answers `--json` with exactly one document.
const CLI_218_EXCLUSIONS: &[&[&str]] = &[
    &["dump"],
    &["completions"],
    &["man"],
    &["evolve"],
    &["init-source"],
];

/// Every invocable command path in clap's tree: the leaves, so
/// `config lobes add` rather than `config`. clap's synthesized `help`
/// subcommands are not mind verbs and are skipped.
fn clap_command_paths(cmd: &clap::Command, prefix: &[String]) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for sub in cmd.get_subcommands() {
        let name = sub.get_name();
        if name == "help" {
            continue;
        }
        let mut path = prefix.to_vec();
        path.push(name.to_string());
        let children = clap_command_paths(sub, &path);
        if children.is_empty() {
            out.push(path);
        } else {
            out.extend(children);
        }
    }
    out
}

/// The CLI-218 boundary as a GATE rather than a restatement: enumerate the
/// commands from clap itself (`Cli::command()`), not from a list someone
/// maintains by hand, and require every one of them to be classified. A
/// verb (or a new `config`/`hooks` child) added tomorrow has no
/// `VERB_SAMPLES` row, so this test goes red and its author has to decide,
/// explicitly, whether it answers `--json` with a document or joins the
/// closed exclusion list. That is exactly what the CLI-218 statement buys,
/// and what the end-to-end
/// `cli_218_every_driven_verb_is_json_or_a_named_exclusion` (a fixed list
/// of invocations, which a new verb simply would not appear in) cannot do.
// spec: CLI-217 CLI-218
#[test]
fn cli_218_boundary_is_closed_over_every_clap_subcommand() {
    let cmd = Cli::command();
    let paths = clap_command_paths(&cmd, &[]);
    assert!(
        paths.len() > 10,
        "the walk must actually find the command tree, got {paths:?}"
    );
    let has_sample = |path: &[String]| {
        VERB_SAMPLES
            .iter()
            .any(|(p, _)| p.len() == path.len() && p.iter().zip(path).all(|(a, b)| a == b))
    };

    // 1. Every command clap knows about is classified here.
    for path in &paths {
        assert!(
            has_sample(path),
            "`mind {}` has no CLI-218 classification: add a VERB_SAMPLES row \
                 and either give it a `--json` document or add it to \
                 CLI_218_EXCLUSIONS (and to spec/cli.md's CLI-218 list)",
            path.join(" ")
        );
    }
    // 2. ...and nothing here names a command clap dropped.
    for (path, _) in VERB_SAMPLES {
        assert!(
            paths
                .iter()
                .any(|p| p.len() == path.len() && p.iter().zip(*path).all(|(a, b)| a == b)),
            "VERB_SAMPLES names `mind {}`, which is not a clap command any more",
            path.join(" ")
        );
    }
    // 3. Every exclusion is a real command (a typo would silently widen the
    //    "answers with a document" side otherwise).
    for path in CLI_218_EXCLUSIONS {
        assert!(
            paths
                .iter()
                .any(|p| p.len() == path.len() && p.iter().zip(*path).all(|(a, b)| a == b)),
            "CLI_218_EXCLUSIONS names `mind {}`, which is not a clap command",
            path.join(" ")
        );
    }
    // 4. The reservation agrees with the classification, command by command.
    for (path, args) in VERB_SAMPLES {
        let cli = Cli::try_parse_from(*args).expect("sample args should parse");
        let reserves = json_reserves_stdout(&cli.command);
        let excluded = CLI_218_EXCLUSIONS.contains(path);
        assert_eq!(
            reserves,
            !excluded,
            "`mind {}`: json_reserves_stdout said {reserves}, but CLI-218 \
                 classifies it as {}",
            path.join(" "),
            if excluded {
                "an exclusion"
            } else {
                "answering with a document"
            }
        );
    }
}

/// The verb table at the top of docs/src/commands.md names every visible
/// top-level verb clap knows, so a new verb cannot ship without a row.
#[test]
fn the_commands_doc_lists_every_visible_verb() {
    let doc = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/src/commands.md"),
    )
    .expect("read docs/src/commands.md");
    let table: Vec<&str> = doc
        .lines()
        .skip_while(|l| !l.starts_with("| verb |"))
        .take_while(|l| l.starts_with('|'))
        .collect();
    assert!(table.len() > 10, "found the verb table: {table:?}");
    let cmd = Cli::command();
    for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
        let name = format!("`{}`", sub.get_name());
        assert!(
            table.iter().any(|row| row.contains(&name)),
            "docs/src/commands.md's verb table has no row for {name}"
        );
    }
}

/// Every markdown page a reader copies commands from: the book and the README.
fn doc_pages() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("README.md")];
    let entries = std::fs::read_dir(root.join("docs/src")).expect("read docs/src");
    files.extend(entries.map(|e| e.unwrap().path()));
    files.retain(|f| f.extension().is_some_and(|e| e == "md"));
    files.sort();
    assert!(files.len() > 10, "found the docs: {files:?}");
    let name = |f: &std::path::Path| f.strip_prefix(root).unwrap().display().to_string();
    let read = |f: &std::path::Path| std::fs::read_to_string(f).unwrap();
    files.iter().map(|f| (name(f), read(f))).collect()
}

/// The fenced code blocks of a page, each with its language and its line.
fn code_blocks(text: &str) -> Vec<(String, usize, String)> {
    use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
    let mut blocks: Vec<(String, usize, String)> = Vec::new();
    let mut open = false;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang))) => {
                let line = text[..range.start].lines().count() + 1;
                blocks.push((lang.to_string(), line, String::new()));
                open = true;
            }
            Event::End(TagEnd::CodeBlock) => open = false,
            Event::Text(t) if open => blocks.last_mut().unwrap().2.push_str(&t),
            _ => {}
        }
    }
    blocks
}

/// The words of a shell line up to a comment, a pipe, or another operator.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.get_or_insert_default().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, '\\') => word.get_or_insert_default().extend(chars.next()),
            (None, '#') if word.is_none() => break,
            // `<name>` is a placeholder, not a redirect.
            (None, '|' | ';' | '&' | '>' | ')')
                if !word.as_ref().is_some_and(|w| w.starts_with('<')) =>
            {
                break;
            }
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (None, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// Every `mind` command in a shell block of the docs parses, so a renamed flag
/// or verb cannot stay behind in an example.
#[test]
fn every_command_in_the_docs_parses() {
    let mut seen = 0;
    let mut bad = Vec::new();
    for (page, text) in doc_pages() {
        for (lang, line, block) in code_blocks(&text) {
            if !matches!(lang.as_str(), "" | "sh" | "bash" | "console" | "shell") {
                continue;
            }
            for command in block.replace("\\\n", " ").lines() {
                let command = command.trim().trim_start_matches("$ ");
                // The reference page's usage lines are checked below.
                let usage = page.ends_with("commands.md") && command.contains(['[', '|']);
                if !command.starts_with("mind ") || usage {
                    continue;
                }
                seen += 1;
                use clap::error::ErrorKind::{DisplayHelp, DisplayVersion};
                match Cli::try_parse_from(shell_words(command)) {
                    Err(e) if !matches!(e.kind(), DisplayHelp | DisplayVersion) => {
                        bad.push(format!("{page}:{line}: {command}\n{e}"));
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(seen > 100, "found the commands: {seen}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The `--flag` names in `text`.
fn long_flags(text: &str) -> std::collections::BTreeSet<String> {
    let words = text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-');
    let flags = words.filter_map(|w| w.strip_prefix("--"));
    flags
        .filter(|f| f.starts_with(|c: char| c.is_ascii_lowercase()))
        .map(str::to_string)
        .collect()
}

/// The visible flags of `cmd` and its subcommands, aliases included in the
/// second set, global ones only there.
fn flags_of(cmd: &clap::Command) -> [std::collections::BTreeSet<String>; 2] {
    let [mut listed, mut known] = <[std::collections::BTreeSet<String>; 2]>::default();
    for arg in cmd.get_arguments().filter(|a| !a.is_hide_set()) {
        let long = arg.get_long().map(str::to_string);
        if !arg.is_global_set() && !matches!(arg.get_id().as_str(), "help" | "version") {
            listed.extend(long.clone());
        }
        known.extend(long);
        let aliases = arg.get_visible_aliases().unwrap_or_default();
        known.extend(aliases.iter().map(|a| a.to_string()));
    }
    for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
        let [l, k] = flags_of(sub);
        listed.extend(l);
        known.extend(k);
    }
    [listed, known]
}

/// The reference page's section on each verb names every flag the verb has, and
/// its usage lines and flag tables name no other.
#[test]
fn the_commands_doc_lists_every_visible_flag() {
    let pages = doc_pages();
    let (_, text) = pages
        .iter()
        .find(|(p, _)| p.ends_with("commands.md"))
        .unwrap();
    let cmd = Cli::command();
    let [_, global] = flags_of(&cmd.clone().mut_subcommands(|s| s.hide(true)));
    let mut bad = Vec::new();
    for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
        let verb = sub.get_name();
        let section = text.split("\n## ").find(|s| {
            let heading = s.lines().next().unwrap_or_default();
            heading.split(" and ").any(|h| h == verb)
        });
        let Some(section) = section else {
            bad.push(format!("no section for {verb}"));
            continue;
        };
        let [listed, known] = flags_of(sub);
        let named = long_flags(section);
        bad.extend(
            listed
                .difference(&named)
                .map(|f| format!("{verb}: --{f} is missing")),
        );
        for line in section.lines() {
            let line = match line.strip_prefix("| `") {
                Some(row) => row.split(" | ").next().unwrap_or_default(),
                None if line.starts_with("mind ") => line,
                None => continue,
            };
            for flag in long_flags(line) {
                if !known.contains(&flag) && !global.contains(&flag) {
                    bad.push(format!("{verb}: has no --{flag}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "docs/src/commands.md:\n{}", bad.join("\n"));
}

/// Every TOML block in the docs is a file `mind` reads: a `mind.toml` (of a
/// source or of an item), a `config.toml`, or a policy.
#[test]
fn every_toml_example_in_the_docs_loads() {
    use crate::discovery::mindfile::{ItemToml, MindToml};
    let dir = std::env::temp_dir().join(format!("mind-doc-toml-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mind.toml");
    let mut seen = 0;
    let mut bad = Vec::new();
    for (page, text) in doc_pages() {
        for (lang, line, block) in code_blocks(&text) {
            if lang != "toml" {
                continue;
            }
            seen += 1;
            std::fs::write(&file, &block).unwrap();
            let source = MindToml::load(&dir).err();
            let item = ItemToml::load(&dir).err();
            let policy = crate::policy::load_file(&file).err();
            let config = toml::from_str::<crate::config::Config>(&block).err();
            if let (Some(source), Some(_), Some(policy), Some(config)) =
                (source, item, policy, config)
            {
                bad.push(format!(
                    "{page}:{line}:\n{block}\nmind.toml: {source}\npolicy: {policy}\nconfig: {config}"
                ));
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(seen > 30, "found the examples: {seen}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn lockless_commands_take_no_lock() {
    // completions and man touch no persisted state, so they skip the lock
    // entirely (and so work even with no mind home).
    // spec: STO-40 STO-41
    assert_eq!(mode_of(&["mind", "completions", "bash"]), LockMode::None);
    assert_eq!(mode_of(&["mind", "man"]), LockMode::None);
}

/// `hooks run` takes the exclusive lock (it mutates sources.json recorded
/// run-commits and, for --event build, the store). `hooks list` is read-only
/// and takes the shared lock.
// spec: HOOK-100 HOOK-101 HOOK-103 CLI-194 CLI-195 CLI-196
#[test]
fn hooks_run_exclusive_list_shared() {
    assert_eq!(
        mode_of(&["mind", "hooks", "run", "agents"]),
        LockMode::Exclusive,
        "hooks run must take the exclusive lock"
    );
    assert_eq!(
        mode_of(&["mind", "hooks", "run", "agents", "--event", "install"]),
        LockMode::Exclusive,
    );
    assert_eq!(
        mode_of(&[
            "mind",
            "hooks",
            "run",
            "agents#skill:scan",
            "--event",
            "build"
        ]),
        LockMode::Exclusive,
    );
    assert_eq!(
        mode_of(&["mind", "hooks", "list", "agents"]),
        LockMode::Shared,
        "hooks list must take the shared lock"
    );
    // spec: HOOK-167
    assert_eq!(
        mode_of(&["mind", "hooks", "history"]),
        LockMode::Shared,
        "hooks history only reads, so it takes the shared lock"
    );
}

/// `hooks run --event` accepts install, uninstall, build value variants and
/// parses correctly. `--force` and `--accept-hooks` parse as expected.
// spec: CLI-195
#[test]
fn hooks_run_flags_parse() {
    use cli::HookEventArg;
    // Default event is install.
    let cli = Cli::try_parse_from(["mind", "hooks", "run", "agents"])
        .expect("bare hooks run should parse");
    match cli.command {
        Command::Hooks {
            action:
                HooksCmd::Run {
                    target,
                    event,
                    force,
                    accept,
                },
        } => {
            assert_eq!(target, "agents");
            assert_eq!(event, HookEventArg::Install);
            assert!(!force);
            assert_eq!(accept.accept(), crate::hook::Accept::default());
        }
        other => panic!("expected HooksCmd::Run, got {other:?}"),
    }

    // --event build parses.
    let cli = Cli::try_parse_from([
        "mind",
        "hooks",
        "run",
        "agents#skill:scan",
        "--event",
        "build",
        "--force",
        "--accept-hooks",
    ])
    .expect("hooks run with all flags should parse");
    match cli.command {
        Command::Hooks {
            action:
                HooksCmd::Run {
                    event,
                    force,
                    accept,
                    ..
                },
        } => {
            assert_eq!(event, HookEventArg::Build);
            assert!(force);
            assert_eq!(accept.accept(), crate::hook::Accept::ALL);
        }
        other => panic!("expected HooksCmd::Run, got {other:?}"),
    }

    // hooks list parses.
    let cli = Cli::try_parse_from(["mind", "hooks", "list", "owner/repo"])
        .expect("hooks list should parse");
    match cli.command {
        Command::Hooks {
            action: HooksCmd::List { target },
        } => assert_eq!(target, "owner/repo"),
        other => panic!("expected HooksCmd::List, got {other:?}"),
    }
}

/// `review` with no `<target>` and no `--policy` is a valid invocation: it
/// defaults to the current directory (CLI-26). Supplying BOTH a `<target>`
/// and `--policy` is a usage error (CLI-134). Verified at the parse layer.
// spec: CLI-26 CLI-134
#[test]
fn review_target_and_policy_are_mutually_exclusive() {
    // Bare `review` parses (it defaults to `.` at dispatch time).
    assert!(
        Cli::try_parse_from(["mind", "review"]).is_ok(),
        "a bare `review` must parse (defaults to the current directory)"
    );
    // Both a target and --policy together is rejected by clap.
    assert!(
        Cli::try_parse_from(["mind", "review", "owner/repo", "--policy", "/tmp/p.toml"]).is_err(),
        "review with both a <target> and --policy must be a usage error"
    );
}

#[test]
fn introspect_fix_flag_flips_the_lock_mode() {
    // Pin the exact boundary: the same verb is shared without --fix and
    // exclusive with it. A regression that ignored the flag would fail here.
    // spec: STO-41
    assert_ne!(
        mode_of(&["mind", "introspect"]),
        mode_of(&["mind", "introspect", "--fix"]),
        "introspect and introspect --fix must take different locks"
    );
}

/// `sync --upgrade --accept-hooks` must parse and the flag must be forwarded
/// to the upgrade pass so non-TTY CI can trigger hook re-runs unattended
/// (HOOK-11, HOOK-23). Verified here by inspecting the parsed struct; the
/// end-to-end behavior is covered by tests/cli/.
// spec: HOOK-11 HOOK-23 CLI-250
#[test]
fn sync_accept_hooks_parses() {
    let sync_accept = |args: &[&str]| match Cli::try_parse_from(args)
        .expect("sync should parse")
        .command
    {
        Command::Sync {
            upgrade, accept, ..
        } => {
            assert!(upgrade, "--upgrade should be true");
            accept.accept()
        }
        other => panic!("expected Sync, got {other:?}"),
    };
    assert_eq!(
        sync_accept(&["mind", "sync", "--upgrade"]),
        crate::hook::Accept::default()
    );
    assert_eq!(
        sync_accept(&["mind", "sync", "--upgrade", "--accept-hooks"]),
        crate::hook::Accept::ALL
    );

    // The flag requires --upgrade so it cannot be a silent no-op.
    for flag in ["--accept-hooks", "--accept-hooks=install"] {
        assert!(
            Cli::try_parse_from(["mind", "sync", flag]).is_err(),
            "sync {flag} without --upgrade must be a parse error"
        );
    }

    // Confirm the lock mode is still Exclusive with the flag.
    assert_eq!(
        mode_of(&["mind", "sync", "--upgrade", "--accept-hooks"]),
        LockMode::Exclusive,
        "sync --upgrade --accept-hooks must take the exclusive lock"
    );
}

/// `--accept-hooks` alone accepts every event, `=a,b` (or a repeat) only
/// the named ones, an unknown event is a usage error, and the bare form
/// does not swallow a following positional.
// spec: CLI-250
#[test]
fn accept_hooks_parses_events() {
    use crate::hook::Accept;
    let upgrade_accept = |args: &[&str]| match Cli::try_parse_from(args)
        .expect("upgrade should parse")
        .command
    {
        Command::Upgrade { accept, .. } => accept.accept(),
        other => panic!("expected Upgrade, got {other:?}"),
    };
    assert_eq!(upgrade_accept(&["mind", "upgrade"]), Accept::default());
    assert_eq!(
        upgrade_accept(&["mind", "upgrade", "--accept-hooks"]),
        Accept::ALL
    );
    assert_eq!(
        upgrade_accept(&["mind", "upgrade", "--accept-hooks=install,build"]),
        Accept {
            install: true,
            build: true,
            ..Accept::default()
        }
    );
    assert_eq!(
        upgrade_accept(&[
            "mind",
            "upgrade",
            "--accept-hooks=update",
            "--accept-hooks=uninstall",
        ]),
        Accept {
            update: true,
            uninstall: true,
            ..Accept::default()
        }
    );
    assert!(
        Cli::try_parse_from(["mind", "upgrade", "--accept-hooks=deploy"]).is_err(),
        "an unknown event must be a usage error"
    );
    assert!(
        Cli::try_parse_from(["mind", "upgrade", "--accept-hooks="]).is_err(),
        "an empty event list must be a usage error"
    );

    // The bare flag takes no value, so the next word stays the positional.
    match Cli::try_parse_from(["mind", "upgrade", "--accept-hooks", "review"])
        .expect("upgrade --accept-hooks <item> should parse")
        .command
    {
        Command::Upgrade { item, accept, .. } => {
            assert_eq!(item.as_deref(), Some("review"));
            assert_eq!(accept.accept(), Accept::ALL);
        }
        other => panic!("expected Upgrade, got {other:?}"),
    }

    // Every verb that runs hooks takes the flag, and `verb::accept_hooks` sees
    // it, which is what lets a policy refuse it.
    // spec: POL-79
    let verbs = [
        &["mind", "meld", "owner/repo", "--accept-hooks"][..],
        &["mind", "learn", "review", "--accept-hooks"],
        &["mind", "forget", "review", "--accept-hooks"],
        &["mind", "prune", "--accept-hooks"],
        &["mind", "unmeld", "owner/repo", "--accept-hooks"],
        &["mind", "upgrade", "--accept-hooks"],
        &["mind", "sync", "--upgrade", "--accept-hooks"],
        &["mind", "curate", "--accept-hooks"],
        &["mind", "hooks", "run", "repo", "--accept-hooks"],
    ];
    for args in verbs {
        let cli = Cli::try_parse_from(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        assert_eq!(verb::accept_hooks(&cli.command), Accept::ALL, "{args:?}");
        let bare = Cli::try_parse_from(&args[..args.len() - 1]).unwrap();
        assert_eq!(
            verb::accept_hooks(&bare.command),
            Accept::default(),
            "{args:?}"
        );
    }

    // No other subcommand has the flag, so the list above is complete.
    fn with_flag(cmd: &clap::Command) -> usize {
        let own = cmd
            .get_arguments()
            .any(|a| a.get_long() == Some("accept-hooks"));
        usize::from(own) + cmd.get_subcommands().map(with_flag).sum::<usize>()
    }
    assert_eq!(
        with_flag(&<Cli as clap::CommandFactory>::command()),
        verbs.len()
    );
}

/// `-h` and the completions show the first paragraph of a doc comment.
// spec: CLI-315
#[test]
fn short_help_is_a_line_for_every_command_and_option() {
    fn long_ones(cmd: &clap::Command, path: &str, found: &mut Vec<String>) {
        let path = format!("{path} {}", cmd.get_name());
        let mut check = |what: String, help: Option<&clap::builder::StyledStr>| {
            let text = help.map(ToString::to_string).unwrap_or_default();
            if text.is_empty() || text.chars().count() > 170 {
                found.push(format!("{path} {what}: {text:?}"));
            }
        };
        check(String::new(), cmd.get_about());
        for arg in cmd.get_arguments() {
            check(arg.get_id().to_string(), arg.get_help());
        }
        for sub in cmd.get_subcommands() {
            long_ones(sub, &path, found);
        }
    }
    let mut found = Vec::new();
    long_ones(&<Cli as clap::CommandFactory>::command(), "", &mut found);
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// `evolve` (the binary self-update verb) parses with and without its flags
/// and classifies `None` (no outer command lock): it acquires the exclusive
/// lock itself inside `download_and_swap` (STO-46), so an outer exclusive lock
/// would deadlock the inner acquisition (C4). `--to` resolves offline.
// spec: STO-48
#[test]
fn evolve_self_update_parses_and_takes_no_outer_lock() {
    // Bare evolve parses.
    let cli = Cli::try_parse_from(["mind", "evolve"]).expect("evolve should parse");
    assert!(!cli.yes, "global --yes should default to false");
    match cli.command {
        Command::Evolve { check, version } => {
            assert!(!check);
            assert_eq!(version, None);
        }
        other => panic!("expected Evolve, got {other:?}"),
    }

    // evolve --check parses with the flag set.
    let cli = Cli::try_parse_from(["mind", "evolve", "--check"]).expect("evolve --check parses");
    match cli.command {
        Command::Evolve { check, .. } => assert!(check, "--check should be true"),
        other => panic!("expected Evolve, got {other:?}"),
    }

    // evolve --to <v> carries the explicit version.
    let cli = Cli::try_parse_from(["mind", "evolve", "--to", "1.2.3"]).expect("evolve --to parses");
    match cli.command {
        Command::Evolve { version, .. } => {
            assert_eq!(version.as_deref(), Some("1.2.3"));
        }
        other => panic!("expected Evolve, got {other:?}"),
    }

    // All three forms classify None: `evolve` takes the exclusive lock itself
    // inside download_and_swap (STO-46). Taking it here too would deadlock the
    // inner acquisition on a second fd (C4 regression guard).
    assert_eq!(mode_of(&["mind", "evolve"]), LockMode::None);
    assert_eq!(mode_of(&["mind", "evolve", "--check"]), LockMode::None);
    assert_eq!(
        mode_of(&["mind", "evolve", "--to", "1.2.3"]),
        LockMode::None
    );
}

/// Global --json suppresses the TUI for `probe` regardless of flag position.
///
/// `mind probe --json` and `mind --json probe` must both be accepted by clap
/// (global flag, CLI-150) and both cause `probe` to take the Shared lock
/// (listing mode, not TUI mode).
// spec: CLI-150
#[test]
fn global_json_suppresses_probe_tui_and_takes_shared_lock() {
    // Post-verb position: `mind probe --json`
    assert_eq!(
        mode_of(&["mind", "probe", "--json"]),
        LockMode::Shared,
        "probe --json (post-verb) must take the Shared lock (suppresses TUI)"
    );
    // Pre-verb position: `mind --json probe`
    assert_eq!(
        mode_of(&["mind", "--json", "probe"]),
        LockMode::Shared,
        "mind --json probe (pre-verb) must take the Shared lock (suppresses TUI)"
    );
    // Both positions parse identically at the Cli level.
    let post = Cli::try_parse_from(["mind", "probe", "--json"]).expect("probe --json parses");
    let pre = Cli::try_parse_from(["mind", "--json", "probe"]).expect("--json probe parses");
    assert!(post.json, "probe --json: cli.json must be true");
    assert!(pre.json, "--json probe: cli.json must be true");
}

/// Global --yes is accepted before or after any verb (CLI-150).
// spec: CLI-150
#[test]
fn global_yes_is_accepted_before_or_after_verb() {
    // Post-verb: `mind learn --yes skill:foo`
    let cli = Cli::try_parse_from(["mind", "learn", "--yes", "skill:foo"])
        .expect("learn --yes should parse");
    assert!(cli.yes, "learn --yes: cli.yes must be true");

    // Pre-verb: `mind --yes learn skill:foo`
    let cli = Cli::try_parse_from(["mind", "--yes", "learn", "skill:foo"])
        .expect("--yes learn should parse");
    assert!(cli.yes, "--yes learn: cli.yes must be true");

    // Short form -y: `mind learn -y skill:foo`
    let cli =
        Cli::try_parse_from(["mind", "learn", "-y", "skill:foo"]).expect("learn -y should parse");
    assert!(cli.yes, "learn -y: cli.yes must be true");
}

/// `config lobes detect` reads confirmation from the global -y/--yes (CLI-150).
///
/// The local `yes` field was removed from `LobesCmd::Detect`; the global
/// `cli.yes` is the sole source of the flag for this subcommand.
// spec: CLI-150
#[test]
fn detect_uses_global_yes_not_local() {
    // Post-verb --yes: `mind config lobes detect --yes`
    let cli = Cli::try_parse_from(["mind", "config", "lobes", "detect", "--yes"])
        .expect("detect --yes should parse");
    assert!(cli.yes, "detect --yes: cli.yes must be true");
    assert!(
        matches!(
            cli.command,
            Command::Config {
                action: ConfigCmd::Lobes {
                    action: LobesCmd::Detect
                }
            }
        ),
        "command must be Detect unit variant"
    );

    // Pre-verb --yes: `mind --yes config lobes detect`
    let cli = Cli::try_parse_from(["mind", "--yes", "config", "lobes", "detect"])
        .expect("--yes detect should parse");
    assert!(cli.yes, "--yes detect: cli.yes must be true");

    // Short form -y post-verb: `mind config lobes detect -y`
    let cli = Cli::try_parse_from(["mind", "config", "lobes", "detect", "-y"])
        .expect("detect -y should parse");
    assert!(cli.yes, "detect -y: cli.yes must be true");

    // Short form -y pre-verb: `mind -y config lobes detect`
    let cli = Cli::try_parse_from(["mind", "-y", "config", "lobes", "detect"])
        .expect("-y detect should parse");
    assert!(cli.yes, "-y detect: cli.yes must be true");
}

/// Global --ascii is accepted before or after any verb (CLI-150).
// spec: CLI-150
#[test]
fn global_ascii_is_accepted_before_or_after_verb() {
    // Post-verb: `mind probe --ascii`
    let cli =
        Cli::try_parse_from(["mind", "probe", "--ascii"]).expect("probe --ascii should parse");
    assert!(cli.ascii, "probe --ascii: cli.ascii must be true");

    // Pre-verb: `mind --ascii probe`
    let cli =
        Cli::try_parse_from(["mind", "--ascii", "probe"]).expect("--ascii probe should parse");
    assert!(cli.ascii, "--ascii probe: cli.ascii must be true");
}

/// Global --verbose/-v is accepted before or after any verb and defaults false (CLI-162).
// spec: CLI-162
#[test]
fn global_verbose_is_accepted_before_or_after_verb() {
    // Default: cli.verbose is false.
    let cli = Cli::try_parse_from(["mind", "probe"]).expect("probe should parse");
    assert!(!cli.verbose, "cli.verbose must default to false");

    // Post-verb long form: `mind probe --verbose`
    let cli =
        Cli::try_parse_from(["mind", "probe", "--verbose"]).expect("probe --verbose should parse");
    assert!(cli.verbose, "probe --verbose: cli.verbose must be true");

    // Pre-verb long form: `mind --verbose probe`
    let cli =
        Cli::try_parse_from(["mind", "--verbose", "probe"]).expect("--verbose probe should parse");
    assert!(cli.verbose, "--verbose probe: cli.verbose must be true");

    // Post-verb short form: `mind probe -v`
    let cli = Cli::try_parse_from(["mind", "probe", "-v"]).expect("probe -v should parse");
    assert!(cli.verbose, "probe -v: cli.verbose must be true");

    // Pre-verb short form: `mind -v probe`
    let cli = Cli::try_parse_from(["mind", "-v", "probe"]).expect("-v probe should parse");
    assert!(cli.verbose, "-v probe: cli.verbose must be true");
}
