#![cfg(test)]

use super::*;

/// A bare-string lobe entry parses to a no-kinds lobe (backward compat for an
/// existing `lobes = ["~/.claude"]` config).
// spec: HARN-1
#[test]
fn bare_string_lobe_parses_as_all_kinds() {
    let cfg: Config = toml::from_str("lobes = [\"~/.claude\"]\n").unwrap();
    assert_eq!(cfg.lobes.len(), 1);
    assert_eq!(cfg.lobes[0].path(), "~/.claude");
    assert_eq!(cfg.lobes[0].kinds(), None, "bare entry admits all kinds");
}

/// The flag beats the environment, which beats the config key, and none of
/// the three yields the default.
// spec: DSC-104
#[test]
fn metadata_limit_precedence_is_flag_then_env_then_config() {
    let mib = 1024 * 1024;
    assert_eq!(
        resolve_metadata_limit(Some("1MiB"), Some("2MiB"), Some("3MiB")).unwrap(),
        mib
    );
    assert_eq!(
        resolve_metadata_limit(None, Some("2MiB"), Some("3MiB")).unwrap(),
        2 * mib
    );
    assert_eq!(
        resolve_metadata_limit(None, None, Some("3MiB")).unwrap(),
        3 * mib
    );
    assert_eq!(
        resolve_metadata_limit(None, None, None).unwrap(),
        crate::limits::METADATA_SIZE_LIMIT
    );
}

/// The detail form reports the origin that won, carrying its raw value, so
/// `config show` can credit it without re-reading the environment.
// spec: DSC-104 CLI-241
#[test]
fn metadata_limit_detail_reports_the_winning_origin() {
    let mib = 1024 * 1024;
    assert_eq!(
        resolve_metadata_limit_detail(Some("1MiB"), Some("2MiB"), Some("3MiB")).unwrap(),
        (mib, MetadataLimitOrigin::Flag("1MiB".into()))
    );
    assert_eq!(
        resolve_metadata_limit_detail(None, Some("2MiB"), Some("3MiB")).unwrap(),
        (2 * mib, MetadataLimitOrigin::Env("2MiB".into()))
    );
    assert_eq!(
        resolve_metadata_limit_detail(None, None, Some("3MiB")).unwrap(),
        (3 * mib, MetadataLimitOrigin::Config("3MiB".into()))
    );
    assert_eq!(
        resolve_metadata_limit_detail(None, None, None).unwrap(),
        (
            crate::limits::METADATA_SIZE_LIMIT,
            MetadataLimitOrigin::Default
        )
    );
    let err = resolve_metadata_limit_detail(None, Some("nope"), None).unwrap_err();
    assert!(err.to_string().contains(MIND_MAX_METADATA_SIZE), "{err}");
}

/// Every zero-valued spelling is flagged as turning the cap off by
/// accident; the words that say so on purpose, a real size, and a literal
/// u64::MAX byte count are not.
// spec: DSC-110
#[test]
fn zero_turns_cap_off_matches_only_zero_spellings() {
    for raw in ["0", "0MiB", " 0 kb ", "000", "0b"] {
        assert!(zero_turns_cap_off(raw), "{raw:?} is a zero spelling");
    }
    for raw in [
        "unlimited",
        "NONE",
        " Unlimited ",
        "8MiB",
        "1",
        "18446744073709551615",
        "junk",
        "",
    ] {
        assert!(!zero_turns_cap_off(raw), "{raw:?} is not a zero spelling");
    }
}

/// A bad value fails, naming its own origin, and a valid lower-precedence
/// value does not rescue it: a typo that silently fell through to the
/// default would leave the operator no way to see the cap was not applied.
// spec: DSC-105
#[test]
fn a_bad_metadata_limit_fails_naming_where_it_came_from() {
    for (flag, env, cfg, origin) in [
        (
            Some("1.5MiB"),
            Some("2MiB"),
            Some("3MiB"),
            "--max-metadata-size",
        ),
        (None, Some("nope"), Some("3MiB"), MIND_MAX_METADATA_SIZE),
        (None, None, Some("huge"), "max-metadata-size"),
    ] {
        let err = resolve_metadata_limit(flag, env, cfg)
            .expect_err("an unparseable value must be a hard error");
        assert_eq!(err.kind(), "bad-metadata-size");
        let msg = err.to_string();
        assert!(
            msg.contains(origin),
            "message must name the origin '{origin}': {msg}"
        );
        assert!(
            msg.contains("unlimited") && msg.contains("32MiB"),
            "message must show the accepted forms: {msg}"
        );
    }
}

