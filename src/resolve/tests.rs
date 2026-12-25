#![cfg(test)]

// spec: CLI-1, CLI-2, CLI-3, CLI-4, CLI-5, CLI-31 (item ref parsing, resolution, selection)
use super::*;
use std::path::PathBuf;

// ---- source suffix forms ----

// spec: CLI-5 LNK-4 -- the suffix forms of an item-link identity end at
// its `#<path>`: `repo#<path>`, `owner/repo#<path>`, and the full identity
// select it, but a tail of the path does not. Before, `review` (meant for
// a repo named `review`) also selected `host/o/lib#skills/review`, so
// `forget 'review#*'` removed the link's item too.
#[test]
fn a_suffix_inside_a_link_path_does_not_select_the_link() {
    let link = "github.com/o/lib#skills/review";
    for sel in [link, "o/lib#skills/review", "lib#skills/review"] {
        assert!(source_matches(link, sel), "{sel}");
        assert!(source_matches_glob(link, sel), "{sel}");
    }
    for sel in ["review", "skills/review"] {
        assert!(!source_matches(link, sel), "{sel}");
        assert!(!source_matches_glob(link, sel), "{sel}");
    }
    // A glob still matches the whole identity, and an aliased link keeps
    // its alias in every form.
    assert!(source_matches_glob(link, "*review"));
    assert!(!source_matches_glob(link, "rev*"));
    let aliased = "github.com/o/lib#skills/review@jk";
    assert!(source_matches(aliased, "lib#skills/review@jk"));
    assert!(!source_matches(aliased, "review@jk"));
    // A plain identity is unchanged.
    let plain = "github.com/acme/review";
    for sel in [plain, "acme/review", "review"] {
        assert!(source_matches(plain, sel), "{sel}");
    }
    assert!(!source_matches(plain, "eview"));
}

// ---- parse_hook_target ----

// spec: CLI-194
#[test]
fn parse_hook_target_no_hash_is_source() {
    // A bare name, an owner/repo pair, and a full host/owner/repo are all
    // source selectors when they contain no `#`.
    let t = parse_hook_target("agents").unwrap();
    assert!(matches!(t, HookTarget::Source(s) if s == "agents"));

    let t = parse_hook_target("owner/repo").unwrap();
    assert!(matches!(t, HookTarget::Source(s) if s == "owner/repo"));

    let t = parse_hook_target("github.com/owner/repo").unwrap();
    assert!(matches!(t, HookTarget::Source(s) if s == "github.com/owner/repo"));
}

// spec: CLI-194
#[test]
fn parse_hook_target_glob_source() {
    // Glob metacharacters with no `#` remain a source selector.
    let t = parse_hook_target("*").unwrap();
    assert!(matches!(t, HookTarget::Source(s) if s == "*"));

    let t = parse_hook_target("owner/*").unwrap();
    assert!(matches!(t, HookTarget::Source(s) if s == "owner/*"));
}

// spec: CLI-194
#[test]
fn parse_hook_target_with_hash_is_item() {
    // Bare item ref: source="agents", name="scan", kind=None.
    let t = parse_hook_target("agents#scan").unwrap();
    match t {
        HookTarget::Item(r) => {
            assert_eq!(r.source.as_deref(), Some("agents"));
            assert_eq!(r.name, "scan");
            assert_eq!(r.kind, None);
        }
        HookTarget::Source(_) => panic!("expected Item"),
    }

    // Kind-qualified item ref.
    let t = parse_hook_target("owner/repo#skill:scan").unwrap();
    match t {
        HookTarget::Item(r) => {
            assert_eq!(r.source.as_deref(), Some("owner/repo"));
            assert_eq!(r.kind, Some(ItemKind::Skill));
            assert_eq!(r.name, "scan");
        }
        HookTarget::Source(_) => panic!("expected Item"),
    }

    // Glob item ref.
    let t = parse_hook_target("agents#*").unwrap();
    match t {
        HookTarget::Item(r) => {
            assert_eq!(r.source.as_deref(), Some("agents"));
            assert_eq!(r.name, "*");
        }
        HookTarget::Source(_) => panic!("expected Item"),
    }
}

// spec: CLI-194
#[test]
fn parse_hook_target_invalid_item_ref_errors() {
    // A hash with an empty repo part is invalid.
    assert!(matches!(
        parse_hook_target("#item"),
        Err(MindError::InvalidItemRef { .. })
    ));
    // A hash with a bad kind (empty name after kind) is invalid.
    assert!(matches!(
        parse_hook_target("repo#skill:"),
        Err(MindError::InvalidItemRef { .. })
    ));
}

