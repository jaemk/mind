//! Release versions (spec/versions.md): the `[source].release-tags` template,
//! semver tag parsing and precedence, and caret/exact version ranges.
//!
//! Pure logic only. Listing a remote's tags and checking out the selected
//! release live in `git.rs`; reading the template from a `mind.toml` lives in
//! `mindfile.rs`.

use std::cmp::Ordering;
use std::fmt;

/// A semver version `MAJOR.MINOR.PATCH[-pre][+build]` (VER-10).
///
/// Equality and ordering are semver precedence, so build metadata is ignored
/// by both (VER-11): `1.2.3+a == 1.2.3+b`.
#[derive(Debug, Clone)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<String>,
    pub build: Option<String>,
}

impl Version {
    /// Parse a strict semver version. `None` for anything else: a missing or
    /// extra component (`1.2`, `1.2.3.4`), a leading zero (`01.2.3`), or an
    /// empty or malformed prerelease/build identifier.
    pub fn parse(s: &str) -> Option<Version> {
        let (rest, build) = match s.split_once('+') {
            Some((r, b)) => {
                if !valid_identifiers(b, false) {
                    return None;
                }
                (r, Some(b.to_string()))
            }
            None => (s, None),
        };
        let (core, pre) = match rest.split_once('-') {
            Some((c, p)) => {
                if !valid_identifiers(p, true) {
                    return None;
                }
                (c, p.split('.').map(str::to_string).collect())
            }
            None => (rest, Vec::new()),
        };
        let mut parts = core.split('.');
        let major = numeric(parts.next()?)?;
        let minor = numeric(parts.next()?)?;
        let patch = numeric(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version {
            major,
            minor,
            patch,
            pre,
            build,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    fn triple(&self) -> (u64, u64, u64) {
        (self.major, self.minor, self.patch)
    }

    /// The `semver` crate's form, for matching a [`Range::Req`]. Build
    /// metadata is dropped, since it never affects a match.
    fn to_semver(&self) -> Option<semver::Version> {
        let pre = if self.pre.is_empty() {
            semver::Prerelease::EMPTY
        } else {
            semver::Prerelease::new(&self.pre.join(".")).ok()?
        };
        Some(semver::Version {
            major: self.major,
            minor: self.minor,
            patch: self.patch,
            pre,
            build: semver::BuildMetadata::EMPTY,
        })
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    // spec: VER-11
    fn cmp(&self, other: &Self) -> Ordering {
        self.triple().cmp(&other.triple()).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A prerelease has lower precedence than its release.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => pre_cmp(&self.pre, &other.pre),
            }
        })
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        if let Some(b) = &self.build {
            write!(f, "+{b}")?;
        }
        Ok(())
    }
}

/// A numeric version component: ASCII digits, no leading zero unless it is
/// exactly `0`.
fn numeric(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse().ok()
}

/// A dot-separated run of non-empty `[0-9A-Za-z-]` identifiers. In a
/// prerelease, a numeric identifier may not carry a leading zero.
fn valid_identifiers(s: &str, prerelease: bool) -> bool {
    s.split('.').all(|id| {
        !id.is_empty()
            && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            && !(prerelease
                && id.len() > 1
                && id.starts_with('0')
                && id.bytes().all(|c| c.is_ascii_digit()))
    })
}

/// Semver precedence between two prerelease identifier lists: pairwise, a
/// numeric identifier compares numerically and sorts below an alphanumeric
/// one; a shorter list that is a prefix of the longer sorts first.
///
/// A numeric identifier has no size limit in semver, so it is compared as a
/// digit string (shorter is smaller once leading zeros are dropped) rather than
/// parsed: one past `u64::MAX` is still numeric, not alphanumeric.
fn pre_cmp(a: &[String], b: &[String]) -> Ordering {
    fn numeric_id(s: &str) -> Option<&str> {
        (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.trim_start_matches('0'))
    }
    for (x, y) in a.iter().zip(b) {
        let c = match (numeric_id(x), numeric_id(y)) {
            (Some(xn), Some(yn)) => xn.len().cmp(&yn.len()).then_with(|| xn.cmp(yn)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => x.cmp(y),
        };
        if c != Ordering::Equal {
            return c;
        }
    }
    a.len().cmp(&b.len())
}

/// A `[source].release-tags` template (VER-1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Template {
    /// `release-tags = true`: matches both `v{version}` and a bare `{version}`.
    Default,
    /// A literal prefix and suffix around the one `{version}` placeholder.
    Literal { prefix: String, suffix: String },
}

const PLACEHOLDER: &str = "{version}";

impl Template {
    /// Parse a template string. The error is a message for the caller to wrap
    /// in a `MindToml` error (VER-2).
    // spec: VER-1 VER-2
    pub fn parse(s: &str) -> Result<Template, String> {
        let count = s.matches(PLACEHOLDER).count();
        if count != 1 {
            return Err(format!(
                "release-tags {s:?} must contain exactly one {PLACEHOLDER} placeholder, found {count}"
            ));
        }
        let (prefix, suffix) = s.split_once(PLACEHOLDER).expect("one placeholder");
        if [prefix, suffix]
            .iter()
            .any(|p| p.contains('{') || p.contains('}'))
        {
            return Err(format!(
                "release-tags {s:?} may contain no token other than {PLACEHOLDER}"
            ));
        }
        // Only a whole tag name reaches git, so check the template filled in
        // with a sample version: a suffix like `-final` is fine, a leading `-`
        // on the tag is not.
        crate::git::validate_ref_value(&format!("{prefix}0.0.0{suffix}"))
            .map_err(|e| format!("release-tags {s:?}: {e}"))?;
        Ok(Template::Literal {
            prefix: prefix.to_string(),
            suffix: suffix.to_string(),
        })
    }

