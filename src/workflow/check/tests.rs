#![cfg(test)]

use super::*;

fn meta(name: Option<&str>, description: Option<&str>) -> WorkflowMeta {
    WorkflowMeta {
        name: name.map(str::to_string),
        description: description.map(str::to_string),
        when_to_use: None,
    }
}

/// A [`WorkflowRead`] as an uncapped read of a file of `size` would produce.
fn read_of(meta: WorkflowMeta, size: Option<u64>) -> WorkflowRead {
    WorkflowRead {
        meta,
        size,
        over_mind_cap: None,
    }
}

/// A complete `meta` under the cap is not reported.
// spec: WF-30
#[test]
fn a_loadable_workflow_has_no_skip_reasons() {
    let m = meta(Some("review"), Some("Review the diff"));
    assert!(skip_reasons(&read_of(m, Some(1024))).is_empty());
}

/// An unreadable `meta` is ONE reason, not three, and it says what mind
/// read rather than claiming the file declares no `meta` at all -- which is
/// false for a present-but-empty `export const meta = {}`.
// spec: WF-30
#[test]
fn an_unreadable_meta_is_a_single_skip_reason() {
    let reasons = skip_reasons(&read_of(WorkflowMeta::default(), Some(10)));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("mind read no `name`, `description`, or `whenToUse`"),
        "{reasons:?}"
    );
}

/// Missing and empty are distinguished, and both are reported.
// spec: WF-30
#[test]
fn a_missing_name_and_an_empty_description_are_both_reported() {
    let reasons = skip_reasons(&read_of(meta(None, Some("   ")), None));
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(reasons[0].contains("`meta.name` is missing"), "{reasons:?}");
    assert!(
        reasons[1].contains("`meta.description` is empty"),
        "{reasons:?}"
    );
}

/// The size cap is a reason on its own, over an otherwise complete `meta`.
// spec: WF-7 WF-30 WF-32
#[test]
fn a_file_over_the_cap_is_reported_by_itself() {
    let m = meta(Some("review"), Some("Review the diff"));
    assert!(
        skip_reasons(&read_of(m.clone(), Some(SIZE_CAP))).is_empty(),
        "cap is not <"
    );
    let reasons = skip_reasons(&read_of(m, Some(SIZE_CAP + 1)));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("524288-byte cap"), "{reasons:?}");
}

/// A read mind's OWN cap refused says nothing about the file's `meta`: it
/// is reported as mind's cap, naming the flag that raises it, and not as a
/// defect in the source. The harness's own cap still applies, since that
/// one is read off the file's size rather than its content.
// spec: WF-56
#[test]
fn minds_own_cap_is_reported_apart_from_what_the_file_declares() {
    let capped = WorkflowRead {
        meta: WorkflowMeta::default(),
        size: Some(SIZE_CAP + 1),
        over_mind_cap: Some(2048),
    };
    let reasons = skip_reasons(&capped);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("524288-byte cap"), "{reasons:?}");
    assert!(
        !reasons.iter().any(|r| r.contains("mind read no")),
        "an unread file must not be reported as an empty one: {reasons:?}"
    );
    let notice = cap_notice(&capped).expect("the cap is reported on its own terms");
    assert!(notice.contains("2 KiB"), "{notice}");
    assert!(notice.contains("--max-metadata-size"), "{notice}");
    assert!(
        !notice.contains("will not load"),
        "mind read nothing, so it claims nothing about the harness: {notice}"
    );
    // An ordinary read has no such notice.
    assert_eq!(
        cap_notice(&read_of(WorkflowMeta::default(), Some(10))),
        None
    );
}

/// `read` of an absent file yields the empty meta WF-5 promises, not an
/// error, and does not claim mind's cap was involved.
// spec: WF-5 WF-30 WF-56
#[test]
fn reading_an_absent_file_yields_an_empty_meta() {
    let r = read(Path::new("./does-not-exist-workflow.js"));
    assert!(r.meta.is_empty());
    assert_eq!(r.size, None);
    assert_eq!(r.over_mind_cap, None);
}

