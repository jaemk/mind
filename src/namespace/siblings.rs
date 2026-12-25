//! Which item of its source a reference names.

use std::collections::{HashMap, HashSet};

use super::apply;
use crate::error::BadRefReason;
use crate::kind::ItemKind;

/// An item of a source, as a reference to it sees it.
#[derive(Debug, Clone)]
pub struct Sibling {
    pub kind: ItemKind,
    /// Bare name as it appears in the source.
    pub name: String,
    /// Entrypoint relative to the item dir, used by `{{tools:name}}`. Only tools
    /// carry one; `None` when the item is not a tool or declares no entrypoint.
    pub bin: Option<String>,
    /// The namespace it installs under.
    pub prefix: Option<String>,
    /// The marketplace plugin that offers it.
    pub plugin: Option<String>,
}

#[cfg(test)]
impl Sibling {
    /// An item with no entrypoint, offered by no plugin.
    pub fn fixture(kind: ItemKind, name: &str, prefix: Option<&str>) -> Sibling {
        Sibling {
            kind,
            name: name.to_string(),
            bin: None,
            prefix: prefix.map(str::to_string),
            plugin: None,
        }
    }
}

/// Of `hits`, the items a reference matches, those it names: the ones of the
/// referring item's `own` plugin, else the ones of the only other plugin that
/// has any. Every item of a source that is not a marketplace has the plugin
/// `None`, so all of them count.
// spec: MKT-24
pub(crate) fn of_plugin<'p, T>(
    own: Option<&'p str>,
    mut hits: Vec<T>,
    plugin: impl Fn(&T) -> Option<&'p str>,
) -> Result<Vec<T>, BadRefReason> {
    if hits.iter().any(|h| plugin(h) == own) {
        hits.retain(|h| plugin(h) == own);
    } else if hits.iter().any(|h| plugin(h) != plugin(&hits[0])) {
        return Err(BadRefReason::AmbiguousPlugin);
    }
    Ok(hits)
}

/// The items of one source, by bare name.
#[derive(Debug, Default)]
pub struct Siblings {
    by_name: HashMap<String, Vec<Sibling>>,
}

impl Siblings {
    pub fn new(items: impl IntoIterator<Item = Sibling>) -> Self {
        let mut by_name: HashMap<String, Vec<Sibling>> = HashMap::new();
        for item in items {
            by_name.entry(item.name.clone()).or_default().push(item);
        }
        Siblings { by_name }
    }

    /// The items as the references in an item of `plugin` see them.
    pub fn scope<'a>(&'a self, plugin: Option<&'a str>) -> Scope<'a> {
        Scope {
            siblings: self,
            plugin,
        }
    }

    /// The bare name of every tool.
    pub(super) fn tool_names(&self) -> impl Iterator<Item = &str> {
        self.by_name
            .iter()
            .filter(|(_, items)| items.iter().any(|s| s.kind == ItemKind::Tool))
            .map(|(name, _)| name.as_str())
    }
}

/// [`Siblings`] seen from one item: what each reference in it resolves to.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    siblings: &'a Siblings,
    plugin: Option<&'a str>,
}

impl<'a> Scope<'a> {
    /// The items a reference to `name` names, narrowed to `kind` when it gives
    /// one. Never empty.
    // spec: MKT-24
    pub fn named(
        &self,
        name: &str,
        kind: Option<ItemKind>,
    ) -> Result<Vec<&'a Sibling>, BadRefReason> {
        let hits: Vec<&Sibling> = self
            .siblings
            .by_name
            .get(name)
            .into_iter()
            .flatten()
            .filter(|s| kind.is_none_or(|k| s.kind == k))
            .collect();
        if hits.is_empty() {
            return Err(BadRefReason::NoMatch);
        }
        of_plugin(self.plugin, hits, |s| s.plugin.as_deref())
    }

    /// The one item a reference to `name` names, for a reference that must name
    /// a single one.
    // spec: DEP-6 TOOL-18
    pub fn one(&self, name: &str, kind: Option<ItemKind>) -> Result<&'a Sibling, BadRefReason> {
        match self.named(name, kind)?.as_slice() {
            [one] => Ok(one),
            _ => Err(BadRefReason::AmbiguousKind),
        }
    }

    /// What `{{ns:name}}` expands to: the effective name, which is bare for an
    /// agent, unless another item the harness finds by name has the name too
    /// (NS-42).
    // spec: NS-11 NS-42
    pub fn ns_name(&self, name: &str) -> Result<String, BadRefReason> {
        let named = self.named(name, None)?;
        let mut found = named.iter().filter(|s| found_by_name(s)).peekable();
        if found.peek().is_none() {
            return Ok(apply(name, &named[0].prefix));
        }
        Ok(match found.find(|s| s.kind != ItemKind::Agent) {
            Some(s) => apply(name, &s.prefix),
            None => name.to_string(),
        })
    }

    /// The names a mention in prose may be wrapped in `{{ns:}}` for: not those
    /// of a tool or resource alone, which only a path token reaches (CLI-192).
    // spec: CLI-138 INIT-5
    pub fn names(&self) -> HashSet<String> {
        self.names_where(|_, _| true)
    }

    /// The names that need the token: `{{ns:name}}` expands to something else
    /// than the name.
    // spec: NS-20 NS-23 NS-42
    pub fn prefixed_names(&self) -> HashSet<String> {
        self.names_where(|name, expanded| name != expanded)
    }

    fn names_where(&self, keep: impl Fn(&str, &str) -> bool) -> HashSet<String> {
        self.siblings
            .by_name
            .keys()
            .filter(|n| {
                self.named(n, None)
                    .is_ok_and(|named| named.iter().any(|s| found_by_name(s)))
                    && self.ns_name(n).is_ok_and(|expanded| keep(n, &expanded))
            })
            .cloned()
            .collect()
    }
}

/// Whether the harness can find `item` by its name: a tool or resource is
/// store-only (TOOL-3, RES-6).
fn found_by_name(item: &Sibling) -> bool {
    ItemKind::LINKABLE.contains(&item.kind)
}
