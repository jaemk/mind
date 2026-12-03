//! Recorded filesystem operations and hook markers.

use super::*;

/// Rename `from` to `to` (both in one filesystem), recorded first.
pub(crate) fn move_path(from: &Path, to: &Path) -> Result<()> {
    let (from, to) = (normalize_home(from), normalize_home(to));
    if let Some(parent) = to.parent() {
        crate::paths::mkdir_p(parent)?;
    }
    with_active(|tx| {
        tx.record(
            Intent::Move {
                from: from.clone(),
                to: to.clone(),
                identity: identity_of(&from),
            },
            None,
        )?;
        if let Err(e) = fs::rename(&from, &to) {
            // A failed rename changed nothing, so the intent goes too.
            tx.unrecord();
            return Err(MindError::io(&to, e));
        }
        // A failed sync after the rename did change something: the intent
        // stays, so a rollback moves it back.
        let synced = sync_parent(&from).and_then(|()| {
            if from.parent() != to.parent() {
                sync_parent(&to)?;
            }
            Ok(())
        });
        if let Err(e) = synced {
            return Err(MindError::io(&to, e));
        }
        crash_point();
        Ok(())
    })
}

/// Move `path` aside into this transaction's trash in `home` (same
/// filesystem), so a rollback can move it back and a commit deletes it.
pub(crate) fn move_aside(path: &Path, home: &Path) -> Result<()> {
    let trash = with_active(|tx| Ok(tx.trash_path(home)))?;
    move_path(path, &trash)
}

/// Create a symlink at `link` to `target`, recorded first.
pub(crate) fn create_link(target: &Path, link: &Path) -> Result<()> {
    let link = normalize_home(link);
    if let Some(parent) = link.parent() {
        crate::paths::mkdir_p(parent)?;
    }
    with_active(|tx| {
        tx.record(
            Intent::CreateLink {
                path: link.clone(),
                target: target.to_path_buf(),
            },
            None,
        )?;
        if let Err(e) = make_symlink(target, &link) {
            tx.unrecord();
            return Err(MindError::io(&link, e));
        }
        crash_point();
        Ok(())
    })
}

/// Remove mind's own symlink at `link`, recording its target first so a
/// rollback can recreate it.
pub(crate) fn remove_link(link: &Path) -> Result<()> {
    let link = normalize_home(link);
    let target = fs::read_link(&link).map_err(|e| MindError::io(&link, e))?;
    with_active(|tx| {
        tx.record(
            Intent::RemoveLink {
                path: link.clone(),
                target,
            },
            None,
        )?;
        if let Err(e) = fs::remove_file(&link) {
            tx.unrecord();
            return Err(MindError::io(&link, e));
        }
        crash_point();
        Ok(())
    })
}

/// Record that a hook is starting (LIFE-62), when a command transaction is
/// open. Its effects are outside the journal; recovery reports it instead.
/// `site` (the hook's working directory) places a journal not yet open in
/// the home holding it.
pub(crate) fn hook_started(label: &str, site: &Path) {
    let mut guard = active();
    if let Some(tx) = guard.as_mut()
        && tx.durable.is_some()
        && !tx.poisoned
        && tx
            .record(
                Intent::Hook {
                    label: label.to_string(),
                },
                Some(site),
            )
            .is_err()
    {
        tx.poisoned = true;
    }
}

/// Record that the hook [`hook_started`] announced has finished.
pub(crate) fn hook_finished() {
    let mut guard = active();
    if let Some(tx) = guard.as_mut()
        && tx.durable.is_some()
        && tx.journal.is_some()
        && !tx.poisoned
        && tx.record(Intent::HookDone, None).is_err()
    {
        tx.poisoned = true;
    }
}
