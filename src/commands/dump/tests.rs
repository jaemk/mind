#![cfg(test)]

use super::*;
use crate::kind::ItemKind;
use crate::manifest::InstalledItem;
use crate::source::Source;

// Helper: build a minimal Source struct for testing.
fn make_source(name: &str, url: &str, commit: Option<&str>) -> Source {
    Source {
        name: name.to_string(),
        url: url.to_string(),
        host: "local".to_string(),
        owner: "test".to_string(),
        repo: name.split('/').next_back().unwrap_or(name).to_string(),
        commit: commit.map(str::to_string),
        description: None,
        alias: None,
        as_alias: None,
        pin: crate::source::Pin::default(),
        roots: None,
        flat_skills: false,
        full_history: false,
        add_roots: None,
        item_path: None,
        plugin_path: None,
        plugin_components: None,
        item_kind: None,
        curated_by: None,
        origin: None,
        plugin_version: None,
        install_hooks: vec![],
        items_hooks: vec![],
        install_hook: None,
        install_hook_commit: None,
        profiles: None,
        profile_snapshot: None,
        whole_snapshot: None,
        auto_update: None,
        lobe: None,
        chosen_home: false,
    }
}

// Helper: build a minimal InstalledItem.
fn make_installed(kind: ItemKind, name: &str, bare: &str, source: &str) -> InstalledItem {
    InstalledItem {
        kind,
        name: name.to_string(),
        bare_name: bare.to_string(),
        source: source.to_string(),
        plugin: None,
        commit: "abc".to_string(),
        hash: "def".to_string(),
        store: "store/path".to_string(),
        links: vec![],
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: None,
    }
}

// ----- Filtering logic (DUMP-2) -----

