//! The workflow checks mind reports and never enforces (WF-24, WF-29, WF-30).
//!
//! Three questions, all answered by reading a workflow's `meta` (WF-5) and none
//! of them able to fail an install:
//!
//! - would the harness load this file at all (WF-30, reported by `review`,
//!   warned by `learn` under WF-31)? -- and, kept apart from it, did mind's own
//!   metadata cap stop mind from even looking (WF-56)?
//! - does the name the harness answers to differ from the name mind installed
//!   the item under (WF-24)?
//! - do two workflows answer to one name (WF-29)?
//!
//! They live together because they share one read and one notion of the
//! harness-facing name, and apart from `workflow::meta` because that module is a
//! reader with no opinion about what it read. Every message is composed here, so
//! `review`'s finding, `learn`'s warning, and `recall <item>`'s detail line say
//! the same thing about the same file.
//!
//! Source-controlled text (a `meta.name`) is sanitized here, once, as it is
//! composed into a message (DSC-95, CLI-224), so no call site has to remember.

use std::collections::HashSet;
use std::path::Path;

use crate::error::MindError;
use crate::sanitize::{has_blocked_chars, strip_ansi};
use crate::workflow::meta::WorkflowMeta;

/// The harness's workflow file size cap: it skips a larger file (WF-7).
///
/// mind reports an overage and installs anyway (WF-32): DSC-90 records that mind
/// does not cap the size of item content, and a cap mind enforced would be
/// mind's, not the harness's.
pub const SIZE_CAP: u64 = 524_288;

/// How many other claimants a collision message names before it counts the rest
/// (WF-59). A reader acts on the first few; a source with three hundred
/// same-named workflows would otherwise turn one defect into a message longer
/// than the file that caused it.
const MAX_NAMED_CLAIMANTS: usize = 3;

/// One read of a workflow file: what its `meta` yielded, how big the file is,
/// and whether mind's own metadata cap is why the `meta` is empty (WF-56).
///
/// The last of those is the reason this is a struct and not a pair. "mind read
/// nothing" and "the file declares nothing" are different facts about different
/// things -- mind's configurable cap (DSC-91, DSC-103) versus the source's
/// content -- and collapsing them makes mind report a lowered cap of its own as
/// a defect in someone else's file.
#[derive(Debug, Default, Clone)]
pub struct WorkflowRead {
    /// What the WF-5 reader extracted. Empty when nothing was readable, for
    /// whatever reason.
    pub meta: WorkflowMeta,
    /// The file's size in bytes, or `None` when its metadata cannot be read.
    pub size: Option<u64>,
    /// `Some(limit)` when mind's own metadata cap refused the read (WF-56), so
    /// `meta` is empty because mind never looked, not because the file is bare.
    pub over_mind_cap: Option<u64>,
}

/// Read a workflow file's `meta` and its size in one pass.
///
/// Never fails, matching WF-5: an absent, unreadable, non-UTF-8, or over-cap
/// file yields an empty [`WorkflowMeta`]. An over-cap file is kept apart from
/// the rest (`over_mind_cap`), because that one is mind's own doing and
/// [`cap_notice`] says so rather than letting [`skip_reasons`] blame the source
/// (WF-56). The size is `None` only when the file's metadata cannot be read at
/// all.
pub fn read(file: &Path) -> WorkflowRead {
    let (meta, over_mind_cap) = match crate::workflow::meta::file_meta(file) {
        Ok(meta) => (meta, None),
        // spec: WF-56 -- mind's cap, carried through instead of collapsed.
        Err(MindError::MetadataTooLarge { limit, .. }) => (WorkflowMeta::default(), Some(limit)),
        Err(_) => (WorkflowMeta::default(), None),
    };
    let size = std::fs::metadata(file).ok().map(|m| m.len());
    WorkflowRead {
        meta,
        size,
        over_mind_cap,
    }
}

/// The WF-56 notice: mind read none of this workflow because the file is past
/// mind's own metadata cap, so nothing here is a statement about the harness.
///
/// `None` when the read was not capped, which is every ordinary case.
pub fn cap_notice(read: &WorkflowRead) -> Option<String> {
    let limit = read.over_mind_cap?;
    Some(format!(
        "mind read no `meta` from this workflow: the file is over mind's own {} metadata read cap, \
         so mind read none of it. That cap is mind's, not the harness's, and says nothing about \
         whether the harness loads the file; raise it with `--max-metadata-size` to have mind read \
         this workflow.",
        crate::limits::format_metadata_size(limit)
    ))
}