fn cat(kind: ItemKind, name: &str, source: &str) -> CatalogItem {
    CatalogItem {
        kind,
        name: name.to_string(),
        source: source.to_string(),
        plugin: None,
        prefix: None,
        path: PathBuf::new(),
        description: None,
        when_to_use: None,
        link_rel: None,
        bin: None,
        build: None,
        requires: Vec::new(),
        expand: Vec::new(),
        hooks: Vec::new(),
        ignore: None,
    }
}

#[test]
fn parses_bare_name_as_any_kind() {
    let r = parse_item_ref("review").unwrap();
    assert_eq!(r.kind, None);
    assert_eq!(r.name, "review");
    assert_eq!(r.source, None);
}

#[test]
fn parses_kind_prefix() {
    let r = parse_item_ref("skill:review").unwrap();
    assert_eq!(r.kind, Some(ItemKind::Skill));
    assert_eq!(r.name, "review");
}

#[test]
fn parses_source_qualified() {
    let r = parse_item_ref("james/agents#agent:dev").unwrap();
    assert_eq!(r.source.as_deref(), Some("james/agents"));
    assert_eq!(r.kind, Some(ItemKind::Agent));
    assert_eq!(r.name, "dev");
}

// spec: NS-26
#[test]
fn colon_token_is_kind_only_when_reserved_word() {
    // A non-kind pre-colon token: the WHOLE ref is the effective name, kind=None.
    // This lets a prefixed effective name like `jk:review` be used as a ref.
    let r = parse_item_ref("jk:review").unwrap();
    assert_eq!(r.kind, None);
    assert_eq!(r.name, "jk:review");
    assert_eq!(r.source, None);

    // A reserved kind word stays kind-qualified.
    let s = parse_item_ref("skill:review").unwrap();
    assert_eq!(s.kind, Some(ItemKind::Skill));
    assert_eq!(s.name, "review");

    // Resolve by effective name: an item whose effective name is `jk:review`
    // (built with prefix=None so this is independent of the separator constant)
    // is found by the kindless effective-name ref.
    let items = vec![cat(ItemKind::Skill, "jk:review", "agents")];
    let found = resolve(&items, &parse_item_ref("jk:review").unwrap(), 1).unwrap();
    assert_eq!(found.effective_name(), "jk:review");

    // Source-qualified, kindless: the post-`#` token still parses as a name.
    let q = parse_item_ref("owner/repo#jk:review").unwrap();
    assert_eq!(q.source.as_deref(), Some("owner/repo"));
    assert_eq!(q.kind, None);
    assert_eq!(q.name, "jk:review");
}

#[test]
fn source_selector_matches_full_name_or_trailing_suffix() {
    let full = "github.com/james/agents";
    assert!(source_matches(full, "github.com/james/agents"));
    assert!(source_matches(full, "james/agents"));
    assert!(source_matches(full, "agents"));
    // Not a component-boundary suffix.
    assert!(!source_matches(full, "james"));
    assert!(!source_matches(full, "ts"));
    assert!(!source_matches(full, "bob/agents"));
}

// STO-64: `source_matches` treats `@` as an ordinary character in the
// suffix it compares (it only splits on `/`), so an `<repo>@<alias>`-style
// selector like `unmeld foo@bar` still matches by trailing-suffix, exactly
// as any other selector does -- this function's own semantics are
// unchanged by the CLI-204/STO-64 tightening. What DID change is at the
// identity-construction layer (`source::validate_identity_part`): before
// STO-64, `host/owner/foo@bar` could be produced two ways -- a repo
// literally named `foo@bar` (unaliased), or repo `foo` melded `--namespace bar`
// -- so the string a selector matches against was not reliably tied to
// one meaning. `repo` can no longer contain `@`, so this suffix form is
// now producible only via an identity alias, making a selector like
// `foo@bar` an unambiguous reference to that aliased instance. Driven
// through real `Source` construction (`parse_spec` + `apply_alias`), not
// a hand-built string, so the identity is built exactly as production
// builds it.
// spec: STO-64
#[test]
fn at_suffixed_selector_matches_only_the_aliased_instance_and_is_unambiguous() {
    let mut aliased = crate::source::parse_spec("https://forge.example.com/owner/foo")
        .expect("plain repo must parse");
    aliased.apply_alias(Some("bar".into()));
    assert_eq!(aliased.name, "forge.example.com/owner/foo@bar");

    // The selector `foo@bar` (as `unmeld foo@bar` would parse it) matches
    // the aliased instance's full name by trailing-suffix, same as any
    // other bare-name selector.
    assert!(source_matches(&aliased.name, "foo@bar"));
    // A different alias does not match.
    let mut other = crate::source::parse_spec("https://forge.example.com/owner/foo").unwrap();
    other.apply_alias(Some("baz".into()));
    assert!(!source_matches(&other.name, "foo@bar"));

    // STO-64 pins that no OTHER construction path can produce this same
    // suffix: a repo literally named `foo@bar` is refused at parse time
    // (see `source::tests::at_and_hash_are_rejected_in_repo`), so
    // `foo@bar` can only ever resolve to the identity-aliased instance,
    // never collide with an unaliased repo of that literal name.
    assert!(matches!(
        crate::source::parse_spec("https://forge.example.com/owner/foo@bar"),
        Err(crate::error::MindError::UnsafeRepoSpec { .. })
    ));
}