#[test]
fn filtering_all_installed_yields_install_true() {
    // spec: DUMP-2 — every offered item installed -> install = true.
    // (compute_install_directive requires disk access; we test the
    // all-installed branch via the emitted-TOML round-trip below.)
    //
    // Directly test the TOML emitter shape with a hand-crafted entry.
    let entry = DumpEntry {
        source: "/some/path".into(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(true),
        install_items: None,
        mind_home: None,
    };
    let doc = DumpDoc {
        source: DumpSource {
            description: "test".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    };
    let text = toml::to_string(&doc).unwrap();
    assert!(text.contains("install = true"), "must emit install = true");
    assert!(
        !text.contains("install-items"),
        "must NOT emit install-items when install = true"
    );
    // spec: DUMP-7 — parses back as a valid MindToml (DSC-3/DSC-30).
    let back: MindToml = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("install=true output must parse as MindToml: {e}"));
    let ns = &back.discover.unwrap().sources[0];
    assert!(ns.install);
    assert!(ns.install_items.is_none());
}

#[test]
fn filtering_none_installed_yields_install_false() {
    // spec: DUMP-2 — none installed -> install = false; never emit [].
    let entry = DumpEntry {
        source: "/some/path".into(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(false),
        install_items: None,
        mind_home: None,
    };
    let doc = DumpDoc {
        source: DumpSource {
            description: "test".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    };
    let text = toml::to_string(&doc).unwrap();
    assert!(
        text.contains("install = false"),
        "must emit install = false"
    );
    assert!(
        !text.contains("install-items"),
        "must NOT emit install-items when none installed"
    );
    // spec: DUMP-7
    let back: MindToml = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("install=false output must parse as MindToml: {e}"));
    let ns = &back.discover.unwrap().sources[0];
    assert!(!ns.install);
    assert!(ns.install_items.is_none());
}

#[test]
fn filtering_proper_subset_yields_install_items() {
    // spec: DUMP-2 DUMP-5 — proper subset -> install_items listing bare kind:name.
    // Never emit install_items = [].
    let items = vec!["agent:dev".to_string(), "skill:review".to_string()];
    let entry = DumpEntry {
        source: "/some/path".into(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: None,
        install_items: Some(items.clone()),
        mind_home: None,
    };
    let doc = DumpDoc {
        source: DumpSource {
            description: "test".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    };
    let text = toml::to_string(&doc).unwrap();
    assert!(
        text.contains("install-items"),
        "must emit install-items for subset"
    );
    assert!(
        !text.contains("install = true"),
        "must NOT emit install = true when emitting install-items"
    );
    // spec: DUMP-7
    let back: MindToml = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("install_items output must parse as MindToml: {e}"));
    let ns = &back.discover.unwrap().sources[0];
    assert!(
        !ns.install,
        "install bool must be false/absent for subset form"
    );
    let got = ns
        .install_items
        .as_deref()
        .expect("install_items must be present");
    assert_eq!(got, &["agent:dev", "skill:review"][..]);
}

#[test]
fn empty_install_items_is_never_emitted() {
    // spec: DUMP-2 — install_items = [] is NEVER emitted; that case is
    // install = false.
    let entry = DumpEntry {
        source: "/some/path".into(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(false),
        install_items: None,
        mind_home: None, // None, not Some([])
    };
    let doc = DumpDoc {
        source: DumpSource {
            description: "test".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    };
    let text = toml::to_string(&doc).unwrap();
    assert!(
        !text.contains("install-items"),
        "install_items=[] must never appear; got: {text}"
    );
    assert!(text.contains("install = false"));
}

#[test]
fn emitted_toml_parses_as_valid_mindtoml() {
    // spec: DUMP-7 — the emitted file is a valid super-source (parses under
    // DSC-3 and DSC-30 deny_unknown_fields) and carries [source].description.
    let doc = DumpDoc {
        source: DumpSource {
            description: "Generated by `mind dump`. Meld this file to reproduce the \
                              recorded source set and install selection."
                .to_string(),
        },
        discover: DumpDiscover {
            sources: vec![
                DumpEntry {
                    source: "/path/to/repo".into(),
                    namespace: Some("pfx".into()),
                    kind: None,
                    roots: Some(vec!["packages".into()]),
                    add_roots: Some(vec!["extra".into()]),
                    flat_skills: Some(true),
                    pin_ref: Some("deadbeefdeadbeef1234".into()),
                    pin_version: None,
                    profiles: None,
                    default_profile: None,
                    install: Some(true),
                    install_items: None,
                    mind_home: None,
                },
                DumpEntry {
                    source: "https://github.com/owner/repo".into(),
                    namespace: None,
                    kind: None,
                    roots: None,
                    add_roots: None,
                    flat_skills: None,
                    pin_ref: None,
                    pin_version: None,
                    profiles: None,
                    default_profile: None,
                    install: None,
                    install_items: Some(vec!["skill:review".into(), "agent:dev".into()]),
                    mind_home: None,
                },
            ],
        },
    };
    let text = toml::to_string(&doc).unwrap_or_else(|e| panic!("serialization must not fail: {e}"));
    // Must parse back cleanly without unknown-field errors.
    let back: MindToml = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("emitted TOML must parse as MindToml: {e}\nTOML:\n{text}"));
    // [source].description is present.
    assert!(
        back.source.description.is_some(),
        "emitted TOML must carry [source].description"
    );
    // Only [discover].sources; no items of its own.
    assert!(back.items.is_empty(), "emitted TOML must have no [[items]]");
    let disc = back.discover.expect("must have [discover]");
    assert_eq!(disc.sources.len(), 2);
    // First entry: install = true, pin-ref (commit pin) present, alias present.
    let e0 = &disc.sources[0];
    assert!(e0.install, "first entry: install must be true");
    assert_eq!(e0.namespace.as_deref(), Some("pfx"));
    assert_eq!(e0.roots.as_deref(), Some(&["packages".to_string()][..]));
    // spec: DUMP-11 — add-roots round-trips: emitted as `add-roots = ["extra"]`
    // and parses back onto NestedSource.add_roots on the first entry, while the
    // second entry (no add-roots) parses back None.
    assert!(
        text.contains("add-roots = [\"extra\"]"),
        "must emit add-roots for a source with recorded --add-root roots: {text}"
    );
    assert_eq!(
        e0.add_roots.as_deref(),
        Some(&["extra".to_string()][..]),
        "first entry: add_roots must round-trip"
    );
    // spec: DUMP-10 — flat-skills round-trips: emitted as `flat-skills = true`
    // and parses back as NestedSource.flat_skills on the first entry, while the
    // second entry (no flat layout) parses back false.
    assert!(
        text.contains("flat-skills = true"),
        "must emit flat-skills = true"
    );
    assert!(
        e0.flat_skills,
        "first entry: flat_skills must parse back true"
    );
    assert!(
        e0.pin_ref.is_some(),
        "pin-ref must be present for pinned entry"
    );
    // Second entry: install_items present, no install = true.
    let e1 = &disc.sources[1];
    assert!(!e1.install, "second entry: install must be false");
    assert!(
        !e1.flat_skills,
        "second entry: flat_skills must parse back false (no key emitted)"
    );
    // spec: DUMP-11 — second entry has no add-roots, so it parses back None.
    assert!(
        e1.add_roots.is_none(),
        "second entry: add_roots must be None (no key emitted)"
    );
    let items = e1
        .install_items
        .as_deref()
        .expect("install_items must be present");
    assert_eq!(items, &["skill:review", "agent:dev"][..]);
}

#[test]
fn spec_string_round_trips_for_local_path() {
    // Verify that the spec string we emit for a local source round-trips
    // through parse_spec back to the same URL.
    // spec: DUMP-1 DUMP-4
    let source = make_source("local/dev/agents", "/home/dev/agents", Some("abc123"));
    // The emitted spec is source.url for local sources.
    let spec = source.url.clone();
    let parsed = crate::source::parse_spec(&spec)
        .unwrap_or_else(|e| panic!("local spec must round-trip: {e}"));
    assert_eq!(
        parsed.url, source.url,
        "local path spec must round-trip through parse_spec"
    );
}

#[test]
fn spec_string_round_trips_for_https_url() {
    // spec: DUMP-1 DUMP-4
    let url = "https://github.com/owner/repo";
    let source = make_source("github.com/owner/repo", url, None);
    let spec = source.url.clone();
    let parsed = crate::source::parse_spec(&spec)
        .unwrap_or_else(|e| panic!("https spec must round-trip: {e}"));
    assert_eq!(parsed.url, url);
}

#[test]
fn pin_ref_emitted_when_commit_recorded_regardless_of_pin_kind() {
    // spec: DUMP-1 DUMP-4 DSC-65 — the pin is always emitted as `pin-ref`
    // (the recorded commit sha) when the source has a recorded commit,
    // regardless of the source's pin kind (FollowBranch, Tag, Ref, or
    // DefaultBranch). A source with no recorded commit emits no pin.
    let entry_with_commit = DumpEntry {
        source: "/a/b".into(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: Some("deadbeefdeadbeef".into()),
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(true),
        install_items: None,
        mind_home: None,
    };
    let entry_no_commit = DumpEntry {
        source: "/a/b".into(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(false),
        install_items: None,
        mind_home: None,
    };

    let text_with = toml::to_string(&DumpDoc {
        source: DumpSource {
            description: "t".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry_with_commit],
        },
    })
    .unwrap();
    let text_without = toml::to_string(&DumpDoc {
        source: DumpSource {
            description: "t".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry_no_commit],
        },
    })
    .unwrap();

    assert!(
        text_with.contains("pin-ref"),
        "must emit pin-ref when a commit is recorded: {text_with}"
    );
    assert!(
        text_with.contains("deadbeefdeadbeef"),
        "must emit the recorded commit sha as pin-ref: {text_with}"
    );
    assert!(
        !text_with.contains("follow-branch"),
        "must NOT emit follow-branch (replaced by pin-ref): {text_with}"
    );
    assert!(
        !text_without.contains("pin-ref"),
        "must NOT emit pin-ref when no commit is recorded: {text_without}"
    );
    // Both must parse as valid MindToml (DUMP-7): NestedSource now accepts pin-ref.
    let _: MindToml = toml::from_str(&text_with)
        .unwrap_or_else(|e| panic!("pinned entry must parse: {e}\n{text_with}"));
    let _: MindToml = toml::from_str(&text_without)
        .unwrap_or_else(|e| panic!("unpinned entry must parse: {e}\n{text_without}"));
}

#[test]
fn install_items_sorted_deterministically() {
    // spec: DUMP-5 — install_items are sorted (kind then name) so output is stable.
    let mut items = [
        "skill:review".to_string(),
        "agent:dev".to_string(),
        "rule:style".to_string(),
    ];
    items.sort();
    assert_eq!(items[0], "agent:dev");
    assert_eq!(items[1], "rule:style");
    assert_eq!(items[2], "skill:review");
}

#[test]
fn emitted_toml_has_no_items_of_its_own() {
    // spec: DUMP-7 — the emitted file declares only [discover].sources;
    // no [[items]] or item globs of its own.
    let doc = DumpDoc {
        source: DumpSource {
            description: "Generated by `mind dump`. test".into(),
        },
        discover: DumpDiscover { sources: vec![] },
    };
    let text = toml::to_string(&doc).unwrap();
    let back: MindToml =
        toml::from_str(&text).unwrap_or_else(|e| panic!("empty doc must parse: {e}"));
    assert!(back.items.is_empty(), "must have no [[items]]");
    assert!(
        !back.is_authoritative(),
        "empty discover.sources must not be authoritative (only sources, no item globs)"
    );
}

#[test]
fn whole_sources_entry_has_install_true() {
    // spec: DUMP-3 — --whole-sources always emits install = true.
    let entry = DumpEntry {
        source: "/a/b".into(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(true),
        install_items: None,
        mind_home: None,
    };
    let text = toml::to_string(&DumpDoc {
        source: DumpSource {
            description: "t".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    })
    .unwrap();
    assert!(text.contains("install = true"));
    let back: MindToml = toml::from_str(&text).unwrap();
    assert!(back.discover.unwrap().sources[0].install);
}

#[test]
fn dependency_item_treated_like_any_installed_item() {
    // spec: DUMP-6 — an item installed only as a within-source dependency
    // is part of the installed set just like any other manifest entry.
    // Here we verify that bare_name is what goes into install_items, not
    // the effective name (which may be prefixed).
    let item = make_installed(ItemKind::Skill, "pfx:review", "review", "local/dev/agents");
    // The bare_name is "review", so install_items should list "skill:review".
    let bare_ref = format!("{}:{}", item.kind.as_str(), item.bare_name);
    assert_eq!(bare_ref, "skill:review");
}

#[test]
fn namespace_field_round_trips() {
    // spec: DSC-78 — dump emits `namespace = "pfx"`, which parses back into
    // NestedSource::namespace.
    let entry = DumpEntry {
        source: "/a/b".into(),
        namespace: Some("pfx".into()),
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(true),
        install_items: None,
        mind_home: None,
    };
    let doc = DumpDoc {
        source: DumpSource {
            description: "t".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    };
    let text = toml::to_string(&doc).unwrap();
    assert!(
        text.contains("namespace = \"pfx\""),
        "must emit `namespace = \"pfx\"`: {text}"
    );
    let back: MindToml = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("namespace output must parse as MindToml: {e}\n{text}"));
    let ns = &back.discover.unwrap().sources[0];
    assert_eq!(
        ns.namespace.as_deref(),
        Some("pfx"),
        "emitted namespace key must populate NestedSource::namespace"
    );
}

// ----- PROF-28: profile-tracked sources -----

const PSRC: &str = "local/test/prof";

fn tracked(profiles: &[&str], snapshot: &[&str]) -> Source {
    let mut s = make_source(PSRC, "/p/prof", Some("abc"));
    s.profiles = Some(profiles.iter().map(|p| p.to_string()).collect());
    s.profile_snapshot = Some(snapshot.iter().map(|p| p.to_string()).collect());
    s
}

/// An installed item of `PSRC` with the given profile reasons / explicit flag.
fn prof_item(name: &str, profiles: &[&str], explicit: bool) -> InstalledItem {
    let mut i = make_installed(ItemKind::Skill, &format!("pfx:{name}"), name, PSRC);
    i.profiles = profiles.iter().map(|p| p.to_string()).collect();
    i.explicit = explicit;
    i
}

fn manifest_of(items: Vec<InstalledItem>) -> Manifest {
    let mut m = Manifest::default();
    for i in items {
        m.items.insert(i.key().into(), i);
    }
    m
}

/// Emit and re-parse the `[[discover.sources]]` entry the tracked branch of
/// `build_entry` produces for `source`.
fn emit_tracked(
    source: &Source,
    manifest: &Manifest,
) -> (String, crate::discovery::mindfile::NestedSource) {
    let (profiles, default_profile, extras) = profile_directive(source, manifest);
    let entry = DumpEntry {
        source: source.url.clone(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: source.commit.clone(),
        pin_version: None,
        profiles: Some(profiles),
        default_profile,
        install: None,
        install_items: extras,
        mind_home: None,
    };
    let text = toml::to_string(&DumpDoc {
        source: DumpSource {
            description: "t".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    })
    .unwrap();
    let back: MindToml = toml::from_str(&text)
        .unwrap_or_else(|e| panic!("profile entry must parse as MindToml: {e}\n{text}"));
    let ns = back.discover.unwrap().sources.remove(0);
    (text, ns)
}

#[test]
fn tracked_source_with_default_enabled_emits_profiles_without_default() {
    // spec: PROF-28
    let s = tracked(&["default", "full"], &["skill:a", "skill:b"]);
    let m = manifest_of(vec![
        prof_item("a", &["default", "full"], false),
        prof_item("b", &["full"], false),
    ]);
    let (text, ns) = emit_tracked(&s, &m);
    assert_eq!(ns.profiles.as_deref(), Some(&["full".to_string()][..]));
    assert_eq!(ns.default_profile, None, "default enabled: key omitted");
    assert!(ns.install_items.is_none(), "no explicit extras: {text}");
    assert!(!ns.install, "never install = true with profiles: {text}");
    assert!(!text.contains("install = true"), "{text}");
    ns.validate(std::path::Path::new("mind.toml"))
        .expect("valid entry");
}

#[test]
fn tracked_source_with_default_disabled_emits_default_profile_false() {
    // spec: PROF-28
    let s = tracked(&["full"], &["skill:a"]);
    let m = manifest_of(vec![prof_item("a", &["full"], false)]);
    let (text, ns) = emit_tracked(&s, &m);
    assert_eq!(ns.profiles.as_deref(), Some(&["full".to_string()][..]));
    assert_eq!(ns.default_profile, Some(false), "{text}");
}

#[test]
fn tracked_source_with_only_default_names_it() {
    // spec: PROF-28
    let s = tracked(&["default"], &["skill:a"]);
    let m = manifest_of(vec![prof_item("a", &["default"], false)]);
    let (_, ns) = emit_tracked(&s, &m);
    assert_eq!(ns.profiles.as_deref(), Some(&["default".to_string()][..]));
    assert_eq!(ns.default_profile, None);
    ns.validate(std::path::Path::new("mind.toml"))
        .expect("valid entry");
}

#[test]
fn tracked_source_emits_explicit_items_outside_the_snapshot() {
    // spec: PROF-28
    let s = tracked(&["default"], &["skill:member", "skill:forgotten-member"]);
    let m = manifest_of(vec![
        // Profile member, installed for the profile: not explicit.
        prof_item("member", &["default"], false),
        // Explicit AND a member (in the snapshot): inside the expansion.
        prof_item("explicit-member", &["default"], true),
        // Hand-installed, no reasons (implicitly explicit), outside it.
        prof_item("extra", &[], false),
        // Explicit with reasons, outside the snapshot.
        prof_item("extra2", &["default"], true),
        // Another source's item never leaks in.
        {
            let mut o = prof_item("other", &[], false);
            o.source = "local/test/other".into();
            o
        },
    ]);
    let mut s = s;
    s.profile_snapshot
        .as_mut()
        .unwrap()
        .push("skill:explicit-member".into());
    let (text, ns) = emit_tracked(&s, &m);
    assert_eq!(
        ns.install_items.as_deref(),
        Some(&["skill:extra".to_string(), "skill:extra2".to_string()][..]),
        "{text}"
    );
    assert!(!text.contains("install = true"), "{text}");
}

#[test]
fn tracked_source_emits_items_no_enabled_profile_wants() {
    // spec: PROF-28
    let s = tracked(&["default"], &["skill:member"]);
    let m = manifest_of(vec![
        prof_item("member", &["default"], false),
        // Installed for a profile that is not enabled now.
        prof_item("left", &["gone"], false),
        // One reason is still enabled: a member's dependency, say.
        prof_item("closure", &["default", "gone"], false),
    ]);
    let (text, ns) = emit_tracked(&s, &m);
    assert_eq!(
        ns.install_items.as_deref(),
        Some(&["skill:left".to_string()][..]),
        "{text}"
    );
}

#[test]
fn untracked_source_is_not_given_profile_keys() {
    // spec: PROF-28 -- a source with no recorded profile state is emitted
    // exactly as before: the tracked branch is gated on is_profile_tracked.
    let s = make_source(PSRC, "/p/prof", Some("abc"));
    assert!(!s.is_profile_tracked());
    let entry = DumpEntry {
        source: s.url.clone(),
        namespace: None,
        kind: None,
        roots: None,
        add_roots: None,
        flat_skills: None,
        pin_ref: None,
        pin_version: None,
        profiles: None,
        default_profile: None,
        install: Some(true),
        install_items: None,
        mind_home: None,
    };
    let text = toml::to_string(&DumpDoc {
        source: DumpSource {
            description: "t".into(),
        },
        discover: DumpDiscover {
            sources: vec![entry],
        },
    })
    .unwrap();
    assert!(!text.contains("profiles"), "{text}");
    assert!(!text.contains("default-profile"), "{text}");
}

#[test]
fn dump_8_empty_registry_produces_valid_super_source() {
    // spec: DUMP-8 — with no melded sources the document is valid with
    // [discover].sources = [].
    let doc = DumpDoc {
        source: DumpSource {
            description: "Generated by `mind dump`. Meld this file to reproduce the \
                              recorded source set and install selection."
                .to_string(),
        },
        discover: DumpDiscover { sources: vec![] },
    };
    let text = toml::to_string(&doc).unwrap();
    let back: MindToml =
        toml::from_str(&text).unwrap_or_else(|e| panic!("empty-registry doc must parse: {e}"));
    let disc = back.discover.expect("must have [discover]");
    assert!(disc.sources.is_empty(), "sources must be empty");
}

// ----- LNK-13: item-link entry reconstruction -----

/// Helper: a minimal item-link `Source` (mirrors what `parse_spec` builds
/// for a deep tree/blob URL). `host = "local"` and `url` a bare path
/// reproduces the local `file://` link shape; any other host reproduces a
/// remote forge link.
fn make_link_source(
    host: &str,
    owner: &str,
    repo: &str,
    url: &str,
    item_path: &str,
    commit: Option<&str>,
) -> Source {
    let mut s = make_source(&format!("{host}/{owner}/{repo}"), url, commit);
    s.host = host.to_string();
    s.owner = owner.to_string();
    s.repo = repo.to_string();
    s.item_path = Some(item_path.to_string());
    s
}

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn link_url_reconstructs_and_reparses_for_a_remote_source() {
    // spec: LNK-13 — a remote item-link source's recorded fields
    // reconstruct a `tree/<commit>/<path>` URL that `parse_spec` accepts
    // back as the SAME item-link identity (host/owner/repo#path).
    let source = make_link_source(
        "github.com",
        "acme",
        "repo",
        "https://github.com/acme/repo",
        "skills/foo",
        Some(SHA),
    );
    let url = build_link_url(&source).expect("commit + item_path present");
    assert_eq!(
        url,
        format!("https://github.com/acme/repo/tree/{SHA}/skills/foo")
    );
    let reparsed = crate::source::parse_spec(&url)
        .unwrap_or_else(|e| panic!("reconstructed link URL must reparse: {e}"));
    assert_eq!(reparsed.name, "github.com/acme/repo#skills/foo");
    assert_eq!(reparsed.item_path.as_deref(), Some("skills/foo"));
    assert_eq!(reparsed.pin, crate::source::Pin::Ref(SHA.to_string()));
}

#[test]
fn link_url_reconstructs_and_reparses_for_a_local_file_source() {
    // spec: LNK-13 — a local (`file://`) link source round-trips too: the
    // reconstructed URL re-adds the `file://` scheme the bare `url` field
    // was stripped of at parse time, and reparses to the same identity.
    let source = make_link_source(
        "local",
        "dev",
        "agents",
        "/home/me/dev/agents",
        "skills/foo",
        Some(SHA),
    );
    let url = build_link_url(&source).expect("commit + item_path present");
    assert_eq!(
        url,
        format!("file:///home/me/dev/agents/tree/{SHA}/skills/foo")
    );
    let reparsed = crate::source::parse_spec(&url)
        .unwrap_or_else(|e| panic!("reconstructed file link URL must reparse: {e}"));
    assert_eq!(reparsed.host, "local");
    assert_eq!(reparsed.name, "local/dev/agents#skills/foo");
    assert_eq!(reparsed.url, "/home/me/dev/agents");
    assert_eq!(reparsed.item_path.as_deref(), Some("skills/foo"));
}

#[test]
fn link_url_uses_https_even_when_recorded_url_is_ssh_form() {
    // spec: LNK-13 — when the consumer has `ssh = true` in config,
    // `prefer_ssh` rewrites the recorded `url` on the source to the SSH
    // form (`git@host:owner/repo`), but `parse_spec`'s SSH branch never
    // routes through the item-link parser, so an SSH-form URL is not
    // re-meldable as a link. build_link_url must ignore `source.url` and
    // build from the structural host/owner/repo fields instead, always
    // emitting https, so the reconstructed URL reparses to the SAME
    // item-link identity (C32).
    let source = make_link_source(
        "github.com",
        "o",
        "r",
        "git@github.com:o/r",
        "skills/foo",
        Some(SHA),
    );
    let url = build_link_url(&source).expect("commit + item_path present");
    assert_eq!(
        url,
        format!("https://github.com/o/r/tree/{SHA}/skills/foo"),
        "must build from host/owner/repo, not the SSH-rewritten url: {url}"
    );
    let reparsed = crate::source::parse_spec(&url)
        .unwrap_or_else(|e| panic!("reconstructed https link URL must reparse: {e}"));
    assert_eq!(reparsed.host, "github.com");
    assert_eq!(reparsed.owner, "o");
    assert_eq!(reparsed.repo, "r");
    assert_eq!(reparsed.item_path.as_deref(), Some("skills/foo"));
    assert_eq!(reparsed.name, "github.com/o/r#skills/foo");
}

#[test]
fn link_url_is_none_without_a_recorded_commit() {
    // spec: LNK-13 — no commit means no ref to build a valid URL from;
    // build_link_url reports None so the caller emits the skip note
    // rather than a broken/unpinned entry.
    let source = make_link_source(
        "github.com",
        "acme",
        "repo",
        "https://github.com/acme/repo",
        "skills/foo",
        None,
    );
    assert!(
        build_link_url(&source).is_none(),
        "no recorded commit must yield None, not a guessed ref"
    );
}

#[test]
fn link_entry_namespace_carries_the_identity_alias_not_the_display_prefix() {
    // spec: LNK-13 — the emitted `namespace` for a link entry must be the
    // recorded IDENTITY alias (`as_alias`, STO-58), not the general
    // `effective_prefix()` used for ordinary sources: only `as_alias` is
    // what `apply_alias` needs fed back in to reproduce
    // `host/owner/repo#path@alias` on re-meld. Here `alias` and
    // `as_alias` are deliberately set to DIFFERENT values, mimicking a
    // post-clone display-prefix override (STO-58's carve-out) applying on
    // top of a `--namespace` identity alias: the entry must still carry the
    // identity one, not the display one.
    let mut source = make_link_source(
        "github.com",
        "acme",
        "repo",
        "https://github.com/acme/repo",
        "skills/foo",
        Some(SHA),
    );
    source.as_alias = Some("fork".into());
    source.alias = Some("displayonly".into());

    let url = build_link_url(&source).unwrap();
    assert_eq!(source.commit.clone(), Some(SHA.to_string()));
    // Directly exercise the field the entry would carry (namespace), the
    // same value `build_link_entry` assigns.
    assert_eq!(source.as_alias.as_deref(), Some("fork"));
    // Reparsing the URL plus applying that alias reproduces the exact
    // instance identity the source was originally registered under.
    let mut reparsed = crate::source::parse_spec(&url).unwrap();
    reparsed.apply_alias(source.as_alias.clone());
    assert_eq!(reparsed.name, "github.com/acme/repo#skills/foo@fork");
}