/// A `meta.name` carrying an invisible code point is no usable name: it is
/// reported as its own defect, and it never becomes a harness name that
/// would print as some other name entirely.
// spec: WF-58
#[test]
fn an_invisible_character_in_a_meta_name_is_not_a_usable_name() {
    let m = meta(Some("revi\u{200B}ew"), Some("Review the diff"));
    assert_eq!(
        harness_name(&m),
        None,
        "a name that prints as a different string is not one mind can use"
    );
    let reasons = skip_reasons(&read_of(m.clone(), Some(10)));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("control or invisible character"),
        "{reasons:?}"
    );
    // And with no harness name there is no divergence to report on top,
    // which would have read "resolves it as 'review', not 'review'".
    assert_eq!(
        divergence("review", "review", harness_name(&m).as_deref()),
        None
    );
}

/// The trim comes BEFORE the WF-58 character test, so a name whose only
/// defect is padding is a usable name (and agrees with the item's own name),
/// while a control character the trim cannot reach makes it unusable. Get
/// the order wrong the other way and every padded name becomes a defect.
// spec: WF-58 WF-24
#[test]
fn a_padded_name_trims_while_an_interior_control_character_does_not() {
    for padded in ["  review  ", "\treview\n", "review\n"] {
        let m = meta(Some(padded), Some("d"));
        assert_eq!(
            harness_name(&m).as_deref(),
            Some("review"),
            "padding is trimmed, not a defect: {padded:?}"
        );
        assert!(
            skip_reasons(&read_of(m.clone(), Some(10))).is_empty(),
            "a padded name draws no reason: {padded:?}"
        );
        assert_eq!(
            divergence("review", "review", harness_name(&m).as_deref()),
            None,
            "and it agrees with the item's own name: {padded:?}"
        );
    }
    for hostile in [
        "revi\tew",
        "revi\u{1b}[31mew",
        "revi\u{202E}ew",
        "revi\u{200B}ew",
    ] {
        let m = meta(Some(hostile), Some("d"));
        assert_eq!(
            harness_name(&m),
            None,
            "an interior control/invisible character is unusable: {hostile:?}"
        );
        let reasons = skip_reasons(&read_of(m, Some(10)));
        assert!(
            reasons.iter().any(|r| r.contains("control or invisible")),
            "and is reported as its own reason: {hostile:?} -> {reasons:?}"
        );
    }
    // A name that is nothing BUT whitespace is empty, not unusable: the trim
    // reaches it, so the wording that fits is `is empty`.
    let reasons = skip_reasons(&read_of(meta(Some("\t  "), Some("d")), Some(10)));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("`meta.name` is empty"), "{reasons:?}");
    // A name that is nothing but an invisible character has no trim to reach
    // it, so it is the WF-58 reason instead.
    let reasons = skip_reasons(&read_of(meta(Some("\u{200B}"), Some("d")), Some(10)));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("control or invisible"), "{reasons:?}");
}

/// An unusable name is one reason among the others its `meta` earns, not a
/// replacement for them: the missing `description` beside it is still
/// reported, and so is the WF-7 overage.
// spec: WF-58 WF-30 WF-7
#[test]
fn an_unusable_name_does_not_suppress_the_other_reasons() {
    let reasons = skip_reasons(&read_of(
        meta(Some("revi\u{200B}ew"), None),
        Some(SIZE_CAP + 1),
    ));
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    assert!(reasons[0].contains("control or invisible"), "{reasons:?}");
    assert!(
        reasons[1].contains("`meta.description` is missing"),
        "{reasons:?}"
    );
    assert!(reasons[2].contains("524288-byte cap"), "{reasons:?}");
}

/// The other half of WF-56: a capped read whose file size is unknown too
/// (the file went away between the read and the `stat`) reports the cap and
/// nothing else. No reason may be invented for a file mind never saw.
// spec: WF-56
#[test]
fn a_capped_read_with_no_size_reports_only_the_cap() {
    let capped = WorkflowRead {
        meta: WorkflowMeta::default(),
        size: None,
        over_mind_cap: Some(1024),
    };
    assert!(skip_reasons(&capped).is_empty(), "nothing is known");
    let notice = cap_notice(&capped).expect("an over-cap read yields a notice");
    assert!(
        notice.contains("over mind's own 1 KiB metadata read cap"),
        "{notice}"
    );
}