// spec: CLI-28, CLI-86
#[test]
fn source_glob_matches_full_id_and_suffix_forms() {
    let full = "github.com/jaemk/agents";
    // `*` spans `/`, matching against the full identity as a plain string.
    assert!(source_matches_glob(full, "*agents"));
    assert!(source_matches_glob(full, "github.com/*/agents"));
    assert!(source_matches_glob(full, "*"));
    // Matched against a trailing-suffix form (`agents`).
    assert!(source_matches_glob(full, "ag*"));
    assert!(source_matches_glob(full, "jaemk/*"));
    // `?` and `[..]` metacharacters are honored.
    assert!(source_matches_glob(full, "agent?"));
    assert!(source_matches_glob(full, "[ab]gents"));
}

// spec: CLI-28, CLI-86
#[test]
fn source_glob_matching_nothing_is_false() {
    let full = "github.com/jaemk/agents";
    assert!(!source_matches_glob(full, "*foo"));
    assert!(!source_matches_glob(full, "skills*"));
}

// spec: CLI-28, CLI-86
#[test]
fn source_glob_non_glob_falls_back_to_exact_or_suffix() {
    let full = "github.com/jaemk/agents";
    // No glob metacharacters: exact/suffix semantics of `source_matches`.
    assert!(source_matches_glob(full, "agents"));
    assert!(source_matches_glob(full, "jaemk/agents"));
    assert!(source_matches_glob(full, "github.com/jaemk/agents"));
    // A non-component-boundary substring still does not match without a glob.
    assert!(!source_matches_glob(full, "jaemk"));
    assert!(!source_matches_glob(full, "ts"));
}

// spec: CLI-28, CLI-86
#[test]
fn validate_source_selector_accepts_valid_glob() {
    // A well-formed glob compiles, so validation passes.
    assert!(validate_source_selector("*agents").is_ok());
    assert!(validate_source_selector("github.com/*/agents").is_ok());
    assert!(validate_source_selector("[ab]gents").is_ok());
    assert!(validate_source_selector("agent?").is_ok());
}

// spec: CLI-28, CLI-86
#[test]
fn validate_source_selector_rejects_malformed_glob() {
    // `[bad` opens a character class that is never closed -- glob compilation
    // fails, and validation must surface InvalidPattern (not silently pass and
    // later read as SourceNotFound).
    let err = validate_source_selector("[bad").unwrap_err();
    assert!(
        matches!(err, MindError::InvalidPattern { ref pattern, .. } if pattern == "[bad"),
        "expected InvalidPattern carrying the offending pattern, got {err:?}"
    );
    // The user-facing message names the failure mode.
    assert!(
        err.to_string().contains("not a valid glob selector"),
        "message should explain the invalid glob: {err}"
    );
}

// spec: CLI-86
#[test]
fn validate_source_selector_passes_non_glob() {
    // No glob metacharacters: nothing to compile, always Ok even for a name
    // that would carry an unbalanced bracket meaning only as a literal.
    assert!(validate_source_selector("agents").is_ok());
    assert!(validate_source_selector("github.com/jaemk/agents").is_ok());
    assert!(validate_source_selector("").is_ok());
}

#[test]
fn rejects_bad_refs() {
    for bad in ["", "skill:"] {
        assert!(
            matches!(parse_item_ref(bad), Err(MindError::InvalidItemRef { .. })),
            "expected InvalidItemRef for {bad:?}"
        );
    }
}

#[test]
fn resolves_unique_match() {
    let items = vec![cat(ItemKind::Skill, "review", "agents")];
    let r = parse_item_ref("review").unwrap();
    assert_eq!(resolve(&items, &r, 1).unwrap().name, "review");
}

#[test]
fn errors_on_no_match() {
    let items = vec![cat(ItemKind::Skill, "review", "agents")];
    let r = parse_item_ref("nope").unwrap();
    assert!(matches!(
        resolve(&items, &r, 1),
        Err(MindError::ItemNotFound { .. })
    ));
}

