#![cfg(test)]

use super::*;

fn v(s: &str) -> Version {
    Version::parse(s).unwrap_or_else(|| panic!("{s:?} should parse"))
}

fn r(s: &str) -> Range {
    Range::parse(s).unwrap_or_else(|| panic!("{s:?} should parse as a range"))
}

#[test]
fn version_parses_strict_semver() {
    // spec: VER-10
    for good in [
        "0.0.0",
        "1.2.3",
        "10.20.30",
        "1.0.0-rc.1",
        "1.0.0+b.5",
        "1.0.0-a-b.0+x",
    ] {
        assert_eq!(v(good).to_string(), good);
    }
    for bad in [
        "1.2",
        "1.2.3.4",
        "01.2.3",
        "1.02.3",
        "1.2.3-",
        "1.2.3+",
        "1.2.3-01",
        "1.2.3-a..b",
        "v1.2.3",
        "",
        "1.2.x",
    ] {
        assert!(Version::parse(bad).is_none(), "{bad:?} must not parse");
    }
}

#[test]
fn version_orders_by_precedence_ignoring_build() {
    // spec: VER-11
    let ordered = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
        "1.0.1",
        "1.10.0",
        "2.0.0",
    ];
    for w in ordered.windows(2) {
        assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
    }
    assert_eq!(v("1.2.3+a"), v("1.2.3+b"));
    assert_eq!(v("1.2.3+a"), v("1.2.3"));
}

#[test]
fn a_numeric_prerelease_past_u64_still_orders_numerically() {
    // spec: VER-11 -- a numeric identifier has no size limit, so one that
    // does not fit a u64 is still numeric: above a smaller number, below
    // any alphanumeric identifier.
    let ordered = [
        "1.0.0-9",
        "1.0.0-18446744073709551615",
        "1.0.0-18446744073709551616",
        "1.0.0-100000000000000000000",
        "1.0.0-alpha",
    ];
    for w in ordered.windows(2) {
        assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
    }
    assert_eq!(
        v("1.0.0-18446744073709551616"),
        v("1.0.0-18446744073709551616+b")
    );
}

#[test]
fn template_parses_and_rejects() {
    // spec: VER-1 VER-2
    assert_eq!(
        Template::parse("v{version}").unwrap(),
        Template::Literal {
            prefix: "v".into(),
            suffix: String::new()
        }
    );
    assert_eq!(
        Template::parse("skills-v{version}-final").unwrap(),
        Template::Literal {
            prefix: "skills-v".into(),
            suffix: "-final".into()
        }
    );
    assert!(Template::parse("{version}").is_ok());
    for bad in [
        "v",
        "",
        "{version}-{version}",
        "{name}-{version}",
        "v{version}{x}",
        "-v{version}",
        "a b{version}",
        "a..{version}",
    ] {
        assert!(Template::parse(bad).is_err(), "{bad:?} must be rejected");
    }
}

#[test]
fn template_matches_tags() {
    // spec: VER-10
    let t = Template::parse("skills-v{version}").unwrap();
    assert_eq!(t.match_tag("skills-v1.2.3"), Some(v("1.2.3")));
    assert_eq!(t.match_tag("v1.2.3"), None);
    assert_eq!(t.match_tag("skills-v1.2"), None);
    assert!(t.is_near_miss("skills-v1.2"));
    assert!(t.is_near_miss("skills-v1.2.3.4"));
    assert!(!t.is_near_miss("skills-v1.2.3"));
    assert!(!t.is_near_miss("other"));
    // A remainder that does not start with a digit is some other tag, not
    // a mistyped version: under the default template every tag fits the
    // empty prefix, and `latest` is not worth reporting.
    assert!(!t.is_near_miss("skills-vnext"));
    assert!(Template::Default.is_near_miss("v1.2"));
    assert!(!Template::Default.is_near_miss("latest"));
    assert!(!Template::Default.is_near_miss("stable"));

    // A suffix is stripped as a literal before the version is read, so
    // `1.2.3-stable` is the stable 1.2.3, and a prerelease sits before it.
    let s = Template::parse("{version}-stable").unwrap();
    assert_eq!(s.match_tag("1.2.3-stable"), Some(v("1.2.3")));
    assert!(!s.match_tag("1.2.3-stable").unwrap().is_prerelease());
    assert_eq!(s.match_tag("1.3.0-rc.1-stable"), Some(v("1.3.0-rc.1")));
    assert_eq!(s.match_tag("1.2.3"), None);
    let slash = Template::parse("release/{version}").unwrap();
    assert_eq!(slash.match_tag("release/1.2.3"), Some(v("1.2.3")));

    let d = Template::Default;
    assert_eq!(d.match_tag("v1.2.3"), Some(v("1.2.3")));
    assert_eq!(d.match_tag("1.2.3"), Some(v("1.2.3")));
    assert_eq!(d.match_tag("release-1.2.3"), None);
}