/// The claimant cap is exclusive: exactly [`MAX_NAMED_CLAIMANTS`] others are
/// all named with no count appended, and one more tips it over. A cap that
/// were off by one here would either drop a claimant silently or say "and 0
/// more".
// spec: WF-59
#[test]
fn the_claimant_cap_is_exclusive_at_its_boundary() {
    let keys: Vec<String> = (0..4).map(|i| format!("workflow:w{i}")).collect();
    let at = collision("deploy", &keys[..MAX_NAMED_CLAIMANTS]);
    assert!(at.contains("workflow:w0, workflow:w1, workflow:w2"), "{at}");
    assert!(!at.contains("more"), "exactly the cap names them all: {at}");
    assert!(at.contains("also claim:"), "plural at three: {at}");
    let over = collision("deploy", &keys);
    assert!(over.contains("and 1 more"), "{over}");
    assert!(!over.contains("workflow:w3"), "{over}");
}

/// Grouping is by name, in order of each name's FIRST claim, and a claimant
/// list keeps the order the claims arrived in. `collisions` then names the
/// first claimant as the subject and never repeats it among the others --
/// which is what keeps a report from reading "x also claims" against x.
// spec: WF-59 WF-29
#[test]
fn claim_groups_keep_first_claim_order_and_never_list_the_subject() {
    let claims: Vec<(String, String)> = [
        ("ship", "workflow:zeta"),
        ("deploy", "workflow:mid"),
        ("ship", "workflow:alpha"),
        ("solo", "workflow:only"),
        ("deploy", "workflow:other"),
    ]
    .into_iter()
    .map(|(n, k)| (n.to_string(), k.to_string()))
    .collect();

    let groups = claim_groups(&claims);
    assert_eq!(
        groups
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<&str>>(),
        vec!["ship", "deploy"],
        "first-claim order, and `solo` is no group: {groups:?}"
    );
    assert_eq!(groups[0].1, vec!["workflow:zeta", "workflow:alpha"]);

    let reports = collisions(&claims);
    assert_eq!(reports.len(), 2, "{reports:?}");
    assert_eq!(
        reports[0].0, "workflow:zeta",
        "the first claimant is subject"
    );
    assert!(
        reports[0].1.contains("workflow:alpha also claims"),
        "{}",
        reports[0].1
    );
    for (subject, msg) in &reports {
        assert!(
            !msg.contains(&format!("{subject} also")),
            "the subject must not be listed among the others: {msg}"
        );
    }
    // Nothing to group is nothing to report.
    assert!(claim_groups(&[]).is_empty());
    assert!(collisions(&[]).is_empty());
}

/// Two DIFFERENT names never share a group, however similar they look once
/// displayed: the comparison is the exact string, which is why WF-58 refuses
/// a name that only prints like another one.
// spec: WF-59 WF-58
#[test]
fn grouping_compares_exact_names_not_displayed_ones() {
    let claims: Vec<(String, String)> = [
        ("deploy", "workflow:a"),
        ("deploy ", "workflow:b"),
        ("Deploy", "workflow:c"),
    ]
    .into_iter()
    .map(|(n, k)| (n.to_string(), k.to_string()))
    .collect();
    assert!(
        claim_groups(&claims).is_empty(),
        "three distinct strings are three names"
    );
}

/// A token in `meta.name` expands before the comparison (WF-23), so a
/// tokenized name under a prefix does NOT diverge. The UNINSTALLED form is
/// the only one that takes a prefix: the installed file carries the
/// expanded literal, which is what [`harness_name`] models.
// spec: WF-23 WF-24
#[test]
fn a_tokenized_meta_name_matches_the_prefixed_effective_name() {
    let m = meta(Some("{{ns:review}}"), Some("d"));
    let siblings: HashSet<String> = ["review".to_string()].into_iter().collect();
    let name = harness_name_with_bare(&m, &Some("jk".to_string()), &siblings, &HashSet::new());
    assert_eq!(name.as_deref(), Some("jk:review"));
    assert_eq!(divergence("jk:review", "review", name.as_deref()), None);
    // And the installed copy, where the token is already a literal.
    let installed = meta(Some("jk:review"), Some("d"));
    assert_eq!(harness_name(&installed).as_deref(), Some("jk:review"));
}

/// The same file under no prefix expands bare and still agrees.
// spec: WF-23 WF-24
#[test]
fn a_tokenized_meta_name_expands_bare_without_a_prefix() {
    let m = meta(Some("{{ns:review}}"), Some("d"));
    let siblings: HashSet<String> = ["review".to_string()].into_iter().collect();
    let name = harness_name_with_bare(&m, &None, &siblings, &HashSet::new());
    assert_eq!(name.as_deref(), Some("review"));
    assert_eq!(divergence("review", "review", name.as_deref()), None);
}