#[test]
fn errors_on_ambiguous_match() {
    let items = vec![
        cat(ItemKind::Skill, "review", "agents"),
        cat(ItemKind::Skill, "review", "other"),
    ];
    let r = parse_item_ref("review").unwrap();
    assert!(matches!(
        resolve(&items, &r, 2),
        Err(MindError::AmbiguousItem { .. })
    ));
}

/// DSC-95: `AmbiguousItem`'s `candidates` (built from `it.source` and
/// `it.key()`, both source-controlled) must reach the caller already
/// sanitized -- `MindError::AmbiguousItem`'s `#[error(...)]` Display has
/// no sanitizing step of its own, so a raw ESC byte in either half of
/// the composed `source#kind:name` candidate would otherwise ride
/// straight to a terminal via `main.rs`'s `eprintln!("error: {err}")`.
/// The candidate string is built from TWO independently sanitized
/// fields (`strip_ansi(&it.source)` and `it.key().display()`), so an ESC
/// is planted in BOTH the source AND the item name here: sanitizing only
/// the source half (e.g. reverting `it.key().display()` back to
/// `it.key().as_str()`) would still compile and would still pass a test
/// that only puts the ESC in `source`.
///
/// Asserts against the `candidates` field directly, not the full
/// `Display` message: `query` echoes the ref the caller passed in
/// verbatim (a CLI-typed string, not source-controlled catalog content)
/// and is a separate, out-of-scope concern from the candidate list this
/// test targets.
// spec: DSC-95
#[test]
fn ambiguous_item_candidates_are_sanitized_for_display() {
    let items = vec![
        cat(ItemKind::Skill, "evil\x1b[32mname", "evil\x1b[31msource"),
        cat(ItemKind::Skill, "evil\x1b[32mname", "other"),
    ];
    let r = parse_item_ref("evil\x1b[32mname").unwrap();
    let err = resolve(&items, &r, 2).unwrap_err();
    match err {
        MindError::AmbiguousItem { candidates, .. } => {
            assert!(
                candidates.iter().all(|c| !c.contains('\x1b')),
                "candidates must not carry a raw ESC byte: {candidates:?}"
            );
            // The sanitized source half (only the first item's source
            // carries the ESC) and the sanitized item name half (every
            // candidate carries it, since both items share the name)
            // must each still be readable post-sanitization.
            assert!(
                candidates.iter().any(|c| c.contains("evilsource")),
                "must still name the sanitized source: {candidates:?}"
            );
            assert!(
                candidates.iter().all(|c| c.contains("evilname")),
                "must still name the sanitized item name in every \
                     candidate: {candidates:?}"
            );
        }
        other => panic!("expected AmbiguousItem, got {other:?}"),
    }
}

#[test]
fn kind_prefix_disambiguates() {
    let items = vec![
        cat(ItemKind::Skill, "x", "a"),
        cat(ItemKind::Agent, "x", "a"),
    ];
    let r = parse_item_ref("agent:x").unwrap();
    assert_eq!(resolve(&items, &r, 1).unwrap().kind, ItemKind::Agent);
}

fn inst(kind: ItemKind, name: &str, source: &str) -> InstalledItem {
    InstalledItem {
        kind,
        name: name.to_string(),
        bare_name: name.to_string(),
        source: source.to_string(),
        plugin: None,
        commit: String::new(),
        hash: String::new(),
        store: String::new(),
        links: Vec::new(),
        description: None,
        install_hooks: Vec::new(),
        dropped_requires: Vec::new(),
        profiles: Vec::new(),
        explicit: false,
        version: None,
        lobe: None,
    }
}

fn manifest(items: Vec<InstalledItem>) -> std::collections::BTreeMap<String, InstalledItem> {
    items.into_iter().map(|it| (it.key().into(), it)).collect()
}

/// DSC-95: `resolve_installed`'s `AmbiguousItem` candidates must reach the
/// caller already sanitized, mirroring `ambiguous_item_candidates_are_sanitized_for_display`
/// for the catalog-side `resolve` above. As there, the ESC is planted in
/// BOTH the source and the item name so both halves of the composed
/// candidate string are exercised -- an ESC in `source` alone would not
/// catch a reversion of the item-name half back to `as_str()`. Asserts
/// against `candidates` directly (see the sibling test's doc for why
/// `query` is out of scope here).
// spec: DSC-95
#[test]
fn resolve_installed_ambiguous_item_candidates_are_sanitized_for_display() {
    let m = manifest(vec![
        inst(ItemKind::Skill, "evil\x1b[32mname", "evil\x1b[31msource"),
        inst(ItemKind::Agent, "evil\x1b[32mname", "other"),
    ]);
    let bare = parse_item_ref("evil\x1b[32mname").unwrap();
    let err = resolve_installed(&m, &bare).unwrap_err();
    match err {
        MindError::AmbiguousItem { candidates, .. } => {
            assert!(
                candidates.iter().all(|c| !c.contains('\x1b')),
                "candidates must not carry a raw ESC byte: {candidates:?}"
            );
            // As in the catalog-side sibling test: only the first item's
            // source carries the ESC, but both items share the ESC-laden
            // name, so the sanitized source half must appear in some
            // candidate and the sanitized name half in all of them.
            assert!(
                candidates.iter().any(|c| c.contains("evilsource")),
                "must still name the sanitized source: {candidates:?}"
            );
            assert!(
                candidates.iter().all(|c| c.contains("evilname")),
                "must still name the sanitized item name in every \
                     candidate: {candidates:?}"
            );
        }
        other => panic!("expected AmbiguousItem, got {other:?}"),
    }
}

