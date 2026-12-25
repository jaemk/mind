use super::*;

// ----- DSC-91: metadata size cap -----
//
// Mirrors the documented cap in src/limits.rs (`METADATA_SIZE_LIMIT`, 8 MiB):
// this integration suite hardcodes the same number rather than importing the
// binary's internal constant (an integration test only has the compiled
// binary to drive, not the crate's internals). If the cap is ever tuned, this
// constant needs a matching update.
const METADATA_SIZE_LIMIT: u64 = 8 * 1024 * 1024;

#[test]
fn dsc91_oversized_mind_toml_refused_at_meld() {
    // spec: DSC-91 — an oversized mind.toml is refused at meld, naming the file.
    let registry = Sandbox::bare("dsc91-big-mindtoml");
    registry.write_sparse_and_commit("mind.toml", METADATA_SIZE_LIMIT + 1);

    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(!r.success, "meld with an oversized mind.toml must fail");
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("mind.toml"),
        "error must name mind.toml: {combined}"
    );
    assert!(
        combined.contains("MiB"),
        "error must name the size cap: {combined}"
    );
}

#[test]
fn dsc91_normal_mind_toml_is_unaffected_by_the_cap() {
    // spec: DSC-91 — a normal-sized mind.toml melds exactly as before the cap.
    let registry = Sandbox::bare("dsc91-ok-mindtoml");
    registry.write_and_commit(
        "mind.toml",
        "[source]\ndescription = \"a perfectly normal source\"\n",
    );

    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(
        r.success,
        "meld with a normal-sized mind.toml must succeed: {} {}",
        r.stdout, r.stderr
    );
    let registry_json = std::fs::read_to_string(registry.mind_home.join("sources.json")).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&registry_json).unwrap();
    assert_eq!(
        doc["sources"].as_array().map(Vec::len),
        Some(1),
        "the source must be registered: {registry_json}"
    );
}

#[test]
fn dsc91_oversized_skill_frontmatter_refused_at_meld() {
    // spec: DSC-91 — an oversized SKILL.md is refused at meld, naming the file.
    let registry = Sandbox::bare("dsc91-big-skill");
    registry.write_sparse_and_commit("skills/huge/SKILL.md", METADATA_SIZE_LIMIT + 1);

    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(
        !r.success,
        "meld with an oversized SKILL.md frontmatter must fail"
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("SKILL.md"),
        "error must name SKILL.md: {combined}"
    );
    assert!(
        combined.contains("MiB"),
        "error must name the size cap: {combined}"
    );
}

#[test]
fn dsc91_normal_skill_frontmatter_is_unaffected_by_the_cap() {
    // spec: DSC-91 — a normal-sized skill melds exactly as before the cap.
    let registry = Sandbox::bare("dsc91-ok-skill");
    registry.write_and_commit(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: Review the diff\n---\n# review\n",
    );

    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(
        r.success,
        "meld with a normal-sized SKILL.md must succeed: {} {}",
        r.stdout, r.stderr
    );
    // The frontmatter was read under the cap: its description is what is shown.
    let probe = registry.mind(&["probe", "--no-tui", "review"]);
    assert!(
        probe.stdout.contains("skill:review") && probe.stdout.contains("Review the diff"),
        "the skill and its frontmatter description must be discovered: {}",
        probe.stdout
    );
}

#[test]
fn dsc91_oversized_plugin_manifest_refused_at_meld() {
    // spec: DSC-91 — an oversized .claude-plugin/plugin.json is refused at
    // meld, naming the file.
    let registry = Sandbox::bare("dsc91-big-plugin");
    registry.write_sparse_and_commit(".claude-plugin/plugin.json", METADATA_SIZE_LIMIT + 1);

    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(!r.success, "meld with an oversized plugin.json must fail");
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("plugin.json"),
        "error must name plugin.json: {combined}"
    );
    assert!(
        combined.contains("MiB"),
        "error must name the size cap: {combined}"
    );
}

