//! Default version pins and breaking-release handling.

use super::*;

/// The pin a source gets on `meld` when no layer names one (VER-50): when its
/// default-branch `mind.toml` declares `release-tags`, the caret of its highest
/// stable, non-yanked release that this binary meets (VER-41), already resolved
/// to that release. When none fits, the highest one. `None` when it declares no
/// `release-tags`, or declares them but no stable release matches (the source
/// then follows its default branch, and the meld says so). `dir` is the clone
/// the release tags are fetched into.
pub(in crate::commands) fn default_version_pin(
    source: &crate::source::Source,
    mindfile: Option<&MindToml>,
    toml_path: &std::path::Path,
    dir: &std::path::Path,
) -> Result<Option<Pin>> {
    let Some(m) = mindfile else {
        return Ok(None);
    };
    let Some(template) = m.source.release_template(toml_path)? else {
        return Ok(None);
    };
    let yanked = m.source.yanked_versions(toml_path)?;
    let tags = git::ls_remote_tags(&source.url)?;
    let (releases, _) = crate::version::releases(&template, &tags);
    let Some(highest) = crate::version::highest_stable(&releases, &yanked) else {
        eprintln!(
            "note: {} declares release-tags but has no stable release; following the default branch",
            strip_ansi(&source.name)
        );
        return Ok(None);
    };
    // spec: VER-41 -- the default is the caret of a release this binary can
    // run, so a newest release that needs a newer mind does not strand the
    // meld on it while an older one fits.
    let stable: Vec<&crate::version::Release> = releases
        .iter()
        .filter(|r| !r.version.is_prerelease() && !yanked.contains(&r.version))
        .collect();
    let mut chosen = highest;
    if stable.len() > 1
        && let Some(fits) = stable.iter().find(|rel| {
            release_needs_newer_mind(&source.name, &source.url, dir, true, rel).is_none()
        })
    {
        chosen = *fits;
    }
    let range = crate::version::Range::caret_of(&chosen.version);
    let mut res = crate::version::resolve(&template, &tags, &range, &yanked);
    // Every release above `chosen` was skipped above.
    res.selected = Some(chosen.clone());
    for (a, b) in &res.ambiguous {
        // spec: PRG-5
        crate::progress::suspend(|| {
            eprintln!(
                "warning: {}: tags {} and {} name the same version at different commits; skipping that version",
                strip_ansi(&source.name),
                strip_ansi(a),
                strip_ansi(b)
            )
        });
    }
    let mut pin = crate::source::VersionPin::unresolved(&range);
    pin.recommended = m.source.recommended_range().map(|r| r.to_string());
    pin.auto_update = m.source.auto_update_level(toml_path)?;
    Ok(res
        .selected
        .as_ref()
        .map(|rel| Pin::Version(filled_version_pin(&pin, rel, &res))))
}

/// Honor `min-mind-version` in a resolution (VER-41): when the selected
/// release needs a newer `mind`, select the highest in-range release this
/// binary meets instead, reporting each one skipped. When none fits, the
/// highest stays selected and the DSC-40 warning applies later. `dir` holds
/// the source's git objects; `fetch` says whether it is a clone that must
/// fetch each tag first.
// spec: VER-41
pub(in crate::commands) fn fit_min_mind_version(
    source_name: &str,
    url: &str,
    dir: &std::path::Path,
    fetch: bool,
    res: &mut crate::version::Resolution,
) -> Result<()> {
    // A single candidate is selected whether it fits or not.
    if res.candidates.len() < 2 {
        return Ok(());
    }
    for rel in &res.candidates {
        if release_needs_newer_mind(source_name, url, dir, fetch, rel).is_none() {
            res.selected = Some(rel.clone());
            return Ok(());
        }
    }
    res.selected = res.candidates.first().cloned();
    Ok(())
}

