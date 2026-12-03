//! Overwrite prompts, the install flow, project scoping, and lobe call-outs.

use super::*;

/// `mind learn <item> [--dry-run] [--yes]` — install one item, its
/// intra-source dependency closure (DEP-30), or many via a glob.
/// How to handle a link target that already exists and is not mind's own
/// (the clobber guard, LIFE-41), encountered during install.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Clobber {
    /// Refuse and surface `LinkOccupied` (the default; used by the TUI, which
    /// shows the error in the UI rather than reading a terminal prompt).
    Error,
    /// On a TTY, prompt to overwrite the conflicting target; otherwise refuse.
    Prompt,
    /// Overwrite the conflicting target without asking (`--force`).
    Force,
    /// Overwrite every conflicting target without asking, and nothing else
    /// `--force` implies (a re-meld's HOOK-60 re-offer): `--overwrite`
    /// (CLI-246).
    Overwrite,
}

impl Clobber {
    /// Whether an occupied link target is replaced without a prompt: by the
    /// flag (`--force`/`--overwrite`), or because the user answered `a` to an
    /// earlier overwrite prompt in this run (CLI-247).
    pub(in crate::commands) fn overwrites(self) -> bool {
        match self {
            Clobber::Force | Clobber::Overwrite => true,
            Clobber::Prompt => OVERWRITE_ALL.load(std::sync::atomic::Ordering::Relaxed),
            Clobber::Error => false,
        }
    }
}

/// Set when the user answers `a` (all) to an overwrite prompt (CLI-247): the
/// rest of the run overwrites every conflict without asking again.
pub(super) static OVERWRITE_ALL: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The answer to an overwrite prompt: `y` this one, `a` this and every later
/// one in the run, `n` (or Enter, or EOF) no.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OverwriteAnswer {
    Yes,
    All,
    No,
}

/// The replies of the `[y/N/a]` overwrite prompt (CLI-247, CLI-257).
pub(super) const OVERWRITE_CHOICES: [crate::prompt::Choice<OverwriteAnswer>; 3] = [
    crate::prompt::Choice {
        keys: &["y", "yes"],
        value: OverwriteAnswer::Yes,
    },
    crate::prompt::Choice {
        keys: &["n", "no"],
        value: OverwriteAnswer::No,
    },
    crate::prompt::Choice {
        keys: &["a", "all"],
        value: OverwriteAnswer::All,
    },
];

/// Prompt `[y/N/a]` to overwrite an occupied link target (CLI-35, CLI-247).
/// An `a` sets `OVERWRITE_ALL` so later conflicts in the run do not ask.
pub(super) fn confirm_overwrite(prompt: &str) -> Result<bool> {
    // spec: DSC-95 -- the prompt embeds a path; sanitize it.
    let prompt = crate::sanitize::strip_ansi(prompt);
    let answer = crate::prompt::ask(
        &format!("\n{prompt} [y/N/a] "),
        &OVERWRITE_CHOICES,
        OverwriteAnswer::No,
        "overwriting an existing link target",
    )?;
    Ok(match answer {
        OverwriteAnswer::Yes => true,
        OverwriteAnswer::All => {
            OVERWRITE_ALL.store(true, std::sync::atomic::Ordering::Relaxed);
            true
        }
        OverwriteAnswer::No => false,
    })
}

/// The install-time options that travel together through the learn/meld chain:
/// whether to skip confirmation (`yes`), how to treat an occupied link target
/// (`clobber`), and which hook events run unattended (`accept`: the lifecycle
/// hooks, HOOK-83, and the item build hook, HOOK-74).
#[derive(Clone, Copy)]
pub struct InstallFlow {
    pub yes: bool,
    pub clobber: Clobber,
    pub accept: crate::hook::Accept,
}