#[test]
fn range_parses_and_rejects() {
    // spec: VER-20
    for (input, shown) in [
        ("^1", "^1"),
        ("^1.2", "^1.2"),
        ("^1.2.3", "^1.2.3"),
        ("1.2", "^1.2"),
        ("=1.2.3", "=1.2.3"),
        ("^1.3.0-rc.1", "^1.3.0-rc.1"),
        ("<2.0", "<2.0"),
        (">=1.2, <2", ">=1.2, <2"),
        (">=1.2,<2", ">=1.2, <2"),
        ("~1.2", "~1.2"),
        ("1.*", "1.*"),
        ("*", "*"),
        ("=1.2", "=1.2"),
        (">=1", ">=1"),
    ] {
        assert_eq!(r(input).to_string(), shown);
    }
    for bad in [
        "",
        " ",
        "^",
        "v1",
        "<",
        "<v2",
        "^1.2.3.4",
        "^1.2-rc.1",
        "^1.2.3+b",
        "<2.0.0+b",
        ">=1.2, ",
        "main",
    ] {
        assert!(Range::parse(bad).is_none(), "{bad:?} must not parse");
    }
}

#[test]
fn caret_follows_cargo() {
    // spec: VER-20
    let cases: &[(&str, &[&str], &[&str])] = &[
        ("^1.2", &["1.2.0", "1.9.9"], &["1.1.9", "2.0.0"]),
        ("^1", &["1.0.0", "1.99.0"], &["0.9.0", "2.0.0"]),
        ("^1.2.3", &["1.2.3", "1.3.0"], &["1.2.2", "2.0.0"]),
        ("^0.3", &["0.3.0", "0.3.9"], &["0.2.9", "0.4.0"]),
        ("^0.3.1", &["0.3.1", "0.3.5"], &["0.3.0", "0.4.0"]),
        ("^0.0.3", &["0.0.3"], &["0.0.4", "0.0.2", "0.1.0"]),
        ("^0.0", &["0.0.0", "0.0.9"], &["0.1.0"]),
        ("^0", &["0.0.0", "0.9.0"], &["1.0.0"]),
        ("=1.2.3", &["1.2.3", "1.2.3+b"], &["1.2.4", "1.2.2"]),
    ];
    for (range, yes, no) in cases {
        let rg = r(range);
        for x in *yes {
            assert!(rg.matches(&v(x)), "{range} should admit {x}");
        }
        for x in *no {
            assert!(!rg.matches(&v(x)), "{range} should refuse {x}");
        }
    }
}

#[test]
fn comparator_ranges_follow_cargo() {
    // spec: VER-20
    let cases: &[(&str, &[&str], &[&str])] = &[
        ("<2.0", &["0.1.0", "1.0.0", "1.99.9"], &["2.0.0", "2.1.0"]),
        (">=1.2, <2", &["1.2.0", "1.9.0"], &["1.1.9", "2.0.0"]),
        (">1.2.3", &["1.2.4", "3.0.0"], &["1.2.3"]),
        ("<=1.4", &["1.4.0", "1.4.9"], &["1.5.0"]),
        ("~1.2", &["1.2.0", "1.2.9"], &["1.3.0", "1.1.9"]),
        ("~1.2.3", &["1.2.3", "1.2.9"], &["1.3.0", "1.2.2"]),
        ("1.*", &["1.0.0", "1.9.9"], &["2.0.0", "0.9.0"]),
        ("=1.2", &["1.2.0", "1.2.9"], &["1.3.0"]),
        ("*", &["0.0.1", "1.0.0", "99.0.0"], &["2.0.0-rc.1"]),
    ];
    for (range, yes, no) in cases {
        let rg = r(range);
        for x in *yes {
            assert!(rg.matches(&v(x)), "{range} should admit {x}");
        }
        for x in *no {
            assert!(!rg.matches(&v(x)), "{range} should refuse {x}");
        }
    }
}

#[test]
fn comparator_ranges_need_a_prerelease_opt_in() {
    // spec: VER-21
    assert!(!r("<2.0").matches(&v("2.0.0-rc.1")));
    assert!(!r("<2.0").matches(&v("1.5.0-rc.1")));
    let rc = r(">=1.3.0-rc.1, <2");
    assert!(rc.matches(&v("1.3.0-rc.2")));
    assert!(rc.matches(&v("1.4.0")));
    assert!(!rc.matches(&v("1.4.0-rc.1")));
}