/// NS-74: `workflow:review` is the workflow `review` AND the effective name
/// `workflow:review` (a legacy prefix equal to a kind word). Both matching
/// is ambiguous; only the alternate matching resolves to it; only the
/// primary matching is unchanged.
#[test]
fn kind_qualified_ref_also_reads_as_an_effective_name_in_resolve() {
    // spec: NS-74
    let mut aliased = cat(ItemKind::Skill, "review", "h/o/a");
    aliased.prefix = Some("workflow".to_string());
    let wf = cat(ItemKind::Workflow, "review", "h/o/b");
    let r = parse_item_ref("workflow:review").unwrap();

    match resolve(&[aliased.clone(), wf.clone()], &r, 2) {
        Err(MindError::AmbiguousItem { candidates, .. }) => {
            assert_eq!(candidates.len(), 2, "{candidates:?}");
        }
        other => panic!("expected AmbiguousItem, got {other:?}"),
    }
    let only_alt = [aliased];
    assert_eq!(
        resolve(&only_alt, &r, 1).unwrap().kind,
        ItemKind::Skill,
        "only the effective-name reading matches"
    );
    let only_primary = [wf];
    assert_eq!(
        resolve(&only_primary, &r, 1).unwrap().kind,
        ItemKind::Workflow
    );
    // A source selector suppresses the alternate reading.
    let mut aliased2 = cat(ItemKind::Skill, "review", "h/o/a");
    aliased2.prefix = Some("workflow".to_string());
    let scoped = parse_item_ref("h/o/a#workflow:review").unwrap();
    assert!(matches!(
        resolve(&[aliased2], &scoped, 1),
        Err(MindError::ItemNotFound { .. })
    ));
}

#[test]
fn kind_qualified_ref_also_reads_as_an_effective_name_in_resolve_installed() {
    // spec: NS-74
    let m = manifest(vec![
        inst(ItemKind::Skill, "workflow:review", "h/o/a"),
        inst(ItemKind::Workflow, "review", "h/o/b"),
    ]);
    let r = parse_item_ref("workflow:review").unwrap();
    assert!(matches!(
        resolve_installed(&m, &r),
        Err(MindError::AmbiguousItem { .. })
    ));
    let only_alt = manifest(vec![inst(ItemKind::Skill, "workflow:review", "h/o/a")]);
    assert_eq!(
        resolve_installed(&only_alt, &r).unwrap().kind,
        ItemKind::Skill
    );
    let only_primary = manifest(vec![inst(ItemKind::Workflow, "review", "h/o/b")]);
    assert_eq!(
        resolve_installed(&only_primary, &r).unwrap().kind,
        ItemKind::Workflow
    );
}

#[test]
fn alternate_reading_unions_candidates_and_is_suppressed_by_a_source_selector() {
    // spec: NS-74
    let mut aliased = cat(ItemKind::Skill, "review", "h/o/a");
    aliased.prefix = Some("workflow".to_string());
    let wf = cat(ItemKind::Workflow, "review", "h/o/b");
    let r = parse_item_ref("workflow:review").unwrap();
    match resolve(&[aliased, wf], &r, 2) {
        Err(MindError::AmbiguousItem { candidates, .. }) => {
            assert!(
                candidates.iter().any(|c| c.contains("workflow:review"))
                    && candidates.iter().any(|c| c == "h/o/b#workflow:review"),
                "union must name the aliased skill and the workflow: {candidates:?}"
            );
        }
        other => panic!("expected AmbiguousItem, got {other:?}"),
    }
    // Two aliased items and no workflow: the alternate itself is ambiguous.
    let mut a1 = cat(ItemKind::Skill, "review", "h/o/a");
    a1.prefix = Some("workflow".to_string());
    let mut a2 = cat(ItemKind::Skill, "review", "h/o/c");
    a2.prefix = Some("workflow".to_string());
    assert!(matches!(
        resolve(&[a1, a2], &r, 2),
        Err(MindError::AmbiguousItem { .. })
    ));
    // A bare (kind-less) ref never gets an alternate.
    assert!(alternate_ref(&parse_item_ref("review").unwrap()).is_none());
    // Installed: a source selector suppresses the alternate reading.
    let m = manifest(vec![inst(ItemKind::Skill, "workflow:review", "h/o/a")]);
    let scoped = parse_item_ref("h/o/a#workflow:review").unwrap();
    assert!(matches!(
        resolve_installed(&m, &scoped),
        Err(MindError::NotInstalled { .. })
    ));
    // Neither reading matches.
    assert!(matches!(
        resolve_installed(&m, &parse_item_ref("agent:review").unwrap()),
        Err(MindError::NotInstalled { .. })
    ));
}

