//! Parsing and resolving item refs against a catalog.

use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::manifest::InstalledItem;

/// A parsed item ref, before it is matched against a catalog.
#[derive(Debug, Clone)]
pub struct ItemRef {
    /// `None` means "any kind".
    pub kind: Option<ItemKind>,
    pub name: String,
    /// `Some(source_name)` for the `owner/repo#name` form (uses repo as source name).
    pub source: Option<String>,
}

/// The ref as it is written, qualifiers included. An error about a ref that
/// matched nothing names this, since the bare name may well exist elsewhere.
// spec: CLI-273
impl std::fmt::Display for ItemRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(source) = &self.source {
            write!(f, "{source}#")?;
        }
        if let Some(kind) = self.kind {
            write!(f, "{}:", kind.as_str())?;
        }
        f.write_str(&self.name)
    }
}

/// A parsed hook target: either a source selector or an item ref.
///
/// The rule is simple: if the raw string contains `#`, it is an item ref
/// (`<source>#<item>`); otherwise it is a source selector. Source selectors may
/// carry glob metacharacters (`*`, `?`, `[..]`) to match multiple sources.
// spec: CLI-194
#[derive(Debug)]
pub enum HookTarget {
    /// A source selector (no `#` in the raw target string). May be a glob.
    Source(String),
    /// An item ref `<source>#<item>` (contains `#`). Parsed via
    /// [`parse_item_ref`]; the source part acts as a filter and may itself be a
    /// glob.
    Item(ItemRef),
}

/// Parse a hook target string, distinguishing a source selector (no `#`) from
/// an `<source>#<item>` item ref (contains `#`). Used by `mind hooks run` and
/// `mind hooks list` to decide what the target addresses.
///
/// This is the `#`-split heuristic only; it does not know about the registry.
/// An item-link instance's own source identity carries a `#<path>` suffix
/// (LNK-4), so its exact identity string would otherwise parse here as an item
/// ref matching nothing. The caller (`commands::hooks_run::resolve_hook_target`) checks
/// for an exact match against a registered source identity BEFORE falling
/// back to this function, so that case resolves as a source target (HOOK-105).
/// This function stays a pure string-shape parser.
// spec: CLI-194
pub fn parse_hook_target(target: &str) -> Result<HookTarget> {
    let target = target.trim();
    if target.contains('#') {
        Ok(HookTarget::Item(parse_item_ref(target)?))
    } else {
        Ok(HookTarget::Source(target.to_string()))
    }
}

/// Parse one of: `name`, `skill:name`, `agent:name`, `rule:name`, `owner/repo#name`.
pub fn parse_item_ref(raw: &str) -> Result<ItemRef> {
    let raw = raw.trim();
    let invalid = || MindError::InvalidItemRef {
        name: raw.to_string(),
    };

    // Source-qualified: owner/repo#name (or repo#name). The selector is kept
    // verbatim and matched in `resolve` against the full name or the basename.
    // Split at the LAST '#': an item-link source's own identity carries a
    // '#<path>' suffix (LNK-4), so `<link-source>#<name>` has two.
    if let Some((repo_part, name_part)) = raw.rsplit_once('#') {
        let selector = repo_part.trim();
        if selector.is_empty() {
            return Err(invalid());
        }
        let (kind, name) = split_kind(name_part)?;
        return Ok(ItemRef {
            kind,
            name,
            source: Some(selector.to_string()),
        });
    }

    let (kind, name) = split_kind(raw)?;
    Ok(ItemRef {
        kind,
        name,
        source: None,
    })
}