#[test]
fn dsc91_normal_plugin_manifest_is_unaffected_by_the_cap() {
    // spec: DSC-91 — a normal-sized plugin.json melds exactly as before the cap.
    let registry = Sandbox::bare("dsc91-ok-plugin");
    registry.write_and_commit(".claude-plugin/plugin.json", "{\"name\":\"myplugin\"}\n");

    let r = registry.mind(&["meld", &registry.source_spec(), "--register-only"]);
    assert!(
        r.success,
        "meld with a normal-sized plugin.json must succeed: {} {}",
        r.stdout, r.stderr
    );
    let sources = registry.mind(&["recall", "--sources"]);
    assert!(
        sources.stdout.contains("origin:claude-plugin"),
        "the plugin manifest must have been read: {}",
        sources.stdout
    );
}

// ----- DSC-103..107, CLI-240/241: configuring the metadata cap -----
//
// The default (DSC-91) is exercised above. These drive the three ways to change
// it, through the real binary: the cap is installed into a process-wide slot
// before dispatch, so only an end-to-end run can prove the flag, the
// environment, and the config key reach every reader.

/// A skill whose `SKILL.md` is past the default cap melds and installs under a
/// raised one. This is the case the knob exists for: the cap is a default, not
/// a property of the format, and a source with a legitimately large metadata
/// file has a remedy that does not involve editing the source.
// spec: DSC-103 CLI-240
#[test]
fn dsc103_a_raised_cap_admits_a_skill_the_default_refuses() {
    let registry = Sandbox::bare("dsc103-raise");
    registry.write_sparse_and_commit("skills/huge/SKILL.md", METADATA_SIZE_LIMIT + 1);
    let spec = registry.source_spec();

    let refused = registry.mind(&["meld", &spec, "--register-only"]);
    assert!(!refused.success, "the default cap must still refuse it");

    let r = registry.mind(&[
        "meld",
        &spec,
        "--register-only",
        "--max-metadata-size",
        "16MiB",
    ]);
    assert!(
        r.success,
        "a raised cap must admit it: {} {}",
        r.stdout, r.stderr
    );

    // The flag is global, so it reaches the install path too, not just the
    // scan that meld ran.
    let learn = registry.mind(&["learn", "skill:huge", "--max-metadata-size", "16MiB"]);
    assert!(
        learn.success,
        "the raised cap must reach learn as well: {} {}",
        learn.stdout, learn.stderr
    );
    assert!(
        registry.claude_home.join("skills/huge").exists(),
        "the skill must be linked into the lobe"
    );
}

/// The same file under `unlimited`, which is the DSC-107 escape hatch: no
/// ceiling at all, and the `limit + 1` read must not wrap to a zero-byte read.
// spec: DSC-107 DSC-105
#[test]
fn dsc107_unlimited_and_zero_both_remove_the_ceiling() {
    let registry = Sandbox::bare("dsc107-unlimited");
    registry.write_sparse_and_commit("skills/huge/SKILL.md", METADATA_SIZE_LIMIT + 1);
    let spec = registry.source_spec();

    for value in ["unlimited", "none", "0"] {
        let r = registry.mind(&["review", &spec, "--max-metadata-size", value]);
        assert!(
            r.success,
            "'{value}' must remove the ceiling: {} {}",
            r.stdout, r.stderr
        );
        let combined = format!("{}{}", r.stdout, r.stderr);
        assert!(
            !combined.contains("size cap"),
            "'{value}' must not report a cap at all: {combined}"
        );
    }
}

/// Lowering works too, which is why the knob takes a size rather than being an
/// allow-large boolean: an operator melding a source they do not trust can
/// bound the read further than the default does. The refusal names the cap in
/// effect and the flag that changes it.
// spec: DSC-103 DSC-106
#[test]
fn dsc106_a_lowered_cap_refuses_an_ordinary_source_naming_the_flag() {
    let registry = Sandbox::bare("dsc106-lower");
    registry.write_and_commit(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: Review the diff\n---\n# review\n",
    );

    let r = registry.mind(&[
        "meld",
        &registry.source_spec(),
        "--register-only",
        "--max-metadata-size",
        "16",
    ]);
    assert!(!r.success, "a 16-byte cap must refuse an ordinary SKILL.md");
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("16 bytes"),
        "a sub-KiB cap must render as bytes, not '0 MiB': {combined}"
    );
    assert!(
        combined.contains("--max-metadata-size"),
        "the refusal must name the flag that changes the cap: {combined}"
    );
}