/// The `min-mind-version` release `rel` declares when this binary does not
/// meet it (VER-41), reporting the skip. A release whose `mind.toml` cannot be
/// read (the tag fetch fails) is warned about and treated as fitting, so a
/// flaky fetch keeps the selection rather than failing the meld or sync.
pub(super) fn release_needs_newer_mind(
    source_name: &str,
    url: &str,
    dir: &std::path::Path,
    fetch: bool,
    rel: &crate::version::Release,
) -> Option<String> {
    let shown = strip_ansi(source_name);
    let text = match git::tag_mind_toml(url, dir, &rel.tag, fetch) {
        Ok(text) => text,
        Err(e) => {
            // spec: PRG-5 -- runs inside a counted sync step.
            crate::progress::suspend(|| {
                eprintln!(
                    "warning: {shown}: could not read min-mind-version of {}: {}",
                    rel.version,
                    strip_ansi(&e.to_string())
                )
            });
            return None;
        }
    };
    let required = text
        .as_deref()
        .and_then(crate::discovery::mindfile::unmet_min_version_in_text)?;
    crate::progress::suspend(|| {
        eprintln!(
            "{shown}: skipped {}: needs mind {}",
            rel.version,
            strip_ansi(&required)
        )
    });
    Some(required)
}

/// The error for a range no release satisfies (VER-4, VER-42).
pub(in crate::commands) fn no_matching_release(
    source_name: &str,
    pin: &crate::source::VersionPin,
    res: &crate::version::Resolution,
) -> MindError {
    MindError::NoMatchingRelease {
        source_name: source_name.to_string(),
        range: pin.range.clone(),
        highest: res.highest.as_ref().map(|r| r.version.to_string()),
    }
}

/// The release an installed item's commit came from (VER-60): its source's
/// resolved version, when the source is version-pinned and still at that
/// commit.
pub(in crate::commands) fn release_version(
    registry: &Registry,
    item: &crate::manifest::InstalledItem,
) -> Option<String> {
    let source = registry.find(&item.source)?;
    match &source.pin {
        Pin::Version(vp) if source.commit.as_deref() == Some(item.commit.as_str()) => {
            vp.resolved.clone()
        }
        _ => None,
    }
}

/// A version-pinned source's breaking release (VER-61): the highest stable
/// release seen at the last sync, when it is newer than the resolved one and
/// outside the range. An exact hold is never offered one.
pub(super) fn breaking_release(pin: &Pin) -> Option<(String, crate::version::Version)> {
    let Pin::Version(vp) = pin else {
        return None;
    };
    let range = vp.parsed_range()?;
    if matches!(range, crate::version::Range::Exact(_)) {
        return None;
    }
    let highest = crate::version::Version::parse(vp.highest.as_deref()?)?;
    let resolved = vp
        .resolved
        .as_deref()
        .and_then(crate::version::Version::parse);
    if range.matches(&highest) || resolved.is_some_and(|r| r >= highest) {
        return None;
    }
    Some((vp.resolved.clone().unwrap_or_default(), highest))
}

/// The range the source recommends when it admits `pin`'s breaking release
/// (VER-141), for the "recommends ^2" hint. `None` with no breaking release,
/// no recommendation, or one that does not admit it.
pub(in crate::commands) fn recommended_for_breaking(pin: &Pin) -> Option<String> {
    let Pin::Version(vp) = pin else {
        return None;
    };
    let (_, to) = breaking_release(pin)?;
    let recommended = crate::version::Range::parse(vp.recommended.as_deref()?)?;
    recommended.matches(&to).then(|| recommended.to_string())
}