/// A literal name that differs from the item's effective name diverges, and
/// the message names both spellings plus the token remedy.
///
/// The remedy names the BARE name. `{{ns:}}` resolves against bare sibling
/// names, so the prefixed spelling would be a token naming no sibling, and
/// an author who followed the advice would get a hard `bad-reference`
/// instead of a working install.
// spec: WF-24 NS-11
#[test]
fn a_literal_meta_name_diverges_from_a_prefixed_effective_name() {
    let m = meta(Some("review"), Some("d"));
    let name = harness_name_with_bare(
        &m,
        &Some("jk".to_string()),
        &HashSet::new(),
        &HashSet::new(),
    );
    assert_eq!(name.as_deref(), Some("review"));
    let msg = divergence("jk:review", "review", name.as_deref()).expect("diverges");
    assert!(msg.contains("'review'"), "{msg}");
    assert!(msg.contains("'jk:review'"), "{msg}");
    assert!(
        msg.contains("{{ns:review}}"),
        "the remedy must be a token that resolves: {msg}"
    );
    assert!(
        !msg.contains("{{ns:jk:review}}"),
        "a prefixed referent resolves to no sibling (NS-11): {msg}"
    );
}

/// No readable name is WF-30's business, not WF-24's: no divergence.
// spec: WF-24 WF-30
#[test]
fn an_unreadable_name_does_not_also_report_a_divergence() {
    let m = meta(None, Some("d"));
    assert_eq!(harness_name(&m), None);
    assert_eq!(divergence("review", "review", None), None);
}

/// A `meta.name` token naming no sibling yields no name, so the hard
/// `bad-reference` elsewhere is not doubled by a derived divergence.
// spec: WF-24 WF-27
#[test]
fn an_unresolvable_token_in_a_meta_name_yields_no_harness_name() {
    let m = meta(Some("{{ns:typo}}"), Some("d"));
    assert_eq!(
        harness_name_with_bare(&m, &None, &HashSet::new(), &HashSet::new()),
        None
    );
}

/// A `{{ns:}}` naming a sibling AGENT expands bare even under a prefix, the
/// way install writes it, so the predicted name carries no prefix and there
/// is no divergence to report.
// spec: NS-42 WF-23 WF-24
#[test]
fn an_agent_referent_in_a_meta_name_expands_bare_under_a_prefix() {
    let m = meta(Some("{{ns:review}}"), Some("d"));
    let siblings: HashSet<String> = ["review".to_string()].into_iter().collect();
    let bare: HashSet<String> = ["review".to_string()].into_iter().collect();
    let name = harness_name_with_bare(&m, &Some("jk".to_string()), &siblings, &bare);
    assert_eq!(name.as_deref(), Some("review"));
    assert_eq!(divergence("review", "review", name.as_deref()), None);
}

/// The collision message agrees in number with how many others claim it.
// spec: WF-29
#[test]
fn the_collision_message_names_every_other_claimant() {
    let one = collision("review", &["workflow:jk:review".to_string()]);
    assert!(one.contains("workflow:jk:review also claims"), "{one}");
    let two = collision(
        "review",
        &["workflow:a".to_string(), "workflow:b".to_string()],
    );
    assert!(two.contains("workflow:a, workflow:b also claim:"), "{two}");
}

/// However many workflows pile onto one name, the message names a few and
/// counts the rest: the report is bounded by the wording, not by the size
/// of the source.
// spec: WF-59
#[test]
fn a_collision_message_caps_the_claimants_it_names() {
    let others: Vec<String> = (0..300).map(|i| format!("workflow:w{i:03}")).collect();
    let msg = collision("deploy", &others);
    assert!(
        msg.contains("workflow:w000, workflow:w001, workflow:w002"),
        "{msg}"
    );
    assert!(msg.contains("and 297 more"), "{msg}");
    assert!(
        !msg.contains("workflow:w003"),
        "the fourth claimant is counted, not named: {msg}"
    );
    assert!(msg.len() < 400, "the message must stay bounded: {msg}");
}