/// `MIND_MAX_METADATA_SIZE` sets the cap, the flag outranks it, and an empty
/// value reads as unset rather than as an invalid size.
// spec: DSC-104
#[test]
fn dsc104_the_environment_sets_the_cap_and_the_flag_outranks_it() {
    let registry = Sandbox::bare("dsc104-env");
    registry.write_and_commit(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: Review the diff\n---\n# review\n",
    );
    let spec = registry.source_spec();

    let env_only = registry.mind_env(
        &["review", &spec],
        &[("MIND_MAX_METADATA_SIZE", "16")],
        None,
    );
    assert!(!env_only.success, "the environment must set the cap");

    let flag_wins = registry.mind_env(
        &["review", &spec, "--max-metadata-size", "16MiB"],
        &[("MIND_MAX_METADATA_SIZE", "16")],
        None,
    );
    assert!(
        flag_wins.success,
        "the flag must outrank the environment: {} {}",
        flag_wins.stdout, flag_wins.stderr
    );

    let empty = registry.mind_env(
        &["review", &spec],
        &[("MIND_MAX_METADATA_SIZE", "  ")],
        None,
    );
    assert!(
        empty.success,
        "an empty MIND_MAX_METADATA_SIZE must read as unset, not as an \
         invalid size: {} {}",
        empty.stdout, empty.stderr
    );
}

/// The `max-metadata-size` config key sets the cap, and the environment
/// outranks it.
// spec: DSC-104
#[test]
fn dsc104_the_config_key_sets_the_cap_and_the_environment_outranks_it() {
    let registry = Sandbox::bare("dsc104-config");
    registry.write_and_commit(
        "skills/review/SKILL.md",
        "---\nname: review\ndescription: Review the diff\n---\n# review\n",
    );
    let spec = registry.source_spec();
    std::fs::create_dir_all(&registry.mind_home).unwrap();
    std::fs::write(
        registry.mind_home.join("config.toml"),
        "max-metadata-size = \"16\"\n",
    )
    .unwrap();

    let config_only = registry.mind(&["review", &spec]);
    assert!(
        !config_only.success,
        "the config key must set the cap: {} {}",
        config_only.stdout, config_only.stderr
    );

    let env_wins = registry.mind_env(
        &["review", &spec],
        &[("MIND_MAX_METADATA_SIZE", "16MiB")],
        None,
    );
    assert!(
        env_wins.success,
        "the environment must outrank the config key: {} {}",
        env_wins.stdout, env_wins.stderr
    );
}

/// An unparseable cap fails before any work, naming which of the three origins
/// supplied it, and never falls through to the next one down.
// spec: DSC-105
#[test]
fn dsc105_an_unparseable_cap_is_a_hard_error_naming_its_origin() {
    let registry = Sandbox::bare("dsc105-bad");

    let flag = registry.mind(&["recall", "--max-metadata-size", "1.5MiB"]);
    assert!(!flag.success, "a fraction must be refused, not rounded");
    let combined = format!("{}{}", flag.stdout, flag.stderr);
    assert!(
        combined.contains("--max-metadata-size"),
        "the error must name the flag: {combined}"
    );
    assert!(
        combined.contains("32MiB") && combined.contains("unlimited"),
        "the error must show the accepted forms: {combined}"
    );

    let json = registry.mind(&["--json", "recall", "--max-metadata-size", "16 tons"]);
    assert!(!json.success, "an unknown unit must be refused");
    assert!(
        json.stdout.contains("bad-metadata-size") || json.stderr.contains("bad-metadata-size"),
        "the JSON error must carry the stable kind slug: {} {}",
        json.stdout,
        json.stderr
    );

    let env = registry.mind_env(&["recall"], &[("MIND_MAX_METADATA_SIZE", "nope")], None);
    assert!(!env.success, "an unparseable environment value must fail");
    let combined = format!("{}{}", env.stdout, env.stderr);
    assert!(
        combined.contains("MIND_MAX_METADATA_SIZE"),
        "the error must name the environment variable: {combined}"
    );
}