/// The config key accepts both its canonical kebab-case spelling and the
/// snake_case alias, like `absorb-to`.
// spec: DSC-103
#[test]
fn max_metadata_size_parses_under_both_spellings() {
    let kebab: Config = toml::from_str("max-metadata-size = \"32MiB\"\n").unwrap();
    assert_eq!(kebab.max_metadata_size.as_deref(), Some("32MiB"));
    let snake: Config = toml::from_str("max_metadata_size = \"32MiB\"\n").unwrap();
    assert_eq!(snake.max_metadata_size.as_deref(), Some("32MiB"));
    let absent: Config = toml::from_str("ssh = true\n").unwrap();
    assert_eq!(absent.max_metadata_size, None);
}

/// A table lobe entry parses its path and `kinds` filter.
// spec: HARN-1
#[test]
fn table_lobe_parses_kinds() {
    let cfg: Config =
        toml::from_str("lobes = [{ path = \"~/.gemini\", kinds = [\"skill\", \"agent\"] }]\n")
            .unwrap();
    assert_eq!(cfg.lobes.len(), 1);
    assert_eq!(cfg.lobes[0].path(), "~/.gemini");
    assert_eq!(
        cfg.lobes[0].kinds(),
        Some([ItemKind::Skill, ItemKind::Agent].as_slice())
    );
}

/// A no-kinds lobe round-trips back to a bare string (so an existing config is
/// rewritten unchanged), while a filtered lobe round-trips to a table.
// spec: HARN-1
#[test]
fn lobe_entries_round_trip_by_shape() {
    let cfg = Config {
        lobes: vec![
            LobeEntry::bare("~/.claude"),
            LobeEntry {
                path: "~/.gemini".to_string(),
                kinds: Some(vec![ItemKind::Skill, ItemKind::Agent]),
            },
        ],
        ..Default::default()
    };
    let text = toml::to_string(&cfg).unwrap();
    // The bare entry serializes as a plain string, not a table.
    assert!(
        text.contains("\"~/.claude\""),
        "bare lobe must serialize as a string: {text}"
    );
    assert!(
        text.contains("kinds"),
        "filtered lobe must serialize with its kinds: {text}"
    );

    // And it parses back to the same value.
    let reparsed: Config = toml::from_str(&text).unwrap();
    assert_eq!(reparsed.lobes, cfg.lobes);
    assert_eq!(reparsed.lobes[0].kinds(), None);
    assert_eq!(
        reparsed.lobes[1].kinds(),
        Some([ItemKind::Skill, ItemKind::Agent].as_slice())
    );
}

/// An unknown key inside a lobe table is rejected (deny_unknown_fields on the
/// table variant).
// spec: HARN-1
#[test]
fn table_lobe_rejects_unknown_key() {
    let err = toml::from_str::<Config>(
        "lobes = [{ path = \"~/.gemini\", kinds = [\"skill\"], bogus = true }]\n",
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("unknown field `bogus`"),
        "unknown table key must be rejected: {err}"
    );
}

/// An invalid kind string in a lobe table is rejected.
// spec: HARN-1
#[test]
fn table_lobe_rejects_invalid_kind() {
    let err = toml::from_str::<Config>("lobes = [{ path = \"~/.x\", kinds = [\"wizard\"] }]\n")
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("'wizard' is not a valid item kind"),
        "invalid kind must be rejected: {err}"
    );
}