/// Apply `--local` install scoping for one `learn`/`meld` invocation
/// (HARN-20/HARN-21).
///
/// When `local` is set, resolve the registered project lobe that lives AT or
/// BELOW the cwd (`Paths::detect_local_lobe`: `lobe_path.starts_with(cwd) &&
/// lobe_path != cwd`, i.e. the cwd must be an ancestor of the lobe directory,
/// not the lobe directory itself or a descendant of it) and return an RAII
/// guard that restricts the install fan-out to it (a subset of the normally-
/// resolved homes). If no registered project lobe lives under the cwd, this is
/// an error: the user asked to install locally but there is no local target.
/// An actionable note is printed to stderr first (matching the hint-then-error
/// pattern `learn` already uses for a missed item), and the returned error is
/// [`MindError::LobeTargetRequired`] -- the same "a lobe target is required"
/// condition, whose `kind` (`lobe-target-required`) is apt for `--json`
/// consumers.
///
/// When `local` is unset but the cwd IS inside a registered project lobe, print
/// a one-line note advertising `--local` (so the fan-out default stays
/// discoverable) and return `None`, leaving the global fan-out unchanged. All
/// notes are stderr-only and suppressed under `--json`.
pub fn apply_local_scope(
    paths: &Paths,
    local: bool,
) -> Result<Option<crate::paths::LocalLobeGuard>> {
    let out = crate::render::ctx();
    let detected = paths.detect_local_lobe()?;
    if local {
        match detected {
            Some(lobe) => {
                if !out.json {
                    eprintln!(
                        "note: --local -- installing into the project lobe {} only",
                        lobe.path.display()
                    );
                }
                Ok(Some(Paths::scope_to_local_lobe(lobe)))
            }
            None => {
                if !out.json {
                    // spec: CLI-232 -- M4 fix: the note and the hint now state
                    // the same rule `detect_local_lobe` actually applies
                    // (`lobe_path.starts_with(cwd) && lobe_path != cwd`): the
                    // cwd must be an ancestor of the lobe, not the lobe dir
                    // itself or somewhere below it.
                    eprintln!(
                        "note: --local installs into a project lobe that lives at or below the \
                         current directory, but no registered project lobe lives under this \
                         directory"
                    );
                    eprintln!(
                        "hint: --local matches a lobe directory strictly BELOW the current one, \
                         so run it from the project root (not from inside the lobe dir or a \
                         nested subdirectory)"
                    );
                    eprintln!(
                        "hint: register one with `mind link-project` (or `mind config lobes add`), \
                         or drop --local to install into every configured agent home"
                    );
                }
                Err(MindError::LobeTargetRequired)
            }
        }
    } else {
        if let Some(lobe) = detected
            && !out.json
        {
            eprintln!(
                "note: this directory has a registered project lobe ({}); \
                 pass --local to install only there",
                lobe.path.display()
            );
        }
        Ok(None)
    }
}

/// Record the consumer's lobe for melded source `name` (LOBE-7), from `meld
/// --lobe` / `learn <url> --lobe`: an empty `lobe` clears it. The lobe is
/// checked first (LOBE-2); then every installed item of the source whose
/// links are not where the lobe now puts them is relinked through the
/// upgrade pass (LOBE-5). Running it again changes nothing.
// spec: LOBE-7
pub(crate) fn set_lobe(
    paths: &Paths,
    name: &str,
    lobe: &str,
    yes: bool,
    accept: crate::hook::Accept,
) -> Result<()> {
    let lobe = lobe.trim();
    let mut registry = Registry::load(paths)?;
    let Some(entry) = registry.sources.iter_mut().find(|s| s.name == name) else {
        return Ok(());
    };
    let wanted = if lobe.is_empty() {
        None
    } else {
        paths.resolve_lobe(name, lobe, "--lobe")?;
        Some(lobe.to_string())
    };
    paths.set_consumer_lobe(name, wanted.as_deref());
    if entry.lobe != wanted {
        entry.lobe = wanted;
        registry.save(paths)?;
    }
    let keys: Vec<String> = Manifest::load(paths)?
        .items
        .values()
        .filter(|it| it.source == name)
        .map(|it| it.key().as_str().to_string())
        .collect();
    if !keys.is_empty() {
        let family = vec![name.to_string()];
        // The verb's own result is the one `--json` document (CLI-217).
        upgrade_pass(
            paths,
            UpgradeOpts {
                no_sync: true,
                sources: SourceScope::Names(&family, None),
                keys: Some(&keys),
                ..UpgradeOpts::new(yes, accept)
            },
        )?;
    }
    Ok(())
}

/// Sources whose lobe was already called out this run (LOBE-8).
pub(super) static CALLED_OUT_LOBES: std::sync::Mutex<BTreeSet<String>> =
    std::sync::Mutex::new(BTreeSet::new());

/// Call out, once per source per run, a source lobe the items about to be
/// installed link into in place of the default lobe (LOBE-8). It is printed
/// with the install preview, ahead of the confirmation, in bold, and names a
/// lobe outside every mind home as such.
// spec: LOBE-8
pub(super) fn call_out_lobes<'a>(paths: &Paths, items: impl IntoIterator<Item = &'a CatalogItem>) {
    let out = crate::render::ctx();
    let Ok(default) = paths.default_lobe_path() else {
        return;
    };
    for item in items {
        let Ok(Some(root)) = paths.source_lobe(&item.source) else {
            continue;
        };
        let in_effect = paths
            .agent_homes_for(&item.source)
            .is_ok_and(|ls| ls.iter().any(|l| l.path == root));
        // Keyed by source and lobe: a lobe that changes within the run (the
        // `probe` TUI) is called out again.
        let key = format!("{}\0{}", item.source, root.display());
        if !in_effect
            || !CALLED_OUT_LOBES
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key)
        {
            continue;
        }
        let mut line = format!(
            "{} links its items into {} in place of {}",
            strip_ansi(&item.source),
            crate::sanitize::display_path(&root),
            crate::sanitize::display_path(&default)
        );
        if paths.lobe_outside_homes(&root) {
            line.push_str(", a directory outside every mind home");
        }
        crate::render::note(format!("{} {}", out.warn(), out.bold(&line)));
    }
}