/// `config show` reports the cap in force, not the config key's value.
// spec: CLI-241 CLI-242
#[test]
fn cli241_config_show_reports_the_effective_cap() {
    let registry = Sandbox::bare("cli241-show");

    let default = registry.mind(&["config", "show"]);
    assert!(
        default.success,
        "config show must succeed: {}",
        default.stderr
    );
    assert!(
        default.stdout.contains("max-metadata-size = 8 MiB"),
        "config show must report the default cap: {}",
        default.stdout
    );

    // The flag outranks the config key, so the reported value has to follow the
    // flag: reporting the key would name a cap that is not in force.
    std::fs::create_dir_all(&registry.mind_home).unwrap();
    std::fs::write(
        registry.mind_home.join("config.toml"),
        "max-metadata-size = \"1MiB\"\n",
    )
    .unwrap();
    let overridden = registry.mind(&["config", "show", "--max-metadata-size", "32MiB"]);
    assert!(
        overridden.stdout.contains("max-metadata-size = 32 MiB"),
        "config show must report the effective cap, not the config key: {}",
        overridden.stdout
    );

    let json = registry.mind(&[
        "--json",
        "config",
        "show",
        "--max-metadata-size",
        "unlimited",
    ]);
    assert!(
        json.stdout.contains("\"max_metadata_size\": \"unlimited\""),
        "--json must carry the rendered cap: {}",
        json.stdout
    );
    // spec: CLI-242 -- the unlimited cap (held as u64::MAX) is emitted as
    // i64::MAX, so a consumer parsing signed 64-bit integers does not overflow.
    assert!(
        json.stdout.contains("9223372036854775807")
            && !json.stdout.contains("18446744073709551615"),
        "--json must carry the byte count a consumer compares, capped at i64::MAX: {}",
        json.stdout
    );
}

/// A `config.toml` that will not parse falls back to the default cap rather
/// than failing a verb that never reads the config.
// spec: DSC-104
#[test]
fn dsc104_a_malformed_config_does_not_break_a_verb_that_never_reads_it() {
    let registry = Sandbox::bare("dsc104-badconfig");
    std::fs::create_dir_all(&registry.mind_home).unwrap();
    std::fs::write(registry.mind_home.join("config.toml"), "this is not toml\n").unwrap();

    let r = registry.mind(&["completions", "bash"]);
    assert!(
        r.success,
        "resolving the cap must not make `completions` read the config: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("_mind") && r.stderr.is_empty(),
        "completions must print a script and no config error: {} {}",
        r.stdout,
        r.stderr
    );
}

/// `completions` and `man` read no metadata, so a malformed cap from ANY of the
/// three origins does not fail them; every other verb keeps DSC-105's hard
/// error, so `recall` under the same config still fails naming the key.
// spec: DSC-113 DSC-105
#[test]
fn dsc113_completions_and_man_ignore_a_malformed_cap() {
    let registry = Sandbox::bare("dsc113-skip");
    std::fs::create_dir_all(&registry.mind_home).unwrap();
    std::fs::write(
        registry.mind_home.join("config.toml"),
        "max-metadata-size = \"junk\"\n",
    )
    .unwrap();

    for args in [vec!["completions", "bash"], vec!["man"]] {
        let r = registry.mind(&args);
        assert!(
            r.success,
            "`mind {}` must not resolve the cap: {} {}",
            args.join(" "),
            r.stdout,
            r.stderr
        );
        assert!(
            !r.stdout.trim().is_empty(),
            "`mind {}` must still print its output",
            args.join(" ")
        );
    }
    // The flag and the environment are skipped too.
    let flag = registry.mind(&["completions", "bash", "--max-metadata-size", "1.5MiB"]);
    assert!(
        flag.success,
        "a bad flag must not fail completions: {}",
        flag.stderr
    );
    let env = registry.mind_env(&["man"], &[("MIND_MAX_METADATA_SIZE", "nope")], None);
    assert!(
        env.success,
        "a bad env value must not fail man: {}",
        env.stderr
    );

    let recall = registry.mind(&["recall"]);
    assert!(
        !recall.success,
        "every other verb keeps the hard error: {} {}",
        recall.stdout, recall.stderr
    );
    assert!(
        format!("{}{}", recall.stdout, recall.stderr).contains("max-metadata-size"),
        "and names the config key: {} {}",
        recall.stdout,
        recall.stderr
    );
}

