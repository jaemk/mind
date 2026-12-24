//! `mind config lobes` and `mind link-project`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error::{MindError, Result};
use crate::install;
use crate::manifest::Manifest;
use crate::paths::Paths;

use super::config::{
    LOBES_LOCKED_NOTE, format_lobe, lobe_lines, locks_out, policy_lobes_json, shown_policy_lobes,
};
use super::shared::{MutationResult, confirm, print_json};

/// Backfill all installed items into `new_lobes`. Called after a lobe is added
/// so existing items also land in the new home.
///
/// spec: HARN-17 -- for a lobe registered in fan-out mode (today's only mode),
/// this runs unconditionally in every invocation mode (`--yes`, an interactive
/// TTY, a non-interactive non-TTY context, and `--json`): it never prompts and
/// never defers to `introspect --fix`. A pre-existing foreign file at a backfill
/// target is never clobbered unless `force` is set: `link_into_new_lobes` guards
/// each target with the same `ensure_unoccupied` check used at install time
/// (LIFE-41), and a blocked target surfaces as an ordinary failure (naming the
/// `--force` remedy) in the `errs` list printed below as a warning, rather than
/// overwriting it.
fn backfill_new_lobes(paths: &Paths, new_lobes: &[crate::paths::Lobe], force: bool) -> Result<()> {
    let mut manifest = Manifest::load(paths)?;
    if manifest.items.is_empty() {
        return Ok(());
    }

    for item in manifest.items.values_mut() {
        let (created, errs) = install::link_into_new_lobes(paths, item, new_lobes, force);
        item.links.extend(
            created
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned()),
        );
        for (p, e) in errs {
            // spec: CLI-217 -- HARN-17 runs this backfill under `--json` too, and
            // the caller prints its JSON result AFTER this loop, so a bare
            // `println!` here would land ahead of the envelope on stdout.
            crate::render::warn(format!("could not link {}: {e}", p.display()));
        }
    }
    manifest.save(paths)?;
    Ok(())
}

