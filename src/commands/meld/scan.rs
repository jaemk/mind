//! Phase two of a direct meld: apply the discovery overrides, scan the tree,
//! and report what was found.

use super::*;

/// The consumer's discovery overrides and prompts for one source.
pub(super) struct Overrides {
    pub(super) roots: Vec<String>,
    pub(super) add_roots: Vec<String>,
    pub(super) flat_skills: bool,
    pub(super) top_level: bool,
    pub(super) yes: bool,
}

/// Check the source's version gate, apply the overrides, scan, resolve name
/// collisions, and print the meld summary. Returns whether the source's
/// `mind.toml` is authoritative.
pub(super) fn scan_and_report(
    st: &MeldState<'_>,
    acquired: &mut Acquired,
    overrides: Overrides,
) -> Result<bool> {
    let paths = st.paths;
    let accept_newer_mind = st.accept_newer_mind;
    let Overrides {
        roots,
        add_roots,
        flat_skills,
        top_level,
        yes,
    } = overrides;
    let out = crate::render::ctx();
    let Acquired {
        source,
        dir,
        mindfile,
        curated,
        apply_curated,
        ..
    } = acquired;
    let apply_curated = *apply_curated;
    // spec: DSC-116 -- a source that declares a newer `min-mind-version` may
    // not work under this binary. Warn and ask before registering it; with no
    // terminal to ask on, only an explicit `--yes` carries on.
    if let Some(required) = crate::discovery::mindfile::unmet_min_version(mindfile.as_ref()) {
        let required = required.to_string();
        // `--json` is non-interactive (LIFE-45): a prompt would corrupt its stdout.
        let interactive = !yes && !json_mode() && crate::hook::is_tty();
        if accept_newer_mind || interactive {
            eprintln!("{}", catalog::newer_mind_warning(&source.name, &required));
            catalog::first_version_warning(&source.name);
        }
        let proceed = accept_newer_mind
            || (interactive && confirm(&format!("continue melding {} anyway?", source.name))?);
        if !proceed {
            if !source.is_linked() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(MindError::IncompatibleVersion {
                source_name: source.name.clone(),
                required,
                running: env!("CARGO_PKG_VERSION").to_string(),
            });
        }
    }

    // Persist the consumer's --root override (STO-17, DSC-51).
    // DSC-52: if --root is given for an authoritative source, print a note.
    let is_authoritative = mindfile.as_ref().is_some_and(|m| m.is_authoritative());

    // MKT-2/MKT-15: when an own-item source-discovery directive is in effect, the
    // plugin-manifest's own-item layer is suppressed. Emit an advisory note so the
    // user is not surprised to find the manifest ignored. Both plugin.json and
    // marketplace.json trigger the note; catalog/ stays quiet and leaves
    // reporting here. Three distinct cases:
    //   - authoritative `[[items]]`/`[discover]` globs (MKT-2): the manifest is
    //     wholly ignored (its external curator entries are not walked either).
    //   - a mind.toml `[source].roots`/`flat-skills` scan layout (MKT-15): only the
    //     manifest's own-item layer is ignored; convention discovery supplies the
    //     repo's items and any marketplace external entries still compose.
    //   - a consumer `--root`/`--flat-skills` override (MKT-15, DSC-51/DSC-75):
    //     same as the scan-layout case, so the flag is not a silent no-op on a
    //     manifest source.
    // A bare `[discover].sources` list is NOT an own-item directive and prints no
    // note: the manifest still defines the immediate source (MKT-16).
    let declares_scan_layout = mindfile.as_ref().is_some_and(|m| m.declares_scan_layout());
    let consumer_scan_layout = !roots.is_empty() || flat_skills;
    if !out.json && (is_authoritative || declares_scan_layout || consumer_scan_layout) {
        let has_plugin = plugin_manifest::find_plugin_manifest(dir).is_some();
        let has_marketplace = plugin_manifest::find_marketplace_manifest(dir).is_some();
        if has_plugin || has_marketplace {
            if is_authoritative {
                println!(
                    "note: {} uses an authoritative mind.toml; its .claude-plugin/ manifest is ignored",
                    source.name
                );
            } else {
                // spec: MKT-15 — the manifest's own-item layer is suppressed; name
                // where the convention layout came from (consumer flag vs mind.toml).
                let via = if declares_scan_layout {
                    "mind.toml [source].roots/flat-skills"
                } else {
                    "--root/--flat-skills"
                };
                println!(
                    "note: {} discovers its own items by convention ({via}); \
                     the .claude-plugin/ manifest's plugin components are ignored",
                    source.name
                );
            }
        }
    }

    if !roots.is_empty() {
        if is_authoritative {
            // spec: DSC-52
            if !out.json {
                println!(
                    "note: {} uses an authoritative mind.toml; --root is ignored",
                    source.name
                );
            }
        } else {
            source.roots = Some(roots);
        }
    } else if apply_curated && curated.roots.is_some() {
        // DSC-61: with no consumer --root override, curator-supplied roots govern
        // convention discovery just like a source's own [source].roots (DSC-50).
        // An open gate means the source is not authoritative.
        source.roots = curated.roots.clone();
    }

    // Persist the consumer's --flat-skills override (STO-44, DSC-75), mirroring
    // the --root handling above.
    // DSC-76: if --flat-skills is given for an authoritative source, print a note
    // (it affects convention discovery only).
    if flat_skills {
        if is_authoritative {
            // spec: DSC-76
            if !out.json {
                println!(
                    "note: {} uses an authoritative mind.toml; --flat-skills is ignored",
                    source.name
                );
            }
        } else {
            source.flat_skills = true;
        }
    } else if apply_curated && curated.flat_skills {
        // spec: DSC-77 / DSC-60 — with no consumer override, curator-supplied
        // flat-skills governs convention discovery, applied only because the
        // gate is open (so the source cannot be authoritative).
        source.flat_skills = true;
    }

    // spec: DSC-84 / STO-55 -- persist the consumer's --add-root roots. They
    // compose with whatever layer is authoritative (manifest, authoritative
    // mind.toml, or convention), so unlike --root there is no ignored/suppressed
    // note to print for a direct consumer `--add-root`. Root validation happens
    // in the scan (InvalidRoot).
    if !add_roots.is_empty() {
        source.add_roots = Some(add_roots);
    } else if apply_curated && curated.add_roots.is_some() {
        // spec: DSC-88 -- unlike a direct consumer `--add-root`, a CURATOR's
        // `add-roots` (from a `[discover].sources` entry) is gated by DSC-60
        // exactly like `roots`/`flat-skills`/hooks: it composes only while the
        // gate is open. Without this gate a
        // curator could reach into a nested source's authoritative export list
        // (DSC-3) and surface everything it deliberately did not export.
        source.add_roots = curated.add_roots.clone();
    }

    // Scan before registering. If the source is rejected here (e.g. the
    // version gate, DSC-40), remove the clone so no orphan is left on disk.
    // Use `!source.is_linked()` (not `!is_local`) so that a pinned-local clone
    // (which is NOT a linked working tree) is also cleaned up on failure (CLI-18,
    // CLI-27).
    let mut items = match catalog::scan(paths, &single(source)) {
        Ok(items) => items,
        Err(e) => {
            if !source.is_linked() {
                let _ = std::fs::remove_dir_all(&dir);
            }
            return Err(e);
        }
    };

    // CLI-24: a source that declares `[source].prefix` and was not melded with an
    // explicit `--as` prefix prompts (interactively) whether to namespace its
    // items under that prefix. The items were scanned with no alias, so their
    // effective names already reflect the declared prefix; show them so the choice
    // is concrete (the names the items will install as). The choice becomes the
    // source alias; if it differs from the declared prefix, re-scan so the recorded
    // names, the warning, and the count match. Non-interactive runs accept the
    // declared prefix as-is (alias stays None).
    if top_level
        && source.alias.is_none()
        && crate::hook::is_tty()
        && let Some(declared) = mindfile.as_ref().and_then(|m| m.source.prefix.clone())
        && !declared.is_empty()
    {
        let preview = if items.is_empty() {
            String::new()
        } else {
            // spec: DSC-95 -- sanitize each name before joining (not the
            // composed preview afterward): an unterminated escape in one name
            // would otherwise consume the rest of the joined list.
            let names: Vec<String> = items.iter().map(|it| it.display_key()).collect();
            format!("\n  items would install as: {}", names.join(", "))
        };
        let answer = prompt_line(&format!(
            "{} suggests the prefix '{declared}'.{preview}\n  use it? [Y]es / type a different prefix / [n]o prefix: ",
            source.name
        ))?;
        let chosen = crate::namespace::prefix_choice(&answer);
        // NS-25: a custom prefix typed at the prompt is held to the same rule.
        if let Some(c) = &chosen {
            crate::namespace::validate_prefix(c)?;
        }
        if chosen != source.alias {
            source.alias = chosen;
            items = match catalog::scan(paths, &single(source)) {
                Ok(items) => items,
                Err(e) => {
                    if !source.is_linked() {
                        let _ = std::fs::remove_dir_all(&dir);
                    }
                    return Err(e);
                }
            };
        }
    }

    // NS-43: Cross-source skill/rule/tool collision check. Only runs for a
    // top-level `meld` (not for curated nested sources which the caller controls).
    if top_level {
        let manifest = crate::manifest::Manifest::load(paths)?;
        let mut conflicts: Vec<(String, String, String)> = Vec::new();
        for entry in manifest.items.values() {
            // Agents are handled separately by NS-41.
            if entry.kind == crate::kind::ItemKind::Agent {
                continue;
            }
            // Skip items from the same source (re-meld / upgrade).
            if entry.source == source.name {
                continue;
            }
            // Collision: same (kind, effective_name) pair from a different source.
            let eff_name = entry.name.as_str();
            if items
                .iter()
                .any(|it| it.kind == entry.kind && it.effective_name() == eff_name)
            {
                conflicts.push((
                    entry.kind.as_str().to_string(),
                    eff_name.to_string(),
                    entry.source.clone(),
                ));
            }
        }
        if !conflicts.is_empty() {
            let suggested = suggested_namespace(&source.url);
            // spec: NS-44 NS-45 — interactive only on a real TTY AND without --yes.
            if crate::hook::is_tty() && !yes {
                // NS-44: interactive TTY path — prompt for a namespace prefix.
                // spec: NS-44
                let answer = prompt_line(&format!(
                    "name collision detected -- the following items conflict with \
                     already-installed items:\n{}\n\
                     enter a namespace prefix [{suggested}] (. to abort): ",
                    format_conflicts_display(&conflicts),
                ))?;
                // spec: NS-44 — parse the collision answer:
                //   empty  → accept the suggested prefix
                //   "."    → abort (SkillCollision, same as non-interactive)
                //   other  → use as custom prefix
                match parse_collision_answer(&answer, &suggested) {
                    CollisionAnswer::Abort => {
                        if !source.is_linked() {
                            let _ = std::fs::remove_dir_all(&dir);
                        }
                        return Err(MindError::SkillCollision {
                            conflicts,
                            suggested,
                        });
                    }
                    CollisionAnswer::Prefix(chosen_str) => {
                        let chosen = if chosen_str.is_empty() {
                            None
                        } else {
                            Some(chosen_str)
                        };
                        if let Some(c) = &chosen {
                            crate::namespace::validate_prefix(c)?;
                        }
                        if chosen != source.alias {
                            source.alias = chosen;
                            items = match catalog::scan(paths, &single(source)) {
                                Ok(items) => items,
                                Err(e) => {
                                    if !source.is_linked() {
                                        let _ = std::fs::remove_dir_all(&dir);
                                    }
                                    return Err(e);
                                }
                            };
                        }
                    }
                }
            } else {
                // spec: NS-43 NS-45 — non-interactive (no TTY or --yes): hard error.
                if !source.is_linked() {
                    let _ = std::fs::remove_dir_all(&dir);
                }
                return Err(MindError::SkillCollision {
                    conflicts,
                    suggested,
                });
            }
        }
    }

    warn_forged_namespaces(&items); // spec: DSC-99 advisory
    warn_unguarded_references(&items);
    warn_agent_collisions(paths, &items); // spec: NS-41 advisory
    if !out.json {
        // spec: CLI-205 -- a top-level meld that discovers zero items by
        // convention scanning gets a non-success glyph plus explicit guidance
        // (the convention paths and the escapes), rather than a "0 item(s))"
        // line that reads identically to a legitimate empty source. Suppressed
        // for a nested/curated meld (noise the caller doesn't control), an
        // authoritative mind.toml (roots/--add-root/--flat-skills don't apply
        // there, DSC-52/76), a pure super-source that only curates other
        // sources (zero own items is expected), and a plugin/marketplace
        // manifest source (which has its own guidance path above).
        let curates_other_sources = mindfile
            .as_ref()
            .and_then(|m| m.discover.as_ref())
            .is_some_and(|d| !d.sources.is_empty());
        let has_manifest = plugin_manifest::find_plugin_manifest(dir).is_some()
            || plugin_manifest::find_marketplace_manifest(dir).is_some();
        if items.is_empty()
            && top_level
            && !is_authoritative
            && !curates_other_sources
            && !has_manifest
        {
            println!("{} melded {} (0 item(s))", out.warn(), source.name);
            println!(
                "  no items found by convention scanning \
                 (skills/<name>/SKILL.md, agents/<name>.md, rules/<name>.md, \
                 commands/<name>.md, workflows/<name>.js, \
                 tools/<name>/); if your layout differs, use --root <dir>, \
                 --add-root <dir>, or --flat-skills"
            );
        } else {
            println!(
                "{} melded {} ({} item(s))",
                out.ok(),
                source.name,
                items.len()
            );
        }
        // spec: STO-60 -- when this meld forks a NEW aliased instance (STO-58) of
        // a repo that already has one or more melded instances, say so plainly:
        // the trailing `@<alias>` is otherwise the sole signal that a coexisting
        // instance (a second clone) was registered rather than an existing
        // source's prefix being changed. The registry does not yet contain this
        // source (pushed below), so a prior entry sharing the base identity means
        // a genuine fork.
        if source.as_alias.as_deref().is_some_and(|a| !a.is_empty()) {
            let base = source.base_identity();
            // spec: STO-63 -- name the actual registered instance(s) sharing this
            // base identity, not the bare base itself: when every pre-existing
            // instance is aliased, the bare `host/owner/repo` never appears in the
            // registry and is not a name `unmeld` (or anything else) can resolve.
            let existing: Vec<&str> = st
                .registry
                .sources
                .iter()
                .filter(|s| s.base_identity() == base)
                .map(|s| s.name.as_str())
                .collect();
            if !existing.is_empty() {
                let (subject, verb) = if existing.len() == 1 {
                    (format!("the existing {}", existing[0]), "remains")
                } else {
                    (
                        format!("the existing instances {}", existing.join(", ")),
                        "remain",
                    )
                };
                println!(
                    "note: registered a new instance {}; {subject} {verb}",
                    source.name
                );
            }
        }
    }

    // MKT-4: for a single-plugin source, report any unsupported component kinds
    // (hooks, mcp servers, etc.) that were silently dropped. This is advisory and
    // never a silent drop: the user sees a count so they are not misled into
    // thinking the plugin is fully represented. Only for plugin.json sources
    // (not marketplace catalogs, not convention-discovered sources).
    if !is_authoritative && !out.json && plugin_manifest::find_plugin_manifest(dir).is_some() {
        let skipped_comps = catalog::plugin_skipped_components(dir);
        if let Some(summary) = skipped_comps.summary() {
            println!("note: {summary}");
        }
    }
    Ok(is_authoritative)
}