/// A zero-valued cap turns the ceiling off with a stderr warning naming its
/// origin (a zero is the likelier typo for a small cap); `unlimited` says so
/// on purpose and stays silent. Under `--json` the warning stays on stderr so
/// stdout is still one document.
// spec: DSC-110
#[test]
fn dsc110_a_zero_cap_warns_and_unlimited_does_not() {
    let registry = Sandbox::bare("dsc110-warn");

    let zero = registry.mind(&["recall", "--max-metadata-size", "0"]);
    assert!(zero.success, "a zero cap still runs: {}", zero.stderr);
    assert!(
        zero.stderr
            .contains("warning: --max-metadata-size value '0' is zero")
            && zero.stderr.contains("turns mind's metadata cap off"),
        "a zero flag must warn, naming the flag: {}",
        zero.stderr
    );

    for word in ["unlimited", "none"] {
        let r = registry.mind(&["recall", "--max-metadata-size", word]);
        assert!(r.success, "'{word}': {}", r.stderr);
        assert!(
            !r.stderr.contains("is zero"),
            "'{word}' turns the cap off on purpose and must not warn: {}",
            r.stderr
        );
    }

    let env = registry.mind_env(&["recall"], &[("MIND_MAX_METADATA_SIZE", "0MiB")], None);
    assert!(env.success, "env zero still runs: {}", env.stderr);
    assert!(
        env.stderr
            .contains("warning: MIND_MAX_METADATA_SIZE value '0MiB' is zero"),
        "a zero env value must warn naming the variable: {}",
        env.stderr
    );

    let json = registry.mind(&["--json", "config", "show", "--max-metadata-size", "0"]);
    assert!(json.success, "--json with a zero cap: {}", json.stderr);
    assert!(
        json.stderr.contains("is zero"),
        "the warning goes to stderr under --json: {}",
        json.stderr
    );
    let doc: serde_json::Value = serde_json::from_str(&json.stdout)
        .unwrap_or_else(|e| panic!("stdout must be one JSON document ({e}): {}", json.stdout));
    assert_eq!(doc["max_metadata_size"], "unlimited", "{doc}");
}

/// `config show` credits the flag whenever it was given, even when its value
/// equals the config key or the default (the flag still won), and a finite
/// cap's byte count in `--json` is emitted unchanged.
// spec: CLI-241 CLI-242
#[test]
fn cli241_config_show_credits_the_flag_even_at_the_default_value() {
    let registry = Sandbox::bare("cli241-flag-note");
    let r = registry.mind(&["config", "show", "--max-metadata-size", "8MiB"]);
    assert!(r.success, "config show: {}", r.stderr);
    assert!(
        r.stdout.contains("max-metadata-size = 8 MiB")
            && r.stdout.contains(
                "note: the max-metadata-size shown is this run's --max-metadata-size (8MiB)"
            ),
        "the flag must be credited even at the default value: {}",
        r.stdout
    );

    let plain = registry.mind(&["config", "show"]);
    assert!(
        !plain.stdout.contains("note: the max-metadata-size shown"),
        "no flag, no note: {}",
        plain.stdout
    );

    let env = registry.mind_env(
        &["config", "show"],
        &[("MIND_MAX_METADATA_SIZE", "4KiB")],
        None,
    );
    assert!(
        env.stdout
            .contains("note: MIND_MAX_METADATA_SIZE is set and overrides the max-metadata-size config key: 4KiB"),
        "the environment must be credited: {}",
        env.stdout
    );

    let json = registry.mind(&["--json", "config", "show", "--max-metadata-size", "32MiB"]);
    let doc: serde_json::Value = serde_json::from_str(&json.stdout)
        .unwrap_or_else(|e| panic!("stdout must be one JSON document ({e}): {}", json.stdout));
    assert_eq!(
        doc["max_metadata_size_bytes"].as_i64(),
        Some(32 * 1024 * 1024),
        "a finite cap is emitted unchanged: {doc}"
    );
}