/// Why the harness would not load this workflow, as message clauses (WF-30).
///
/// Empty when mind's reader sees nothing wrong, which is not a promise that the
/// file loads: the harness's reader is stricter and is the authority (WF-5).
/// That asymmetry is the whole reason this is a report and not a gate.
///
/// A read mind's own cap refused (WF-56) yields no `meta` complaint at all:
/// mind did not read the file, so it knows nothing about what the file
/// declares, and [`cap_notice`] reports that separately. The WF-7 overage still
/// applies there, since it is read off the file's size rather than its content.
pub fn skip_reasons(read: &WorkflowRead) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let meta = &read.meta;
    if read.over_mind_cap.is_none() {
        if meta.is_empty() {
            // No key was readable at all; naming the missing `name` and
            // `description` separately here would be three complaints about one
            // fact. The wording says what mind did, not what the file has: a
            // `meta` object that is present but empty declares a `meta` object.
            out.push(
                "mind read no `name`, `description`, or `whenToUse` from its `meta`".to_string(),
            );
        } else {
            for (key, value) in [
                ("name", meta.name.as_deref()),
                ("description", meta.description.as_deref()),
            ] {
                match value {
                    None => out.push(format!("`meta.{key}` is missing")),
                    // An empty value is kept as `Some("")` by the reader
                    // precisely so this check can tell it apart from an absent
                    // one.
                    Some(v) if v.trim().is_empty() => out.push(format!("`meta.{key}` is empty")),
                    // spec: WF-58 -- an invisible or control character makes a
                    // name mind cannot use: it prints as some OTHER name once
                    // sanitized, so a collision against that name reads as a
                    // comparison of a string with itself. Named here because
                    // `harness_name_with_bare` then yields nothing, and an
                    // unusable name with no reason given is a silent drop.
                    //
                    // Tested on the TRIMMED value, because that is the name mind
                    // uses (WF-20): `harness_name_with_bare` trims first and
                    // then applies this same test, so testing the raw value here
                    // would report `name: '  review\n'` -- padding a template
                    // literal spanning lines produces exactly that -- as a name
                    // mind cannot use while mind went on using it as `review`.
                    Some(v) if key == "name" && has_blocked_chars(v.trim()) => out.push(
                        "`meta.name` contains a control or invisible character, so mind cannot \
                         use it as a harness name"
                            .to_string(),
                    ),
                    Some(_) => {}
                }
            }
        }
    }
    // spec: WF-7 WF-32 -- reported, never enforced.
    if let Some(bytes) = read.size
        && bytes > SIZE_CAP
    {
        out.push(format!(
            "the file is {bytes} bytes, over the harness's {SIZE_CAP}-byte cap"
        ));
    }
    out
}

/// The name the harness will answer to (WF-20): `meta.name` after `{{ns:}}`
/// expansion (WF-23), trimmed.
///
/// `None` when there is no usable string name: absent, empty, or carrying a
/// token that resolves to no sibling. That last case is already a hard
/// `bad-reference` wherever this is called (NS-12, WF-27), so guessing at what
/// the token meant here would only add a second, derived complaint.
///
/// This form models an INSTALLED file, where the tokens are already expanded,
/// so there is no prefix and no sibling set to apply and this is a trim. It
/// takes no such arguments precisely so the unsound call cannot be written: a
/// caller that expands an UNINSTALLED file under a prefix must use
/// [`harness_name_with_bare`], or a `{{ns:}}` naming a sibling agent is
/// predicted with a prefix install would not write (NS-42).
pub fn harness_name(meta: &WorkflowMeta) -> Option<String> {
    harness_name_with_bare(meta, &None, &HashSet::new(), &HashSet::new())
}

/// [`harness_name`] with the NS-42 bare-name set spelled out.
///
/// This form models what INSTALL will write (`install.rs`'s `expand_references`):
/// a `{{ns:}}` token naming a sibling agent expands BARE even under a prefix, so
/// predicting the harness-facing name without that set would report a `prefix:x`
/// the store never contains and raise a false WF-24 divergence. `bare_names` is
/// the set install computes: sibling agent names minus any name a non-agent
/// sibling also holds (the cross-kind shadow rule).
///
/// spec: WF-58 -- a name carrying a control or invisible code point is no name
/// either. The WF-29 collision test is an exact comparison while every message
/// prints the name sanitized, so a `revi<U+200B>ew` would print as `review`,
/// collide with nothing, and compose the absurd "resolves it as 'review', not
/// 'review'". [`skip_reasons`] reports it as its own defect instead.
pub fn harness_name_with_bare(
    meta: &WorkflowMeta,
    prefix: &Option<String>,
    siblings: &HashSet<String>,
    bare_names: &HashSet<String>,
) -> Option<String> {
    let raw = meta.name.as_deref()?;
    let expanded = crate::namespace::expand(raw, prefix, siblings, bare_names).ok()?;
    let trimmed = expanded.trim();
    if trimmed.is_empty() || has_blocked_chars(trimmed) {
        return None;
    }
    Some(trimmed.to_string())
}

