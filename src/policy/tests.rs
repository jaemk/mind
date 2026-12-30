#![cfg(test)]

use super::*;

fn parse(text: &str) -> Result<Policy> {
    parse_str(text, Path::new("test-policy.toml"))
}

// POL-1/POL-2: the system path is authoritative when present (env ignored);
// the env var is honored only when no system file exists; neither => None.
// spec: POL-1
// spec: POL-2
#[test]
fn locate_with_precedence() {
    let system = Path::new("/etc/mind/policy.toml");
    let env = Path::new("/tmp/custom-policy.toml");

    // System present => authoritative, env ignored.
    assert_eq!(
        locate_with(Some(system), Some(env)),
        Some(system.to_path_buf()),
        "system file is authoritative; env must be ignored"
    );
    // System absent + env set => env used.
    assert_eq!(
        locate_with(None, Some(env)),
        Some(env.to_path_buf()),
        "env is honored only when no system file exists"
    );
    // System present, no env => system.
    assert_eq!(locate_with(Some(system), None), Some(system.to_path_buf()));
    // Neither => None.
    assert_eq!(locate_with(None, None), None);
}

// POL-4: with no policy configured, the feature is inert. Through the locate
// seam, "no system file and no env" yields None, which load() maps to
// Ok(None) (unmanaged).
// spec: POL-4
#[test]
fn no_policy_is_inert() {
    assert_eq!(locate_with(None, None), None);
}

// POL-5: a TOML with an unknown key is a hard error (fail closed).
// spec: POL-5
#[test]
fn unknown_key_is_error() {
    let err = parse("[sources]\nallowed = []\n").unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "got {err:?}"
    );
}

// POL-5: a malformed table is a hard error.
// spec: POL-5
#[test]
fn malformed_toml_is_error() {
    let err = parse("[sources\nallow = [").unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "got {err:?}"
    );
}