/// Settle every in-scope source's breaking release before the upgrade pass
/// (VER-61..63). Each is listed; an accepted one has its range moved to the
/// caret of the new release (`^2.0.0`) and is resolved there, so its items then
/// upgrade through the ordinary pass. `--allow-breaking` accepts them all; on a
/// terminal without `--yes` or `--json` each gets its own `[y/N]` prompt;
/// otherwise they are skipped. A `preview` (CLI-263) lists them all as not
/// applied, changing nothing; the caller passes `allow` false with it.
// spec: VER-61 VER-62 VER-63
pub(in crate::commands) fn settle_breaking_moves(
    paths: &Paths,
    registry: &mut Registry,
    in_scope: &dyn Fn(&str) -> bool,
    yes: bool,
    allow: bool,
    preview: bool,
    out: &crate::render::OutputCtx,
) -> Result<Vec<BreakingMoveJson>> {
    // `--json` is non-interactive (LIFE-45): a prompt would corrupt its stdout.
    let interactive = !preview && !yes && !out.json && crate::hook::is_tty();
    let mut changed = false;
    let mut moves = Vec::new();
    for source in &mut registry.sources {
        if !in_scope(&source.name) {
            continue;
        }
        let Some((from, to)) = breaking_release(&source.pin) else {
            continue;
        };
        let shown = strip_ansi(&source.name);
        // spec: VER-141 -- the source's own nudge toward the new major.
        let recommended = recommended_for_breaking(&source.pin);
        let line = match &recommended {
            Some(r) => format!("{shown} {from} -> {to} (breaking, {shown} recommends {r})"),
            None => format!("{shown} {from} -> {to} (breaking)"),
        };
        let accept = if allow {
            true
        } else if interactive {
            print_release_notes(paths, source);
            confirm(&format!("take breaking release {line}?"))?
        } else {
            false
        };
        let mut record = BreakingMoveJson {
            source: shown.clone(),
            from: from.clone(),
            to: to.to_string(),
            applied: false,
            recommended: recommended.is_some(),
        };
        if !accept {
            if !out.json {
                let nudge = recommended
                    .as_deref()
                    .map(|r| format!("; {shown} recommends {r}"))
                    .unwrap_or_default();
                println!(
                    "{} {shown} {from} -> {to} (breaking, not applied{nudge}; take it with `mind upgrade --allow-breaking --source {}`)",
                    out.warn(),
                    crate::sanitize::shell_quote(&shown)
                );
            }
            moves.push(record);
            continue;
        }
        let Pin::Version(vp) = &source.pin else {
            continue;
        };
        let mut moved = source.clone();
        moved.pin = Pin::Version(crate::source::VersionPin {
            range: crate::version::Range::caret_of(&to).to_string(),
            resolved: None,
            tag: None,
            highest: vp.highest.clone(),
            highest_tag: vp.highest_tag.clone(),
            yanked: false,
            recommended: vp.recommended.clone(),
            auto_update: vp.auto_update,
        });
        let applied = clone_dir_checked(paths, &moved)
            .and_then(|dir| sync_clone_to_pin(&moved, &dir))
            .and_then(|(commit, pin)| match &pin {
                // Nothing selectable in the new range: the clone did not move,
                // so the old pin stays.
                Pin::Version(v) if v.resolved.is_none() => Err(MindError::NoMatchingRelease {
                    source_name: source.name.clone(),
                    range: v.range.clone(),
                    highest: v.highest.clone(),
                }),
                _ => Ok((commit, pin)),
            });
        match applied {
            Ok((commit, pin)) => {
                if !out.json {
                    println!(
                        "{} {line}: range now {}",
                        out.bullet(),
                        match &pin {
                            Pin::Version(v) => v.range.as_str(),
                            _ => "",
                        }
                    );
                }
                source.pin = pin;
                source.commit = Some(commit);
                changed = true;
                record.applied = true;
            }
            Err(e) => {
                eprintln!(
                    "  {} could not take breaking release for {shown}: {}",
                    out.err(),
                    // spec: CLI-279
                    crate::sanitize::strip_ansi_lines(e.to_string().trim_end())
                );
            }
        }
        moves.push(record);
    }
    if changed {
        registry.save(paths)?;
    }
    Ok(moves)
}