/// Every zero-valued spelling of the cap means "unlimited", whatever unit it
/// carries and wherever it is written. A cap of literally zero bytes would
/// refuse every metadata file, so it is not a value anyone can mean; the rule
/// lives in the one size parser so the flag, the environment, the config key,
/// and a direct caller cannot disagree about what `0B` is.
// spec: DSC-110
#[test]
fn dsc110_every_zero_spelling_of_the_cap_means_unlimited() {
    let registry = Sandbox::bare("dsc110-zero");
    registry.write_sparse_and_commit("skills/huge/SKILL.md", METADATA_SIZE_LIMIT + 1);
    let spec = registry.source_spec();

    for value in ["0", "00", "0B", "0MiB", "0 mib", "0GB"] {
        // The flag.
        let r = registry.mind(&["review", &spec, "--max-metadata-size", value]);
        assert!(
            r.success,
            "'{value}' must remove the ceiling: {} {}",
            r.stdout, r.stderr
        );
        let combined = format!("{}{}", r.stdout, r.stderr);
        assert!(
            !combined.contains("size cap"),
            "'{value}' must not report a cap at all: {combined}"
        );

        // The environment, which resolves through the same parser.
        let env = registry.mind_env(
            &["review", &spec],
            &[("MIND_MAX_METADATA_SIZE", value)],
            None,
        );
        assert!(
            env.success,
            "'{value}' from the environment must remove the ceiling too: {} {}",
            env.stdout, env.stderr
        );

        // And what the operator is told the cap is.
        let show = registry.mind(&["config", "show", "--max-metadata-size", value]);
        assert!(
            show.stdout.contains("max-metadata-size = unlimited"),
            "'{value}' must report as unlimited, not as 0 bytes: {}",
            show.stdout
        );
    }

    // The help text names the same set the parser accepts, so the two cannot
    // drift: an operator reading `--help` must not have to discover `0MiB`.
    let help = registry.mind(&["--help"]);
    let help_text = format!("{}{}", help.stdout, help.stderr);
    assert!(
        help_text.contains("0MiB"),
        "--help must name a zero-with-unit spelling among the accepted forms: {help_text}"
    );
}

/// A `MIND_MAX_METADATA_SIZE` that is set but is not valid UTF-8 is a
/// present-and-unparseable value, not an absent one: reporting it is the whole
/// point of DSC-105, and silently applying the default under a cap the
/// operator did set is undetectable from the outside.
// spec: DSC-111
#[cfg(unix)]
#[test]
fn dsc111_a_non_unicode_env_cap_is_reported_rather_than_read_as_unset() {
    use std::os::unix::ffi::OsStringExt;

    let registry = Sandbox::bare("dsc111-nonunicode");
    // "32MiB" with a trailing byte that is not valid UTF-8 in any position.
    let bad = std::ffi::OsString::from_vec(vec![b'3', b'2', b'M', b'i', b'B', 0xff]);
    let r = registry.mind_env_os(&["recall"], &[("MIND_MAX_METADATA_SIZE", bad)], None);
    assert!(
        !r.success,
        "a set-but-undecodable cap must fail, not fall back to the default: {} {}",
        r.stdout, r.stderr
    );
    let combined = format!("{}{}", r.stdout, r.stderr);
    assert!(
        combined.contains("MIND_MAX_METADATA_SIZE"),
        "the error must name the origin: {combined}"
    );
    assert!(
        combined.contains("UTF-8"),
        "the error must say what is wrong with the value: {combined}"
    );

    // The DSC-104 reading of an empty value as unset is unchanged: only the
    // undecodable case is new.
    let empty = registry.mind_env(&["recall"], &[("MIND_MAX_METADATA_SIZE", "")], None);
    assert!(
        empty.success,
        "an empty value must still read as unset: {} {}",
        empty.stdout, empty.stderr
    );
}

/// An undecodable environment value is reported only when the environment is
/// the origin that would have been USED. The flag outranks the environment
/// (DSC-104), and it has to outrank it for every kind of bad value alike: a
/// junk-but-decodable `MIND_MAX_METADATA_SIZE` is never even parsed when the
/// flag is present, so an undecodable one must not be either, or the
/// precedence rule holds or fails depending on the bytes in a variable the
/// flag was supposed to override.
// spec: DSC-104 DSC-111
#[cfg(unix)]
#[test]
fn dsc111_an_explicit_flag_outranks_a_non_unicode_env_cap() {
    use std::os::unix::ffi::OsStringExt;

    let registry = Sandbox::bare("dsc111-precedence");
    let bad = std::ffi::OsString::from_vec(vec![0xff, 0xfe, b'!']);

    // The baseline the flag must match: a decodable value the parser refuses is
    // ignored outright when the flag supplies the cap.
    let junk = registry.mind_env(
        &["config", "show", "--max-metadata-size", "32MiB"],
        &[("MIND_MAX_METADATA_SIZE", "banana")],
        None,
    );
    assert!(
        junk.success,
        "an unparseable env value must be ignored when the flag sets the cap: {} {}",
        junk.stdout, junk.stderr
    );
    assert!(
        junk.stdout.contains("max-metadata-size = 32 MiB"),
        "the flag's value must be the cap in force: {}",
        junk.stdout
    );

    // The same must hold for the undecodable one.
    let r = registry.mind_env_os(
        &["config", "show", "--max-metadata-size", "32MiB"],
        &[("MIND_MAX_METADATA_SIZE", bad.clone())],
        None,
    );
    assert!(
        r.success,
        "the flag must outrank an undecodable env value, not be pre-empted by it: {} {}",
        r.stdout, r.stderr
    );
    assert!(
        r.stdout.contains("max-metadata-size = 32 MiB"),
        "the flag's value must be the cap in force: {} {}",
        r.stdout,
        r.stderr
    );

    // And the report is not lost: with no flag, the same variable is the origin
    // and is named.
    let reported = registry.mind_env_os(
        &["config", "show"],
        &[("MIND_MAX_METADATA_SIZE", bad)],
        None,
    );
    assert!(
        !reported.success,
        "with no flag the undecodable value is the origin and must be reported: {} {}",
        reported.stdout, reported.stderr
    );
}

