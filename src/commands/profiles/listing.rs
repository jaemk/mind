//! Listing a source's profiles in text and JSON.

use super::*;

/// A source's declared profiles for display (PROF-29), or `None` when it
/// declares none (or its `mind.toml` cannot be read: display never fails on
/// it).
pub(super) fn display_profile_table(
    paths: &Paths,
    source: &crate::source::Source,
) -> Option<crate::profile::ProfileTable> {
    source_profile_table(paths, source)
        .ok()
        .flatten()
        .filter(|t| !t.is_empty())
}

/// The declared profiles as one line, each enabled one marked (PROF-29):
/// `basic, default (enabled), full`.
pub(super) fn profile_summary(table: &crate::profile::ProfileTable, enabled: &[String]) -> String {
    table
        .keys()
        .map(|p| {
            if enabled.contains(p) {
                format!("{p} (enabled)")
            } else {
                p.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Print the `profiles:` block of `recall --sources` / `probe --no-tui`
/// (PROF-29): one line per source that declares profiles. Nothing at all
/// when none does.
pub(in crate::commands) fn print_profile_block(paths: &Paths, sources: &[&crate::source::Source]) {
    let lines: Vec<String> = sources
        .iter()
        .filter_map(|s| {
            let table = display_profile_table(paths, s)?;
            let enabled = s.profiles.clone().unwrap_or_default();
            Some(format!(
                "  {}: {}",
                strip_ansi(&s.name),
                profile_summary(&table, &enabled)
            ))
        })
        .collect();
    if lines.is_empty() {
        return;
    }
    println!("profiles:");
    for l in lines {
        println!("{l}");
    }
}

/// One profile of a `recall --profiles` listing (PROF-31, PROF-32): either its
/// expansion (`items`, `installed`, `total`) or the `error` expanding it gave.
#[derive(Serialize, Debug)]
pub(super) struct ProfileListing {
    pub(in crate::commands) name: String,
    pub(in crate::commands) enabled: bool,
    pub(in crate::commands) members: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) items: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) installed: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) total: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(in crate::commands) error: Option<String>,
}

/// One source of a `recall --profiles` listing (PROF-31, PROF-32).
#[derive(Serialize, Debug)]
pub(super) struct SourceProfiles {
    pub(in crate::commands) source: String,
    pub(in crate::commands) profiles: Vec<ProfileListing>,
}

/// The PROF-31 listing of `source`'s declared profiles, or `None` when it
/// declares none. Each profile is expanded on its own against the source's
/// current catalog; an expansion error (or a scan failure) is reported on the
/// row instead of failing the listing.
pub(super) fn source_profile_listing(
    paths: &Paths,
    source: &crate::source::Source,
    manifest: &Manifest,
) -> Option<SourceProfiles> {
    let table = display_profile_table(paths, source)?;
    let enabled = source.profiles.clone().unwrap_or_default();
    let items = catalog::scan_one_strict(paths, source);
    let profiles = table
        .iter()
        .map(|(name, members)| {
            let mut row = ProfileListing {
                name: name.clone(),
                enabled: enabled.contains(name),
                members: members.iter().map(|m| strip_ansi(m)).collect(),
                items: None,
                installed: None,
                total: None,
                error: None,
            };
            let expansion = items.as_ref().map_err(|e| e.to_string()).and_then(|items| {
                crate::profile::expand(&table, std::slice::from_ref(name), items, &source.name)
                    .map(|x| (x, items))
                    .map_err(|e| e.to_string())
            });
            match expansion {
                Ok((x, items)) => {
                    let keys: Vec<String> = x
                        .keys
                        .keys()
                        .filter_map(|bare| {
                            items
                                .iter()
                                .find(|it| format!("{}:{}", it.kind.as_str(), it.name) == *bare)
                                .map(|it| it.key().as_str().to_string())
                        })
                        .collect();
                    let installed = keys
                        .iter()
                        .filter(|k| {
                            manifest
                                .items
                                .get(*k)
                                .is_some_and(|m| m.source == source.name)
                        })
                        .count();
                    row.total = Some(keys.len());
                    row.installed = Some(installed);
                    row.items = Some(keys.iter().map(|k| strip_ansi(k)).collect());
                }
                Err(e) => row.error = Some(strip_ansi(&e)),
            }
            row
        })
        .collect();
    Some(SourceProfiles {
        source: source.name.clone(),
        profiles,
    })
}

/// `recall --profiles [<source>]` (PROF-31, PROF-32), and `learn <source>
/// --profile` with no value (PROF-33): each listed source's declared profiles
/// with their members, enabled state, and installed count, then the `learn`
/// command that enables each profile that is not enabled.
// spec: PROF-31 PROF-32 PROF-33
pub fn list_profiles(paths: &Paths, source_ref: Option<&str>, json: bool) -> Result<()> {
    let registry = Registry::load(paths)?;
    let selected: Vec<&crate::source::Source> = match source_ref {
        Some(r) => {
            let name = resolve_profile_source(paths, r)?;
            registry.sources.iter().filter(|s| s.name == name).collect()
        }
        None => registry.sources.iter().collect(),
    };
    let manifest = Manifest::load(paths)?;
    let listings: Vec<SourceProfiles> = selected
        .iter()
        .filter_map(|s| source_profile_listing(paths, s, &manifest))
        .collect();
    if json {
        return print_json_envelope(&listings);
    }
    if listings.is_empty() {
        match selected.as_slice() {
            [only] if source_ref.is_some() => {
                println!("{} declares no profiles", strip_ansi(&only.name))
            }
            _ => println!("no melded source declares profiles"),
        }
        return Ok(());
    }
    let out = crate::render::ctx();
    let width = crate::render::term_width();
    for (i, listing) in listings.iter().enumerate() {
        if i > 0 {
            println!();
        }
        println!("profiles of {}:", strip_ansi(&listing.source));
        let quoted = crate::sanitize::shell_quote(&strip_ansi(&listing.source));
        let names: Vec<String> = listing
            .profiles
            .iter()
            .map(|p| {
                let name = strip_ansi(&p.name);
                if p.enabled {
                    format!("{name} (enabled)")
                } else {
                    name
                }
            })
            .collect();
        let name_width = names
            .iter()
            .map(|n| crate::render::visible_width(n))
            .max()
            .unwrap_or(0);
        for (p, name) in listing.profiles.iter().zip(&names) {
            print_profile_listing_block(&out, p, name, name_width, &quoted, width);
        }
    }
    Ok(())
}

/// One profile of the PROF-36 listing: a heading line (name, enabled marker,
/// installed count), then its members and any expansion error wrapped to
/// `width` under a hanging indent, then the `learn` command that enables it,
/// kept on one line so it copies whole.
pub(super) fn print_profile_listing_block(
    out: &crate::render::OutputCtx,
    p: &ProfileListing,
    name: &str,
    name_width: usize,
    quoted_source: &str,
    width: usize,
) {
    const INDENT: &str = "      ";
    const HANG: &str = "               ";
    let count = match (p.installed, p.total) {
        (Some(n), Some(m)) => format!("{n}/{m} installed"),
        _ => String::new(),
    };
    let pad = name_width.saturating_sub(crate::render::visible_width(name));
    let heading = format!(
        "  {} {name}{}  {}",
        out.bullet(),
        " ".repeat(pad),
        out.dim(&count)
    );
    println!("{}", heading.trim_end());

    let mut members: Vec<String> = p.members.clone();
    if members.is_empty() {
        members.push("(none)".into());
    }
    let last = members.len() - 1;
    for m in &mut members[..last] {
        m.push(',');
    }
    let first = format!("{INDENT}members: ");
    for line in crate::render::wrap_tokens(&members, &first, HANG, width) {
        println!("{line}");
    }
    if let Some(e) = &p.error {
        let words: Vec<&str> = e.split_whitespace().collect();
        let first = format!("{INDENT}error:   ");
        for line in crate::render::wrap_tokens(&words, &first, HANG, width) {
            println!("{}", out.red(&line));
        }
    }
    if !p.enabled {
        println!(
            "{INDENT}enable:  mind learn {quoted_source} --profile {}",
            strip_ansi(&p.name)
        );
    }
}

/// Insert PROF-29's `profiles` (profile name -> declared members, members
/// sanitized) and `enabled_profiles` into a source's `--json` object. A source
/// that declares no profiles and has none enabled is left unchanged; the
/// registry's own `profiles` field (the enabled set) is replaced either way so
/// the key has one meaning in the document.
pub(in crate::commands) fn insert_profile_json(
    paths: &Paths,
    source: &crate::source::Source,
    obj: &mut serde_json::Map<String, serde_json::Value>,
) {
    obj.remove("profiles");
    let table = display_profile_table(paths, source);
    let enabled = source.profiles.clone().unwrap_or_default();
    if table.is_none() && enabled.is_empty() {
        return;
    }
    let declared: serde_json::Map<String, serde_json::Value> = table
        .unwrap_or_default()
        .into_iter()
        .map(|(name, members)| {
            (
                name,
                serde_json::Value::Array(
                    members
                        .iter()
                        .map(|m| serde_json::Value::String(strip_ansi(m)))
                        .collect(),
                ),
            )
        })
        .collect();
    obj.insert("profiles".into(), serde_json::Value::Object(declared));
    obj.insert(
        "enabled_profiles".into(),
        serde_json::Value::Array(enabled.into_iter().map(serde_json::Value::String).collect()),
    );
}
