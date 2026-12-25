//! Syncing a clone to a pin.

use super::*;

/// The most lines of a tag message the breaking prompt shows (VER-64).
pub(super) const RELEASE_NOTES_MAX_LINES: usize = 20;

/// Print the breaking release's tag message ahead of its prompt (VER-64),
/// sanitized like other source-derived text. A lightweight tag, or a message
/// that cannot be fetched, shows nothing: the notes never block the prompt.
// spec: VER-64
pub(super) fn print_release_notes(paths: &Paths, source: &crate::source::Source) {
    let Pin::Version(vp) = &source.pin else {
        return;
    };
    let Some(tag) = vp.highest_tag.as_deref() else {
        return;
    };
    let notes = clone_dir_checked(paths, source)
        .and_then(|dir| git::tag_annotation(&source.url, &dir, tag));
    let Ok(Some(notes)) = notes else {
        return;
    };
    eprintln!("notes for {}:", strip_ansi(tag));
    let lines: Vec<&str> = notes.lines().collect();
    for l in lines.iter().take(RELEASE_NOTES_MAX_LINES) {
        eprintln!("  {}", strip_ansi(l));
    }
    if lines.len() > RELEASE_NOTES_MAX_LINES {
        eprintln!("  ...");
    }
}

/// Bring an existing pinned clone at `dir` to `source`'s recorded pin (CLI-55)
/// and return the new HEAD with the pin to record. A version pin is
/// re-resolved against the default branch's `release-tags` first (VER-43);
/// the range itself never changes.
pub(in crate::commands) fn sync_clone_to_pin(
    source: &crate::source::Source,
    dir: &std::path::Path,
) -> Result<(String, Pin)> {
    let synced = sync_clone_to_pin_inner(source, dir)?;
    honor_full_history(source, dir)?;
    Ok(synced)
}

/// Deepen `source`'s clone at `dir` when the consumer melded it with
/// `--full-history` (DSC-121). A linked local source's "clone" is the user's
/// own working tree, which `mind` never fetches into.
// spec: DSC-121
pub(in crate::commands) fn honor_full_history(
    source: &crate::source::Source,
    dir: &std::path::Path,
) -> Result<()> {
    if source.full_history && !source.is_linked() {
        git::deepen(&source.url, dir)?;
    }
    Ok(())
}

/// Clone `source` into `dir`, where its clone is missing or damaged. What is
/// left of the old one goes once the new one is there, and stays when it cannot
/// be made: its files still say what the source offers.
// spec: CLI-293
fn clone_again(source: &crate::source::Source, dir: &std::path::Path, pin: &Pin) -> Result<()> {
    if let Some(parent) = dir.parent() {
        crate::paths::mkdir_p(parent)?;
    }
    let mut old = std::ffi::OsString::from(".");
    old.push(dir.file_name().unwrap_or_default());
    old.push(".old");
    let old = dir.with_file_name(old);
    let had_one = dir.exists();
    if had_one {
        crate::install::remove_path(&old)?;
        std::fs::rename(dir, &old).map_err(|e| MindError::io(dir, e))?;
    }
    let cloned = git::clone_at(&source.url, dir, pin);
    if had_one && cloned.is_err() {
        crate::install::remove_path(dir)?;
        std::fs::rename(&old, dir).map_err(|e| MindError::io(dir, e))?;
    }
    cloned?;
    crate::install::remove_path(&old)
}