/// Many claims of one name are ONE group, not one per claimant, and a name
/// only one workflow claims is no group at all.
// spec: WF-59
#[test]
fn claims_group_by_name_into_one_report_each() {
    let mut claims: Vec<(String, String)> = (0..300)
        .map(|i| ("deploy".to_string(), format!("workflow:w{i:03}")))
        .collect();
    claims.push(("lonely".to_string(), "workflow:solo".to_string()));
    claims.push(("ship".to_string(), "workflow:a".to_string()));
    claims.push(("ship".to_string(), "workflow:b".to_string()));

    let groups = claim_groups(&claims);
    assert_eq!(groups.len(), 2, "one group per colliding name: {groups:?}");
    assert_eq!(groups[0].0, "deploy");
    assert_eq!(groups[0].1.len(), 300);
    assert_eq!(groups[1].0, "ship");

    let reports = collisions(&claims);
    assert_eq!(reports.len(), 2, "{reports:?}");
    assert_eq!(
        reports[0].0, "workflow:w000",
        "the first claimant is the subject"
    );
    assert!(reports[0].1.contains("and 296 more"), "{}", reports[0].1);
    assert_eq!(reports[1].0, "workflow:a");
    assert!(
        reports[1].1.contains("workflow:b also claims"),
        "{}",
        reports[1].1
    );
}

/// The tail counts the claimants: "both" for two, "all N" beyond, and the
/// review wording speaks of what mind WOULD install, never "are installed".
// spec: WF-29 WF-59
#[test]
fn the_collision_tail_is_count_aware_and_site_aware() {
    let one = collision("d", &["workflow:a".to_string()]);
    assert!(one.ends_with("and both are installed"), "{one}");
    let three: Vec<String> = (0..3).map(|i| format!("workflow:w{i}")).collect();
    let four = collision("d", &three);
    assert!(four.ends_with("and all 4 are installed"), "{four}");
    assert!(!four.contains("both"), "{four}");

    let claims2: Vec<(String, String)> = vec![
        ("d".into(), "workflow:a".into()),
        ("d".into(), "workflow:b".into()),
    ];
    let r2 = &collisions(&claims2)[0].1;
    assert!(
        r2.ends_with("and mind would install both"),
        "review wording: {r2}"
    );
    assert!(r2.contains("the harness would see one"), "{r2}");
    assert!(!r2.contains("are installed"), "{r2}");
    let claims4: Vec<(String, String)> = (0..4)
        .map(|i| ("d".to_string(), format!("workflow:w{i}")))
        .collect();
    let r4 = &collisions(&claims4)[0].1;
    assert!(r4.ends_with("and mind would install all 4"), "{r4}");
    assert!(!r4.contains("are installed"), "{r4}");
}

/// The 2/3 claimant boundary: two is "both", three is already "all 3" at both
/// sites, and the head is byte-identical between them.
// spec: WF-29 WF-59
#[test]
fn three_claimants_say_all_3_not_both_at_either_site() {
    let others = vec!["workflow:a".to_string(), "workflow:b".to_string()];
    let inst = collision("d", &others);
    assert!(inst.ends_with("and all 3 are installed"), "{inst}");
    assert!(!inst.contains("both"), "{inst}");
    let claims: Vec<(String, String)> = ["workflow:x", "workflow:a", "workflow:b"]
        .iter()
        .map(|k| ("d".to_string(), k.to_string()))
        .collect();
    let rev = &collisions(&claims)[0].1;
    assert!(rev.ends_with("and mind would install all 3"), "{rev}");
    assert!(!rev.contains("both"), "{rev}");
    let head = |s: &str| s.split(": ").next().unwrap().to_string();
    assert!(head(&inst).starts_with("it answers to the harness name 'd'"));
    assert!(rev.starts_with("it answers to the harness name 'd', which"));
}

/// Source-controlled text is stripped as it is composed, at this boundary,
/// so no call site has to remember.
// spec: DSC-95 CLI-224
#[test]
fn a_meta_name_is_sanitized_into_every_message() {
    let msg = divergence("review", "review", Some("ev\u{1b}[31mil")).expect("diverges");
    assert!(!msg.contains('\u{1b}'), "{msg:?}");
    let msg = collision("ev\u{1b}[31mil", &["workflow:x".to_string()]);
    assert!(!msg.contains('\u{1b}'), "{msg:?}");
}