fn split_kind(raw: &str) -> Result<(Option<ItemKind>, String)> {
    let invalid = || MindError::InvalidItemRef {
        name: raw.to_string(),
    };
    // A pre-colon token is read as a KIND only when it is a reserved kind word
    // (NS-26). Otherwise the WHOLE ref (colon and all) is the effective name with
    // kind=None, so a prefixed effective name like `jk:review` parses as a name and
    // resolves by effective-name match, while `skill:review` stays kind-qualified.
    //
    // spec: NS-74 -- a kind-qualified ref with no source selector is ALSO
    // read as the effective name `<kind>:<name>` by `resolve` and
    // `resolve_installed` (a legacy prefix equal to a kind word); see
    // `alternate_ref`.
    //
    // spec: DSC-112 -- the set of kind words grows (`workflow` joined it with
    // the workflow kind), and a word joining it silently re-reads every
    // existing `<word>:<name>` ref as kind-qualified. Prefixes are guarded at
    // their own ingress (`namespace::validate_prefix`, whose reserved list is
    // append-only and pre-reserves plausible future kind words), plus the
    // warning `catalog::scan_source_at` prints for a registered source whose
    // recorded prefix the list has since caught up with. Nothing is decided
    // here: this function reads what the vocabulary now says.
    if let Some((prefix, name)) = raw.split_once(':')
        && let Some(kind) = ItemKind::parse(prefix)
    {
        // Kind-qualified: the name after the kind word must be non-empty
        // (so `skill:` stays invalid).
        if name.is_empty() {
            return Err(invalid());
        }
        return Ok((Some(kind), name.to_string()));
    }
    if raw.is_empty() {
        return Err(invalid());
    }
    Ok((None, raw.to_string()))
}

/// Whether a source selector matches a full `host/owner/repo` source name. It
/// matches the full name or any trailing path suffix at a component boundary, so
/// `repo`, `owner/repo`, and `host/owner/repo` all select it. A selector resolves
/// uniquely only when one source carries that suffix.
pub fn source_matches(full_name: &str, selector: &str) -> bool {
    source_suffix_forms(full_name).contains(&selector)
}

/// The full source identity plus each of its trailing-suffix forms at a component
/// boundary (e.g. `host/owner/repo`, `owner/repo`, `repo`). The candidates a
/// selector is matched against in both [`source_matches`] and
/// [`source_matches_glob`].
///
/// spec: CLI-5 LNK-4 -- only the `host/owner/repo` part is split: an item-link
/// identity's `#<path>` stays on every form (`repo#skills/x`), so a tail of the
/// path (`x`) never selects the link.
fn source_suffix_forms(full_name: &str) -> Vec<&str> {
    let base_len = full_name.find('#').unwrap_or(full_name.len());
    let mut forms = vec![full_name];
    let mut start = 0;
    while let Some(idx) = full_name[start..base_len].find('/') {
        start += idx + 1;
        forms.push(&full_name[start..]);
    }
    forms
}

/// Whether a source selector matches a full `host/owner/repo` source name,
/// permitting a glob. When `selector` carries glob metacharacters (CLI-28,
/// CLI-86), it is compiled as a [`glob::Pattern`] and matched as a plain string
/// against the full identity or any trailing-suffix form, so `*` spans any run
/// including `/` (`*agents` matches `github.com/jaemk/agents`). Otherwise it
/// falls back to the exact/unambiguous-suffix semantics of [`source_matches`].
/// The full name always matches, also when it has a glob character of its own
/// (an item link's path may).
// spec: CLI-28 CLI-86 CLI-320
pub fn source_matches_glob(full_name: &str, selector: &str) -> bool {
    if full_name == selector {
        true
    } else if is_glob(selector) {
        match glob::Pattern::new(selector) {
            Ok(pattern) => source_suffix_forms(full_name)
                .iter()
                .any(|form| pattern.matches(form)),
            Err(_) => false,
        }
    } else {
        source_matches(full_name, selector)
    }
}

/// Validate a source selector that may carry glob metacharacters (CLI-28). When
/// `selector` is a glob, compile it once and surface a malformed pattern as
/// [`MindError::InvalidPattern`] so a typo like `[bad` reports a clear
/// invalid-pattern error rather than silently matching nothing (which would
/// surface downstream as `SourceNotFound`). A non-glob selector is always valid.
pub fn validate_source_selector(selector: &str) -> Result<()> {
    if is_glob(selector) {
        glob::Pattern::new(selector).map_err(|source| MindError::InvalidPattern {
            pattern: selector.to_string(),
            source,
        })?;
    }
    Ok(())
}