/// The WF-24 divergence message, or `None` when the two names agree.
///
/// A workflow with no readable name does not diverge: it is unloadable, which
/// [`skip_reasons`] already reports, and saying it also answers to the wrong
/// name would be a second complaint about the same defect.
///
/// The remedy clause names the BARE name, not the effective one: `{{ns:}}`
/// resolves against an item's bare sibling names (NS-11), so `{{ns:jk:review}}`
/// under a `jk` prefix names no sibling at all and the install that followed
/// mind's own advice would die with a hard `bad-reference` (NS-12). The token
/// renders as the effective name once expanded, which is the whole point of
/// WF-23.
pub fn divergence(
    effective_name: &str,
    bare_name: &str,
    harness_name: Option<&str>,
) -> Option<String> {
    let harness = harness_name?;
    if harness == effective_name {
        return None;
    }
    Some(format!(
        "the harness resolves it as '{}', not '{}' -- it answers to its `meta.name`, not its \
         file name (write `meta.name: '{{{{ns:{}}}}}'` to keep the two in step)",
        strip_ansi(harness),
        strip_ansi(effective_name),
        strip_ansi(bare_name),
    ))
}

/// The WF-29 collision message for a harness name two or more workflows claim.
///
/// `others` is every OTHER item key answering to the same name, already
/// display-sanitized by its own producer, and must not be empty: a name nobody
/// else claims is not a collision, and the count-aware wording below reads as
/// nonsense ("which  also claim") if it is called anyway.
///
/// spec: WF-59 -- at most [`MAX_NAMED_CLAIMANTS`] are named and the rest are
/// counted, so the message stays bounded however many workflows pile onto one
/// name.
///
/// This is the installed-site wording (`learn`, `upgrade`, `recall <item>`);
/// `review` says the same thing about what it would install ([`collisions`]).
pub fn collision(harness_name: &str, others: &[String]) -> String {
    collision_at(harness_name, others, Site::Installed)
}

/// Where a collision message is read, which decides only its tail.
#[derive(Clone, Copy)]
enum Site {
    /// The workflows are (or are being) installed.
    Installed,
    /// `review` of an uninstalled source: nothing is installed yet.
    Review,
}

fn collision_at(harness_name: &str, others: &[String], site: Site) -> String {
    debug_assert!(
        !others.is_empty(),
        "collision() takes the OTHER claimants of a shared name; there is always at least one"
    );
    let listed = match others.len() > MAX_NAMED_CLAIMANTS {
        true => format!(
            "{}, and {} more",
            others[..MAX_NAMED_CLAIMANTS].join(", "),
            others.len() - MAX_NAMED_CLAIMANTS
        ),
        false => others.join(", "),
    };
    let total = others.len() + 1;
    let q = match total {
        2 => "both".to_string(),
        n => format!("all {n}"),
    };
    let tail = match site {
        Site::Installed => {
            format!("the harness sees one workflow under that name, and {q} are installed")
        }
        Site::Review => format!(
            "the harness would see one workflow under that name, and mind would install {q}"
        ),
    };
    format!(
        "it answers to the harness name '{}', which {listed} also claim{}: {tail}",
        strip_ansi(harness_name),
        match others.len() {
            1 => "s",
            _ => "",
        },
    )
}

/// Group harness-name claims into the WF-59 collision groups they produce: one
/// entry per COLLIDING name, never one per claimant.
///
/// `claims` is `(harness name, item key)` in report order; the result is
/// `(name, every key claiming it)` for each name with two or more claimants, in
/// order of the name's first claim. Grouping once is what keeps the report
/// linear: the per-claimant form this replaces rebuilt the other n-1 keys for
/// each of n claims, so a source with many same-named workflows produced
/// quadratic output from linear input.
pub fn claim_groups(claims: &[(String, String)]) -> Vec<(String, Vec<String>)> {
    let mut order: Vec<&str> = Vec::new();
    let mut by_name: std::collections::HashMap<&str, Vec<String>> =
        std::collections::HashMap::new();
    for (name, key) in claims {
        let claimants = by_name.entry(name.as_str()).or_default();
        if claimants.is_empty() {
            order.push(name.as_str());
        }
        claimants.push(key.clone());
    }
    order
        .into_iter()
        .filter_map(|name| {
            let claimants = by_name.remove(name)?;
            match claimants.len() >= 2 {
                true => Some((name.to_string(), claimants)),
                false => None,
            }
        })
        .collect()
}

/// The WF-59 collision reports for `claims`: one `(subject key, message)` per
/// colliding name, the subject being the first claimant of that name.
///
/// The shape `review` wants, which has no reason to prefer one claimant over
/// another. `learn`/`upgrade` build theirs from [`claim_groups`] directly, so
/// the subject can be an item that run actually touched.
pub fn collisions(claims: &[(String, String)]) -> Vec<(String, String)> {
    claim_groups(claims)
        .into_iter()
        .map(|(name, claimants)| {
            let others: Vec<String> = claimants[1..].iter().map(|k| strip_ansi(k)).collect();
            (
                claimants[0].clone(),
                collision_at(&name, &others, Site::Review),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