#[test]
fn installed_lookup_honors_kind_and_source_qualifier() {
    // spec: CLI-40, CLI-63, CLI-71
    let m = manifest(vec![
        inst(ItemKind::Skill, "review", "github.com/james/agents"),
        inst(ItemKind::Agent, "review", "github.com/james/agents"),
    ]);
    // A bare name shared across kinds is ambiguous.
    let bare = parse_item_ref("review").unwrap();
    assert!(matches!(
        resolve_installed(&m, &bare),
        Err(MindError::AmbiguousItem { .. })
    ));
    // A kind prefix disambiguates.
    let skill = parse_item_ref("skill:review").unwrap();
    assert_eq!(resolve_installed(&m, &skill).unwrap().kind, ItemKind::Skill);
    // A source qualifier that does not match yields NotInstalled.
    let wrong = parse_item_ref("other/repo#skill:review").unwrap();
    assert!(matches!(
        resolve_installed(&m, &wrong),
        Err(MindError::NotInstalled { .. })
    ));
    // A matching source qualifier resolves.
    let right = parse_item_ref("james/agents#skill:review").unwrap();
    assert_eq!(resolve_installed(&m, &right).unwrap().kind, ItemKind::Skill);
}

#[test]
fn select_installed_matches_glob_kind_and_source() {
    // spec: CLI-41
    // The manifest is keyed by `kind:effective_name`, so names are distinct.
    let m = manifest(vec![
        inst(ItemKind::Skill, "review", "github.com/james/agents"),
        inst(ItemKind::Skill, "release", "github.com/james/agents"),
        inst(ItemKind::Agent, "dev", "github.com/james/agents"),
        inst(ItemKind::Skill, "audit", "github.com/bob/agents"),
    ]);
    // Glob over all skills (across both sources).
    assert_eq!(
        select_installed(&m, &parse_item_ref("skill:*").unwrap()).len(),
        3
    );
    // Prefix glob.
    assert_eq!(
        select_installed(&m, &parse_item_ref("rele*").unwrap()).len(),
        1
    );
    // Everything.
    assert_eq!(select_installed(&m, &parse_item_ref("*").unwrap()).len(), 4);
    // Source-scoped glob.
    assert_eq!(
        select_installed(&m, &parse_item_ref("bob/agents#*").unwrap()).len(),
        1
    );
    // Exact name (no glob) still matches by equality.
    assert_eq!(
        select_installed(&m, &parse_item_ref("review").unwrap()).len(),
        1
    );
}

// spec: CLI-65
#[test]
fn installed_matches_glob_bare_star_matches_all() {
    let items = [
        inst(ItemKind::Skill, "review", "github.com/james/agents"),
        inst(ItemKind::Agent, "dev", "github.com/james/agents"),
        inst(ItemKind::Rule, "style", "github.com/bob/agents"),
    ];
    let r = parse_item_ref("*").unwrap();
    assert!(items.iter().all(|it| installed_matches_glob(it, &r)));
}

// spec: CLI-65
#[test]
fn installed_matches_glob_kind_prefix_narrows() {
    let skill = inst(ItemKind::Skill, "review", "github.com/james/agents");
    let agent = inst(ItemKind::Agent, "dev", "github.com/james/agents");
    let r = parse_item_ref("skill:*").unwrap();
    assert!(installed_matches_glob(&skill, &r));
    assert!(!installed_matches_glob(&agent, &r));
}

// spec: CLI-65
#[test]
fn installed_matches_glob_source_qualifier_narrows() {
    let james = inst(ItemKind::Skill, "review", "github.com/james/agents");
    let bob = inst(ItemKind::Skill, "audit", "github.com/bob/agents");
    let r = parse_item_ref("james/agents#*").unwrap();
    assert!(installed_matches_glob(&james, &r));
    assert!(!installed_matches_glob(&bob, &r));
}