/// A malformed `config.toml` produces `MindError::ConfigToml`, not
/// `MindError::Toml`. The display must mention "config" (not "mind.toml")
/// so the user looks at the right file.
#[test]
fn malformed_config_toml_yields_config_toml_variant() {
    use crate::paths::Paths;
    use std::path::PathBuf;

    let tmp = std::env::temp_dir().join(format!("mind-config-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let config_path = tmp.join("config.toml");
    std::fs::write(&config_path, b"[[[not valid toml").unwrap();

    let paths = Paths::new(tmp.clone(), PathBuf::from("/tmp/claude-unused"));

    let err = paths.settings().config().unwrap_err();

    // Must be the ConfigToml variant, not Toml.
    assert!(
        matches!(err, MindError::ConfigToml { .. }),
        "expected ConfigToml, got: {err:?}"
    );

    // The display must say "config" and must not say "mind.toml".
    let msg = err.to_string();
    assert!(
        msg.contains("config"),
        "display must mention 'config': {msg}"
    );
    assert!(
        !msg.contains("mind.toml"),
        "display must not name the wrong file 'mind.toml': {msg}"
    );

    std::fs::remove_dir_all(&tmp).ok();
}

/// A `config.toml` with an unknown top-level key (rejected by
/// `deny_unknown_fields`) also produces `MindError::ConfigToml`.
#[test]
fn unknown_key_in_config_toml_yields_config_toml_variant() {
    use crate::paths::Paths;
    use std::path::PathBuf;

    let tmp = std::env::temp_dir().join(format!("mind-config-test-uk-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let config_path = tmp.join("config.toml");
    std::fs::write(&config_path, b"no_such_field = true\n").unwrap();

    let paths = Paths::new(tmp.clone(), PathBuf::from("/tmp/claude-unused"));

    let err = paths.settings().config().unwrap_err();

    assert!(
        matches!(err, MindError::ConfigToml { .. }),
        "expected ConfigToml for unknown key, got: {err:?}"
    );

    let msg = err.to_string();
    assert!(
        msg.contains("config"),
        "display must mention 'config': {msg}"
    );
    assert!(
        !msg.contains("mind.toml"),
        "display must not name the wrong file: {msg}"
    );

    std::fs::remove_dir_all(&tmp).ok();
}

/// `hook-log` takes a bool or a path; anything else is an error that
/// names what it takes.
#[test]
fn hook_log_takes_a_bool_or_a_path() {
    // spec: HOOK-165
    let cfg: Config = toml::from_str("hook-log = true\n").unwrap();
    assert_eq!(cfg.hook_log, Some(HookLogSetting::Enabled(true)));
    let cfg: Config = toml::from_str("hook-log = \"logs\"\n").unwrap();
    assert_eq!(cfg.hook_log, Some(HookLogSetting::Dir("logs".into())));
    let err = toml::from_str::<Config>("hook-log = 1\n").unwrap_err();
    assert!(
        err.to_string().contains("true, false, or a directory path"),
        "{err}"
    );
}

/// The canonical `absorb-to` (kebab-case) key is accepted in config.toml.
// spec: CLI-171
#[test]
fn absorb_to_kebab_key_is_accepted() {
    let cfg: Config = toml::from_str("\"absorb-to\" = \"/some/path\"\n").unwrap();
    assert_eq!(cfg.absorb_to.as_deref(), Some("/some/path"));
}

/// The legacy `absorb_to` (snake_case) key is still accepted as an alias.
// spec: CLI-171
#[test]
fn absorb_to_snake_key_is_alias() {
    let cfg: Config = toml::from_str("absorb_to = \"/legacy/path\"\n").unwrap();
    assert_eq!(cfg.absorb_to.as_deref(), Some("/legacy/path"));
}

/// Serializing a config with `absorb_to` set emits the kebab-case key.
// spec: CLI-171
#[test]
fn absorb_to_serializes_as_kebab() {
    let cfg = Config {
        absorb_to: Some("/out/path".to_string()),
        ..Config::default()
    };
    let s = toml::to_string(&cfg).unwrap();
    assert!(
        s.contains("absorb-to"),
        "serialized config must use kebab key: {s}"
    );
    assert!(
        !s.contains("absorb_to"),
        "serialized config must not use snake key: {s}"
    );
}