/// Whether a ref name is a glob pattern (selects many) rather than an exact name.
pub fn is_glob(name: &str) -> bool {
    name.contains(['*', '?', '['])
}

/// Apply the `learn --all` flag (CLI-36): append the `#*` selector so the
/// positional ref is read as a source qualifier selecting every item of that
/// source. Errors `InvalidItemRef` when the ref already carries a `#` selector,
/// since the selector would be doubled.
pub fn all_selector(item: &str) -> Result<String> {
    let item = item.trim();
    if item.contains('#') {
        return Err(MindError::InvalidItemRef {
            name: item.to_string(),
        });
    }
    Ok(format!("{item}#*"))
}

/// Select every catalog item matching `r`: the name as a glob when it contains
/// glob metacharacters, else by exact effective name, with the kind and source
/// qualifier filtering as in [`resolve`]. Used for multi-item `learn`.
pub fn select<'a>(items: &'a [CatalogItem], r: &ItemRef) -> Vec<&'a CatalogItem> {
    let pattern = glob::Pattern::new(&r.name).ok();
    items
        .iter()
        .filter(|it| {
            r.kind.is_none_or(|k| it.kind == k)
                && r.source
                    .as_ref()
                    .is_none_or(|s| source_matches(&it.source, s))
                && match &pattern {
                    Some(p) => p.matches(&it.effective_name()),
                    None => it.effective_name() == r.name,
                }
        })
        .collect()
}

/// NS-74: the second reading of a kind-qualified ref with no source selector.
/// `workflow:review` is the workflow `review`, but it is also the effective name
/// `workflow:review` (a legacy prefix that equals a kind word, DSC-112). `None`
/// when the ref is not kind-qualified or carries a source selector.
fn alternate_ref(r: &ItemRef) -> Option<ItemRef> {
    let kind = r.kind?;
    if r.source.is_some() {
        return None;
    }
    Some(ItemRef {
        kind: None,
        name: format!("{}:{}", kind.as_str(), r.name),
        source: None,
    })
}

/// Find the single catalog item matching `r`, erroring on none or ambiguity.
pub fn resolve<'a>(
    items: &'a [CatalogItem],
    r: &ItemRef,
    sources: usize,
) -> Result<&'a CatalogItem> {
    let matching = |r: &ItemRef| -> Vec<&'a CatalogItem> {
        items
            .iter()
            .filter(|it| {
                r.kind.is_none_or(|k| it.kind == k)
                    && it.effective_name() == r.name
                    && r.source
                        .as_ref()
                        .is_none_or(|s| source_matches(&it.source, s))
            })
            .collect()
    };
    let mut matches = matching(r);
    if let Some(alt) = alternate_ref(r) {
        // spec: NS-74 -- both readings matching is ambiguous; only the
        // effective-name reading matching resolves to it.
        matches.extend(matching(&alt));
    }

    match matches.as_slice() {
        [] => Err(MindError::ItemNotFound {
            query: r.to_string(),
            sources,
        }),
        [only] => Ok(only),
        many => Err(MindError::AmbiguousItem {
            query: r.name.clone(),
            // spec: DSC-95 -- `MindError::AmbiguousItem`'s `#[error(...)]`
            // Display joins `candidates` verbatim into the rejection message
            // with no sanitizing step of its own, so each entry (both the
            // source name and the item key, both source-controlled) must
            // already be display-safe here. Sanitize each field individually,
            // before composing, per `strip_ansi`'s own caveat: a dangling
            // escape in one field must not be able to swallow the next.
            candidates: many
                .iter()
                .map(|it| {
                    format!(
                        "{}#{}",
                        crate::sanitize::strip_ansi(&it.source),
                        it.key().display()
                    )
                })
                .collect(),
        }),
    }
}

