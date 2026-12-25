#![cfg(test)]

use super::*;
use std::path::PathBuf;

const SRC: &str = "local/o/r";

fn table(rows: &[(&str, &[&str])]) -> ProfileTable {
    rows.iter()
        .map(|(k, v)| (k.to_string(), v.iter().map(|s| s.to_string()).collect()))
        .collect()
}

fn cat(kind: ItemKind, name: &str, source: &str) -> CatalogItem {
    CatalogItem {
        kind,
        name: name.to_string(),
        source: source.to_string(),
        plugin: None,
        prefix: Some("ns".to_string()),
        path: PathBuf::from(name),
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        ignore: None,
        expand: Vec::new(),
        hooks: Vec::new(),
    }
}

fn catalog() -> Vec<CatalogItem> {
    vec![
        cat(ItemKind::Skill, "review", SRC),
        cat(ItemKind::Skill, "test", SRC),
        cat(ItemKind::Skill, "deploy", SRC),
        cat(ItemKind::Rule, "style", SRC),
        cat(ItemKind::Agent, "planner", SRC),
        // Another source's item: never reachable from SRC's profiles.
        cat(ItemKind::Agent, "foreign", "local/x/y"),
    ]
}

fn installed(name: &str, profiles: &[&str], explicit: bool) -> InstalledItem {
    InstalledItem {
        kind: ItemKind::Skill,
        name: name.to_string(),
        bare_name: name.to_string(),
        source: SRC.to_string(),
        plugin: None,
        commit: "c".to_string(),
        hash: "h".to_string(),
        store: format!("store/skill/{name}"),
        links: Vec::new(),
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: profiles.iter().map(|s| s.to_string()).collect(),
        explicit,
        version: None,
        lobe: None,
    }
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn validate_msg(t: &ProfileTable) -> String {
    match validate_table(t, Path::new("mind.toml")) {
        Err(MindError::MindToml { msg, .. }) => msg,
        other => panic!("expected a MindToml error, got {other:?}"),
    }
}

// spec: PROF-2
#[test]
fn name_grammar() {
    for ok in ["default", "a", "0", "full-set", "x_y", "a1-b_2"] {
        assert!(is_valid_name(ok), "{ok}");
    }
    assert!(is_valid_name(&"a".repeat(64)), "64 bytes is the limit");
    assert!(!is_valid_name(&"a".repeat(65)), "65 bytes is over");
    for bad in [
        "",
        "Full",
        "-a",
        "_a",
        "a b",
        "a.b",
        "skill:review",
        "a:b",
        "é",
    ] {
        assert!(!is_valid_name(bad), "{bad:?} must be invalid");
    }
    let t = table(&[("Bad", &[])]);
    let msg = validate_msg(&t);
    assert!(msg.starts_with("[profiles]: profile name 'Bad'"), "{msg}");
    let t = table(&[("a:b", &[])]);
    assert!(validate_msg(&t).contains("contains ':'"));
}

// spec: PROF-3
#[test]
fn member_forms() {
    assert!(matches!(parse_member("*"), Ok(Member::All)));
    match parse_member("skill:review").unwrap() {
        Member::Item { kind, name, glob } => {
            assert_eq!(kind, ItemKind::Skill);
            assert_eq!(name, "review");
            assert!(glob.is_none());
        }
        other => panic!("{other:?}"),
    }
    match parse_member("agent:*").unwrap() {
        Member::Item { kind, glob, .. } => {
            assert_eq!(kind, ItemKind::Agent);
            assert!(glob.is_some());
        }
        other => panic!("{other:?}"),
    }
    match parse_member("command:frontend:build").unwrap() {
        Member::Item { kind, name, .. } => {
            assert_eq!(kind, ItemKind::Command);
            assert_eq!(name, "frontend:build", "kind splits at the first ':'");
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(parse_member("basic"), Ok(Member::Profile(p)) if p == "basic"));
    assert!(parse_member("skill:").is_err());
    assert!(parse_member("skill:[").is_err(), "malformed glob");
    assert!(parse_member("Basic").is_err());
}

// spec: PROF-3
#[test]
fn unknown_kind_and_undeclared_profile_members_are_mindtoml_errors() {
    let t = table(&[("basic", &["widget:x"])]);
    let msg = validate_msg(&t);
    assert!(
        msg.starts_with("[profiles]: profile 'basic': member 'widget:x'"),
        "{msg}"
    );
    assert!(msg.contains("unknown kind 'widget'"), "{msg}");

    let t = table(&[("full", &["basic"])]);
    let msg = validate_msg(&t);
    assert!(msg.starts_with("[profiles]: "), "{msg}");
    assert!(
        msg.contains("'basic' names a profile the table does not declare"),
        "{msg}"
    );

    let ok = table(&[
        ("default", &["basic"]),
        ("basic", &["skill:review", "rule:style"]),
        ("full", &["basic", "agent:*"]),
        ("all", &["*"]),
    ]);
    validate_table(&ok, Path::new("mind.toml")).expect("the spec's example table is valid");
}

// spec: PROF-4
#[test]
fn cycles_are_named() {
    let t = table(&[("loop", &["loop"])]);
    assert_eq!(
        validate_msg(&t),
        "[profiles]: profile inclusion cycle: loop -> loop"
    );
    let t = table(&[("basic", &["full"]), ("full", &["basic", "skill:x"])]);
    assert_eq!(
        validate_msg(&t),
        "[profiles]: profile inclusion cycle: basic -> full -> basic"
    );
    let t = table(&[("a", &["b"]), ("b", &["c"]), ("c", &["a"]), ("d", &["a"])]);
    assert_eq!(
        validate_msg(&t),
        "[profiles]: profile inclusion cycle: a -> b -> c -> a"
    );
    // A diamond is not a cycle.
    let t = table(&[("a", &["b", "c"]), ("b", &["d"]), ("c", &["d"]), ("d", &[])]);
    validate_table(&t, Path::new("mind.toml")).expect("diamond is acyclic");
}

// spec: PROF-4
#[test]
fn a_very_deep_inclusion_chain_validates_without_overflowing_the_stack() {
    const DEPTH: usize = 200_000;
    let name = |i: usize| format!("p{i:06}");
    let mut t: ProfileTable = (0..DEPTH)
        .map(|i| {
            let next = if i + 1 < DEPTH {
                vec![name(i + 1)]
            } else {
                vec![]
            };
            (name(i), next)
        })
        .collect();
    // Acyclic, but its closures sum to ~2*10^10 (PROF-42); the check stops
    // at the bound instead of walking them all.
    let msg = validate_msg(&t);
    assert!(
        msg.starts_with("[profiles]: profile inclusion reaches more than 1000000 profiles"),
        "{msg}"
    );

    // Close the chain back to its head: the cycle is the whole chain, and
    // the cycle check runs first.
    t.insert(name(DEPTH - 1), vec![name(0)]);
    let msg = validate_msg(&t);
    let path: Vec<&str> = msg
        .strip_prefix("[profiles]: profile inclusion cycle: ")
        .expect("a cycle message")
        .split(" -> ")
        .collect();
    assert_eq!(path.len(), DEPTH + 1);
    assert_eq!(path[0], "p000000");
    assert_eq!(path[DEPTH], "p000000");
}

// spec: PROF-42
#[test]
fn a_chain_within_the_closure_bound_validates() {
    // 1000 chained profiles: closures sum to 500,500, under the bound.
    let name = |i: usize| format!("p{i:04}");
    let t: ProfileTable = (0..1000)
        .map(|i| (name(i), if i < 999 { vec![name(i + 1)] } else { vec![] }))
        .collect();
    validate_table(&t, Path::new("mind.toml")).expect("within the bound");
    assert!(!closures_exceed(&t, 500_500));
    assert!(closures_exceed(&t, 500_499));
}

// spec: PROF-30
#[test]
fn lint_of_a_very_deep_inclusion_chain_is_linear() {
    // Taking each profile's closure made this quadratic (2*10^10 steps here).
    const DEPTH: usize = 200_000;
    let name = |i: usize| format!("p{i:06}");
    let mut t: ProfileTable = (0..DEPTH)
        .map(|i| {
            let members = if i + 1 < DEPTH {
                vec![name(i + 1)]
            } else {
                vec!["skill:review".to_string()]
            };
            (name(i), members)
        })
        .collect();
    t.insert("lonely".to_string(), vec!["skill:nothing-*".to_string()]);
    let l = lint(&t, &catalog(), SRC);
    // Only the tail matches directly, and every profile above it reaches it.
    assert_eq!(l.empty_profiles, vec!["lonely".to_string()]);
    assert_eq!(
        l.empty_globs,
        vec![("lonely".to_string(), "skill:nothing-*".to_string())]
    );
    assert!(l.missing_exact.is_empty());
}

// spec: PROF-5
#[test]
fn expand_matches_each_profile_once_however_many_roots_reach_it() {
    // A chain where every profile is enabled: each item is attributed to every
    // enabled profile above it, the same as before the per-profile cache.
    let t = table(&[
        ("a", &["b", "skill:review"]),
        ("b", &["c", "skill:test"]),
        ("c", &["rule:style"]),
    ]);
    let enabled = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let e = expand(&t, &enabled, &catalog(), SRC).unwrap();
    assert_eq!(e.keys["skill:review"], set(&["a"]));
    assert_eq!(e.keys["skill:test"], set(&["a", "b"]));
    assert_eq!(e.keys["rule:style"], set(&["a", "b", "c"]));
    // The PROF-5 miss still names the profile that lists it.
    let bad = table(&[("a", &["b"]), ("b", &["skill:missing"])]);
    match expand(&bad, &["a".to_string()], &catalog(), SRC) {
        Err(MindError::BadReference { item, referent, .. }) => {
            assert_eq!(item, "profile 'b'");
            assert_eq!(referent, "skill:missing");
        }
        other => panic!("expected a BadReference, got {other:?}"),
    }
}

// spec: PROF-7
#[test]
fn enabled_set_default_semantics() {
    let t = table(&[("default", &["basic"]), ("basic", &[]), ("full", &[])]);
    let plain = Selection {
        include_default: true,
        ..Selection::default()
    };
    assert_eq!(enabled_set(Some(&t), &plain, SRC).unwrap(), vec!["default"]);
    let named = Selection {
        include_default: true,
        named: vec!["full".into(), "full".into()],
        all: false,
    };
    assert_eq!(
        enabled_set(Some(&t), &named, SRC).unwrap(),
        vec!["default", "full"],
        "naming adds to default, deduped and sorted"
    );
    let opt_out = Selection {
        include_default: false,
        named: vec!["full".into()],
        all: false,
    };
    assert_eq!(enabled_set(Some(&t), &opt_out, SRC).unwrap(), vec!["full"]);
    let all = Selection {
        include_default: false,
        named: vec![],
        all: true,
    };
    assert_eq!(
        enabled_set(Some(&t), &all, SRC).unwrap(),
        vec!["basic", "default", "full"]
    );
    // No `default` declared: profiles are opt-in only.
    let no_default = table(&[("basic", &[])]);
    assert!(
        enabled_set(Some(&no_default), &plain, SRC)
            .unwrap()
            .is_empty()
    );
    assert!(enabled_set(None, &plain, SRC).unwrap().is_empty());
}

#[test]
fn enabled_set_undeclared_is_profile_not_found() {
    let t = table(&[("basic", &[]), ("default", &[])]);
    let sel = Selection {
        include_default: true,
        named: vec!["nope".into()],
        all: false,
    };
    match enabled_set(Some(&t), &sel, SRC) {
        Err(MindError::ProfileNotFound {
            profile,
            source_name,
            declared,
        }) => {
            assert_eq!(profile, "nope");
            assert_eq!(source_name, SRC);
            assert_eq!(declared, vec!["basic", "default"]);
        }
        other => panic!("{other:?}"),
    }
    match enabled_set(None, &sel, SRC) {
        Err(MindError::ProfileNotFound { declared, .. }) => assert!(declared.is_empty()),
        other => panic!("{other:?}"),
    }
}

// spec: PROF-26
#[test]
fn curator_undeclared_profile_is_bad_reference() {
    let t = table(&[("basic", &[])]);
    let sel = Selection {
        include_default: true,
        named: vec!["full".into()],
        all: false,
    };
    match enabled_set_for_curator(Some(&t), &sel, "local/n/s", "local/c/c") {
        Err(e @ MindError::BadReference { .. }) => {
            let msg = e.to_string();
            assert!(msg.contains("local/c/c"), "{msg}");
            assert!(msg.contains("profile 'full'"), "{msg}");
            assert!(msg.contains("local/n/s"), "{msg}");
        }
        other => panic!("{other:?}"),
    }
    let ok = Selection {
        include_default: false,
        named: vec!["basic".into()],
        all: false,
    };
    assert_eq!(
        enabled_set_for_curator(Some(&t), &ok, "local/n/s", "local/c/c").unwrap(),
        vec!["basic"]
    );
}

#[test]
fn parse_cli_names_splits_trims_dedupes() {
    let got = parse_cli_names(&["full, basic".into(), "basic".into(), "x".into()]).unwrap();
    assert_eq!(got, vec!["full", "basic", "x"]);
    for bad in ["Full", "a,,b", "", "skill:x"] {
        match parse_cli_names(&[bad.to_string()]) {
            Err(MindError::InvalidProfileName { .. }) => {}
            other => panic!("{bad:?}: {other:?}"),
        }
    }
}

// spec: PROF-1 PROF-3 PROF-5
#[test]
fn expand_matches_bare_names_of_own_source_and_attributes_to_enabled() {
    let t = table(&[
        ("default", &["basic"]),
        ("basic", &["skill:review", "rule:style"]),
        ("full", &["basic", "agent:*", "skill:deploy"]),
    ]);
    let exp = expand(&t, &["full".into()], &catalog(), SRC).unwrap();
    assert_eq!(
        exp.key_list(),
        vec![
            "agent:planner",
            "rule:style",
            "skill:deploy",
            "skill:review"
        ],
        "bare keys, own source only (agent:foreign excluded), namespace not applied"
    );
    assert_eq!(
        exp.keys["skill:review"],
        set(&["full"]),
        "attributed to the enabled profile"
    );

    let both = expand(&t, &["default".into(), "full".into()], &catalog(), SRC).unwrap();
    assert_eq!(both.keys["skill:review"], set(&["default", "full"]));
    assert_eq!(both.keys["skill:deploy"], set(&["full"]));

    let all = table(&[("all", &["*"])]);
    let exp = expand(&all, &["all".into()], &catalog(), SRC).unwrap();
    assert_eq!(exp.keys.len(), 5, "'*' is every item of this source");

    // A namespaced pattern is not source truth: it does not match.
    let ns = table(&[("p", &["skill:ns:review"])]);
    assert_eq!(
        no_match(expand(&ns, &["p".into()], &catalog(), SRC)),
        "skill:ns:review"
    );
}

// spec: PROF-5
#[test]
fn exact_miss_is_bad_reference_glob_miss_is_not() {
    let t = table(&[("basic", &["skill:missing"]), ("full", &["basic"])]);
    match expand(&t, &["full".into()], &catalog(), SRC) {
        Err(e @ MindError::BadReference { .. }) => {
            let msg = e.to_string();
            assert!(
                msg.contains("profile 'basic'"),
                "names the listing profile: {msg}"
            );
            assert!(msg.contains("skill:missing"), "{msg}");
            assert!(msg.contains(SRC), "{msg}");
        }
        other => panic!("{other:?}"),
    }
    let globs = table(&[("p", &["command:*", "skill:rev*"])]);
    let exp = expand(&globs, &["p".into()], &catalog(), SRC).unwrap();
    assert_eq!(exp.key_list(), vec!["skill:review"]);
    // An exact name that exists only in another source is still a miss.
    let foreign = table(&[("p", &["agent:foreign"])]);
    assert_eq!(
        no_match(expand(&foreign, &["p".into()], &catalog(), SRC)),
        "agent:foreign"
    );
}

// spec: PROF-30
#[test]
fn lint_collects_every_problem() {
    let t = table(&[
        ("a", &["skill:missing", "skill:review", "command:*"]),
        ("b", &["workflow:*"]),
        ("c", &["b"]),
        ("d", &["a"]),
    ]);
    let l = lint(&t, &catalog(), SRC);
    assert_eq!(l.missing_exact, vec![("a".into(), "skill:missing".into())]);
    assert_eq!(
        l.empty_globs,
        vec![
            ("a".into(), "command:*".into()),
            ("b".into(), "workflow:*".into())
        ]
    );
    assert_eq!(l.empty_profiles, vec!["b".to_string(), "c".to_string()]);
}

// spec: PROF-23
#[test]
fn diff_reports_additions_and_departures_and_keeps_forgotten_members_out() {
    let mut exp = Expansion::default();
    exp.keys.insert("skill:review".into(), set(&["default"]));
    exp.keys.insert("skill:new".into(), set(&["full"]));
    // skill:forgotten was forgotten by the consumer but is still a member
    // and still in the snapshot: not an addition.
    exp.keys.insert("skill:forgotten".into(), set(&["default"]));
    let snapshot = vec![
        "skill:review".to_string(),
        "skill:forgotten".to_string(),
        "skill:gone".to_string(),
    ];
    let d = diff(&snapshot, &exp);
    assert_eq!(d.additions, vec![("skill:new".to_string(), set(&["full"]))]);
    assert_eq!(d.departures, vec!["skill:gone".to_string()]);
}

// spec: PROF-20
#[test]
fn tag_reasons_and_explicit_rule() {
    // Fresh profile install: tagged, not explicit.
    let mut fresh = installed("a", &[], false);
    tag_reasons(&mut fresh, &set(&["full"]), false);
    assert_eq!(fresh.profiles, vec!["full"]);
    assert!(!fresh.explicit && !fresh.is_explicit());

    // Union with existing reasons, sorted.
    tag_reasons(&mut fresh, &set(&["default", "full"]), true);
    assert_eq!(fresh.profiles, vec!["default", "full"]);
    assert!(
        !fresh.explicit,
        "an item that already had reasons stays non-explicit"
    );

    // Pre-existing by-name (or pre-feature) item: marked explicit first.
    let mut by_name = installed("b", &[], false);
    assert!(by_name.is_explicit());
    tag_reasons(&mut by_name, &set(&["default"]), true);
    assert_eq!(by_name.profiles, vec!["default"]);
    assert!(by_name.explicit && by_name.is_explicit());

    // A by-name learn marks explicit, keeping the names.
    let mut tagged = installed("c", &["full"], false);
    mark_explicit(&mut tagged);
    assert!(tagged.explicit);
    assert_eq!(tagged.profiles, vec!["full"]);
    let mut plain = installed("d", &[], false);
    mark_explicit(&mut plain);
    assert!(
        !plain.explicit && plain.is_explicit(),
        "no reasons: already explicit"
    );

    // Reinstall carries reasons over before tagging.
    let mut re = installed("c", &[], false);
    carry_reasons(&mut re, &tagged);
    assert_eq!(re.profiles, vec!["full"]);
    assert!(re.explicit);
}

// spec: PROF-19
#[test]
fn record_applied_unions_and_sorts() {
    let mut s = crate::source::parse_spec("o/r").unwrap();
    assert!(!s.is_profile_tracked());
    record_applied(
        &mut s,
        &["full".into()],
        &["skill:b".into(), "skill:a".into()],
    );
    record_applied(
        &mut s,
        &["default".into(), "full".into()],
        &["skill:a".into()],
    );
    assert!(s.is_profile_tracked());
    assert_eq!(s.profiles.as_deref().unwrap(), ["default", "full"]);
    assert_eq!(
        s.profile_snapshot.as_deref().unwrap(),
        ["skill:a", "skill:b"]
    );
}

// spec: PROF-40 PROF-41
#[test]
fn record_replaced_sets_exactly_and_trims_the_snapshot() {
    let mut s = crate::source::parse_spec("o/r").unwrap();
    s.profiles = Some(vec!["default".into(), "full".into()]);
    s.profile_snapshot = Some(vec![
        "skill:a".into(),
        "skill:forgotten".into(),
        "skill:gone".into(),
    ]);
    record_replaced(
        &mut s,
        &["full".into(), "basic".into()],
        &[
            "skill:a".into(),
            "skill:forgotten".into(),
            "skill:new".into(),
        ],
        &["skill:new".into()],
    );
    assert_eq!(s.profiles.as_deref().unwrap(), ["basic", "full"]);
    assert_eq!(
        s.profile_snapshot.as_deref().unwrap(),
        ["skill:a", "skill:forgotten", "skill:new"]
    );

    // An empty set untracks the source.
    record_replaced(&mut s, &[], &[], &[]);
    assert!(!s.is_profile_tracked());
    assert_eq!(s.profiles, None);
    assert_eq!(s.profile_snapshot, None);
}

// spec: PROF-40
#[test]
fn strip_disabled_reasons_keeps_reasons_when_none_stays_enabled() {
    let mut both = installed("both", &["basic", "full"], false);
    strip_disabled_reasons(&mut both, &["basic".into()]);
    assert_eq!(both.profiles, vec!["basic"]);

    let mut only_full = installed("only-full", &["full"], false);
    strip_disabled_reasons(&mut only_full, &["basic".into()]);
    assert_eq!(only_full.profiles, vec!["full"], "kept: still a leftover");
}

// spec: PROF-37
#[test]
fn leftover_candidates_are_profile_only_offered_items_outside_the_expansion() {
    let member = installed("member", &["basic"], false);
    let left = installed("left", &["full"], false);
    let explicit = installed("explicit", &["full"], true);
    let by_name = installed("by-name", &[], false);
    let dropped = installed("dropped", &["full"], false);
    let items = [&member, &left, &explicit, &by_name, &dropped];
    let offered: BTreeSet<String> = [
        "skill:member",
        "skill:left",
        "skill:explicit",
        "skill:by-name",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let mut expansion = Expansion::default();
    expansion
        .keys
        .insert("skill:member".into(), set(&["basic"]));
    assert_eq!(
        leftover_candidates(&items, &offered, &expansion),
        vec!["skill:left".to_string()]
    );
    // Nothing enabled: every profile-only item still offered is one.
    assert_eq!(
        leftover_candidates(&items, &offered, &Expansion::default()),
        vec!["skill:left".to_string(), "skill:member".to_string()]
    );
}

// spec: PROF-25
#[test]
fn disable_plan_removes_only_items_left_without_reasons() {
    let mut s = crate::source::parse_spec("o/r").unwrap();
    s.profiles = Some(vec!["default".into(), "full".into()]);
    s.profile_snapshot = Some(vec!["skill:only-full".into(), "skill:both".into()]);
    let only_full = installed("only-full", &["full"], false);
    let both = installed("both", &["default", "full"], false);
    let explicit = installed("explicit", &["full"], true);
    let by_name = installed("by-name", &[], false);
    let items = [&only_full, &both, &explicit, &by_name];
    let mut remaining = Expansion::default();
    remaining
        .keys
        .insert("skill:both".into(), set(&["default"]));

    let plan = disable_plan(&s, &items, "full", &remaining);
    assert!(plan.was_enabled);
    assert_eq!(plan.removable, vec!["skill:only-full".to_string()]);
    assert_eq!(
        plan.strip,
        vec![
            ("skill:both".to_string(), vec!["default".to_string()]),
            ("skill:explicit".to_string(), vec![]),
        ]
    );
    assert_eq!(plan.remaining_enabled, Some(vec!["default".to_string()]));
    assert_eq!(plan.new_snapshot, Some(vec!["skill:both".to_string()]));

    // Disabling the last enabled profile untracks the source.
    s.profiles = Some(vec!["default".into()]);
    let only_default = installed("d", &["default"], false);
    let plan = disable_plan(&s, &[&only_default], "default", &Expansion::default());
    assert_eq!(plan.removable, vec!["skill:d".to_string()]);
    assert_eq!(plan.remaining_enabled, None);
    assert_eq!(plan.new_snapshot, None);

    // A profile that is not enabled is a no-op.
    let plan = disable_plan(&s, &[&only_default], "full", &Expansion::default());
    assert!(!plan.was_enabled);
    assert!(plan.removable.is_empty() && plan.strip.is_empty());
    assert_eq!(plan.remaining_enabled, s.profiles);
}

// spec: PROF-8
#[test]
fn profile_flags_on_item_link_are_refused() {
    reject_on_item_link(&[]).expect("no flags is fine");
    match reject_on_item_link(&["--no-default-profile", "--profile"]) {
        Err(MindError::ProfileFlagOnItemLink { flag }) => {
            assert_eq!(flag, "--no-default-profile")
        }
        other => panic!("{other:?}"),
    }
}

// spec: PROF-14
#[test]
fn parse_cli_names_rejects_blank_and_empty_segments() {
    for bad in [" ", "a,", ",a", "a, ,b", "\t", "a,\u{1b}[31mb"] {
        match parse_cli_names(&[bad.to_string()]) {
            Err(MindError::InvalidProfileName { .. }) => {}
            other => panic!("{bad:?}: {other:?}"),
        }
    }
    // No values at all is an empty selection, not an error.
    assert!(parse_cli_names(&[]).unwrap().is_empty());
    // Surrounding whitespace is trimmed; order is first-seen across values.
    let got = parse_cli_names(&[" b ,a".into(), "a, b,c".into()]).unwrap();
    assert_eq!(got, vec!["b", "a", "c"]);
    // The error echoes the trimmed name and strips escapes from it.
    let e = parse_cli_names(&["  \u{1b}[31mBad  ".into()]).unwrap_err();
    let msg = e.to_string();
    assert!(!msg.contains('\u{1b}'), "{msg}");
    assert!(msg.starts_with("invalid profile name"), "{msg}");
}

// spec: PROF-14
#[test]
fn profile_not_found_message_is_sanitized_end_to_end() {
    let t = table(&[("basic", &[])]);
    let sel = Selection {
        include_default: false,
        named: vec!["\u{1b}[31mfull".into()],
        all: false,
    };
    let e = enabled_set(Some(&t), &sel, "local/\u{1b}[2Jo/r").unwrap_err();
    let msg = e.to_string();
    assert!(!msg.contains('\u{1b}'), "{msg:?}");
    assert!(msg.contains("basic"), "{msg}");
}

// spec: PROF-26
#[test]
fn curator_bad_reference_is_sanitized() {
    let t = table(&[("basic", &[])]);
    let sel = Selection {
        include_default: false,
        named: vec!["\u{1b}[31mfull".into()],
        all: false,
    };
    let e = enabled_set_for_curator(Some(&t), &sel, "n/\u{1b}[2Js", "c/\u{1b}[31mc").unwrap_err();
    let msg = e.to_string();
    assert!(!msg.contains('\u{1b}'), "{msg:?}");
}

// spec: PROF-2 PROF-3
#[test]
fn source_derived_text_in_validation_errors_is_sanitized() {
    let t = table(&[("p", &["\u{1b}[31mwidget:x"])]);
    assert!(!validate_msg(&t).contains('\u{1b}'));
    let t = table(&[("p", &["skill:\u{1b}[31m"]), ("q", &["\u{1b}[31mQ"])]);
    assert!(!validate_msg(&t).contains('\u{1b}'));
    let t = table(&[("\u{1b}[31mbad", &[])]);
    assert!(!validate_msg(&t).contains('\u{1b}'));
    // An exact miss from expand strips the member text too.
    let t = table(&[("p", &["skill:\u{1b}]0;title\u{7}missing"])]);
    let msg = expand(&t, &["p".into()], &catalog(), SRC)
        .unwrap_err()
        .to_string();
    assert!(!msg.contains('\u{1b}'), "{msg:?}");
}

/// The member an `expand` refused as matching nothing (PROF-5): any other
/// outcome, success or another error, fails the test.
fn no_match(result: Result<Expansion>) -> String {
    match result {
        Err(MindError::BadReference {
            referent,
            reason: BadRefReason::NoMatch,
            ..
        }) => referent,
        Err(other) => panic!("expected a NoMatch refusal, got {other:?}"),
        Ok(_) => panic!("expected a NoMatch refusal, got an expansion"),
    }
}

// spec: PROF-3
#[test]
fn member_edge_forms() {
    assert!(parse_member("").is_err());
    assert!(parse_member(":x").is_err(), "empty kind word");
    assert!(
        parse_member("**").is_err(),
        "bare glob is not a profile name"
    );
    assert!(parse_member("skill:a:b").is_ok(), "colon in name is kept");
    // '?' and '[' trigger glob mode; a lone ']' does not.
    assert!(matches!(
        parse_member("skill:a?").unwrap(),
        Member::Item { glob: Some(_), .. }
    ));
    assert!(matches!(
        parse_member("skill:a]").unwrap(),
        Member::Item { glob: None, .. }
    ));
    // Kind words are case-sensitive.
    assert!(parse_member("Skill:x").is_err());
}

// spec: PROF-3 PROF-5
#[test]
fn command_group_names_match_exactly_and_by_glob() {
    let items = vec![
        cat(ItemKind::Command, "frontend:build", SRC),
        cat(ItemKind::Command, "frontend:lint", SRC),
        cat(ItemKind::Command, "backend:build", SRC),
    ];
    let t = table(&[
        ("exact", &["command:frontend:build"]),
        ("glob", &["command:frontend:*"]),
    ]);
    let e = expand(&t, &["exact".into()], &items, SRC).unwrap();
    assert_eq!(e.key_list(), vec!["command:frontend:build"]);
    let g = expand(&t, &["glob".into()], &items, SRC).unwrap();
    assert_eq!(
        g.key_list(),
        vec!["command:frontend:build", "command:frontend:lint"]
    );
}

// spec: PROF-5
#[test]
fn kind_must_match_and_blank_catalog_is_an_exact_miss() {
    // `rule:review` does not match the skill of that name.
    let t = table(&[("p", &["rule:review"])]);
    assert_eq!(
        no_match(expand(&t, &["p".into()], &catalog(), SRC)),
        "rule:review"
    );
    // Empty catalog: exact misses, glob and '*' do not.
    let t = table(&[("g", &["skill:*", "*"])]);
    assert!(expand(&t, &["g".into()], &[], SRC).unwrap().keys.is_empty());
    let t = table(&[("x", &["skill:a"])]);
    assert_eq!(no_match(expand(&t, &["x".into()], &[], SRC)), "skill:a");
}

// spec: PROF-5
#[test]
fn expand_overlapping_enabled_profiles_attribute_to_each_root() {
    // `full` includes `default`; both enabled: a shared key is attributed
    // to both roots, a key only reachable through `full` to `full` alone.
    let t = table(&[
        ("default", &["skill:review"]),
        ("full", &["default", "skill:deploy"]),
        ("other", &["skill:review", "skill:test"]),
    ]);
    let enabled: Vec<String> = vec!["default".into(), "full".into(), "other".into()];
    let e = expand(&t, &enabled, &catalog(), SRC).unwrap();
    assert_eq!(e.keys["skill:review"], set(&["default", "full", "other"]));
    assert_eq!(e.keys["skill:deploy"], set(&["full"]));
    assert_eq!(e.keys["skill:test"], set(&["other"]));
    // Enabling the same root twice changes nothing.
    let twice: Vec<String> = vec!["full".into(), "full".into()];
    let once: Vec<String> = vec!["full".into()];
    assert_eq!(
        expand(&t, &twice, &catalog(), SRC).unwrap(),
        expand(&t, &once, &catalog(), SRC).unwrap()
    );
    // A diamond still attributes each key once, to the root.
    let d = table(&[
        ("a", &["b", "c"]),
        ("b", &["d"]),
        ("c", &["d"]),
        ("d", &["skill:test"]),
    ]);
    let e = expand(&d, &["a".into()], &catalog(), SRC).unwrap();
    assert_eq!(e.keys["skill:test"], set(&["a"]));
}

// spec: PROF-5
#[test]
fn expand_undeclared_or_empty_enabled_contributes_nothing_and_terminates_on_cycles() {
    let t = table(&[("a", &["skill:review"])]);
    assert!(
        expand(&t, &["ghost".into()], &catalog(), SRC)
            .unwrap()
            .keys
            .is_empty()
    );
    assert!(expand(&t, &[], &catalog(), SRC).unwrap().keys.is_empty());
    // An unvalidated cyclic table must not hang expansion.
    let cyc = table(&[("a", &["b", "skill:review"]), ("b", &["a", "skill:test"])]);
    let e = expand(&cyc, &["a".into()], &catalog(), SRC).unwrap();
    assert_eq!(e.key_list(), vec!["skill:review", "skill:test"]);
    // A dangling profile include in an unvalidated table is skipped.
    let dangling = table(&[("a", &["nope", "skill:review"])]);
    let e = expand(&dangling, &["a".into()], &catalog(), SRC).unwrap();
    assert_eq!(e.key_list(), vec!["skill:review"]);
}

// spec: PROF-30
#[test]
fn lint_terminates_on_cycles_and_tolerates_garbage() {
    let cyc = table(&[
        ("a", &["b"]),
        ("b", &["a"]),
        ("self", &["self"]),
        ("ok", &["a", "skill:review"]),
    ]);
    let l = lint(&cyc, &catalog(), SRC);
    assert_eq!(
        l.empty_profiles,
        vec!["a".to_string(), "b".to_string(), "self".to_string()]
    );
    assert!(l.missing_exact.is_empty() && l.empty_globs.is_empty());
    // Unparseable and dangling members are skipped, not reported.
    let junk = table(&[("p", &["widget:x", "Nope", "ghost", "skill:review"])]);
    let l = lint(&junk, &catalog(), SRC);
    assert_eq!(l, ProfileLint::default());
    // A profile of only unparseable members is empty.
    let only_junk = table(&[("p", &["widget:x"]), ("none", &[])]);
    let l = lint(&only_junk, &catalog(), SRC);
    assert_eq!(l.empty_profiles, vec!["none".to_string(), "p".to_string()]);
}

// spec: PROF-30
#[test]
fn lint_scopes_to_own_source_and_reports_star_on_empty_catalog() {
    let t = table(&[("p", &["agent:foreign", "*"])]);
    let l = lint(&t, &catalog(), "local/other/none");
    assert_eq!(l.missing_exact, vec![("p".into(), "agent:foreign".into())]);
    assert_eq!(l.empty_globs, vec![("p".into(), "*".into())]);
    assert_eq!(l.empty_profiles, vec!["p".to_string()]);
    // A profile reaching items only through an include is not empty.
    let t = table(&[("inner", &["skill:review"]), ("outer", &["inner"])]);
    let l = lint(&t, &catalog(), SRC);
    assert_eq!(l, ProfileLint::default());
}

// spec: PROF-23
#[test]
fn diff_edge_cases() {
    let none = diff(&[], &Expansion::default());
    assert_eq!(none, SnapshotDiff::default());
    let mut exp = Expansion::default();
    exp.keys.insert("skill:a".into(), set(&["x"]));
    let d = diff(&[], &exp);
    assert_eq!(d.additions.len(), 1);
    assert!(d.departures.is_empty());
    let d = diff(&["skill:a".into()], &Expansion::default());
    assert!(d.additions.is_empty());
    assert_eq!(d.departures, vec!["skill:a".to_string()]);
    // Duplicate snapshot entries report one departure, sorted.
    let d = diff(
        &["skill:z".into(), "skill:b".into(), "skill:z".into()],
        &Expansion::default(),
    );
    assert_eq!(
        d.departures,
        vec!["skill:b".to_string(), "skill:z".to_string()]
    );
}

// spec: PROF-20
#[test]
fn carry_and_tag_reason_edges() {
    // carry_reasons replaces whatever the fresh entry held.
    let mut fresh = installed("a", &["stale"], true);
    let prev = installed("a", &["full"], false);
    carry_reasons(&mut fresh, &prev);
    assert_eq!(fresh.profiles, vec!["full"]);
    assert!(!fresh.explicit, "explicit is carried too, including false");
    // carry from an entry with no reasons clears them.
    let mut fresh = installed("a", &["x"], false);
    carry_reasons(&mut fresh, &installed("a", &[], false));
    assert!(fresh.profiles.is_empty());
    // carry then tag keeps old reasons and adds the new one, sorted.
    let mut fresh = installed("a", &[], false);
    carry_reasons(&mut fresh, &installed("a", &["zeta"], false));
    tag_reasons(&mut fresh, &set(&["alpha"]), true);
    assert_eq!(fresh.profiles, vec!["alpha", "zeta"]);
    assert!(!fresh.explicit, "had reasons, so not pre-existing by name");

    // Empty profile set is a no-op even when pre-existing.
    let mut by_name = installed("b", &[], false);
    tag_reasons(&mut by_name, &BTreeSet::new(), true);
    assert!(by_name.profiles.is_empty() && !by_name.explicit);

    // Idempotent re-tag: same reasons, no duplicates, never explicit.
    let mut t = installed("c", &[], false);
    tag_reasons(&mut t, &set(&["full"]), false);
    tag_reasons(&mut t, &set(&["full"]), false);
    assert_eq!(t.profiles, vec!["full"]);
    assert!(!t.explicit);

    // Already-explicit stays explicit through a re-tag.
    let mut e = installed("d", &["full"], true);
    tag_reasons(&mut e, &set(&["default"]), true);
    assert!(e.explicit);
    assert_eq!(e.profiles, vec!["default", "full"]);

    // mark_explicit is idempotent.
    mark_explicit(&mut e);
    assert!(e.explicit);
}

// spec: PROF-19
#[test]
fn record_applied_with_empty_inputs_still_tracks() {
    let mut s = crate::source::parse_spec("o/r").unwrap();
    record_applied(&mut s, &[], &[]);
    assert!(s.is_profile_tracked());
    assert_eq!(s.profiles, Some(vec![]));
    assert_eq!(s.profile_snapshot, Some(vec![]));
    // Never removes: a later smaller application keeps earlier names.
    record_applied(&mut s, &["b".into()], &["skill:b".into()]);
    record_applied(&mut s, &["a".into()], &[]);
    assert_eq!(s.profiles.as_deref().unwrap(), ["a", "b"]);
    assert_eq!(s.profile_snapshot.as_deref().unwrap(), ["skill:b"]);
}

// spec: PROF-25
#[test]
fn disable_plan_edges() {
    // Untracked source: no-op, nothing carried invented.
    let s = crate::source::parse_spec("o/r").unwrap();
    let it = installed("a", &["full"], false);
    let p = disable_plan(&s, &[&it], "full", &Expansion::default());
    assert!(!p.was_enabled);
    assert_eq!(p.remaining_enabled, None);
    assert_eq!(p.new_snapshot, None);
    assert!(p.removable.is_empty() && p.strip.is_empty());

    // Tracked with Some(empty) set: nothing to disable.
    let mut s = crate::source::parse_spec("o/r").unwrap();
    s.profiles = Some(vec![]);
    s.profile_snapshot = Some(vec!["skill:k".into()]);
    let p = disable_plan(&s, &[&it], "full", &Expansion::default());
    assert!(!p.was_enabled);
    assert_eq!(p.remaining_enabled, Some(vec![]));
    assert_eq!(p.new_snapshot, Some(vec!["skill:k".to_string()]));

    // Snapshot-only tracked source: profiles None, so no-op.
    let mut s = crate::source::parse_spec("o/r").unwrap();
    s.profile_snapshot = Some(vec![]);
    let p = disable_plan(&s, &[&it], "full", &Expansion::default());
    assert!(!p.was_enabled);
    assert_eq!(p.remaining_enabled, None);

    // Disabling the last profile: explicit items are stripped, by-name
    // items untouched, both clear the enabled set and snapshot.
    let mut s = crate::source::parse_spec("o/r").unwrap();
    s.profiles = Some(vec!["full".into()]);
    s.profile_snapshot = Some(vec!["skill:e".into()]);
    let exp = installed("e", &["full"], true);
    let by_name = installed("n", &[], false);
    let p = disable_plan(&s, &[&exp, &by_name], "full", &Expansion::default());
    assert!(p.was_enabled && p.removable.is_empty());
    assert_eq!(p.strip, vec![("skill:e".to_string(), vec![])]);
    assert_eq!(p.remaining_enabled, None);
    assert_eq!(p.new_snapshot, None);

    // Items of other reasons only are ignored; empty item list is fine.
    s.profiles = Some(vec!["a".into(), "b".into()]);
    let other = installed("o", &["b"], false);
    let p = disable_plan(&s, &[&other], "a", &Expansion::default());
    assert!(p.was_enabled && p.removable.is_empty() && p.strip.is_empty());
    assert_eq!(p.remaining_enabled, Some(vec!["b".to_string()]));
    assert_eq!(p.new_snapshot, Some(vec![]));
    let p = disable_plan(&s, &[], "a", &Expansion::default());
    assert!(p.was_enabled);

    // An item whose reasons are all already-disabled profiles is removable.
    let stale = installed("s", &["gone"], false);
    let p = disable_plan(&s, &[&stale], "a", &Expansion::default());
    assert_eq!(p.removable, vec!["skill:s".to_string()]);
}

// spec: PROF-9
#[test]
fn selection_from_nested_and_all_flag() {
    let sel = Selection::default();
    assert!(!sel.include_default, "Default derive is opt-out");
    let t = table(&[("default", &[]), ("x", &[])]);
    // `all` plus a named duplicate plus default: deduped.
    let s = Selection {
        include_default: true,
        named: vec!["x".into()],
        all: true,
    };
    assert_eq!(
        enabled_set(Some(&t), &s, SRC).unwrap(),
        vec!["default", "x"]
    );
    // Nothing selected, nothing enabled.
    assert!(
        enabled_set(Some(&t), &Selection::default(), SRC)
            .unwrap()
            .is_empty()
    );
    // `all` with no table is empty, not an error.
    let s = Selection {
        all: true,
        ..Selection::default()
    };
    assert!(enabled_set(None, &s, SRC).unwrap().is_empty());
}