// POL-5: an auto-meld entry with two pins is invalid.
// spec: POL-5
#[test]
fn two_pins_is_error() {
    let text = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
tag = "v1"
ref = "abc123"
"#;
    let err = parse(text).unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(reason.contains("more than one"), "reason: {reason}");
            assert!(
                reason.contains("github.com/acme/a"),
                "names entry: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }
}

// POL-10: `*` globs within a segment but does not cross `/`; exact matches and
// non-matches behave as expected.
// spec: POL-10
#[test]
fn allow_matches_segment_globbing() {
    let text = r#"
[sources]
allow = ["github.com/acme/*", "github.example.com/platform/agents"]
"#;
    let p = parse(text).unwrap();

    // `*` matches any repo under acme.
    assert!(p.allow_matches("github.com/acme/repo"));
    assert!(p.allow_matches("github.com/acme/agent-baseline"));
    // Exact pattern matches exactly.
    assert!(p.allow_matches("github.example.com/platform/agents"));

    // `*` does not cross `/`: an extra segment is not covered.
    assert!(!p.allow_matches("github.com/acme/group/repo"));
    // Different owner is not covered.
    assert!(!p.allow_matches("github.com/other/repo"));
    // Different host is not covered.
    assert!(!p.allow_matches("gitlab.com/acme/repo"));
    // The exact pattern does not match a sibling repo.
    assert!(!p.allow_matches("github.example.com/platform/other"));
}

// POL-67: allow_matches truncates an extended source identity
// (`host/owner/repo#path@alias`, see `Source::compute_name`) to its base
// `host/owner/repo` form before matching, at the first of either the
// `#path` or `@alias` marker, so an item-link instance and/or an aliased
// instance of an allowed repo match the same allow pattern as the bare
// repo. Covers: only `@alias`, only `#path`, both (`#path@alias`, where
// truncation at the first marker `#` also strips any later `@`, including
// one inside the path segment itself), and a bare base identity (no-op,
// idempotent). The allow pattern itself is never truncated.
// spec: POL-67
// spec: POL-68
#[test]
fn extended_instance_identities_match_via_structural_base_identity() {
    let text = r#"
[sources]
allow = ["github.com/acme/*"]
"#;
    let p = parse(text).unwrap();

    // Every extended instance form of an allowed repo reduces, through
    // `Source::base_identity`, to the same base identity the bare meld
    // matches on. This is the pairing production code uses; `allow_matches`
    // itself never sees the extended form.
    let base = crate::source::parse_spec("github:acme/repo").unwrap();
    assert_eq!(base.name, "github.com/acme/repo");
    assert!(p.allow_matches(&base.base_identity()));

    let mut aliased = crate::source::parse_spec("github:acme/repo").unwrap();
    aliased.apply_alias(Some("myalias".into()));
    assert_eq!(aliased.name, "github.com/acme/repo@myalias");
    assert!(p.allow_matches(&aliased.base_identity()));

    let link =
        crate::source::parse_spec("https://github.com/acme/repo/tree/main/skills/foo").unwrap();
    assert_eq!(link.name, "github.com/acme/repo#skills/foo");
    assert!(p.allow_matches(&link.base_identity()));

    let mut composed =
        crate::source::parse_spec("https://github.com/acme/repo/tree/main/skills/foo").unwrap();
    composed.apply_alias(Some("myalias".into()));
    assert_eq!(composed.name, "github.com/acme/repo#skills/foo@myalias");
    assert!(p.allow_matches(&composed.base_identity()));

    // A repo genuinely outside the allowlist is refused in every form.
    let other = crate::source::parse_spec("github:other/repo").unwrap();
    assert!(!p.allow_matches(&other.base_identity()));
    let mut other_aliased = crate::source::parse_spec("github:other/repo").unwrap();
    other_aliased.apply_alias(Some("myalias".into()));
    assert!(!p.allow_matches(&other_aliased.base_identity()));
}

// POL-68: `allow_matches` is a verbatim matcher. Passing it an extended
// instance identity does NOT match the base pattern -- the truncation it
// used to perform is gone, because a string scan for the first `#`/`@`
// cannot tell a suffix marker from the same character inside an `owner` or
// `repo`. Callers must pass `Source::base_identity()`; a caller that forgets
// fails closed (refuses) rather than open.
// spec: POL-68
#[test]
fn allow_matches_is_verbatim_and_never_truncates() {
    // An exact pattern, so nothing can match by wildcard coincidence.
    let text = r#"
[sources]
allow = ["github.com/acme/repo"]
"#;
    let p = parse(text).unwrap();
    assert!(p.allow_matches("github.com/acme/repo"));
    assert!(!p.allow_matches("github.com/acme/repo@myalias"));
    assert!(!p.allow_matches("github.com/acme/repo#skills/foo"));
    assert!(!p.allow_matches("github.com/acme/repo#skills/foo@myalias"));
    // Note that a wildcard pattern over the repo segment
    // (`github.com/acme/*`) does match `repo@myalias`, because `@` is an
    // ordinary character inside a segment. That is correct and is exactly
    // why the base identity must be chosen by the caller rather than
    // guessed at here: `*` is the policy author's explicit decision to
    // admit any repo under `acme`, including one whose name contains `@`.
    let wild = parse(
        r#"
[sources]
allow = ["github.com/acme/*"]
"#,
    )
    .unwrap();
    assert!(wild.allow_matches("github.com/acme/repo@myalias"));
    // But a `#path` suffix adds a segment, so it never matches a
    // three-segment pattern.
    assert!(!wild.allow_matches("github.com/acme/repo#skills/foo"));
}

// POL-68: the bypass the structural derivation closes. A source whose
// `repo` legitimately contains `@` must not reduce to a shorter, allowed
// identity, and one that matches an `allow` entry verbatim must not be
// refused. Both are driven through `parse_spec` so the identity is built
// exactly as production builds it.
// spec: POL-68
// spec: STO-64
#[test]
fn marker_bearing_identities_neither_widen_nor_narrow_the_allowlist() {
    // The widening direction is now closed twice over. STO-64 refuses a
    // `repo` carrying `@` at parse time, so the `blessed@evil` shape can no
    // longer reach the allowlist at all; this asserts that outer layer.
    let p = parse(
        r#"
[sources]
allow = ["local/parent/blessed"]
"#,
    )
    .unwrap();
    assert!(
        crate::source::parse_spec("/src/parent/blessed@evil").is_err(),
        "a repo name carrying the alias marker is refused before matching"
    );
    // The genuinely allowed repo still matches.
    let ok = crate::source::parse_spec("/src/parent/blessed").unwrap();
    assert!(p.allow_matches(&ok.base_identity()));
    // And the inner layer stands on its own: even handed the identity
    // directly, verbatim matching does not truncate it down to the allowed
    // one. This is what keeps POL-68 load-bearing if a marker ever becomes
    // reachable in an identity segment again.
    assert!(!p.allow_matches("local/parent/blessed@evil"));

    // The narrowing direction is still reachable and must not regress: an
    // `owner` legitimately containing `@` stays legal (STO-64) and matches a
    // wildcard over that segment rather than being truncated away.
    let p2 = parse(
        r#"
[sources]
allow = ["local/*/agents"]
"#,
    )
    .unwrap();
    let versioned = crate::source::parse_spec("/src/proj@v2/agents").unwrap();
    assert_eq!(versioned.owner, "proj@v2");
    assert!(p2.allow_matches(&versioned.base_identity()));
}

// POL-68: `glob_match`, the shared low-level matcher, treats `#`/`@` as
// ordinary characters in both arguments. Nothing in the matching path
// ascribes meaning to them, so an `allow` pattern naming a literal marker
// matches only an identity carrying the same literal marker.
// spec: POL-68
#[test]
fn glob_match_performs_no_truncation_itself() {
    assert!(glob_match(
        "github.com/acme/repo@pinned",
        "github.com/acme/repo@pinned"
    ));
    assert!(!glob_match(
        "github.com/acme/repo@pinned",
        "github.com/acme/repo"
    ));
    assert!(glob_match(
        "github.com/acme/repo#skills/foo",
        "github.com/acme/repo#skills/foo"
    ));
}

// POL-31/POL-68: validate_at's lock-vs-auto_meld check matches on the
// parsed source's structural base identity, the same form every runtime
// gate uses, so a shorthand auto-meld entry validates against a
// host-qualified pattern.
// spec: POL-68
// spec: POL-31
#[test]
fn lock_matches_auto_meld_on_structural_base_identity() {
    let text = r#"
[sources]
lock = true
allow = ["github.com/acme/*"]
[[sources.auto-meld]]
repo = "acme/baseline"
"#;
    assert!(parse(text).is_ok());
}

// POL-10: a partial-segment `*` matches within the segment only.
// spec: POL-10
#[test]
fn allow_matches_partial_segment() {
    let text = r#"
[sources]
allow = ["github.com/acme/agent-*"]
"#;
    let p = parse(text).unwrap();
    assert!(p.allow_matches("github.com/acme/agent-baseline"));
    assert!(p.allow_matches("github.com/acme/agent-"));
    assert!(!p.allow_matches("github.com/acme/baseline"));
    // The `*` cannot swallow a `/` to reach into another segment.
    assert!(!p.allow_matches("github.com/acme/agent-x/y"));
}

// spec: POL-10 STO-104
#[test]
fn a_pattern_compares_the_host_without_letter_case() {
    let text = r#"
[sources]
allow = ["GitHub.com/acme/*"]
"#;
    let p = parse(text).unwrap();
    assert!(p.allow_matches("github.com/acme/lib"));
    assert!(p.allow_matches("GITHUB.com/acme/lib"));
    assert!(!p.allow_matches("github.com/Acme/lib"));
}

// POL-21: with pinned = true, every auto-meld entry must declare a tag or ref;
// an unpinned or follow_branch entry makes the policy invalid.
// spec: POL-21
#[test]
fn pinned_requires_tag_or_ref() {
    // Unpinned (default branch) entry is rejected.
    let unpinned = r#"
[sources]
pinned = true
[[sources.auto-meld]]
repo = "github.com/acme/a"
"#;
    let err = parse(unpinned).unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(reason.contains("github.com/acme/a"), "reason: {reason}");
            assert!(
                reason.contains("tag, ref, or exact version"),
                "reason: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }

    // follow_branch is also rejected under pinned.
    let branch = r#"
[sources]
pinned = true
[[sources.auto-meld]]
repo = "github.com/acme/a"
follow-branch = "main"
"#;
    assert!(matches!(
        parse(branch).unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));

    // All entries pinned (tag/ref) => accepted.
    let ok = r#"
[sources]
pinned = true
[[sources.auto-meld]]
repo = "github.com/acme/a"
tag = "v1.0.0"
[[sources.auto-meld]]
repo = "github.com/acme/b"
ref = "9f3a1c2e"
"#;
    assert!(parse(ok).is_ok());
}

// spec: VER-101
#[test]
fn auto_meld_accepts_a_version_range_on_ver_100_terms() {
    let entry = |range: &str| {
        format!("[[sources.auto-meld]]\nrepo = \"github.com/acme/a\"\nversion = \"{range}\"\n")
    };
    let p = parse(&entry("^1.2")).unwrap();
    match &p.auto_meld()[0].pin {
        Pin::Version(vp) => assert_eq!(vp.range, "^1.2"),
        other => panic!("expected a version pin, got {other:?}"),
    }

    // A range that does not parse fails the policy at parse time.
    assert!(matches!(
        parse(&entry("not-a-range")).unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));
    // A version is one pin of the at-most-one rule.
    let two =
        "[[sources.auto-meld]]\nrepo = \"github.com/acme/a\"\ntag = \"v1\"\nversion = \"^1\"\n";
    assert!(matches!(
        parse(two).unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));

    // Under pinned, an exact version passes; a range needs allow-version-ranges.
    let pinned = |range: &str, ranges: bool| {
        format!(
            "[sources]\npinned = true\nallow-version-ranges = {ranges}\n{}",
            entry(range)
        )
    };
    assert!(parse(&pinned("=1.2.3", false)).is_ok());
    assert!(matches!(
        parse(&pinned("^1", false)).unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));
    let p = parse(&pinned("^1", true)).unwrap();
    assert!(p.allow_version_ranges());
}

// POL-30: auto_meld parses repo plus each pin variant into AutoMeld correctly.
// spec: POL-30
#[test]
fn auto_meld_parses_each_pin_variant() {
    let text = r#"
[[sources.auto-meld]]
repo = "github.com/acme/tagged"
tag = "v1.4.0"

[[sources.auto-meld]]
repo = "github.com/acme/reffed"
ref = "9f3a1c2e"

[[sources.auto-meld]]
repo = "github.com/acme/branched"
follow-branch = "release"

[[sources.auto-meld]]
repo = "github.com/acme/floating"
"#;
    let p = parse(text).unwrap();
    let am = p.auto_meld();
    assert_eq!(am.len(), 4);
    assert_eq!(
        am[0],
        AutoMeld {
            repo: "github.com/acme/tagged".into(),
            pin: Pin::Tag("v1.4.0".into()),
            install: false,
            run_build_hooks: false,
        }
    );
    assert_eq!(
        am[1],
        AutoMeld {
            repo: "github.com/acme/reffed".into(),
            pin: Pin::Ref("9f3a1c2e".into()),
            install: false,
            run_build_hooks: false,
        }
    );
    assert_eq!(
        am[2],
        AutoMeld {
            repo: "github.com/acme/branched".into(),
            pin: Pin::FollowBranch("release".into()),
            install: false,
            run_build_hooks: false,
        }
    );
    assert_eq!(
        am[3],
        AutoMeld {
            repo: "github.com/acme/floating".into(),
            pin: Pin::DefaultBranch,
            install: false,
            run_build_hooks: false,
        }
    );
}

// The spellings before 1.0 still parse, and one key given both ways is invalid.
// spec: POL-81
#[test]
fn underscored_auto_meld_keys_are_still_read() {
    let old = "[[sources.auto_meld]]\nrepo = \"github.com/acme/a\"\nfollow_branch = \"release\"\n";
    let new = "[[sources.auto-meld]]\nrepo = \"github.com/acme/a\"\nfollow-branch = \"release\"\n";
    let entries = |text: &str| parse(text).unwrap().auto_meld().to_vec();
    assert_eq!(entries(old).len(), 1);
    assert_eq!(entries(old), entries(new));

    for both in [
        format!("{old}\n{new}"),
        format!("{new}follow_branch = \"main\"\n"),
    ] {
        let err = parse(&both).unwrap_err();
        assert!(
            matches!(err, MindError::InvalidPolicy { .. }),
            "{both}\n{err:?}"
        );
    }
}

// POL-31: with lock = true, every auto-meld repo must satisfy allow, matched
// on its parsed `host/owner/repo` identity (so a shorthand spec validates
// against a host-qualified pattern). One outside is invalid; an all-matching
// set is accepted.
// spec: POL-31
#[test]
fn lock_requires_auto_meld_in_allow() {
    let outside = r#"
[sources]
lock = true
allow = ["github.com/acme/*"]
[[sources.auto-meld]]
repo = "other/x"
"#;
    let err = parse(outside).unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(reason.contains("other/x"), "reason: {reason}");
            assert!(reason.contains("allow"), "reason: {reason}");
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }

    // A shorthand spec (`acme/baseline`) parses to identity
    // `github.com/acme/baseline`, which matches the host-qualified pattern.
    let inside = r#"
[sources]
lock = true
allow = ["github.com/acme/*"]
[[sources.auto-meld]]
repo = "acme/baseline"
"#;
    assert!(parse(inside).is_ok());
}

// POL-4: an empty/minimal policy parses, validates, and reports all controls
// off by default.
// spec: POL-4
#[test]
fn empty_policy_has_controls_off() {
    let p = parse("").unwrap();
    assert!(!p.lock());
    assert!(!p.pinned());
    assert!(!p.lobes_lock());
    assert!(p.auto_meld().is_empty());
    assert!(p.lobes_targets().is_empty());
    assert!(p.allow().is_empty());
    // POL-51: absent [binary].self-update defaults to Allowed.
    assert_eq!(p.self_update_control(), &SelfUpdateControl::Allowed);
    // POL-57: absent allow-local defaults to true (existing behavior preserved).
    assert!(p.allow_local());
    assert!(p.allow_accept_hooks());
}

// POL-56: allow-local = false parses and the accessor reflects it.
// POL-57: allow-local = true (explicit) is the same as absent (true).
// spec: POL-56
// spec: POL-57
#[test]
fn allow_local_parses_correctly() {
    // Explicit false.
    let p = parse("[sources]\nallow-local = false\n").unwrap();
    assert!(!p.allow_local());

    // Explicit true.
    let p = parse("[sources]\nallow-local = true\n").unwrap();
    assert!(p.allow_local());

    // Absent defaults to true.
    let p = parse("[sources]\nlock = true\n").unwrap();
    assert!(p.allow_local());
}

// spec: POL-70 POL-71
#[test]
fn allow_insecure_transport_parses_and_defaults_to_true() {
    let p = parse("[sources]\nallow-insecure-transport = false\n").unwrap();
    assert!(!p.allow_insecure_transport());
    let p = parse("[sources]\nallow-insecure-transport = true\n").unwrap();
    assert!(p.allow_insecure_transport());
    let p = parse("[sources]\nlock = true\n").unwrap();
    assert!(p.allow_insecure_transport(), "absent must default to true");
    let p = parse("").unwrap();
    assert!(
        p.allow_insecure_transport(),
        "empty policy must default to true"
    );
}

// POL-51/POL-54: [binary].self-update absent or true -> Allowed.
// spec: POL-51
// spec: POL-54
#[test]
fn binary_self_update_absent_or_true_is_allowed() {
    // Absent [binary] table.
    let p = parse("").unwrap();
    assert_eq!(p.self_update_control(), &SelfUpdateControl::Allowed);

    // Explicit true.
    let p = parse("[binary]\nself-update = true\n").unwrap();
    assert_eq!(p.self_update_control(), &SelfUpdateControl::Allowed);
}

// POL-52: [binary].self-update = false disables evolve.
// spec: POL-52
#[test]
fn binary_self_update_false_is_disabled() {
    let p = parse("[binary]\nself-update = false\n").unwrap();
    assert_eq!(p.self_update_control(), &SelfUpdateControl::Disabled);
}

// POL-53: [binary].self-update = "<version>" pins evolve to that version.
// spec: POL-53
#[test]
fn binary_self_update_version_string_is_pinned() {
    let p = parse("[binary]\nself-update = \"0.14.0\"\n").unwrap();
    assert_eq!(
        p.self_update_control(),
        &SelfUpdateControl::Pinned("0.14.0".to_string())
    );

    // Leading 'v' is stripped.
    let p = parse("[binary]\nself-update = \"v1.2.3\"\n").unwrap();
    assert_eq!(
        p.self_update_control(),
        &SelfUpdateControl::Pinned("1.2.3".to_string())
    );
}

// POL-53/POL-5: an invalid version string in [binary].self-update is a
// hard parse error (fail closed).
// spec: POL-53
// spec: POL-5
#[test]
fn binary_self_update_invalid_version_string_is_error() {
    // Non-numeric component.
    let err = parse("[binary]\nself-update = \"not-a-version\"\n").unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(
                reason.contains("not a valid version string"),
                "reason: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }

    // Empty string.
    let err = parse("[binary]\nself-update = \"\"\n").unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "empty version must be invalid: {err:?}"
    );

    // Trailing dot.
    let err = parse("[binary]\nself-update = \"1.2.\"\n").unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "trailing dot must be invalid: {err:?}"
    );
}