/// Filter a catalog slice to the items named by a set of bare `kind:name` refs
/// (DSC-62). Items are matched by their bare `name` (not effective/prefixed
/// name) and kind; a ref without a kind names the items of every kind (DSC-63).
///
/// Returns the matching subset in catalog order. Does NOT error on unknown refs:
/// the caller (`install_source_items_subset`) is responsible for DSC-63
/// validation before calling this.
pub fn select_by_bare_refs<'a>(
    items: &'a [CatalogItem],
    bare_refs: &[String],
) -> Vec<&'a CatalogItem> {
    // Parse each ref into (kind, bare_name); skip unparseable entries.
    let pairs: Vec<(Option<ItemKind>, String)> = bare_refs
        .iter()
        .filter_map(|r| split_kind(r).ok())
        .collect();

    items
        .iter()
        .filter(|it| {
            pairs
                .iter()
                .any(|(k, n)| k.is_none_or(|k| it.kind == k) && it.name == *n)
        })
        .collect()
}

/// Whether an installed item matches a parsed ref: its kind (when the ref names
/// one), its effective installed name, and the source qualifier (when given).
/// Used by `recall <item>` and `resolve_installed`, which require exact
/// effective-name matching against the manifest.
pub fn installed_matches(it: &InstalledItem, r: &ItemRef) -> bool {
    r.kind.is_none_or(|k| it.kind == k)
        && it.name == r.name
        && r.source
            .as_ref()
            .is_none_or(|s| source_matches(&it.source, s))
}

/// Like [`installed_matches`] but the name matches as a glob when it contains
/// glob metacharacters (`*`, `?`, `[`), else exactly. Used by `forget` and
/// `upgrade` for multi-item selection.
pub fn installed_matches_glob(it: &InstalledItem, r: &ItemRef) -> bool {
    r.kind.is_none_or(|k| it.kind == k)
        && r.source
            .as_ref()
            .is_none_or(|s| source_matches(&it.source, s))
        && if is_glob(&r.name) {
            glob::Pattern::new(&r.name).is_ok_and(|p| p.matches(&it.name))
        } else {
            it.name == r.name
        }
}

/// Select every installed item matching `r`: the name as a glob when it contains
/// glob metacharacters, else by exact effective name, honoring the kind and
/// source qualifier as in [`installed_matches`]. Used for multi-item `forget`
/// and `upgrade`.
pub fn select_installed<'a>(
    items: &'a std::collections::BTreeMap<String, InstalledItem>,
    r: &ItemRef,
) -> Vec<&'a InstalledItem> {
    items
        .values()
        .filter(|it| installed_matches_glob(it, r))
        .collect()
}

/// Find the installed items matching `r`. Errors `NotInstalled` on no match and
/// `AmbiguousItem` on more than one (e.g. a bare name shared across kinds).
pub fn resolve_installed<'a>(
    items: &'a std::collections::BTreeMap<String, InstalledItem>,
    r: &ItemRef,
) -> Result<&'a InstalledItem> {
    let mut matches: Vec<&InstalledItem> = items
        .values()
        .filter(|it| installed_matches(it, r))
        .collect();
    if let Some(alt) = alternate_ref(r) {
        // spec: NS-74 -- see `resolve`.
        matches.extend(items.values().filter(|it| installed_matches(it, &alt)));
    }
    match matches.as_slice() {
        [] => Err(MindError::NotInstalled {
            name: r.to_string(),
        }),
        [only] => Ok(only),
        many => Err(MindError::AmbiguousItem {
            query: r.name.clone(),
            // spec: DSC-95 -- `MindError::AmbiguousItem`'s `#[error(...)]`
            // Display joins `candidates` verbatim into the rejection message
            // with no sanitizing step of its own, so each entry (both the
            // source name and the item key, both source-controlled) must
            // already be display-safe here. Sanitize each field individually,
            // before composing, per `strip_ansi`'s own caveat: a dangling
            // escape in one field must not be able to swallow the next.
            candidates: many
                .iter()
                .map(|it| {
                    format!(
                        "{}#{}",
                        crate::sanitize::strip_ansi(&it.source),
                        it.key().display()
                    )
                })
                .collect(),
        }),
    }
}

#[cfg(test)]
mod tests;