#[test]
fn prereleases_need_an_opt_in() {
    // spec: VER-21
    assert!(!r("^1.2").matches(&v("1.3.0-rc.1")));
    let rc = r("^1.3.0-rc.1");
    assert!(rc.matches(&v("1.3.0-rc.2")));
    assert!(rc.matches(&v("1.3.0")));
    assert!(rc.matches(&v("1.4.0")));
    assert!(!rc.matches(&v("1.3.0-rc.0")));
    assert!(!rc.matches(&v("1.4.0-rc.1")));
    assert!(r("=1.3.0-rc.1").matches(&v("1.3.0-rc.1")));
}

#[test]
fn releases_dedupe_and_flag_ambiguity() {
    // spec: VER-11
    let tags: Vec<(String, String)> = [
        ("v1.0.0", "aaa"),
        ("1.0.0", "aaa"),
        ("v1.1.0", "bbb"),
        ("1.1.0", "ccc"),
        ("v2.0.0-rc.1", "ddd"),
        ("v1.2", "eee"),
        ("junk", "fff"),
    ]
    .iter()
    .map(|(t, c)| (t.to_string(), c.to_string()))
    .collect();
    let (rels, ambiguous) = releases(&Template::Default, &tags);
    let shown: Vec<String> = rels.iter().map(|r| r.version.to_string()).collect();
    assert_eq!(shown, ["2.0.0-rc.1", "1.0.0"]);
    assert_eq!(ambiguous, [("1.1.0".to_string(), "v1.1.0".to_string())]);
}

#[test]
fn resolve_skips_yanked_and_out_of_range() {
    // spec: VER-40 VER-46
    let tags: Vec<(String, String)> = ["v1.0.0", "v1.1.0", "v1.2.0", "v2.0.0"]
        .iter()
        .map(|t| (t.to_string(), format!("c-{t}")))
        .collect();
    let pick = |range: &str, yanked: &[Version]| {
        resolve(&Template::Default, &tags, &r(range), yanked)
            .selected
            .map(|rel| rel.tag)
    };
    assert_eq!(pick("^1", &[]).as_deref(), Some("v1.2.0"));
    assert_eq!(pick("^1", &[v("1.2.0")]).as_deref(), Some("v1.1.0"));
    assert_eq!(pick("^3", &[]), None);
    // The highest seen is stable and not yanked, in range or not (VER-30).
    let res = resolve(&Template::Default, &tags, &r("^1"), &[v("2.0.0")]);
    assert_eq!(res.highest.map(|rel| rel.tag).as_deref(), Some("v1.2.0"));
}

#[test]
fn caret_of_rewrites_to_the_new_major() {
    // The range rewrite an accepted breaking move applies (VER-62).
    assert_eq!(Range::caret_of(&v("2.0.0")).to_string(), "^2.0.0");
    assert!(Range::caret_of(&v("2.0.0")).matches(&v("2.3.0")));
}

// ---- properties, against the `semver` crate as the oracle ------------

use crate::test_gen::{Gen, cases};

/// A numeric component, small or near the `u64` limit.
fn gen_num(g: &mut Gen) -> u64 {
    match g.below(6) {
        0 => u64::MAX - g.below(3) as u64,
        1 => g.u64(),
        _ => g.below(12) as u64,
    }
}

/// One valid identifier: numeric (no leading zero in a prerelease) or
/// alphanumeric with `-`.
fn gen_ident(g: &mut Gen, prerelease: bool) -> String {
    if g.one_in(2) {
        let n = gen_num(g).to_string();
        if !prerelease && g.one_in(4) {
            return format!("0{n}");
        }
        return n;
    }
    let s = g.string_from(&['a', 'Z', 'r', 'c', '-', '0', '9'], 1, 5);
    if s.bytes().all(|b| b.is_ascii_digit()) {
        format!("{s}x")
    } else {
        s
    }
}

fn gen_idents(g: &mut Gen, prerelease: bool) -> Vec<String> {
    (0..g.range(1, 3))
        .map(|_| gen_ident(g, prerelease))
        .collect()
}

fn gen_version(g: &mut Gen) -> Version {
    Version {
        major: gen_num(g),
        minor: gen_num(g),
        patch: gen_num(g),
        pre: if g.one_in(2) {
            gen_idents(g, true)
        } else {
            Vec::new()
        },
        build: g.one_in(3).then(|| gen_idents(g, false).join(".")),
    }
}

/// A string near the version grammar: mostly the characters a version is
/// made of, so many cases are almost-valid.
fn gen_version_like(g: &mut Gen) -> String {
    if g.one_in(3) {
        let mut s = gen_version(g).to_string();
        // One edit: insert, delete, or replace a char.
        let chars = ['.', '-', '+', '0', '1', 'a', ' ', '^', '=', '*'];
        let at = g.below(s.len() + 1);
        match g.below(3) {
            0 => s.insert(at, *g.pick(&chars)),
            1 if at < s.len() => {
                s.remove(at);
            }
            _ if at < s.len() => s.replace_range(at..=at, &g.pick(&chars).to_string()),
            _ => {}
        }
        return s;
    }
    g.string_from(&['0', '1', '9', '.', '.', '-', '+', 'a', 'z', '0'], 0, 14)
}