// POL-5: [binary] with an unknown key is rejected (deny_unknown_fields).
// spec: POL-5
#[test]
fn binary_unknown_key_is_error() {
    let err = parse("[binary]\nauto-update = true\n").unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "unknown [binary] key must be rejected: {err:?}"
    );
}

// load_file with a real temp file round-trips through the filesystem seam.
// spec: POL-30
#[test]
fn load_file_reads_a_real_file() {
    let dir = std::env::temp_dir();
    let path = dir.join(format!("mind-policy-test-{}.toml", std::process::id()));
    std::fs::write(&path, "[lobes]\nlock = true\ntargets = [\"~/.claude\"]\n").unwrap();
    let p = load_file(&path).unwrap();
    std::fs::remove_file(&path).ok();
    assert!(p.lobes_lock());
    assert_eq!(p.lobes_targets(), &["~/.claude".to_string()]);
}

// ---- gap-closing tests ------------------------------------------------

// POL-1/POL-2: the locate seam is the only pure surface for the system/env
// precedence. The real `load()` consults the actual per-OS system path
// (`/etc`, `%PROGRAMDATA%`) and the process environment, neither of which is
// safely manipulable from a hermetic unit test. `locate_with` takes both
// inputs explicitly and contains the entire precedence decision (load() does
// nothing but compute existence and forward to it), so exercising every
// combination here is a complete test of the precedence behavior. Confirming
// the seam is sufficient: load() adds only `Path::exists` + a read, which the
// load_file/parse tests already cover.
// spec: POL-1
// spec: POL-2
#[test]
fn locate_with_is_the_complete_precedence_surface() {
    let system = Path::new("/etc/mind/policy.toml");
    let env = Path::new("/tmp/x.toml");
    // Exhaustive truth table over (system?, env?).
    assert_eq!(locate_with(None, None), None);
    assert_eq!(locate_with(None, Some(env)), Some(env.to_path_buf()));
    assert_eq!(locate_with(Some(system), None), Some(system.to_path_buf()));
    // Both present: system wins, env never consulted.
    assert_eq!(
        locate_with(Some(system), Some(env)),
        Some(system.to_path_buf())
    );
}