/// Convert detected-lobe candidates (name + config entry) into resolved
/// [`Lobe`]s for backfill (HARN-7). Each entry's path is used verbatim (the
/// detection base produces absolute paths) with its declared `kinds` filter.
fn candidates_to_lobes(
    candidates: &[(&'static str, crate::config::LobeEntry)],
) -> Vec<crate::paths::Lobe> {
    candidates
        .iter()
        .map(|(_, entry)| crate::paths::Lobe {
            path: std::path::PathBuf::from(entry.path()),
            kinds: entry.kinds().map(|ks| ks.to_vec()),
        })
        .collect()
}

/// The directory each configured lobe names, resolved.
// spec: HARN-27
fn configured_lobes(cfg: &crate::config::Config) -> Result<HashSet<std::path::PathBuf>> {
    cfg.lobes
        .iter()
        .map(|e| crate::paths::absolute_home(e.path()))
        .collect()
}

/// Unified add path for `config lobes add` and `link-project`.
///
/// Calls `resolve_lobe(base, preset, subdir)` to get `(lobe, preset_opt)`.
///
/// - snapshot=true: materialize frozen real-file copies of admitted items into
///   the lobe path; do NOT register a config entry (HARN-12).
/// - snapshot=false (default): register the lobe in config, preserve HARN-9
///   claude_home, run the HARN-7 backfill offer, print gitignore guidance for
///   a project lobe (HARN-11).
// spec: HARN-10 HARN-11 HARN-12
pub fn lobe_add_resolved(
    paths: &Paths,
    base: Option<&str>,
    preset: Option<&str>,
    subdir: Option<&str>,
    snapshot: bool,
    force: bool,
    // The command that was run, for a refusal to name.
    command: &str,
) -> Result<()> {
    use crate::paths::{Scope, resolve_lobe};

    let out = crate::render::ctx();
    // POL-40: a lobe lock pins the effective agent homes; refuse and change
    // nothing. Load the policy first so the refusal precedes any config write.
    if let Some(policy) = paths.settings().policy()?
        && policy.lobes_lock()
    {
        return Err(lobes_locked_error(command));
    }

    // When a preset name is given, validate it up-front via `preset_lobe`
    // (fast path for unknown-preset errors before any config write). The full
    // `resolve_lobe` call below re-uses the same lookup and handles `base`.
    if let Some(name) = preset {
        Paths::preset_lobe(name)?; // validate; result discarded, resolve_lobe handles base
    }
    let (lobe, preset_opt) = resolve_lobe(base, preset, subdir)?;
    let path_str = lobe.path.to_string_lossy().into_owned();

    if snapshot {
        // HARN-12: snapshot mode -- write frozen real-file copies, no config entry.
        let manifest = Manifest::load(paths)?;
        let agent_homes = paths.agent_homes()?;
        let mut copies: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut frozen_keys: Vec<String> = Vec::new();
        for item in manifest.items.values() {
            // Respect the lobe's kinds filter.
            if !lobe.admits(item.kind) {
                continue;
            }
            // Determine the relative link path (mirrors link_into_new_lobes).
            let Some(link_rel) = install::link_rel_in(&item.links, &agent_homes)
                .or_else(|| paths.default_link_rel(item.kind, &item.name))
            else {
                continue;
            };
            let dst = lobe.path.join(&link_rel);
            // spec: HARN-34 -- mind's own link is not a collision to force.
            if install::names_one_of(&dst, &item.links)
                && install::link_state(paths, item, &dst).is_minds()
            {
                return Err(MindError::LobeAlreadyLinked { path: path_str });
            }
            // Collision check (mirrors LIFE-41), for every item before any copy.
            if !force && std::fs::symlink_metadata(&dst).is_ok() {
                return Err(MindError::LinkOccupied {
                    path: dst.to_string_lossy().into_owned(),
                    forceable: true,
                });
            }
            copies.push((paths.mind_home.join(&item.store), dst));
            // spec: DSC-95 -- `result.installed` below rides straight into the
            // `--json` envelope with no sanitizing step of its own (mirrors the
            // `learn()`/`sync` pattern of sanitizing before assigning to a
            // `--json` field), so sanitize here at collection.
            frozen_keys.push(item.key().display());
        }
        freeze(&copies)?;
        let copied = copies.len();
        // spec: HARN-14 -- machine-readable snapshot result under --json, in place
        // of the prose lines. `outcome` is `snapshot` when anything was frozen,
        // else `no-op`; `count` and `installed` (sorted keys) report what was written.
        if out.json {
            frozen_keys.sort();
            let mut result = MutationResult::new(
                "lobe-add",
                &path_str,
                if copied == 0 { "no-op" } else { "snapshot" },
            );
            result.count = Some(copied);
            result.installed = frozen_keys;
            return print_json(&result);
        }
        if copied == 0 {
            println!("note: no installed items to snapshot into {path_str}");
        } else {
            println!("wrote {copied} frozen item(s) to {path_str}");
            // Advisory: if the target is not inside a git repo, suggest committing.
            let is_git = lobe.path.join(".git").exists()
                || lobe.path.parent().is_some_and(|p| p.join(".git").exists());
            if !is_git {
                println!(
                    "note: {path_str} does not appear to be a git repo; \
                     commit the frozen copies to version-control them"
                );
            }
        }
        return Ok(());
    }

    // Managed (non-snapshot) path: register in config, backfill, gitignore note.
    //
    // spec: HARN-15 -- create the resolved lobe path on disk immediately, before
    // it is recorded in config. A preset base (e.g. `--preset gemini` before
    // Gemini CLI is installed) may not exist yet; the whole point of registering
    // a lobe ahead of its harness is that the lobe becomes reachable (STO-56) the
    // moment it is registered, so the HARN-17 backfill lands, the HARN-11
    // gitignore note names a real directory, and `introspect --fix` does not
    // treat it as vanished (HARN-13) and prune it on the next run. This does NOT
    // relax `resolve_lobe`'s existing `LobeBaseMissing` guard on an EXPLICIT base
    // (HARN-10): a base directory the user mistyped is still refused above,
    // before this point is ever reached.
    crate::paths::mkdir_p(&lobe.path)?;
    paths.ensure_config()?;
    let entry = crate::config::LobeEntry {
        path: path_str.clone(),
        kinds: lobe.kinds.clone(),
    };
    let mut cfg = paths.settings().config()?;
    if configured_lobes(&cfg)?.contains(&lobe.path) {
        if out.json {
            return print_json(&MutationResult::new("lobe-add", &path_str, "no-op"));
        }
        println!("{} lobe already configured: {path_str}", out.available());
        return Ok(());
    }
    // spec: HARN-9 -- preserve the implicit claude_home default when this is
    // the first explicit lobe. Without this the default is silently replaced
    // by the configured list and new installs no longer reach ~/.claude.
    if cfg.lobes.is_empty() {
        let ch = paths.claude_home.to_string_lossy().into_owned();
        if ch.as_str() != path_str {
            cfg.lobes.push(crate::config::LobeEntry::bare(&ch));
        }
    }
    cfg.lobes.push(entry.clone());
    paths.settings().save_config(&cfg)?;

    // Determine if this is a project-scoped lobe for gitignore guidance.
    let is_project_scope =
        preset_opt.is_some_and(|p| p.scope == Scope::Project) || subdir.is_some();

    if out.json {
        backfill_new_lobes(paths, std::slice::from_ref(&lobe), force)?;
        return print_json(&MutationResult::new("lobe-add", &path_str, "added"));
    }
    // Human output: print the added lobe, then gitignore guidance for project lobes.
    match preset_opt {
        Some(p) => {
            println!("{} added {} lobe {}", out.ok(), p.name, format_lobe(&entry));
        }
        None => {
            println!("{} added lobe {}", out.ok(), format_lobe(&entry));
        }
    }
    if is_project_scope {
        let skills_dir = lobe.path.join("skills");
        println!(
            "note: {}/ contains symlinks into {}; \
             add it to .gitignore so the symlinks are not committed",
            skills_dir.display(),
            paths.mind_home.join("store").display()
        );
    }
    backfill_new_lobes(paths, std::slice::from_ref(&lobe), force)?;
    Ok(())
}

/// `mind config lobes add <path>` — add an agent home by path.
pub fn lobe_add(paths: &Paths, path: &str) -> Result<()> {
    lobe_add_resolved(
        paths,
        Some(path),
        None,
        None,
        false,
        false,
        "config lobes add",
    )
}

/// `mind config lobes list` — list the managed policy's and the configured
/// agent homes, with each lobe's `kinds` filter when it carries one (HARN-1).
pub fn lobe_list(paths: &Paths) -> Result<()> {
    let out = crate::render::ctx();
    paths.ensure_config()?;
    let mut cfg = paths.settings().config()?;
    // spec: POL-74
    let policy = shown_policy_lobes(paths)?;
    let lobes_locked = policy.as_ref().is_some_and(|p| p.locked);
    if out.json {
        if cfg.lobes.is_empty() {
            let default = paths.claude_home.display().to_string();
            cfg.lobes.push(crate::config::LobeEntry::bare(default));
        }
        return print_json(&serde_json::json!({
            "schema": 1,
            "lobes": cfg.lobes,
            "policy_lobes": policy_lobes_json(policy.as_ref()),
            "lobes_locked": lobes_locked,
        }));
    }
    for line in lobe_lines(paths, &cfg, policy.as_ref())? {
        println!("{line}");
    }
    let env_set = paths.settings().env().agent_homes().is_some();
    if let Some(policy) = policy.as_ref().filter(|p| p.locked)
        && (env_set || locks_out(policy, &cfg)?)
    {
        println!("{LOBES_LOCKED_NOTE}");
    }
    if show_override_note(env_set, lobes_locked) {
        let above = if policy.is_some() {
            "the lobes above that are not the managed policy's"
        } else {
            "the above"
        };
        println!("note: MIND_AGENT_HOMES is set and overrides {above}");
    }
    Ok(())
}

/// POL-40: the `config lobes list` override note is shown only when
/// `$MIND_AGENT_HOMES` is set AND it actually takes effect. Under a managed lobe
/// lock `Paths::agent_homes` ignores the env var, so the note would be false;
/// suppress it.
fn show_override_note(env_set: bool, lobes_locked: bool) -> bool {
    env_set && !lobes_locked
}

/// What `config lobes remove` does with the links in the lobe.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LobeLinks {
    /// Leave them in place, still recorded.
    Leave,
    /// Replace each with a real copy of its item (`--snapshot`, HARN-12).
    Freeze,
    /// Remove them (`--unlink`, HARN-30).
    Remove,
}

/// A lobe being removed, and the lobes that stay.
struct Leaving {
    lobe: PathBuf,
    remaining: Vec<PathBuf>,
}

impl Leaving {
    /// `configured` are the lobes left in the config. The others in effect stay
    /// too (the default one, the managed policy's, a source's own), unless they
    /// are this directory.
    fn of(
        paths: &Paths,
        manifest: &Manifest,
        lobe: PathBuf,
        configured: HashSet<PathBuf>,
    ) -> Result<Self> {
        let mut others: Vec<PathBuf> = Vec::new();
        if configured.is_empty() {
            others.push(paths.default_lobe_path()?);
        }
        let policy = paths.policy_lobes()?.map(|p| p.homes).unwrap_or_default();
        others.extend(policy.into_iter().map(|l| l.path));
        others.extend(
            manifest
                .items
                .values()
                .filter_map(|it| it.lobe.as_ref().map(PathBuf::from)),
        );
        let real = install::canonical_or_same(&lobe);
        others.retain(|o| install::canonical_or_same(o) != real);
        let mut remaining: Vec<PathBuf> = configured.into_iter().collect();
        remaining.extend(others);
        remaining.sort();
        remaining.dedup();
        Ok(Self { lobe, remaining })
    }

    /// Whether the recorded link `link` is this lobe's: under it, and not in a
    /// remaining lobe inside it. A link recorded under a spelling no lobe has
    /// now is compared by the directory it names.
    // spec: HARN-30 HARN-32
    fn holds(&self, link: &Path) -> bool {
        // Plain components only: a `..` would leave the lobe.
        let within = |link: &Path, lobe: &Path, remaining: &[PathBuf]| {
            link.strip_prefix(lobe)
                .is_ok_and(|rel| install::is_plain_rel(rel) && rel.components().next().is_some())
                && !remaining
                    .iter()
                    .any(|r| r.starts_with(lobe) && link.starts_with(r))
        };
        if link.starts_with(&self.lobe) || self.remaining.iter().any(|r| link.starts_with(r)) {
            return within(link, &self.lobe, &self.remaining);
        }
        let remaining: Vec<PathBuf> = self
            .remaining
            .iter()
            .map(|r| install::canonical_or_same(r))
            .collect();
        within(
            &install::canonicalize_link_parent(link),
            &install::canonical_or_same(&self.lobe),
            &remaining,
        )
    }

    /// Take this lobe's links off `item`'s record. Returns the ones to act on:
    /// an entry another recorded link also names (two lobes sharing one
    /// `skills` directory) is still in use, so only its record goes. One
    /// recorded under two spellings is returned once.
    // spec: HARN-32
    fn take(&self, item: &mut crate::manifest::InstalledItem) -> Vec<String> {
        let links = std::mem::take(&mut item.links);
        let (mut leaving, kept): (Vec<String>, Vec<String>) =
            links.into_iter().partition(|l| self.holds(Path::new(l)));
        let mut seen = HashSet::new();
        leaving.retain(|l| {
            let link = Path::new(l);
            !install::names_one_of(link, &kept)
                && seen.insert(install::canonicalize_link_parent(link))
        });
        item.links = kept;
        leaving
    }
}

/// Remove mind's links in the lobe and their records. Returns how many were
/// removed.
// spec: HARN-30
fn unlink_lobe(paths: &Paths, manifest: &mut Manifest, leaving: &Leaving) -> Result<usize> {
    let mut removed = 0usize;
    for item in manifest.items.values_mut() {
        for recorded in leaving.take(item) {
            let link = Path::new(&recorded);
            // Anything else at the path is not mind's: only the record goes.
            if !install::link_state(paths, item, link).is_minds() {
                continue;
            }
            let home = paths.home_of_item_store(&item.store);
            match install::remove_journaled(paths, link, &home) {
                Ok(()) => removed += 1,
                // spec: LOBE-6
                Err(e) if e.is_unwritable() => {
                    install::note_recorded_link_left_once(link.parent().unwrap_or(link));
                    item.links.push(recorded);
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(removed)
}

/// Replace mind's links in the lobe with copies of their items and drop their
/// records. Returns how many were replaced.
// spec: HARN-12
fn freeze_lobe(paths: &Paths, manifest: &mut Manifest, leaving: &Leaving) -> Result<usize> {
    let mut copies = Vec::new();
    for item in manifest.items.values_mut() {
        let store = paths.mind_home.join(&item.store);
        for recorded in leaving.take(item) {
            let link = PathBuf::from(recorded);
            // Anything there but mind's link is the user's and is left alone.
            if install::link_state(paths, item, &link) != install::LinkState::Replaced {
                copies.push((store.clone(), link));
            }
        }
    }
    freeze(&copies)?;
    Ok(copies.len())
}

/// Put a real copy of each `(source, destination)` pair in place, replacing
/// what is there. Every copy is made beside its destination first, so one that
/// fails leaves every destination as it was.
// spec: HARN-33
fn freeze(copies: &[(PathBuf, PathBuf)]) -> Result<()> {
    let staged = |dst: &Path| {
        let name = dst.file_name().unwrap_or_default().to_string_lossy();
        dst.with_file_name(format!(".{name}.mind-{}", std::process::id()))
    };
    let run = || {
        for (src, dst) in copies {
            install::remove_path(&staged(dst))?;
            install::copy_recursive(src, &staged(dst))?;
        }
        for (_, dst) in copies {
            install::remove_path(dst)?;
            std::fs::rename(staged(dst), dst).map_err(|e| MindError::io(dst, e))?;
        }
        Ok(())
    };
    let result = run();
    if result.is_err() {
        for (_, dst) in copies {
            let _ = install::remove_path(&staged(dst));
        }
    }
    result
}

/// `mind config lobes remove <path> [--snapshot | --unlink]` — drop an agent
/// home, doing `links` with the links in it.
///
/// With `--snapshot` (HARN-12): for each manifest item whose recorded link is
/// confined under the lobe path, replace the symlink with a frozen real-file copy
/// of the store content, strip the link from the manifest, then drop the config
/// entry.
pub fn lobe_remove(paths: &Paths, path: &str, links: LobeLinks) -> Result<()> {
    let out = crate::render::ctx();
    // POL-40: a lobe lock pins the effective agent homes; refuse and change
    // nothing.
    if let Some(policy) = paths.settings().policy()?
        && policy.lobes_lock()
    {
        return Err(lobes_locked_error("config lobes remove"));
    }
    paths.ensure_config()?;
    let mut cfg = paths.settings().config()?;
    // spec: HARN-27
    let lobe_path = crate::paths::absolute_home(path)?;
    let known = configured_lobes(&cfg)?.contains(&lobe_path);
    let policy = paths.policy_lobes()?.map(|p| p.homes).unwrap_or_default();
    let real = install::canonical_or_same(&lobe_path);
    let policy_keeps = policy
        .iter()
        .any(|l| install::canonical_or_same(&l.path) == real);
    // `configured_lobes` resolved every entry above.
    cfg.lobes
        .retain(|e| crate::paths::absolute_home(e.path()).is_ok_and(|p| p != lobe_path));
    let unknown = || MindError::UnknownLobe {
        path: path.to_string(),
    };
    let mut count: Option<usize> = None;
    if links == LobeLinks::Leave {
        if !known {
            return Err(unknown());
        }
    } else {
        let mut manifest = Manifest::load(paths)?;
        let leaving = Leaving::of(paths, &manifest, lobe_path, configured_lobes(&cfg)?)?;
        // spec: HARN-30 HARN-34 -- a lobe removed earlier can still hold links.
        let mut recorded = manifest.items.values().flat_map(|it| &it.links);
        let holds_links = recorded.any(|l| leaving.holds(Path::new(l)));
        if !known && !holds_links {
            return Err(unknown());
        }
        let (n, done) = if links == LobeLinks::Remove {
            let n = unlink_lobe(paths, &mut manifest, &leaving)?;
            (n, format!("removed {n} link(s) in {path}"))
        } else {
            let n = freeze_lobe(paths, &mut manifest, &leaving)?;
            (n, format!("frozen {n} link(s) in {path} to real files"))
        };
        manifest.save(paths)?;
        count = Some(n);
        if !out.json {
            println!("{done}");
        }
    }

    paths.settings().save_config(&cfg)?;
    // spec: CLI-113
    if policy_keeps {
        crate::render::note(
            "note: the managed policy names this lobe, so items still link into it",
        );
    }
    if cfg.lobes.is_empty() {
        crate::render::note(format!(
            "note: no lobe is configured now, so items link into the default one, {}",
            crate::sanitize::display_path(&paths.default_lobe_path()?)
        ));
    }
    if out.json {
        // spec: HARN-14 -- a plain remove is `removed`; a `--snapshot` detach is
        // `detached` with `count` = the number of links frozen.
        // spec: HARN-30 -- an `--unlink` is `unlinked`, `count` the links removed.
        let outcome = match links {
            LobeLinks::Leave => "removed",
            LobeLinks::Freeze => "detached",
            LobeLinks::Remove => "unlinked",
        };
        let mut result = MutationResult::new("lobe-remove", path, outcome);
        result.count = count;
        return print_json(&result);
    }
    println!("{} removed lobe {path}", out.ok());
    Ok(())
}

/// `mind config lobes detect` — detect installed agent homes (lobes) and offer
/// to add their presets (HARN-5). Only global presets (gemini, codex,
/// universal, devin-cli) carry markers, and each is offered for auto-add with
/// confirmation or `--yes`; a project preset is never offered.
/// Honors the POL-40 lobe lock and dedups against the already-configured lobes.
pub fn lobe_detect(paths: &Paths, yes: bool) -> Result<()> {
    let out = crate::render::ctx();
    // POL-40: refuse under a lobe lock before reporting or writing anything.
    if let Some(policy) = paths.settings().policy()?
        && policy.lobes_lock()
    {
        return Err(lobes_locked_error("config lobes detect"));
    }
    paths.ensure_config()?;
    let mut cfg = paths.settings().config()?;
    let configured = configured_lobes(&cfg)?;

    // Dedup detected lobes against the configured set and against each other
    // (codex and universal can both point at ~/.agents).
    let detected = Paths::detect_homes()?;
    let mut seen: HashSet<std::path::PathBuf> = HashSet::new();
    // spec: HARN-5 -- only global presets carry markers, so every candidate
    // is a global lobe.
    let mut global_candidates: Vec<(&'static str, crate::config::LobeEntry)> = Vec::new();
    for (name, lobe) in detected {
        let path = lobe.path.to_string_lossy().into_owned();
        if configured.contains(&lobe.path) || !seen.insert(lobe.path.clone()) {
            continue;
        }
        global_candidates.push((
            name,
            crate::config::LobeEntry {
                path,
                kinds: lobe.kinds.clone(),
            },
        ));
    }

    // Decide whether to mutate global candidates. With --yes, add
    // unconditionally. Without it, a TTY gets a confirm prompt; a non-TTY
    // reports only (HARN-5).
    let do_add = if global_candidates.is_empty() {
        false
    } else if yes {
        true
    } else if crate::hook::is_tty() {
        let names: Vec<String> = global_candidates
            .iter()
            .map(|(n, e)| format!("{n} ({})", format_lobe(e)))
            .collect();
        confirm(&format!("add detected lobe(s): {}?", names.join(", ")))?
    } else {
        false
    };

    if out.json {
        let detected_json: Vec<serde_json::Value> = global_candidates
            .iter()
            .map(|(name, entry)| {
                serde_json::json!({
                    "preset": name,
                    "path": entry.path(),
                    "kinds": entry.kinds().map(|ks| {
                        ks.iter().map(|k| k.as_str()).collect::<Vec<_>>()
                    }),
                    "scope": "global",
                })
            })
            .collect();
        if do_add {
            // spec: HARN-9
            if cfg.lobes.is_empty() {
                let ch = paths.claude_home.to_string_lossy().into_owned();
                if !global_candidates
                    .iter()
                    .any(|(_, e)| e.path() == ch.as_str())
                {
                    cfg.lobes.push(crate::config::LobeEntry::bare(&ch));
                }
            }
            for (_, entry) in &global_candidates {
                cfg.lobes.push(entry.clone());
            }
            paths.settings().save_config(&cfg)?;
            let new_lobes = candidates_to_lobes(&global_candidates);
            // HARN-17: unconditional backfill; no --force plumbing for `detect`,
            // so a foreign target is reported (never clobbered).
            backfill_new_lobes(paths, &new_lobes, false)?;
        }
        return print_json(&serde_json::json!({
            "schema": 1,
            "action": "lobe-detect",
            "detected": detected_json,
            "added": do_add,
        }));
    }

    if global_candidates.is_empty() {
        println!("{} no new agent homes (lobes) detected", out.bullet());
        return Ok(());
    }

    if do_add {
        // spec: HARN-9
        if cfg.lobes.is_empty() {
            let ch = paths.claude_home.to_string_lossy().into_owned();
            if !global_candidates
                .iter()
                .any(|(_, e)| e.path() == ch.as_str())
            {
                cfg.lobes.push(crate::config::LobeEntry::bare(&ch));
            }
        }
        for (name, entry) in &global_candidates {
            cfg.lobes.push(entry.clone());
            println!("{} added {name} lobe {}", out.ok(), format_lobe(entry));
        }
        paths.settings().save_config(&cfg)?;
        let new_lobes = candidates_to_lobes(&global_candidates);
        // HARN-17: unconditional backfill; no --force plumbing for `detect`, so a
        // foreign target is reported (never clobbered).
        backfill_new_lobes(paths, &new_lobes, false)?;
    } else if !global_candidates.is_empty() {
        println!("{} detected agent home(s) (lobes):", out.bullet());
        for (name, entry) in &global_candidates {
            println!("  {} {name}: {}", out.detail(), format_lobe(entry));
        }
        println!("re-run with --yes to add them");
    }
    Ok(())
}

/// Build the refusal error for `mind <command>` under a lobe lock (POL-40). The
/// effective agent homes are pinned by `[lobes].lock`, so the command changes
/// nothing.
fn lobes_locked_error(command: &str) -> MindError {
    MindError::LobesLocked {
        command: command.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::test_support::*;
    use crate::paths::Paths;

    // spec: POL-40
    // The override note is shown only when the env var is set AND actually takes
    // effect. Under a lobe lock the env var is ignored, so suppress it.
    #[test]
    fn pol40_override_note_predicate() {
        // Unlocked: env var set -> show the note (behavior unchanged).
        assert!(show_override_note(true, false));
        // Locked: env var ignored by agent_homes -> suppress the note.
        assert!(!show_override_note(true, true));
        // Env var unset -> never show, locked or not.
        assert!(!show_override_note(false, false));
        assert!(!show_override_note(false, true));
    }

    // spec: POL-40
    // End-to-end against a real `$MIND_POLICY_FILE`: with `[lobes].lock = true`
    // the loaded policy reports lobes_lock(), so the override note must be
    // suppressed even though `$MIND_AGENT_HOMES` is set. Drives the same
    // `paths.settings().policy()?` + `lobes_lock()` path `lobe_list` uses.
    #[test]
    fn pol40_locked_policy_suppresses_override_note() {
        let managed = std::env::temp_dir().join("mind-pol40-managed-target");
        let policy_toml = format!(
            "[lobes]\nlock = true\ntargets = [\"{}\"]\n",
            managed.display()
        );
        let (_guard, base) = with_policy(&policy_toml);
        // Simulate the user setting the override var (ignored under lock).
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("MIND_AGENT_HOMES", base.join("env-lobe").to_str().unwrap());
        }

        let paths = Paths::new(base.clone(), base.join("claude"));
        let policy = paths
            .settings()
            .policy()
            .unwrap()
            .expect("policy should load");
        let env_set = paths.settings().env().agent_homes().is_some();
        let lobes_locked = policy.lobes_lock();

        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("MIND_AGENT_HOMES");
        }

        assert!(env_set, "test must have the override var set");
        assert!(lobes_locked, "policy must report a lobe lock");
        assert!(
            !show_override_note(env_set, lobes_locked),
            "POL-40: a locked policy must suppress the false override note"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    // spec: POL-40
    // With a policy present but lobes unlocked (lock = false), the override note
    // is still shown when the env var is set: the env var really does take
    // effect, so the fix must not change the unlocked path.
    #[test]
    fn pol40_unlocked_keeps_override_note() {
        let policy_toml = "[lobes]\nlock = false\n";
        let (_guard, base) = with_policy(policy_toml);
        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::set_var("MIND_AGENT_HOMES", base.join("env-lobe").to_str().unwrap());
        }

        let paths = Paths::new(base.clone(), base.join("claude"));
        let lobes_locked = matches!(paths.settings().policy().unwrap(), Some(p) if p.lobes_lock());
        let env_set = paths.settings().env().agent_homes().is_some();

        // SAFETY: ENV_LOCK held.
        unsafe {
            std::env::remove_var("MIND_AGENT_HOMES");
        }

        assert!(!lobes_locked, "lock = false means no lobe lock");
        assert!(
            show_override_note(env_set, lobes_locked),
            "unlocked behavior must be unchanged: the note still shows"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    // ---- F3: POL-12 scoped-upgrade skip ordering -----------------------------
}