// spec: CLI-65
#[test]
fn installed_matches_glob_exact_name_matches_only_that_item() {
    let review = inst(ItemKind::Skill, "review", "github.com/james/agents");
    let release = inst(ItemKind::Skill, "release", "github.com/james/agents");
    let r = parse_item_ref("review").unwrap();
    assert!(installed_matches_glob(&review, &r));
    assert!(!installed_matches_glob(&release, &r));
}

// spec: CLI-65
#[test]
fn installed_matches_glob_non_matching_glob_is_false() {
    let review = inst(ItemKind::Skill, "review", "github.com/james/agents");
    let r = parse_item_ref("xyz*").unwrap();
    assert!(!installed_matches_glob(&review, &r));
    // Control: a glob that does fit the same item matches.
    let fits = parse_item_ref("rev*").unwrap();
    assert!(installed_matches_glob(&review, &fits));
}

#[test]
fn all_selector_appends_glob_and_rejects_hash() {
    // spec: CLI-36
    assert_eq!(
        all_selector("local/dev/agents").unwrap(),
        "local/dev/agents#*"
    );
    assert_eq!(all_selector("agents").unwrap(), "agents#*");
    // Whitespace is trimmed before the suffix is appended.
    assert_eq!(all_selector("  agents  ").unwrap(), "agents#*");
    // A ref that already names an item (carries `#`) is rejected.
    assert!(matches!(
        all_selector("agents#review"),
        Err(MindError::InvalidItemRef { .. })
    ));
    assert!(matches!(
        all_selector("agents#*"),
        Err(MindError::InvalidItemRef { .. })
    ));
}

#[test]
fn detects_glob_patterns() {
    assert!(is_glob("*"));
    assert!(is_glob("review*"));
    assert!(is_glob("skill:*"));
    assert!(!is_glob("review"));
}

// ----- DSC-62 / DSC-63: select_by_bare_refs subset filtering -----

#[test]
fn select_by_bare_refs_matches_kind_and_bare_name() {
    // spec: DSC-62 — a bare kind:name ref selects exactly the item of that
    // kind and bare name; an unlisted item is excluded.
    let items = vec![
        cat(ItemKind::Skill, "review", "a"),
        cat(ItemKind::Agent, "dev", "a"),
        cat(ItemKind::Rule, "style", "a"),
    ];
    let refs = vec!["skill:review".to_string(), "agent:dev".to_string()];
    let picked = select_by_bare_refs(&items, &refs);
    assert_eq!(picked.len(), 2);
    assert!(
        picked
            .iter()
            .any(|it| it.kind == ItemKind::Skill && it.name == "review")
    );
    assert!(
        picked
            .iter()
            .any(|it| it.kind == ItemKind::Agent && it.name == "dev")
    );
    assert!(
        !picked.iter().any(|it| it.name == "style"),
        "an unlisted item must not be selected"
    );
}

#[test]
fn select_by_bare_refs_distinguishes_kind_for_same_bare_name() {
    // spec: DSC-63 — refs carry an explicit kind, so two items sharing a bare
    // name across kinds are not conflated: skill:x selects only the skill.
    let items = vec![
        cat(ItemKind::Skill, "x", "a"),
        cat(ItemKind::Agent, "x", "a"),
    ];
    let only_skill = select_by_bare_refs(&items, &["skill:x".to_string()]);
    assert_eq!(only_skill.len(), 1);
    assert_eq!(only_skill[0].kind, ItemKind::Skill);

    let only_agent = select_by_bare_refs(&items, &["agent:x".to_string()]);
    assert_eq!(only_agent.len(), 1);
    assert_eq!(only_agent[0].kind, ItemKind::Agent);

    // Both refs select both items.
    let both = select_by_bare_refs(&items, &["skill:x".to_string(), "agent:x".to_string()]);
    assert_eq!(both.len(), 2);
}

#[test]
fn select_by_bare_refs_matches_by_bare_not_effective_name() {
    // spec: DSC-63 — matching is against the BARE name, so a prefixed item is
    // still selected by its bare ref (the prefix is an install-time transform).
    let mut item = cat(ItemKind::Skill, "review", "a");
    item.prefix = Some("pfx".to_string());
    assert_eq!(item.effective_name(), "pfx:review");
    let items = vec![item];

    // The bare ref selects it.
    let by_bare = select_by_bare_refs(&items, &["skill:review".to_string()]);
    assert_eq!(by_bare.len(), 1, "bare ref must select the prefixed item");

    // A ref written with the prefix does NOT match (refs are bare in source truth).
    let by_prefixed = select_by_bare_refs(&items, &["skill:pfx:review".to_string()]);
    assert!(
        by_prefixed.is_empty(),
        "a prefixed-name ref must not match; refs are bare names"
    );
}