// POL-2/POL-4: `locate_existing` honors only files that exist. A set-but-missing
// `$MIND_POLICY_FILE` resolves to no policy (inert), not a hard error, so a stale
// env path never fails a command (and never makes concurrent tests flaky).
// Pure over real temp files; touches no process env or system path.
// spec: POL-2
// spec: POL-4
#[test]
fn locate_existing_ignores_missing_files() {
    let dir = std::env::temp_dir();
    let present = dir.join(format!("mind-policy-present-{}.toml", std::process::id()));
    std::fs::write(&present, "").unwrap();
    let missing = dir.join(format!("mind-policy-missing-{}.toml", std::process::id()));
    let _ = std::fs::remove_file(&missing);
    let absent_system = dir.join(format!("mind-policy-no-system-{}.toml", std::process::id()));
    let _ = std::fs::remove_file(&absent_system);

    // A set-but-missing env path with no system file => no policy.
    assert_eq!(locate_existing(&absent_system, Some(&missing)), None);
    // An existing env path (no system file) => that path.
    assert_eq!(
        locate_existing(&absent_system, Some(&present)),
        Some(present.clone())
    );
    // An existing system path wins over the env path (POL-1/POL-2 precedence).
    assert_eq!(
        locate_existing(&present, Some(&present)),
        Some(present.clone())
    );
    // No env set, no system file => no policy.
    assert_eq!(locate_existing(&absent_system, None), None);
    // Nor under a path whose parent is a file.
    assert_eq!(locate_existing(&present.join("policy.toml"), None), None);
    std::fs::remove_file(&present).ok();
}