// spec: VER-10
#[test]
fn version_parse_agrees_with_semver() {
    cases(0x5e3e_0001, 20_000, |g| {
        let s = gen_version_like(g);
        let ours = Version::parse(&s);
        let theirs = semver::Version::parse(&s).ok();
        assert_eq!(ours.is_some(), theirs.is_some(), "{s:?}");
        if let (Some(o), Some(t)) = (ours, theirs) {
            assert_eq!(o.to_string(), t.to_string(), "{s:?}");
        }
    });
}

// spec: VER-10
#[test]
fn version_display_round_trips() {
    cases(0x5e3e_0002, 5_000, |g| {
        let v = gen_version(g);
        let s = v.to_string();
        let back = Version::parse(&s).unwrap_or_else(|| panic!("{s:?} must parse"));
        assert_eq!(back.to_string(), s);
        assert_eq!(back.build, v.build, "{s:?}");
    });
}

// spec: VER-11
#[test]
fn version_order_is_semver_precedence() {
    cases(0x5e3e_0003, 20_000, |g| {
        let (a, b) = (gen_version(g), gen_version(g));
        // Shared cores make the prerelease comparison the deciding one.
        let b = if g.one_in(2) {
            Version {
                major: a.major,
                minor: a.minor,
                patch: a.patch,
                ..b
            }
        } else {
            b
        };
        let sa = semver::Version::parse(&a.to_string()).unwrap();
        let sb = semver::Version::parse(&b.to_string()).unwrap();
        assert_eq!(a.cmp(&b), sa.cmp_precedence(&sb), "{a} vs {b}");
        assert_eq!(a == b, sa.cmp_precedence(&sb).is_eq(), "{a} vs {b}");
    });
}

fn gen_caret(g: &mut Gen) -> Range {
    let parts = g.range(1, 3);
    let small = |g: &mut Gen| g.below(3) as u64;
    let pre = if parts == 3 && g.one_in(3) {
        gen_idents(g, true)
    } else {
        Vec::new()
    };
    Range::Caret {
        major: small(g),
        minor: (parts >= 2).then(|| small(g)),
        patch: (parts == 3).then(|| small(g)),
        pre,
    }
}

/// A version close to the small cores [`gen_caret`] makes, so a match is
/// as likely as a miss.
fn gen_near_version(g: &mut Gen) -> Version {
    Version {
        major: g.below(3) as u64,
        minor: g.below(3) as u64,
        patch: g.below(3) as u64,
        pre: if g.one_in(3) {
            vec![g.pick(&["alpha", "beta", "1", "0", "rc"]).to_string()]
        } else {
            Vec::new()
        },
        build: None,
    }
}

// spec: VER-20
#[test]
fn range_display_round_trips() {
    cases(0x5e3e_0004, 5_000, |g| {
        let r = if g.one_in(3) {
            Range::Exact(gen_version(g))
        } else {
            gen_caret(g)
        };
        let s = r.to_string();
        let back = Range::parse(&s).unwrap_or_else(|| panic!("{s:?} must parse"));
        assert_eq!(back.to_string(), s);
        assert_eq!(back, r, "{s:?}");
    });
}

// spec: VER-20 VER-21
#[test]
fn caret_matching_agrees_with_cargo() {
    cases(0x5e3e_0005, 20_000, |g| {
        let r = gen_caret(g);
        let v = gen_near_version(g);
        let req = semver::VersionReq::parse(&r.to_string()).unwrap();
        let sv = semver::Version::parse(&v.to_string()).unwrap();
        assert_eq!(r.matches(&v), req.matches(&sv), "{r} vs {v}");
    });
}

// spec: VER-20 VER-22
#[test]
fn range_parse_never_panics_and_display_is_stable() {
    cases(0x5e3e_0006, 20_000, |g| {
        let s = match g.below(3) {
            0 => format!(
                "{}{}",
                g.pick(&["^", "=", "~", ">=", "<", ""]),
                gen_version_like(g)
            ),
            1 => g.string_from(
                &[
                    '^', '~', '=', '<', '>', ',', ' ', '*', '.', '1', '0', '-', 'a', '+',
                ],
                0,
                12,
            ),
            _ => g.any_string(0, 8),
        };
        if let Some(r) = Range::parse(&s) {
            let shown = r.to_string();
            let again = Range::parse(&shown).unwrap_or_else(|| panic!("{s:?} -> {shown:?}"));
            assert_eq!(again.to_string(), shown, "{s:?}");
        }
    });
}