    /// The version a tag names under this template, or `None` when the tag is
    /// not a release (VER-10).
    // spec: VER-10
    pub fn match_tag(&self, tag: &str) -> Option<Version> {
        self.remainder(tag).and_then(Version::parse)
    }

    /// Whether `tag` fits the template's prefix and suffix and its remainder
    /// starts like a version but is not semver (`v1.2`): skipped on
    /// resolution, reported by `review` (VER-10). A remainder that does not
    /// start with a digit (`latest`) is some other tag.
    pub fn is_near_miss(&self, tag: &str) -> bool {
        self.remainder(tag).is_some_and(|r| {
            r.starts_with(|c: char| c.is_ascii_digit()) && Version::parse(r).is_none()
        })
    }

    fn remainder<'a>(&self, tag: &'a str) -> Option<&'a str> {
        match self {
            Template::Default => Some(tag.strip_prefix('v').unwrap_or(tag)),
            Template::Literal { prefix, suffix } => tag
                .strip_prefix(prefix.as_str())?
                .strip_suffix(suffix.as_str()),
        }
    }
}

impl fmt::Display for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Template::Default => f.write_str("true"),
            Template::Literal { prefix, suffix } => write!(f, "{prefix}{PLACEHOLDER}{suffix}"),
        }
    }
}

/// A version range (VER-20): a caret requirement, an exact version, or any
/// other cargo requirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Range {
    /// `^X`, `^X.Y`, `^X.Y.Z` (or the bare form). Missing components are `None`.
    Caret {
        major: u64,
        minor: Option<u64>,
        patch: Option<u64>,
        pre: Vec<String>,
    },
    /// `=X.Y.Z`.
    Exact(Version),
    /// Any other cargo requirement: comparators (`<2.0`, `>=1.2, <2`), tilde
    /// (`~1.2`), wildcards (`1.*`), or a partial `=X.Y`.
    Req(semver::VersionReq),
}

impl Range {
    /// Parse a range. `None` for anything else, which the caller reports as
    /// `BadPinSpec` (VER-22).
    // spec: VER-20 VER-22
    pub fn parse(s: &str) -> Option<Range> {
        if let Some(v) = s.strip_prefix('=').and_then(Version::parse) {
            return Some(Range::Exact(v));
        }
        Range::parse_caret(s).or_else(|| Range::parse_req(s))
    }

    /// A cargo requirement other than the caret and exact forms (VER-20).
    /// Build metadata means nothing in a requirement, so it is refused.
    fn parse_req(s: &str) -> Option<Range> {
        if s.trim().is_empty() || s.contains('+') {
            return None;
        }
        semver::VersionReq::parse(s).ok().map(Range::Req)
    }