pub(super) fn sync_clone_to_pin_inner(
    source: &crate::source::Source,
    dir: &std::path::Path,
) -> Result<(String, Pin)> {
    let pin = source.pin.clone();
    // A `pin-ref` may name a branch or a tag. It was resolved once, so the
    // commit on record is what the source stays at.
    // spec: CLI-55
    let target = match (&pin, &source.commit) {
        (Pin::Ref(name), Some(commit)) if !git::is_full_sha(name) => Pin::Ref(commit.clone()),
        _ => pin.clone(),
    };
    let recloned = !git::has_clone(dir);
    if recloned {
        clone_again(source, dir, &target)?;
    }
    let Pin::Version(vp) = &pin else {
        if !recloned {
            git::sync_to_pin(&source.url, dir, &target)?;
        }
        return Ok((git::head_commit(&source.url, dir)?, pin));
    };
    // spec: VER-3 -- the template and yanked list come from the default
    // branch tip, not from the release the clone is on.
    let meta = match git::default_branch_mind_toml(&source.url, dir)? {
        Some(text) => {
            crate::discovery::mindfile::release_meta_from_text(&text, &dir.join("mind.toml"))?
        }
        None => crate::discovery::mindfile::ReleaseMeta::default(),
    };
    let yanked = meta.yanked;
    let template = meta.template.unwrap_or(crate::version::Template::Default);
    let mut res = resolve_version(&source.name, &source.url, vp, &template, &yanked)?;
    fit_min_mind_version(&source.name, &source.url, dir, true, &mut res)?;
    let mut next = vp.clone();
    // spec: VER-140 -- recorded fresh each sync, so a recommendation the
    // default branch dropped is dropped here too.
    next.recommended = meta.recommended;
    // spec: AUP-5 -- the declaration too, for the bare `--auto-update`, the
    // first-meld prompt, and recall's note.
    next.auto_update = meta.auto_update;
    next.highest = res.highest.as_ref().map(|r| r.version.to_string());
    next.highest_tag = res.highest.as_ref().map(|r| r.tag.clone());
    // spec: VER-90 -- recorded so `recall` marks it without a fetch.
    next.yanked = vp
        .resolved
        .as_deref()
        .and_then(crate::version::Version::parse)
        .is_some_and(|cur| yanked.contains(&cur));
    match &res.selected {
        // spec: VER-46 -- nothing in range is selectable now (every candidate
        // yanked, or the tags gone): stay where the source is.
        None => {}
        // spec: VER-46 -- a source on a since-yanked release stays there
        // until a newer in-range release appears; it never steps down.
        Some(rel)
            if vp
                .resolved
                .as_deref()
                .and_then(crate::version::Version::parse)
                .is_some_and(|cur| yanked.contains(&cur) && rel.version <= cur) => {}
        Some(rel) if vp.tag.as_deref() == Some(rel.tag.as_str()) => {
            // spec: VER-44 -- the same release; a tag that now peels to a
            // different commit is not followed.
            if let Some(recorded) = source.commit.as_deref()
                && recorded != rel.commit
            {
                // spec: PRG-5 -- runs inside a counted sync step.
                crate::progress::suspend(|| {
                    eprintln!(
                        "warning: {}: release tag {} moved from {} to {}; staying at {} (re-meld with --pin to accept it)",
                        strip_ansi(&source.name),
                        strip_ansi(&rel.tag),
                        short(recorded),
                        short(&rel.commit),
                        short(recorded)
                    )
                });
            }
        }
        Some(rel) => {
            next = filled_version_pin(&next, rel, &res);
            let pin = Pin::Version(next);
            git::sync_to_pin(&source.url, dir, &pin)?;
            return Ok((git::head_commit(&source.url, dir)?, pin));
        }
    }
    // Staying: at the commit on record. The clone is elsewhere when it was made
    // again after the tag moved, or when a run that moved it stopped before it
    // recorded that.
    // spec: VER-44
    let head = git::head_commit(&source.url, dir)?;
    let Some(recorded) = source.commit.as_ref().filter(|c| **c != head) else {
        return Ok((head, Pin::Version(next)));
    };
    if let Err(e) = git::sync_to_pin(&source.url, dir, &Pin::Ref(recorded.clone())) {
        // A new clone at another commit would pass for the recorded one.
        if recloned {
            crate::install::remove_path(dir)?;
        }
        return Err(e);
    }
    Ok((recorded.clone(), Pin::Version(next)))
}