/// A policy that is there but cannot be reached is in effect, so loading it
/// fails, rather than read as "no policy".
#[cfg(unix)]
#[test]
fn a_policy_that_cannot_be_reached_is_in_effect() {
    // spec: POL-75
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("mind-policy-hidden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("closed")).unwrap();
    let absent = dir.join("absent.toml");

    let dangling = dir.join("dangling.toml");
    std::os::unix::fs::symlink(dir.join("nowhere"), &dangling).unwrap();
    assert_eq!(
        locate_existing(&dangling, Some(&absent)),
        Some(dangling.clone())
    );
    assert!(load_file(&dangling).is_err());

    // SAFETY: geteuid has no preconditions and cannot fail. Root can search
    // any directory.
    if unsafe { libc::geteuid() } != 0 {
        let hidden = dir.join("closed/policy.toml");
        std::fs::write(&hidden, "[sources]\nlock = true\n").unwrap();
        let mode = |m| {
            std::fs::set_permissions(dir.join("closed"), std::fs::Permissions::from_mode(m))
                .unwrap();
        };
        mode(0o000);
        let (as_system, as_env) = (
            locate_existing(&hidden, None),
            locate_existing(&absent, Some(&hidden)),
        );
        let loaded = load_file(&hidden);
        mode(0o755);
        assert_eq!(as_system, Some(hidden.clone()));
        assert_eq!(as_env, Some(hidden));
        assert!(loaded.is_err());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// POL-10: `glob_match` directly, asserting `*` never crosses a `/` and that
// segment counts must align. These hit the matcher at its own seam so the
// boundary cases are unambiguous about which layer rejects them.
// spec: POL-10
#[test]
fn glob_match_segment_count_alignment() {
    // More pattern segments than identity segments => no match.
    assert!(!glob_match("a/b/c", "a/b"));
    // Fewer pattern segments than identity segments => no match.
    assert!(!glob_match("a/b", "a/b/c"));
    // A lone `*` is a single segment and cannot span the whole identity.
    assert!(!glob_match("*", "a/b"));
    assert!(glob_match("*", "anything"));
    // Equal segment counts with per-segment wildcards.
    assert!(glob_match("*/*/*", "github.com/acme/repo"));
    assert!(!glob_match("*/*", "github.com/acme/repo"));
    // A `*` segment never swallows a `/`.
    assert!(!glob_match("github.com/*", "github.com/acme/repo"));
}

// POL-10: `segment_match` edge cases - leading/trailing `*`, multiple `*` in
// one segment, and empty pattern vs empty segment. These are the boundaries
// the backtracking matcher is most likely to mishandle.
// spec: POL-10
#[test]
fn segment_match_wildcard_edges() {
    // Empty pattern matches only the empty segment.
    assert!(segment_match("", ""));
    assert!(!segment_match("", "x"));
    // A lone `*` matches anything including empty.
    assert!(segment_match("*", ""));
    assert!(segment_match("*", "anything"));
    // Leading `*`.
    assert!(segment_match("*baseline", "agent-baseline"));
    assert!(segment_match("*baseline", "baseline"));
    assert!(!segment_match("*baseline", "baseline-x"));
    // Trailing `*`.
    assert!(segment_match("agent-*", "agent-baseline"));
    assert!(segment_match("agent-*", "agent-"));
    assert!(!segment_match("agent-*", "baseline"));
    // Multiple `*` in one segment, with required literals between/around.
    assert!(segment_match("a*b*c", "axbyc"));
    assert!(segment_match("a*b*c", "abc"));
    assert!(segment_match("*a*", "xay"));
    assert!(!segment_match("a*b*c", "axby"));
    // Adjacent stars collapse and still anchor the trailing literal.
    assert!(segment_match("a**c", "axyzc"));
    assert!(!segment_match("a**c", "axyz"));
    // A literal that cannot be satisfied even with backtracking.
    assert!(!segment_match("*z", "abc"));
}

// POL-10: a `*` wildcard matches a multibyte Unicode run within a segment,
// and a multibyte literal must match exactly. Guards against any byte- vs
// char-indexing assumption in the matcher.
// spec: POL-10
#[test]
fn segment_match_unicode() {
    assert!(segment_match("café-*", "café-baseline"));
    assert!(segment_match("*-café", "acme-café"));
    assert!(segment_match("*", "日本語"));
    assert!(segment_match("日*語", "日本語"));
    assert!(!segment_match("café", "cafe"));
    // Through the public allow path with a Unicode owner segment.
    let p = parse("[sources]\nallow = [\"github.com/café/*\"]\n").unwrap();
    assert!(p.allow_matches("github.com/café/repo"));
    assert!(!p.allow_matches("github.com/cafe/repo"));
}

// POL-5: deny_unknown_fields must fire on EACH nested table, not just the
// top level. An unknown key under [sources], under [lobes], and under an
// [[sources.auto-meld]] entry each fail closed.
// spec: POL-5
#[test]
fn deny_unknown_fields_on_each_table() {
    // Top-level unknown table.
    assert!(matches!(
        parse("[bogus]\nx = 1\n").unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));
    // Unknown key under [sources].
    assert!(matches!(
        parse("[sources]\nalloww = []\n").unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));
    // Unknown key under [lobes].
    assert!(matches!(
        parse("[lobes]\nlocked = true\n").unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));
    // Unknown key under an [[sources.auto-meld]] entry.
    let am = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
branch = "main"
"#;
    assert!(matches!(
        parse(am).unwrap_err(),
        MindError::InvalidPolicy { .. }
    ));
}

// POL-21/POL-31: when both pinned and lock are true and an entry violates
// both invariants, validate runs pinned first and returns the deterministic,
// clearly-named pinned error (not the lock one). The error is stable across
// runs (no ordering nondeterminism).
// spec: POL-21
// spec: POL-31
#[test]
fn pinned_and_lock_violation_is_deterministic() {
    // `other/x` is both unpinned (POL-21) and outside allow (POL-31).
    let text = r#"
[sources]
pinned = true
lock = true
allow = ["github.com/acme/*"]
[[sources.auto-meld]]
repo = "github.com/other/x"
"#;
    // Run repeatedly to catch any nondeterminism.
    for _ in 0..5 {
        match parse(text).unwrap_err() {
            MindError::InvalidPolicy { reason, .. } => {
                assert!(reason.contains("github.com/other/x"), "reason: {reason}");
                // Pinned check is evaluated first, so its message wins.
                assert!(
                    reason.contains("tag, ref, or exact version"),
                    "expected the pinned error to win deterministically: {reason}"
                );
                assert!(
                    reason.contains("pinned"),
                    "names the offending control: {reason}"
                );
            }
            other => panic!("expected InvalidPolicy, got {other:?}"),
        }
    }
}

// POL-21/POL-31: pinned + lock together with NO auto_meld entries is a valid
// policy (the invariants are vacuously satisfied).
// spec: POL-21
// spec: POL-31
#[test]
fn pinned_and_lock_with_no_auto_meld_is_valid() {
    let text = r#"
[sources]
pinned = true
lock = true
allow = ["github.com/acme/*"]
"#;
    let p = parse(text).unwrap();
    assert!(p.pinned());
    assert!(p.lock());
    assert!(p.auto_meld().is_empty());
    // validate() (the public, system-path-attributed entry point) also passes.
    assert!(p.validate().is_ok());
}

// POL-5: InvalidPolicy attributes the failure to the offending file for both
// parse-time (unknown key) and validate-time (invariant) failures.
// spec: POL-5
#[test]
fn invalid_policy_names_the_file() {
    let path = Path::new("/org/policies/acme.toml");
    // Parse failure (unknown key) carries the path.
    match parse_str("[sources]\nnope = 1\n", path).unwrap_err() {
        MindError::InvalidPolicy { path: p, .. } => {
            assert_eq!(p, "/org/policies/acme.toml");
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }
    // Validate failure (pinned invariant) carries the same path.
    let unpinned = r#"
[sources]
pinned = true
[[sources.auto-meld]]
repo = "github.com/acme/a"
"#;
    match parse_str(unpinned, path).unwrap_err() {
        MindError::InvalidPolicy { path: p, reason } => {
            assert_eq!(p, "/org/policies/acme.toml");
            assert!(reason.contains("github.com/acme/a"), "reason: {reason}");
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }
    // The two-pins parse-time normalization error is likewise attributed.
    let two = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
tag = "v1"
ref = "abc"
"#;
    match parse_str(two, path).unwrap_err() {
        MindError::InvalidPolicy { path: p, .. } => {
            assert_eq!(p, "/org/policies/acme.toml");
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }
}

// POL-30: a policy mixing every pin shape round-trips so each maps to the
// right Pin, and the entries preserve declaration order. Complements
// auto_meld_parses_each_pin_variant by mixing the variants and asserting
// order-sensitive identity.
// spec: POL-30
#[test]
fn auto_meld_mixed_pins_round_trip_in_order() {
    let text = r#"
[[sources.auto-meld]]
repo = "github.com/acme/floating"

[[sources.auto-meld]]
repo = "github.com/acme/branched"
follow-branch = "release"

[[sources.auto-meld]]
repo = "github.com/acme/reffed"
ref = "9f3a1c2e"

[[sources.auto-meld]]
repo = "github.com/acme/tagged"
tag = "v2.0.0"
"#;
    let p = parse(text).unwrap();
    let expected = vec![
        AutoMeld {
            repo: "github.com/acme/floating".into(),
            pin: Pin::DefaultBranch,
            install: false,
            run_build_hooks: false,
        },
        AutoMeld {
            repo: "github.com/acme/branched".into(),
            pin: Pin::FollowBranch("release".into()),
            install: false,
            run_build_hooks: false,
        },
        AutoMeld {
            repo: "github.com/acme/reffed".into(),
            pin: Pin::Ref("9f3a1c2e".into()),
            install: false,
            run_build_hooks: false,
        },
        AutoMeld {
            repo: "github.com/acme/tagged".into(),
            pin: Pin::Tag("v2.0.0".into()),
            install: false,
            run_build_hooks: false,
        },
    ];
    assert_eq!(p.auto_meld(), expected.as_slice());
}

// error.rs: smoke-test the Display formatting of the policy error variants so
// a change to an `#[error(...)]` template is caught. InvalidPolicy is the
// policy-core error (POL-5 fail-closed message); SourceNotAllowed and
// UnpinnedSourceForbidden have no core POL ID in this shard (their enforcement
// is POL-11/POL-20, owned by sibling shards), so they are asserted without a
// spec cite.
// spec: POL-5
#[test]
fn invalid_policy_display() {
    let e = MindError::InvalidPolicy {
        path: "/etc/mind/policy.toml".into(),
        reason: "auto-meld entry 'x' must declare a tag or ref".into(),
    };
    assert_eq!(
        e.to_string(),
        "invalid managed policy at /etc/mind/policy.toml: \
             auto-meld entry 'x' must declare a tag or ref"
    );
}

#[test]
fn enforcement_error_display() {
    let not_allowed = MindError::SourceNotAllowed {
        identity: "gitlab.com/x/y".into(),
    };
    assert_eq!(
        not_allowed.to_string(),
        "source 'gitlab.com/x/y' is not permitted by the managed policy's allowlist"
    );

    let unpinned = MindError::UnpinnedSourceForbidden {
        identity: "github.com/acme/a".into(),
    };
    assert_eq!(
        unpinned.to_string(),
        "source 'github.com/acme/a' must be pinned to a tag, ref, or exact version: \
             the managed policy forbids a floating pin"
    );
}

// POL-40: a [lobes].targets entry that is empty or all-whitespace must be
// rejected at validation time (fail closed) so an empty string never silently
// resolves to the current working directory in Paths::agent_homes.
// spec: POL-40
#[test]
fn lobes_targets_empty_entry_is_invalid() {
    // Literally empty string entry.
    let empty = r#"
[lobes]
targets = [""]
"#;
    let err = parse(empty).unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(
                reason.contains("empty or whitespace"),
                "reason should name the problem: {reason}"
            );
            assert!(
                reason.contains("[lobes].targets"),
                "reason should name the field: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }

    // Whitespace-only entry.
    let whitespace = "[lobes]\ntargets = [\"   \"]\n";
    let err = parse(whitespace).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "whitespace-only target must also be rejected: {err:?}"
    );

    // Mixed list: one valid entry, one empty - still rejected.
    let mixed = "[lobes]\ntargets = [\"~/.claude\", \"\"]\n";
    let err = parse(mixed).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "mixed list with an empty entry must be rejected: {err:?}"
    );

    // A normal, non-empty target passes validation.
    let ok = "[lobes]\ntargets = [\"~/.claude\"]\n";
    let p = parse(ok).expect("non-empty target must be valid");
    assert_eq!(p.lobes_targets(), &["~/.claude".to_string()]);

    // Multiple valid targets also pass.
    let multi = "[lobes]\ntargets = [\"~/.claude\", \"/opt/agent-home\"]\n";
    let p = parse(multi).expect("multiple non-empty targets must be valid");
    assert_eq!(p.lobes_targets().len(), 2);
}

// POL-33: auto_meld pin values are passed through validate_ref_value (DSC-66).
// A leading `-` (injection via option-like value), whitespace, and `..` (git
// range syntax) are all rejected as an invalid policy.
// spec: POL-33
#[test]
fn pin_values_are_validated_against_ref_rules() {
    // Leading dash is rejected (looks like a git option).
    let leading_dash = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
tag = "--upload-pack=/tmp/evil"
"#;
    let err = parse(leading_dash).unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(
                reason.contains("--upload-pack=/tmp/evil"),
                "reason should quote the hostile value: {reason}"
            );
            assert!(
                reason.contains("github.com/acme/a"),
                "reason should name the entry: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }

    // Whitespace in a tag is rejected.
    let with_space = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
tag = "v1 0"
"#;
    let err = parse(with_space).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "whitespace in tag must be rejected: {err:?}"
    );

    // `..` range syntax in a ref is rejected.
    let with_range = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
ref = "HEAD..evil"
"#;
    let err = parse(with_range).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "'..' in ref must be rejected: {err:?}"
    );

    // Leading dash in follow_branch is rejected.
    let dash_branch = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
follow-branch = "-bad-branch"
"#;
    let err = parse(dash_branch).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "leading dash in follow_branch must be rejected: {err:?}"
    );

    // Empty pin value is rejected.
    let empty_tag = "[[sources.auto-meld]]\nrepo = \"github.com/acme/a\"\ntag = \"\"\n";
    let err = parse(empty_tag).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "empty tag must be rejected: {err:?}"
    );

    // Normal values are accepted.
    let ok = r#"
[[sources.auto-meld]]
repo = "github.com/acme/a"
tag = "v1.4.0"

[[sources.auto-meld]]
repo = "github.com/acme/b"
ref = "9f3a1c2edeadbeef"

[[sources.auto-meld]]
repo = "github.com/acme/c"
follow-branch = "main"
"#;
    assert!(parse(ok).is_ok(), "normal pin values must be accepted");
}

// ----- POL-61/62/63: min-mind-version gate --------------------------------

// POL-62: a policy declaring min-mind-version higher than the running binary
// returns a clear "run `mind evolve`" error rather than an opaque unknown-field error.
// POL-61: the check fires before the strict deny_unknown_fields parse.
// spec: POL-61
// spec: POL-62
#[test]
fn min_mind_version_too_high_is_clear_error() {
    // Unknown key alongside min-mind-version ensures the test confirms the
    // gate fires BEFORE the strict parse would reject the unknown key.
    let text = "min-mind-version = \"999.0.0\"\n[sources]\nlock = true\n";
    let path = Path::new("test-policy.toml");
    let err = parse_str(text, path).unwrap_err();
    match err {
        MindError::InvalidPolicy { path: p, reason } => {
            assert_eq!(p, "test-policy.toml");
            assert!(
                reason.contains("requires mind >="),
                "must name the gate: {reason}"
            );
            assert!(
                reason.contains("999.0.0"),
                "must name the required version: {reason}"
            );
            assert!(
                reason.contains("mind evolve"),
                "must tell the user to run `mind evolve`: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }
}

// POL-61: the phase-1 version gate fires BEFORE the phase-2 strict
// deny_unknown_fields parse. A policy that declares BOTH a too-high
// min-mind-version AND an unknown key (which the strict parse would reject)
// must surface the version error, not the unknown-field error. This is the
// core correctness claim of the two-phase parse: an old binary reading a
// newer-schema policy gets "run `mind evolve`", never an opaque unknown-field
// error on whatever new key the newer schema introduced.
// spec: POL-61
// spec: POL-62
#[test]
fn min_mind_version_gate_beats_unknown_field_error() {
    // `[future]` is an unknown top-level table; the strict parse rejects it.
    // The version gate must win regardless.
    let text = "min-mind-version = \"999.0.0\"\n[future]\nunknown-key = 1\n";
    let err = parse_str(text, Path::new("test-policy.toml")).unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(
                reason.contains("requires mind >=") && reason.contains("999.0.0"),
                "version gate must win over the unknown-field error: {reason}"
            );
            assert!(
                !reason.contains("unknown field") && !reason.contains("future"),
                "must NOT be the strict-parse unknown-field error: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }

    // Same claim with an unknown key inside a KNOWN table ([sources]): the
    // version gate still fires first, before deny_unknown_fields on [sources].
    let nested = "min-mind-version = \"999.0.0\"\n[sources]\nbogus-key = true\n";
    match parse_str(nested, Path::new("test-policy.toml")).unwrap_err() {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(
                reason.contains("requires mind >="),
                "version gate must win over a nested unknown-field error: {reason}"
            );
            assert!(
                !reason.contains("unknown field") && !reason.contains("bogus-key"),
                "must not be the unknown-field error: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }
}

// POL-62: min-mind-version equal to the running binary is accepted (>= check).
// spec: POL-62
#[test]
fn min_mind_version_equal_to_current_is_accepted() {
    // `min-mind-version` must be dotted numeric (DSC-40), and between
    // releases the running binary carries a `-dev` pre-release suffix, so
    // compare against the numeric base of the running version rather than
    // the raw string. `version_at_least` strips a trailing `-suffix` from
    // each component before parsing (H1), so `0.22.1-dev` compares equal
    // to its own numeric base `0.22.1` for any dev patch number, not just
    // `.0`. This asserts the `>=` equality boundary (POL-62).
    let current = env!("CARGO_PKG_VERSION");
    let base = current.split('-').next().unwrap();
    let text = format!("min-mind-version = \"{base}\"\n[sources]\nlock = true\n");
    parse_str(&text, Path::new("test-policy.toml"))
        .expect("version == running binary must be accepted");
}

// POL-61: a min-mind-version lower than the running binary is silently OK.
// spec: POL-61
#[test]
fn min_mind_version_lower_than_current_is_accepted() {
    let text = "min-mind-version = \"0.0.1\"\n";
    parse_str(text, Path::new("test-policy.toml"))
        .expect("version < running binary must be accepted");
}

// POL-61: min-mind-version absent means no gate (POL-4 inert).
// spec: POL-61
#[test]
fn min_mind_version_absent_is_fine() {
    let text = "[sources]\nlock = true\n";
    parse_str(text, Path::new("test-policy.toml"))
        .expect("absent min-mind-version must be accepted");
}

// POL-63: an invalid version string in min-mind-version fails closed at
// policy parse, consistent with POL-5.
// spec: POL-63
#[test]
fn min_mind_version_invalid_string_fails_closed() {
    // Non-numeric component.
    let err = parse_str(
        "min-mind-version = \"not-a-version\"\n",
        Path::new("test-policy.toml"),
    )
    .unwrap_err();
    match err {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(
                reason.contains("not a valid version string"),
                "must explain the problem: {reason}"
            );
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }

    // Empty string.
    let err = parse_str("min-mind-version = \"\"\n", Path::new("test-policy.toml")).unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "empty version must be invalid: {err:?}"
    );

    // Trailing dot.
    let err = parse_str(
        "min-mind-version = \"1.2.\"\n",
        Path::new("test-policy.toml"),
    )
    .unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "trailing dot must be invalid: {err:?}"
    );

    // Prerelease suffix.
    let err = parse_str(
        "min-mind-version = \"0.14.0-rc1\"\n",
        Path::new("test-policy.toml"),
    )
    .unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPolicy { .. }),
        "prerelease suffix must be invalid: {err:?}"
    );
}

// POL-61: min-mind-version is recognized by the strict parse (not an unknown
// key) so a version-gated policy with no new keys round-trips cleanly.
// spec: POL-61
#[test]
fn min_mind_version_is_not_rejected_by_strict_parse() {
    // min-mind-version <= running is OK; the key must be in RawPolicy so
    // deny_unknown_fields does not reject it in the strict phase-2 parse.
    let text = "min-mind-version = \"0.1.0\"\n[sources]\nlock = false\n";
    let p = parse_str(text, Path::new("test-policy.toml"))
        .expect("recognized key must not trigger unknown-field error");
    assert!(!p.lock(), "lock should be false");
}

// ----- POL-64/65: permission warning seam ---------------------------------

// POL-65: when load_and_check is called with is_system_path=false (the
// MIND_POLICY_FILE path), no permission check runs even for an insecure file.
// spec: POL-65
#[test]
fn env_path_permissions_not_checked() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-pol65-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("policy.toml");
    std::fs::write(&path, "").unwrap();

    // On unix, make the file world-writable so a permission check WOULD fire.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o666);
        std::fs::set_permissions(&path, perms).unwrap();
    }

    // With is_system_path=false (env path) no warnings are returned.
    let (_, warnings) = load_and_check(&path, false).expect("load must succeed");
    assert!(
        warnings.is_empty(),
        "MIND_POLICY_FILE path must not be checked; got: {warnings:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// POL-64: the pure helper returns warnings for group/world-writable mode.
// Tested against known (mode, uid) pairs without touching the filesystem.
// spec: POL-64
#[cfg(unix)]
#[test]
fn permission_warns_on_group_writable_mode() {
    // Group-writable (mode & 0o020 != 0).
    let w = policy_path_security_warnings("/etc/mind/policy.toml", 0o664, 0, false);
    assert!(!w.is_empty(), "group-writable must warn");
    assert!(
        w[0].contains("group/world-writable"),
        "must name the problem: {}",
        w[0]
    );
    assert!(
        w[0].contains("/etc/mind/policy.toml"),
        "must name the path: {}",
        w[0]
    );
}

// POL-64: world-writable mode warns.
// spec: POL-64
#[cfg(unix)]
#[test]
fn permission_warns_on_world_writable_mode() {
    let w = policy_path_security_warnings("/etc/mind/policy.toml", 0o646, 0, false);
    assert!(!w.is_empty(), "world-writable must warn");
    assert!(w[0].contains("group/world-writable"), "message: {}", w[0]);
}

// POL-64: mode 0o644 with uid 0 (root-owned, not group/world-writable) => no warning.
// spec: POL-64
#[cfg(unix)]
#[test]
fn permission_no_warn_on_secure_root_owned_file() {
    let w = policy_path_security_warnings("/etc/mind/policy.toml", 0o644, 0, false);
    assert!(w.is_empty(), "root-owned 644 file must not warn: {w:?}");
}

// POL-64: non-root uid warns even when mode bits are fine.
// spec: POL-64
#[cfg(unix)]
#[test]
fn permission_warns_on_non_root_uid() {
    let w = policy_path_security_warnings("/etc/mind/policy.toml", 0o644, 1000, false);
    assert!(!w.is_empty(), "non-root uid must warn");
    assert!(
        w[0].contains("not root-owned"),
        "must name the uid problem: {}",
        w[0]
    );
}

// POL-64: parent-directory mode and uid are checked independently.
// spec: POL-64
#[cfg(unix)]
#[test]
fn permission_parent_dir_warnings_are_distinct() {
    // Parent dir group-writable + root-owned => one warning (mode only).
    let w = policy_path_security_warnings("/etc/mind", 0o775, 0, true);
    assert!(!w.is_empty(), "group-writable parent must warn");
    assert!(
        w[0].contains("parent directory"),
        "must say 'parent directory': {}",
        w[0]
    );
    assert!(
        w[0].contains("chown root and chmod 755"),
        "must suggest chmod 755: {}",
        w[0]
    );

    // Parent dir 755 + root-owned => no warnings.
    let w = policy_path_security_warnings("/etc/mind", 0o755, 0, true);
    assert!(w.is_empty(), "secure parent must not warn: {w:?}");
}

// POL-64: load_and_check with is_system_path=true on a real temp file that is
// world-writable produces at least one mode warning on unix.
// spec: POL-64
#[cfg(unix)]
#[test]
fn load_and_check_system_path_world_writable_warns() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-pol64-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("policy.toml");
    std::fs::write(&path, "").unwrap();

    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o666); // world-writable
    std::fs::set_permissions(&path, perms).unwrap();

    let (_, warnings) = load_and_check(&path, true).expect("load must succeed");
    let mode_warn = warnings.iter().any(|w| w.contains("group/world-writable"));
    assert!(
        mode_warn,
        "world-writable file with is_system_path=true must produce a mode warning: {warnings:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// POL-64: the policy is re-read on every `Settings::policy` call, so each
// distinct warning prints once per process, not once per read.
// spec: POL-64
#[test]
fn a_policy_warning_prints_once_per_process() {
    let a = format!("warning: test-once-a-{}", std::process::id());
    let b = format!("warning: test-once-b-{}", std::process::id());
    assert_eq!(
        unseen_warnings(vec![a.clone(), b.clone()]),
        vec![a.clone(), b.clone()]
    );
    assert!(unseen_warnings(vec![a.clone(), b]).is_empty());
    let c = format!("warning: test-once-c-{}", std::process::id());
    assert_eq!(unseen_warnings(vec![a, c.clone()]), vec![c]);
}

// spec: POL-64
#[test]
fn a_policy_warning_waits_while_the_tui_owns_the_terminal() {
    let w = format!("warning: test-quiet-{}", std::process::id());
    // Muted: nothing prints and nothing is recorded as printed...
    assert!(warnings_to_print(vec![w.clone()], true).is_empty());
    // ...so it still prints once the terminal is back, and only once.
    assert_eq!(warnings_to_print(vec![w.clone()], false), vec![w.clone()]);
    assert!(warnings_to_print(vec![w], false).is_empty());
}

// POL-64: load_and_check with is_system_path=true on a mode-secure file
// does not produce a mode warning (uid warning may still fire in a non-root
// test environment, which is expected and correct behavior -- the file is not
// root-owned; we only assert the mode-based warning is absent).
// spec: POL-64
#[cfg(unix)]
#[test]
fn load_and_check_system_path_mode_secure_no_mode_warn() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("mind-pol64-sec-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    use std::os::unix::fs::PermissionsExt;
    // Explicitly set the parent dir to 0o755 so its mode does not trigger
    // a "group/world-writable" warning regardless of the process umask.
    let mut dir_perms = std::fs::metadata(&dir).unwrap().permissions();
    dir_perms.set_mode(0o755);
    std::fs::set_permissions(&dir, dir_perms).unwrap();

    let path = dir.join("policy.toml");
    std::fs::write(&path, "").unwrap();
    let mut file_perms = std::fs::metadata(&path).unwrap().permissions();
    file_perms.set_mode(0o644);
    std::fs::set_permissions(&path, file_perms).unwrap();

    let (_, warnings) = load_and_check(&path, true).expect("load must succeed");
    // Only check that mode-based warnings are absent; uid warnings may fire
    // in a non-root test context and are expected/correct.
    let mode_warn = warnings.iter().any(|w| w.contains("group/world-writable"));
    assert!(
        !mode_warn,
        "mode-secure file must not produce a group/world-writable warning: {warnings:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// spec: POL-77 POL-78 POL-79
#[test]
fn hooks_table_parses_and_defaults_to_off() {
    for text in ["", "[hooks]\n"] {
        let p = parse(text).unwrap();
        assert!(p.hooks_accept().is_empty());
        assert!(p.allow_accept_hooks());
        assert_eq!(p.hook_ruling(Some("github.com/acme/a")), Ruling::Unruled);
        assert_eq!(p.hook_ruling(None), Ruling::Unruled);
    }
    let p = parse("[hooks]\nallow-accept-hooks = false\n").unwrap();
    assert!(!p.allow_accept_hooks());
    assert_eq!(p.hook_ruling(Some("github.com/acme/a")), Ruling::Unruled);
}

// spec: POL-77 POL-78
#[test]
fn hooks_accept_and_lock_rule_on_a_source() {
    let accept = "[hooks]\naccept = [\"github.com/acme/*\", \"github.com/one/tool\"]\n";
    let p = parse(accept).unwrap();
    assert_eq!(p.hook_ruling(Some("github.com/acme/a")), Ruling::Accept);
    assert_eq!(p.hook_ruling(Some("github.com/one/tool")), Ruling::Accept);
    assert_eq!(p.hook_ruling(Some("github.com/one/other")), Ruling::Unruled);
    // A `*` stays within its segment, as in `allow` (POL-10).
    assert_eq!(p.hook_ruling(Some("github.com/acme/a/b")), Ruling::Unruled);
    assert_eq!(p.hook_ruling(None), Ruling::Unruled);

    let p = parse(&format!("{accept}lock = true\n")).unwrap();
    assert_eq!(p.hook_ruling(Some("github.com/acme/a")), Ruling::Accept);
    assert_eq!(p.hook_ruling(Some("github.com/one/other")), Ruling::Forbid);
    assert_eq!(p.hook_ruling(None), Ruling::Forbid);

    // `lock` alone forbids every hook.
    let p = parse("[hooks]\nlock = true\n").unwrap();
    assert_eq!(p.hook_ruling(Some("github.com/acme/a")), Ruling::Forbid);
}

// spec: POL-78
#[test]
fn an_auto_meld_entry_cannot_run_build_hooks_the_policy_forbids() {
    let entry = |repo: &str| {
        format!(
            "[[sources.auto-meld]]\nrepo = \"{repo}\"\ninstall = true\nrun-build-hooks = true\n"
        )
    };
    let locked = "[hooks]\nlock = true\naccept = [\"github.com/acme/*\"]\n";
    // Matched on the parsed identity, so a shorthand spec counts.
    assert!(parse(&format!("{locked}{}", entry("acme/baseline"))).is_ok());
    match parse(&format!("{locked}{}", entry("other/baseline"))).unwrap_err() {
        MindError::InvalidPolicy { reason, .. } => {
            assert!(reason.contains("other/baseline"), "{reason}");
            assert!(reason.contains("[hooks].accept"), "{reason}");
        }
        other => panic!("expected InvalidPolicy, got {other:?}"),
    }
    // Without the lock, or without build hooks, the entry stands.
    assert!(parse(&entry("other/baseline")).is_ok());
    let plain = "[[sources.auto-meld]]\nrepo = \"other/baseline\"\n";
    assert!(parse(&format!("{locked}{plain}")).is_ok());
}