#[test]
fn select_by_bare_refs_matches_kindless_and_skips_malformed_refs() {
    // spec: DSC-63 — a ref without a kind names the items of every kind with
    // that name, and a malformed ref is skipped rather than panicking.
    let items = vec![
        cat(ItemKind::Skill, "review", "a"),
        cat(ItemKind::Agent, "dev", "a"),
        cat(ItemKind::Command, "review", "a"),
        cat(ItemKind::Command, "frontend:build", "a"),
    ];
    let keys = |r: &str| -> Vec<String> {
        select_by_bare_refs(&items, &[r.to_string()])
            .into_iter()
            .map(|it| format!("{}:{}", it.kind.as_str(), it.name))
            .collect()
    };
    assert_eq!(keys("review"), ["skill:review", "command:review"]);
    assert_eq!(keys("frontend:build"), ["command:frontend:build"]);
    // A source qualifier is not part of a bare ref.
    assert!(keys("a#review").is_empty());
    // A prefix that is not a kind word is part of the name; an empty name
    // after a kind word is malformed.
    assert!(select_by_bare_refs(&items, &["bogus:review".to_string()]).is_empty());
    assert!(select_by_bare_refs(&items, &["skill:".to_string()]).is_empty());
    assert!(select_by_bare_refs(&items, &["".to_string()]).is_empty());
}

#[test]
fn select_by_bare_refs_ref_matching_nothing_yields_empty() {
    // spec: DSC-62 — a well-formed ref naming an item that is not present
    // selects nothing (validation of unknown refs is the caller's job).
    let items = vec![cat(ItemKind::Skill, "review", "a")];
    assert!(
        select_by_bare_refs(&items, &["skill:absent".to_string()]).is_empty(),
        "a ref matching no item yields an empty subset"
    );
    // An empty ref list selects nothing.
    assert!(select_by_bare_refs(&items, &[]).is_empty());
}

#[test]
fn select_by_bare_refs_duplicate_refs_do_not_duplicate_items() {
    // spec: DSC-62 — the result is the matching subset in catalog order; a
    // duplicate ref does not yield the same item twice (iteration is over the
    // catalog, filtered by the ref set).
    let items = vec![
        cat(ItemKind::Skill, "review", "a"),
        cat(ItemKind::Agent, "dev", "a"),
    ];
    let refs = vec![
        "skill:review".to_string(),
        "skill:review".to_string(),
        "skill:review".to_string(),
    ];
    let picked = select_by_bare_refs(&items, &refs);
    assert_eq!(
        picked.len(),
        1,
        "a duplicated ref must not duplicate the item"
    );
    assert_eq!(picked[0].name, "review");
}

#[test]
fn select_by_bare_refs_preserves_catalog_order() {
    // spec: DSC-62 — the subset is returned in catalog order, independent of
    // the order refs are listed in install-items.
    let items = vec![
        cat(ItemKind::Skill, "review", "a"),
        cat(ItemKind::Agent, "dev", "a"),
        cat(ItemKind::Rule, "style", "a"),
    ];
    // Refs in reverse order; result follows catalog order.
    let refs = vec![
        "rule:style".to_string(),
        "agent:dev".to_string(),
        "skill:review".to_string(),
    ];
    let picked = select_by_bare_refs(&items, &refs);
    assert_eq!(picked.len(), 3);
    assert_eq!(picked[0].name, "review");
    assert_eq!(picked[1].name, "dev");
    assert_eq!(picked[2].name, "style");
}

#[test]
fn select_matches_glob_kind_and_source() {
    let items = vec![
        cat(ItemKind::Skill, "review", "a"),
        cat(ItemKind::Skill, "release", "a"),
        cat(ItemKind::Agent, "dev", "a"),
        cat(ItemKind::Skill, "review", "b"),
    ];
    // Glob over all skills.
    assert_eq!(select(&items, &parse_item_ref("skill:*").unwrap()).len(), 3);
    // Prefix glob.
    assert_eq!(select(&items, &parse_item_ref("rele*").unwrap()).len(), 1);
    // Everything.
    assert_eq!(select(&items, &parse_item_ref("*").unwrap()).len(), 4);
    // Source-scoped glob.
    assert_eq!(select(&items, &parse_item_ref("a#*").unwrap()).len(), 3);
    // Source + kind + glob compose: skills of source a.
    assert_eq!(
        select(&items, &parse_item_ref("a#skill:*").unwrap()).len(),
        2
    );
    // Exact name (no glob) still matches by equality.
    assert_eq!(select(&items, &parse_item_ref("dev").unwrap()).len(), 1);
}