/// The undecodable-value refusal happens before any verb runs, which is
/// exactly where a `--json` caller is most likely to get a bare text line on
/// stdout instead of the one document CLI-217 promises.
// spec: DSC-111 CLI-181 CLI-217
#[cfg(unix)]
#[test]
fn dsc111_the_non_unicode_env_refusal_is_a_json_error_envelope_under_json() {
    use std::os::unix::ffi::OsStringExt;

    let registry = Sandbox::bare("dsc111-json");
    let bad = std::ffi::OsString::from_vec(vec![b'8', b'M', b'i', b'B', 0x80]);
    let r = registry.mind_env_os(
        &["--json", "recall"],
        &[("MIND_MAX_METADATA_SIZE", bad)],
        None,
    );
    assert!(
        !r.success,
        "the run must still fail: {} {}",
        r.stdout, r.stderr
    );
    // The whole of stdout must parse: a stray text line alongside the document
    // would fail here, which is the contract being tested.
    let doc: serde_json::Value = serde_json::from_str(&r.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout must be exactly one JSON document ({e}): {}",
            r.stdout
        )
    });
    assert_eq!(doc["schema"], 1, "the envelope must be schema 1: {doc}");
    assert_eq!(
        doc["error"]["kind"], "bad-metadata-size",
        "the envelope must carry the machine-readable kind: {doc}"
    );
    assert!(
        doc["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("MIND_MAX_METADATA_SIZE") && m.contains("UTF-8")),
        "the envelope message must name the origin and the fault: {doc}"
    );
}

/// The zero-means-unlimited rule has to survive the way the cap is REPORTED to
/// a machine, not just to a human: every zero spelling must produce the one
/// documented unlimited pair, and must produce the SAME pair `unlimited` does,
/// or a consumer comparing `max_metadata_size_bytes` sees a cap of zero bytes
/// where the human-readable key says there is none.
// spec: DSC-110 CLI-241 CLI-242
#[test]
fn dsc110_config_show_json_reports_a_zero_cap_as_the_documented_unlimited_pair() {
    let registry = Sandbox::bare("dsc110-json");
    let mut seen = Vec::new();
    for value in ["0", "0MiB", "0GB", "unlimited", "none"] {
        let r = registry.mind(&["--json", "config", "show", "--max-metadata-size", value]);
        assert!(
            r.success,
            "'{value}' must be accepted: {} {}",
            r.stdout, r.stderr
        );
        let doc: serde_json::Value = serde_json::from_str(&r.stdout)
            .unwrap_or_else(|e| panic!("stdout must be one JSON document ({e}): {}", r.stdout));
        assert_eq!(
            doc["max_metadata_size"], "unlimited",
            "'{value}' must render as the string `unlimited`: {doc}"
        );
        // CLI-242 fixes the byte count for an unlimited cap at i64::MAX (the
        // largest integer mind emits), so a zero spelling must carry that and
        // never 0 -- a consumer that compares a file size against it would
        // refuse everything.
        assert_eq!(
            doc["max_metadata_size_bytes"].as_i64(),
            Some(i64::MAX),
            "'{value}' must carry the documented unlimited byte count: {doc}"
        );
        seen.push(doc["max_metadata_size_bytes"].clone());
    }
    assert!(
        seen.windows(2).all(|w| w[0] == w[1]),
        "every spelling of no ceiling must report the same pair: {seen:?}"
    );
}