    fn parse_caret(s: &str) -> Option<Range> {
        let body = s.strip_prefix('^').unwrap_or(s);
        // Build metadata means nothing in a requirement.
        if body.contains('+') {
            return None;
        }
        let (core, pre) = match body.split_once('-') {
            Some((c, p)) => {
                if !valid_identifiers(p, true) {
                    return None;
                }
                (c, p.split('.').map(str::to_string).collect::<Vec<_>>())
            }
            None => (body, Vec::new()),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let nums: Option<Vec<u64>> = parts.iter().map(|p| numeric(p)).collect();
        let nums = nums?;
        // A prerelease only makes sense on a full version.
        if !pre.is_empty() && nums.len() != 3 {
            return None;
        }
        Some(Range::Caret {
            major: nums[0],
            minor: nums.get(1).copied(),
            patch: nums.get(2).copied(),
            pre,
        })
    }

    /// Whether `v` satisfies the range, with cargo's caret and prerelease
    /// rules (VER-20, VER-21).
    // spec: VER-20 VER-21
    pub fn matches(&self, v: &Version) -> bool {
        match self {
            Range::Exact(want) => v == want,
            // The semver crate applies the same prerelease rule as VER-21.
            Range::Req(req) => v.to_semver().is_some_and(|sv| req.matches(&sv)),
            Range::Caret {
                major,
                minor,
                patch,
                pre,
            } => {
                let lower = Version {
                    major: *major,
                    minor: minor.unwrap_or(0),
                    patch: patch.unwrap_or(0),
                    pre: pre.clone(),
                    build: None,
                };
                if *v < lower {
                    return false;
                }
                // The upper bound: the leftmost nonzero given component may
                // not change.
                let in_bounds = match (major, minor, patch) {
                    (0, None, _) => v.major == 0,
                    (0, Some(0), None) => v.major == 0 && v.minor == 0,
                    (0, Some(0), Some(p)) => v.triple() == (0, 0, *p),
                    (0, Some(m), _) => v.major == 0 && v.minor == *m,
                    (x, _, _) => v.major == *x,
                };
                if !in_bounds {
                    return false;
                }
                // A prerelease is admitted only when the range names one, and
                // then only for that same MAJOR.MINOR.PATCH.
                !v.is_prerelease() || (!pre.is_empty() && v.triple() == lower.triple())
            }
        }
    }

    /// The caret range a breaking move rewrites the pin to (VER-62), and the
    /// default pin a release-tagged source gets on `meld` (VER-50).
    pub fn caret_of(v: &Version) -> Range {
        Range::Caret {
            major: v.major,
            minor: Some(v.minor),
            patch: Some(v.patch),
            pre: v.pre.clone(),
        }
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Range::Exact(v) => write!(f, "={v}"),
            Range::Req(req) => write!(f, "{req}"),
            Range::Caret {
                major,
                minor,
                patch,
                pre,
            } => {
                write!(f, "^{major}")?;
                if let Some(m) = minor {
                    write!(f, ".{m}")?;
                }
                if let Some(p) = patch {
                    write!(f, ".{p}")?;
                }
                if !pre.is_empty() {
                    write!(f, "-{}", pre.join("."))?;
                }
                Ok(())
            }
        }
    }
}

/// One release found on the remote: its tag, its version, and the commit the
/// tag peels to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    pub commit: String,
}

/// The releases among `(tag, commit)` pairs under `template`, highest first,
/// with VER-11 duplicates collapsed. A version whose duplicate tags peel to
/// different commits is ambiguous: it is dropped, and the conflicting tags are
/// returned so the caller can warn.
// spec: VER-10 VER-11
pub fn releases(
    template: &Template,
    tags: &[(String, String)],
) -> (Vec<Release>, Vec<(String, String)>) {
    let mut found: Vec<Release> = tags
        .iter()
        .filter_map(|(tag, commit)| {
            template.match_tag(tag).map(|version| Release {
                tag: tag.clone(),
                version,
                commit: commit.clone(),
            })
        })
        .collect();
    // Highest first; a stable tiebreak on the tag name keeps the output
    // deterministic.
    found.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.tag.cmp(&b.tag)));
    let mut out: Vec<Release> = Vec::new();
    let mut ambiguous = Vec::new();
    let mut i = 0;
    while i < found.len() {
        let mut j = i + 1;
        while j < found.len() && found[j].version == found[i].version {
            j += 1;
        }
        let group = &found[i..j];
        match group.iter().find(|r| r.commit != group[0].commit) {
            Some(other) => ambiguous.push((group[0].tag.clone(), other.tag.clone())),
            None => out.push(group[0].clone()),
        }
        i = j;
    }
    (out, ambiguous)
}

/// The outcome of resolving a range against a remote's tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The highest admitted, non-yanked release, if any (VER-40, VER-46).
    pub selected: Option<Release>,
    /// The highest stable, non-yanked release, in range or not (VER-30). A
    /// prerelease is not offered as a breaking move.
    pub highest: Option<Release>,
    /// Versions skipped because their duplicate tags disagree (VER-11).
    pub ambiguous: Vec<(String, String)>,
    /// Every admitted, non-yanked release, highest first; `selected` is the
    /// first until VER-41 skips one the running binary is too old for.
    pub candidates: Vec<Release>,
}

/// Resolve `range` against `(tag, commit)` pairs under `template`.
pub fn resolve(
    template: &Template,
    tags: &[(String, String)],
    range: &Range,
    yanked: &[Version],
) -> Resolution {
    let (rels, ambiguous) = releases(template, tags);
    let candidates: Vec<Release> = rels
        .iter()
        .filter(|r| range.matches(&r.version) && !yanked.contains(&r.version))
        .cloned()
        .collect();
    Resolution {
        selected: candidates.first().cloned(),
        highest: highest_stable(&rels, yanked).cloned(),
        ambiguous,
        candidates,
    }
}

/// The highest stable release in `releases` (already highest first) that
/// `yanked` does not list (VER-30, VER-50).
pub fn highest_stable<'a>(releases: &'a [Release], yanked: &[Version]) -> Option<&'a Release> {
    releases
        .iter()
        .find(|r| !r.version.is_prerelease() && !yanked.contains(&r.version))
}

#[cfg(test)]
mod tests;
