//! Suggested sources: the entries melded sources curate that are not melded
//! themselves, and a preview of what one offers (TUI-31).

use std::collections::HashSet;

use crate::cli::{LinkKindArg, MeldArgs};
use crate::commands::{self, PinRequest};
use crate::discovery::mindfile::{MindToml, NestedSource};
use crate::error::Result;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
// spec: CLI-216 -- every parse here runs while the TUI holds the terminal, so
// it is the quiet one: the CLI-215 note would print onto the alternate screen.
// The meld a preview leads to runs with the TUI suspended and notes it there.
use crate::source::{Pin, Registry, parse_spec_quiet as parse_spec};

/// What a not-yet-melded source offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePreview {
    /// The name the source would register under.
    pub name: String,
    /// The `kind:name` of each item it offers.
    // spec: TUI-60
    pub items: Vec<String>,
}

/// Read what melding with `meld` would offer. Registers nothing and leaves no
/// clone behind.
// spec: TUI-31
pub fn preview(paths: &Paths, meld: &MeldArgs) -> Result<SourcePreview> {
    let mut source = parse_spec(meld.repo.as_deref().unwrap_or_default())?;
    source.apply_alias(meld.alias.clone());
    source.item_kind = meld.kind.map(LinkKindArg::to_kind);
    let pin = match commands::parse_pin_flag(meld.pin.clone())? {
        PinRequest::None | PinRequest::Freeze(None) => None,
        // The range is resolved by the meld; the default branch stands in here.
        PinRequest::Follow(Pin::Version(_)) => Some(Pin::DefaultBranch),
        PinRequest::Follow(pin) => Some(pin),
        PinRequest::Freeze(Some(r)) => Some(Pin::Ref(r)),
    };
    let offer = commands::unmelded_items(paths, &mut source, pin)?;
    Ok(SourcePreview {
        name: strip_ansi(&source.name),
        items: offer
            .items
            .iter()
            .map(|i| strip_ansi(i.key().as_str()))
            .collect(),
    })
}

/// A registry suggestion: a not-yet-melded source a melded one curates.
// `PartialEq` so `Snapshot` can be compared by value across poll ticks (TUI-15).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrySuggestion {
    /// The meld that registers it as the entry lists it.
    pub meld: MeldArgs,
    /// The name it would register under.
    pub name: String,
}

/// The `[discover].sources` entries of every melded source that are not melded,
/// each identity once.
// spec: TUI-31
pub fn suggested_registry(paths: &Paths) -> Result<Vec<RegistrySuggestion>> {
    let registry = Registry::load(paths)?;
    let mut seen: HashSet<String> = registry.sources.iter().map(|s| s.identity_key()).collect();
    let mut suggestions = Vec::new();
    for source in &registry.sources {
        // spec: LNK-8 MKT-19 -- one item or plugin of a repo adopts nothing the
        // repo curates.
        if !source.is_whole_repo() {
            continue;
        }
        let clone_dir = source.clone_dir(paths);
        let Ok(Some(mt)) = MindToml::load(&clone_dir) else {
            continue;
        };
        let toml_path = clone_dir.join("mind.toml");
        for entry in mt.discover.iter().flat_map(|d| &d.sources) {
            // spec: DSC-93
            if commands::unresolvable_managed_local_entry(paths, &entry.source).is_some() {
                continue;
            }
            let Some(listed) = commands::curated_source(&entry.source, entry.namespace.clone())
            else {
                continue;
            };
            let Ok(meld) = entry_meld(entry, &toml_path) else {
                continue;
            };
            if seen.insert(listed.identity_key()) {
                suggestions.push(RegistrySuggestion {
                    meld,
                    name: strip_ansi(&listed.name),
                });
            }
        }
    }
    Ok(suggestions)
}

/// The `meld` that registers `entry` under its own identity, at its pin.
// spec: TUI-31 TUI-60
fn entry_meld(entry: &NestedSource, toml_path: &std::path::Path) -> Result<MeldArgs> {
    let pin = entry.pin_directive(toml_path)?;
    let kind = entry.item_kind(toml_path)?;
    Ok(MeldArgs {
        repo: Some(strip_ansi(&entry.source)),
        alias: entry.namespace.as_deref().map(strip_ansi),
        pin: pin.as_ref().and_then(commands::pin_flag_value),
        kind: kind.and_then(LinkKindArg::from_kind),
        ..MeldArgs::default()
    })
}

#[cfg(test)]
mod tests;