/// A zero with a unit large enough to overflow a `u64` is still a zero: the
/// zero check has to come before the multiply, or `0GiB`-style spellings
/// divide into "unlimited" and "overflows a 64-bit byte count" by unit.
// spec: DSC-110 DSC-105
#[test]
fn dsc110_a_zero_with_a_huge_unit_is_unlimited_and_a_maximal_value_still_overflows() {
    let registry = Sandbox::bare("dsc110-overflow");
    let zero = registry.mind(&["config", "show", "--max-metadata-size", "0GiB"]);
    assert!(
        zero.success && zero.stdout.contains("max-metadata-size = unlimited"),
        "a zero of any unit is unlimited: {} {}",
        zero.stdout,
        zero.stderr
    );

    // The overflow refusal is untouched by the zero shortcut: a count that is
    // not zero and cannot be represented is still named as an overflow, not
    // quietly folded into "no ceiling" (which would be the dangerous reading).
    let over = registry.mind(&[
        "config",
        "show",
        "--max-metadata-size",
        "18446744073709551615GiB",
    ]);
    assert!(
        !over.success,
        "a value that overflows must be refused: {} {}",
        over.stdout, over.stderr
    );
    assert!(
        format!("{}{}", over.stdout, over.stderr).contains("overflow"),
        "the refusal must say why: {} {}",
        over.stdout,
        over.stderr
    );
}

/// Spellings that merely START with a zero are not zeros. The zero reading is
/// the widest possible "no ceiling", so anything it swallows by accident
/// silently disables the cap.
// spec: DSC-110 DSC-105
#[test]
fn dsc110_a_value_that_only_begins_with_zero_is_not_unlimited() {
    let registry = Sandbox::bare("dsc110-junk");
    // Each of these must be REFUSED, never read as "no ceiling" and never
    // accepted as some other cap.
    for value in ["0unlimited", "-0", "0.0MiB", "0x10", "0none", "00x0"] {
        // The `=` form so a leading `-` reaches the parser instead of being read
        // as a flag by clap.
        let arg = format!("--max-metadata-size={value}");
        let r = registry.mind(&["config", "show", &arg]);
        let combined = format!("{}{}", r.stdout, r.stderr);
        assert!(
            !r.success,
            "'{value}' is not a size and must be refused: {combined}"
        );
        assert!(
            combined.contains("--max-metadata-size"),
            "'{value}': the refusal must name the origin: {combined}"
        );
        // A refusal is a refusal: no cap line can be reported alongside it.
        assert!(
            !combined.contains("max-metadata-size ="),
            "'{value}' must not report a cap in force at all: {combined}"
        );
    }
    // And a leading zero on a real number is just that number, not a zero.
    let padded = registry.mind(&["config", "show", "--max-metadata-size", "016MiB"]);
    assert!(
        padded.success && padded.stdout.contains("16 MiB"),
        "a zero-padded count is the count it spells: {} {}",
        padded.stdout,
        padded.stderr
    );
    // `0 0` IS read as no ceiling, and that is DSC-105's whitespace rule rather
    // than a hole in the zero rule: internal whitespace is not significant, so
    // the value is the digits `00`. Pinned because it is the one case where the
    // two rules compose into something an operator might not predict.
    let spaced = registry.mind(&["config", "show", "--max-metadata-size", "0 0"]);
    assert!(
        spaced.success && spaced.stdout.contains("max-metadata-size = unlimited"),
        "internal whitespace is not significant, so `0 0` is the zero `00`: {} {}",
        spaced.stdout,
        spaced.stderr
    );
}

// ----- DSC-95: BadReference / uninstall-warning field sanitization -----
//
// `MindError::BadReference`'s Display interpolates `item`, `referent`, and
// `in_source` verbatim (error.rs owns that print format, not install.rs), so
// install.rs must sanitize each field at its construction site before a
// hostile source's raw bytes ever reach it. And the uninstall confinement
// warnings print a manifest-recorded path directly, which for an item
// installed by a pre-DSC-96 binary can carry the same kind of payload. Each
// test below is a PAIR of assertions: the raw ESC/BEL byte is gone from the
// full process output, AND enough of the value survives sanitizing to remain
// actionable -- proving the value was cleaned, not silently dropped.
