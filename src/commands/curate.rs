//! Implementation of `mind curate` (spec/curate.md, CUR-1..CUR-21).
//!
//! One pass over every registered curator: read what each declares now, compare
//! it against what is registered and installed, report the difference as a plan,
//! and (unless `--check`) offer to apply it.
//!
//! `curate` owns no lifecycle mechanics of its own. Every change it applies is
//! an ordinary verb's path -- the nested meld the DSC-57 re-walk uses, `learn`'s
//! install, `meld --pin`'s re-pin, the `upgrade` pass, `unmeld` -- so a curated
//! source ends in exactly the state the equivalent hand-run commands would
//! leave it in (CUR-3, CUR-5, CUR-6, CUR-7).

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::commands::{self, InstallFlow, PinRequest, SkippedEntry};
use crate::discovery::catalog;
use crate::discovery::mindfile::{MindToml, NestedSource};
use crate::error::{MindError, Result};
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Pin, Registry, Source, parse_spec_quiet};

/// The flags `curate` reads, as one value (the CLI has six and they compose).
#[derive(Clone, Default)]
pub struct CurateFlags {
    /// Report the plan and apply nothing (CUR-9). Outranks `yes`.
    pub check: bool,
    /// Apply without the confirmation prompt (CUR-9).
    pub yes: bool,
    /// Also apply `unlist` changes, which uninstall and drop a source (CUR-7).
    pub prune: bool,
    /// Plan against the clones on disk instead of fetching first (CUR-2).
    pub no_sync: bool,
    /// CUR-16: stamp provenance on one unowned identity instead of planning.
    pub adopt: Option<String>,
    /// The hook events run without the safety prompt (`--accept-hooks`).
    pub accept: crate::hook::Accept,
}

/// One proposed change, in the shape `--json` emits (CUR-13). `action` carries
/// what applying it does and is not serialized. Every field that can carry
/// curator-controlled text -- `curator`, `source`, and `detail` -- is
/// sanitized (`strip_ansi`) at construction (CUR-18), via [`Change::new`]: the
/// plan is the consent surface for the single `[Y/n]` prompt, so a curated
/// repo must not be able to spoof what another line says.
#[derive(Serialize)]
struct Change {
    kind: &'static str,
    curator: String,
    source: String,
    detail: String,
    #[serde(skip)]
    action: Action,
}

impl Change {
    /// Build a `Change`, sanitizing every curator-controlled string field
    /// (CUR-18). This is the ONLY place a `Change` is constructed, so a new
    /// field added here is sanitized for free rather than depending on every
    /// call site remembering to do it.
    fn new(
        kind: &'static str,
        curator: impl Into<String>,
        source: impl Into<String>,
        detail: impl Into<String>,
        action: Action,
    ) -> Change {
        Change {
            kind,
            curator: strip_ansi(&curator.into()),
            source: strip_ansi(&source.into()),
            detail: strip_ansi(&detail.into()),
            action,
        }
    }
}

/// What applying a change does. Each variant maps to one existing verb path.
enum Action {
    /// Register a listed-but-unregistered entry (CUR-3), then install per CUR-4.
    Register {
        curator: String,
        toml_path: std::path::PathBuf,
        entry: Box<NestedSource>,
    },
    /// Install the entry's declared items into an already-registered source
    /// (CUR-4). `refs` is the DSC-62 subset, or `None` for DSC-58 "all".
    Install {
        source: String,
        refs: Option<Vec<String>>,
    },
    /// Install an entry's profile members missing from the source's snapshot
    /// (PROF-27) and record the entry's profiles on the source.
    InstallProfiles {
        source: String,
        selection: crate::profile::Selection,
        install_items: Option<Vec<String>>,
    },
    /// Re-pin a curated source to the entry's directive (CUR-5).
    Repin { source: String, pin: Pin },
    /// Upgrade a curated source's out-of-date items (CUR-6).
    Upgrade { source: String },
    /// Uninstall and drop a source no curator lists (CUR-7). `--prune` only.
    Unlist { source: String },
    /// Reported, never applied (CUR-8, CUR-16).
    Advisory,
}

#[derive(Serialize)]
struct CurateResult {
    schema: u8,
    action: &'static str,
    outcome: &'static str,
    // spec: CUR-13 -- `changes`, `applied`, and `skipped` are all always
    // present, including `[]` on a clean run: "always lists the whole plan"
    // would otherwise mean something different for the empty case than every
    // other one, and a caller checking `doc["applied"]` should never have to
    // distinguish an absent key from an empty list.
    changes: Vec<Change>,
    applied: Vec<String>,
    skipped: Vec<SkippedEntry>,
    /// The profile leftovers (PROF-37) the applied profile changes left
    /// installed for `prune`, after the run's upgrade pass (PROF-41).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    profile_leftovers: Vec<String>,
}

/// Run `mind curate`.
pub fn run(paths: &Paths, flags: CurateFlags) -> Result<()> {
    paths.ensure_layout()?;

    // spec: CUR-16 -- `--adopt` is a distinct, narrow sub-mode: it stamps
    // provenance on one identity and does nothing else, so it never mutates
    // anything under an unattended `--yes` run that did not ask for it by name.
    // spec: CUR-9 -- `--check` outranks it too: the flag's promise is that a
    // `--check` run is always safe to paste, which cannot depend on which
    // other flags happen to accompany it.
    if let Some(identity) = &flags.adopt {
        return run_adopt(paths, identity, flags.check);
    }

    let out = crate::render::ctx();
    let mut registry = Registry::load(paths)?;

    // spec: CUR-19 -- scope the CUR-2 refresh to curators and curated sources,
    // not the whole registry: an unrelated directly-melded source has no
    // reason to be re-fetched (network calls, a rewritten `commit`) just
    // because the consumer also happens to run `curate`. Read from the clones
    // already on disk: membership (is this a curator? is that a curated
    // source?) changes slowly, so a pre-sync read is a fine basis for scoping
    // the sync that follows.
    if !flags.no_sync {
        let scope = sync_scope(paths, &registry);
        commands::sync_sources_for_upgrade_scoped(paths, &mut registry, None, Some(&scope), &out)?;
    }

    let (plan, mut skipped) = build_plan(paths, &registry)?;

    if plan.is_empty() {
        if out.json {
            return commands::print_json(&CurateResult {
                schema: 1,
                action: "curate",
                outcome: "clean",
                changes: Vec::new(),
                applied: Vec::new(),
                skipped,
                profile_leftovers: Vec::new(),
            });
        }
        println!("{} curated sources are up to date", out.ok());
        report_skipped(&skipped);
        return Ok(());
    }

    report(&plan, flags.prune);

    // spec: CUR-9 -- `--check` reports and applies nothing, and outranks `--yes`.
    if flags.check {
        return finish(&plan, Vec::new(), skipped, Vec::new(), flags);
    }
    if !should_apply(&plan, &flags)? {
        return finish(&plan, Vec::new(), skipped, Vec::new(), flags);
    }

    let (applied, apply_skipped, leftovers) = apply(paths, plan_in_apply_order(&plan), &flags)?;
    skipped.extend(apply_skipped);
    finish(&plan, applied, skipped, leftovers, flags)
}

/// `mind curate --adopt <identity>` (CUR-16): stamp `curated_by` on a source
/// that is registered, unowned, and currently claimed by exactly one curator
/// whose claim resolves to the same upstream (CUR-20) -- the only state
/// `--adopt` accepts, so a stale or mistyped identity fails loudly rather than
/// silently doing nothing.
///
/// `check` is the CUR-9 `--check` flag: every validation below still runs (so
/// a bad, ambiguous, or mismatched identity errors exactly as it would without
/// it), the resolution is reported, and the function returns before the
/// registry is written.
fn run_adopt(paths: &Paths, identity: &str, check: bool) -> Result<()> {
    let out = crate::render::ctx();
    let mut registry = Registry::load(paths)?;
    let Some(registered) = registry.find(identity).cloned() else {
        return Err(MindError::NotAnAdoptCandidate {
            name: identity.to_string(),
            reason: "no melded source has that identity".to_string(),
        });
    };
    if let Some(owner) = &registered.curated_by {
        return Err(MindError::NotAnAdoptCandidate {
            name: identity.to_string(),
            reason: format!("already curated by {}", strip_ansi(owner)),
        });
    }
    let (curators_list, _) = curators(paths, &registry)?;
    let claims: Vec<Claim> = curators_list
        .iter()
        .flat_map(|c| entry_claims(c, identity))
        .collect();
    if claims.is_empty() {
        return Err(MindError::NotAnAdoptCandidate {
            name: identity.to_string(),
            reason: "no registered curator currently lists it".to_string(),
        });
    }
    // spec: CUR-20 -- exactly one curator may claim an identity. Taking the
    // first claimant in registry order would hand ownership to whichever
    // curator happens to sort first, silently, with the losing claim never
    // reported; refuse and name them instead.
    let mut claimants: Vec<String> = claims
        .iter()
        .map(|c| strip_ansi(&c.curator))
        .collect::<Vec<_>>();
    claimants.sort();
    claimants.dedup();
    if claimants.len() > 1 {
        return Err(MindError::NotAnAdoptCandidate {
            name: identity.to_string(),
            reason: format!(
                "{} registered curators claim it ({}); exactly one curator may claim an identity",
                claimants.len(),
                claimants.join(", ")
            ),
        });
    }
    // spec: CUR-20 -- and that one claim must point at the upstream the source
    // is actually registered from. Identity alone is not proof: two local
    // paths (or two forges reached by different URLs) can derive the same
    // `host/owner/repo`, so without this a curator could claim a source by
    // listing something that merely resolves to its name.
    if let Some(bad) = claims
        .iter()
        .find(|c| !same_upstream(&c.source, &registered))
    {
        return Err(MindError::NotAnAdoptCandidate {
            name: identity.to_string(),
            reason: format!(
                "{} claims it via {} as {}, but it is registered from {}",
                strip_ansi(&bad.curator),
                bad.via,
                strip_ansi(&bad.source.url),
                strip_ansi(&registered.url)
            ),
        });
    }
    let curator_name = claims[0].curator.clone();
    // spec: CUR-9 -- report the resolution and stop: no `registry.save`, so
    // `--check --adopt` leaves sources.json byte-identical.
    if check {
        if out.json {
            return commands::print_json(&serde_json::json!({
                "schema": 1,
                "action": "curate-adopt",
                "outcome": "pending",
                "source": strip_ansi(identity),
                "curator": strip_ansi(&curator_name),
            }));
        }
        println!(
            "{} would adopt {} for {} (--check: nothing written)",
            out.bullet(),
            strip_ansi(identity),
            strip_ansi(&curator_name)
        );
        return Ok(());
    }
    if let Some(source) = registry.sources.iter_mut().find(|s| s.name == identity) {
        source.curated_by = Some(curator_name.clone());
    }
    registry.save(paths)?;
    if out.json {
        return commands::print_json(&serde_json::json!({
            "schema": 1,
            "action": "curate-adopt",
            "outcome": "applied",
            "source": strip_ansi(identity),
            "curator": strip_ansi(&curator_name),
        }));
    }
    println!(
        "{} {} is now curated by {}",
        out.ok(),
        strip_ansi(identity),
        strip_ansi(&curator_name)
    );
    Ok(())
}

/// One curator's claim on an identity (CUR-20): which curator, through which
/// mechanism, and -- the part identity alone does not carry -- the source the
/// claim itself resolves to, so `--adopt` can check it against the source that
/// is actually registered.
struct Claim {
    /// The claiming curator's registered identity.
    curator: String,
    /// The mechanism, for the refusal message.
    via: &'static str,
    /// What the claim resolves to (its URL/path is the CUR-20 comparison).
    source: Source,
}

/// Every claim a curator's entries or marketplace catalog make on `target`
/// (CUR-20), excluding a self-listed entry (CUR-17). A curator may claim one
/// identity more than once (an entry and its own catalog naming the same
/// repo); all of them are yielded, so no claim is validated away unseen.
fn entry_claims<'a>(curator: &'a Curator, target: &'a str) -> impl Iterator<Item = Claim> + 'a {
    let from_entries = curator.entries.iter().filter_map(move |entry| {
        let mut spec = parse_spec_quiet(&entry.source).ok()?;
        spec.apply_alias(entry.effective_alias());
        (spec.name == target && spec.name != curator.source.name).then(|| Claim {
            curator: curator.source.name.clone(),
            via: "a [discover].sources entry",
            source: spec,
        })
    });
    let from_market = curator
        .market
        .iter()
        .filter(move |spec| spec.name == target && spec.name != curator.source.name)
        .map(|spec| Claim {
            curator: curator.source.name.clone(),
            via: "its marketplace catalog",
            source: spec.clone(),
        });
    from_entries.chain(from_market)
}

/// Whether a curator's claim resolves to the same upstream as the registered
/// source (CUR-20).
///
/// Compares the identity parts a URL derives -- `host`/`owner`/`repo` and an
/// item-link `#path` -- never the URL text: an entry written `owner/repo`
/// resolves to `https://github.com/owner/repo`, or to `git@github.com:owner/repo`
/// once the consumer's `ssh = true` config rewrites it (`Source::prefer_ssh`),
/// and a URL may carry a trailing slash or a `.git` suffix. All of those are
/// the same upstream, and a comparison that said otherwise would refuse adopt
/// for ordinary, correctly melded sources.
///
/// A local source is the one case where those parts are not enough: `host` is
/// the literal `local` and `owner`/`repo` are only the last two path segments,
/// so `/a/proj/lib` and `/b/proj/lib` share an identity while being different
/// repos. There the absolute path is compared too (trailing slash and a `.git`
/// suffix normalized away, as identity derivation already does).
fn same_upstream(claim: &Source, registered: &Source) -> bool {
    if claim.base_identity() != registered.base_identity()
        || claim.item_path != registered.item_path
    {
        return false;
    }
    if claim.is_local() || registered.is_local() {
        return local_path_key(claim) == local_path_key(registered);
    }
    true
}

/// A local source's path, normalized for the CUR-20 comparison: the `file://`
/// prefix, a trailing slash, and a `.git` suffix all dropped, since none of
/// them changes which directory the source is read from.
fn local_path_key(source: &Source) -> String {
    let path = source.url.strip_prefix("file://").unwrap_or(&source.url);
    let path = path.trim_end_matches('/');
    path.strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/')
        .to_string()
}

/// The sources the CUR-2 refresh should fetch (CUR-19): every source any
/// curator currently owns (STO-82, so its content is fresh for the CUR-4/5/6
/// comparisons), plus every source that CARRIES a `mind.toml` or marketplace
/// manifest file, whether or not it currently declares anything -- checked by
/// file presence, not by parsing (a source whose `[discover].sources` reads
/// empty right now is exactly the case that needs a fresh fetch to stop
/// reading empty). A source curated before this consumer's binary knew
/// `curated_by` existed reads back unowned (STO-82) and so falls outside the
/// "already owned" half of this scope until `--adopt` claims it, but is still
/// covered by the file-presence half if it is itself a curator.
///
/// The one gap this cannot close: a source that adds its very first
/// `mind.toml` (or marketplace manifest) and populates `[discover].sources` in
/// that same push is invisible to a file-presence check made before the
/// fetch. It surfaces on the next `curate` (or an explicit `mind sync`),
/// exactly like a plain `sync` needing a second run to notice a source that
/// only just started existing.
fn sync_scope(paths: &Paths, registry: &Registry) -> HashSet<String> {
    let mut scope = HashSet::new();
    for source in &registry.sources {
        // A source someone owns is in scope whatever kind of source it is --
        // an item-link instance included. LNK-8 says a link instance curates
        // NOTHING; it says nothing about being CURATED, and a curator may
        // perfectly well list a deep skill URL. Excluding it here left its
        // clone permanently stale, so the CUR-4/CUR-5/CUR-6 checks compared
        // against content no `curate` run ever refreshed.
        if let Some(curator) = &source.curated_by {
            scope.insert(source.name.clone());
            scope.insert(curator.clone());
            continue;
        }
        // spec: LNK-8 -- past this point the question is "could this source be
        // a CURATOR?", which a link instance never is: it exports one item and
        // has no list of its own, so any `mind.toml` sitting in its clone is
        // read as an item's file, never as a registry.
        if source.item_path.is_some() {
            continue;
        }
        let clone = source.clone_dir(paths);
        if clone.join("mind.toml").is_file()
            || crate::discovery::plugin_manifest::find_marketplace_manifest(&clone).is_some()
        {
            scope.insert(source.name.clone());
        }
    }
    scope
}

fn report_skipped(skipped: &[SkippedEntry]) {
    let out = crate::render::ctx();
    if out.json || skipped.is_empty() {
        return;
    }
    for s in skipped {
        println!("  {} {}", out.dim("skipped"), s.describe());
    }
}

/// Emit the result document (`--json`) or the closing text line.
fn finish(
    plan: &[Change],
    applied: Vec<String>,
    skipped: Vec<SkippedEntry>,
    profile_leftovers: Vec<String>,
    flags: CurateFlags,
) -> Result<()> {
    let out = crate::render::ctx();
    if out.json {
        // spec: CUR-13 -- `changes` is always the whole plan, so a caller sees
        // what was proposed as well as what ran.
        let changes = plan
            .iter()
            .map(|c| {
                // Fields are already sanitized (CUR-18); re-running strip_ansi
                // here is idempotent, not a second sanitization pass.
                Change::new(
                    c.kind,
                    c.curator.clone(),
                    c.source.clone(),
                    c.detail.clone(),
                    Action::Advisory,
                )
            })
            .collect();
        return commands::print_json(&CurateResult {
            schema: 1,
            action: "curate",
            outcome: if applied.is_empty() {
                "pending"
            } else {
                "applied"
            },
            changes,
            applied,
            skipped,
            profile_leftovers,
        });
    }
    report_skipped(&skipped);
    let applicable = plan.iter().filter(|c| applies(c, flags.prune)).count();
    if applied.is_empty() && !flags.check && applicable > 0 {
        println!("note: nothing applied; run `mind curate --yes` to apply {applicable} change(s)");
    }
    Ok(())
}

/// Print the plan, one line per change (CUR-1).
fn report(plan: &[Change], prune: bool) {
    let out = crate::render::ctx();
    if out.json {
        return;
    }
    println!("{} curated changes pending:", out.bullet());
    for c in plan {
        // spec: CUR-18 -- `c.source` is already sanitized at construction
        // (`Change::new`), so this print site needs no strip_ansi of its own.
        println!("  {:<10} {}  {}", out.dim(c.kind), c.source, c.detail);
    }
    // spec: CUR-7 / CUR-8 -- say plainly which listed changes an apply will not
    // touch, rather than letting a reported-but-never-applied line read as one
    // the run is about to handle.
    if plan.iter().any(|c| c.kind == "unlist") && !prune {
        println!(
            "note: `unlist` changes uninstall a source's items; pass --prune to apply them too"
        );
    }
    if plan.iter().any(|c| c.kind == "namespace") {
        println!("note: `namespace` changes are advisory; adopt one with the command shown above");
    }
    if plan.iter().any(|c| c.kind == "adopt") {
        println!(
            "note: `adopt` changes are advisory; run the `mind curate --adopt` command shown above to apply one"
        );
    }
}

/// The single confirmation gate (CUR-9).
fn should_apply(plan: &[Change], flags: &CurateFlags) -> Result<bool> {
    if flags.yes {
        return Ok(true);
    }
    // spec: CUR-9 -- json mode and a non-TTY run apply nothing without `--yes`;
    // there is no prompt to answer.
    if crate::render::ctx().json || !crate::hook::is_tty() {
        return Ok(false);
    }
    // spec: CUR-9 CUR-7 -- count what THIS run would apply, `--prune`
    // included. `apply` and `finish` both read `flags.prune`, so a count taken
    // with `prune = false` disagrees with both: a plan of nothing but `unlist`
    // changes under `--prune` would short-circuit to "no applicable change"
    // and apply nothing without ever prompting, and a mixed plan would
    // understate what answering `y` authorizes.
    let applicable = plan.iter().filter(|c| applies(c, flags.prune)).count();
    if applicable == 0 {
        return Ok(false);
    }
    let destructive = plan
        .iter()
        .filter(|c| applies(c, flags.prune) && matches!(c.action, Action::Unlist { .. }))
        .count();
    commands::confirm_default_yes(&confirm_prompt(applicable, destructive))
}

/// The CUR-9 prompt text. Pure, so the destructive-change wording is testable
/// without a terminal.
///
/// `destructive` is how many of the counted changes are `--prune`-driven
/// `unlist`s, which uninstall a source's items and drop the source (CUR-7). A
/// bare count would let one `[Y/n]` answer authorize that alongside ordinary
/// installs without ever naming it, so it is called out separately.
fn confirm_prompt(applicable: usize, destructive: usize) -> String {
    if destructive == 0 {
        return format!("apply these {applicable} change(s) now?");
    }
    format!(
        "apply these {applicable} change(s) now, including {destructive} `unlist` \
         change(s) that --prune applies by uninstalling that source's items and \
         dropping it?"
    )
}

/// Whether a change is one this run would apply, as opposed to one it only
/// reports (CUR-7's `unlist` without `--prune`, CUR-8/CUR-16's advisories).
fn applies(change: &Change, prune: bool) -> bool {
    match change.action {
        Action::Advisory => false,
        Action::Unlist { .. } => prune,
        _ => true,
    }
}

/// The plan in application order (CUR-10).
fn plan_in_apply_order(plan: &[Change]) -> Vec<&Change> {
    let rank = |kind: &str| match kind {
        "register" => 0,
        "install" => 1,
        "repin" => 2,
        "upgrade" => 3,
        "unlist" => 4,
        _ => 5,
    };
    let mut ordered: Vec<&Change> = plan.iter().collect();
    ordered.sort_by_key(|c| rank(c.kind));
    ordered
}

/// Apply the plan in order, returning the applied change ids and anything the
/// registration path skipped, plus (under `--json`) the profile leftovers the
/// applied profile changes left.
fn apply(
    paths: &Paths,
    ordered: Vec<&Change>,
    flags: &CurateFlags,
) -> Result<(Vec<String>, Vec<SkippedEntry>, Vec<String>)> {
    let out = crate::render::ctx();
    let mut applied: Vec<String> = Vec::new();
    let mut skipped: Vec<SkippedEntry> = Vec::new();
    let flow = InstallFlow {
        yes: true,
        clobber: commands::Clobber::Prompt,
        accept: flags.accept,
    };
    // spec: CUR-6 -- the upgrade pass runs once over every source that needs it,
    // not once per source: one report, one hook re-run pass.
    let mut upgrade_scope: Vec<String> = Vec::new();
    // Sources whose profile install was applied, for the PROF-40 leftovers
    // note after the upgrade pass.
    let mut noted: Vec<String> = Vec::new();

    for change in ordered {
        if !applies(change, flags.prune) {
            continue;
        }
        match &change.action {
            Action::Register {
                curator,
                toml_path,
                entry,
            } => {
                let policy = paths.settings().policy()?;
                let prefer_ssh = paths.settings().config()?.ssh;
                let mut registry = Registry::load(paths)?;
                let added = commands::meld_curated_entry(
                    paths,
                    &mut registry,
                    curator,
                    toml_path,
                    entry,
                    policy.as_ref(),
                    prefer_ssh,
                    flags.accept,
                    &mut skipped,
                )?;
                registry.save(paths)?;
                if added == 0 {
                    continue;
                }
                // spec: CUR-3 -- and install what the entry declares, in the
                // same run. This is the half `sync`'s re-walk does not do.
                install_declared(
                    paths,
                    &change.source,
                    curator,
                    entry,
                    flow,
                    &mut skipped,
                    &mut noted,
                )?;
                applied.push(format!("register:{}", change.source));
            }
            Action::Install { source, refs } => {
                match refs {
                    Some(list) => commands::install_source_items_subset(paths, source, list, flow)?,
                    None => commands::install_source_items(paths, source, flow)?,
                };
                applied.push(format!("install:{source}"));
            }
            Action::InstallProfiles {
                source,
                selection,
                install_items,
            } => {
                // spec: PROF-27 -- the profile install, recording the enabled
                // set; only members missing from the snapshot are offered.
                let registry = Registry::load(paths)?;
                if let Some(reg) = registry.find(source) {
                    match install_entry_profiles(
                        paths,
                        reg,
                        selection,
                        install_items.as_ref(),
                        flow,
                        true,
                    ) {
                        Ok(applied) => {
                            if applied && !noted.contains(source) {
                                noted.push(source.clone());
                            }
                        }
                        Err(e) => {
                            // spec: HOOK-172 -- a member's hook failing is not
                            // a bad selection: it stops the run.
                            if e.is_hook_stop() {
                                return Err(e);
                            }
                            warn_skip(source, "could not install the entry's profiles", &e);
                            skipped.push(SkippedEntry::new(
                                source.clone(),
                                "profile_selection_invalid",
                            ));
                            continue;
                        }
                    }
                }
                // spec: PROF-41 PROF-39 -- a change that disabled a profile
                // of a source declaring `prune` puts the source in this run's
                // upgrade pass, which prunes the leftovers.
                let before: Vec<String> = registry
                    .find(source)
                    .and_then(|s| s.profiles.clone())
                    .unwrap_or_default();
                let after_registry = Registry::load(paths)?;
                let after: Vec<String> = after_registry
                    .find(source)
                    .and_then(|s| s.profiles.clone())
                    .unwrap_or_default();
                if before.iter().any(|p| !after.contains(p))
                    && after_registry
                        .find(source)
                        .is_some_and(|s| commands::declares_prune(paths, s))
                    && !upgrade_scope.contains(source)
                {
                    upgrade_scope.push(source.clone());
                }
                applied.push(format!("install:{source}"));
            }
            Action::Repin { source, pin } => {
                commands::repin_source(paths, source, PinRequest::Follow(pin.clone()))?;
                // spec: CUR-10 -- the repin moved the clone, so the source's
                // installed items join the upgrade pass even when they were
                // current at plan time and no `upgrade` change was planned.
                if !upgrade_scope.contains(source) {
                    upgrade_scope.push(source.clone());
                }
                applied.push(format!("repin:{source}"));
            }
            Action::Upgrade { source } => {
                if !upgrade_scope.contains(source) {
                    upgrade_scope.push(source.clone());
                }
                applied.push(format!("upgrade:{source}"));
            }
            Action::Unlist { source } => {
                // spec: CUR-7 -- `--prune` only (guarded by `applies`), and the
                // ordinary uninstall path: hooks, links, and store copies all
                // go through `unmeld`.
                // spec: CLI-28 -- `unmeld`'s selector is glob-aware, and a link
                // instance's identity embeds the linked repo path (LNK-4), so
                // `host/o/r#skills/pdf[x]` would be compiled as a PATTERN:
                // `unmeld` would drop whatever unrelated source that pattern
                // happens to match, or fail outright on an unbalanced bracket.
                // Escaping is a no-op for an identity with no metacharacters,
                // so the ordinary case is unchanged. Same idiom as
                // `link_meld_remedy`'s.
                commands::unmeld(
                    paths,
                    &glob::Pattern::escape(source),
                    false,
                    true,
                    flags.accept,
                    None,
                )?;
                applied.push(format!("unlist:{source}"));
            }
            Action::Advisory => {}
        }
    }

    if !upgrade_scope.is_empty() {
        // Already fetched by CUR-2 (or deliberately not, under --no-sync), so
        // the pass never re-fetches here.
        // spec: CUR-6 -- scoped to the curated set.
        commands::upgrade(
            paths,
            commands::UpgradeOpts {
                no_sync: true,
                sources: commands::SourceScope::Names(&upgrade_scope, None),
                ..commands::UpgradeOpts::new(true, flags.accept)
            },
        )?;
    }
    // spec: PROF-41 PROF-39 -- the leftovers note reads the state after the
    // upgrade pass, so a pruning source the pass cleaned up prints nothing.
    let mut leftovers: Vec<String> = Vec::new();
    for source in &noted {
        if out.json {
            leftovers.extend(commands::source_profile_leftovers(paths, source).0);
        } else {
            commands::note_profile_leftovers(paths, source);
        }
    }
    leftovers.sort();
    leftovers.dedup();
    if !out.json && !applied.is_empty() {
        println!("{} applied {} change(s)", out.ok(), applied.len());
    }
    let leftovers = leftovers.iter().map(|k| strip_ansi(k)).collect();
    Ok((applied, skipped, leftovers))
}

/// Install what a curator entry declares for an already-registered source
/// (CUR-4): the DSC-62 subset when it names one, else everything when DSC-58
/// `install = true`, else nothing.
fn install_declared(
    paths: &Paths,
    source: &str,
    curator: &str,
    entry: &NestedSource,
    flow: InstallFlow,
    skipped: &mut Vec<SkippedEntry>,
    noted: &mut Vec<String>,
) -> Result<()> {
    // spec: PROF-26 -- an entry routed to profiles installs through them, the
    // same rule `meld` applies to the entry.
    let registry = Registry::load(paths)?;
    if let Some(reg) = registry.find(source) {
        match commands::curated_profile_route(paths, reg, entry, curator) {
            Ok(Some((selection, _))) => {
                return match install_entry_profiles(
                    paths,
                    reg,
                    &selection,
                    entry.install_items.as_ref(),
                    flow,
                    false,
                ) {
                    Ok(applied) => {
                        if applied {
                            noted.push(source.to_string());
                        }
                        Ok(())
                    }
                    // spec: HOOK-172 -- a member's hook failing is not a bad
                    // selection: it stops the run.
                    Err(e) if e.is_hook_stop() => Err(e),
                    Err(e) => {
                        warn_skip(source, "could not install the entry's profiles", &e);
                        skipped.push(SkippedEntry::new(
                            source.to_string(),
                            "profile_selection_invalid",
                        ));
                        Ok(())
                    }
                };
            }
            Ok(None) => {}
            Err(e) => {
                warn_skip(source, "could not install the entry's profiles", &e);
                skipped.push(SkippedEntry::new(
                    source.to_string(),
                    "profile_selection_invalid",
                ));
                return Ok(());
            }
        }
    }
    match declared_installs(entry) {
        Some(Some(refs)) => {
            commands::install_source_items_subset(paths, source, &refs, flow).map(drop)
        }
        Some(None) => commands::install_source_items(paths, source, flow).map(drop),
        None => Ok(()),
    }
}

/// What an entry declares for install: `Some(Some(refs))` for a DSC-62 subset,
/// `Some(None)` for DSC-58 "all", `None` for a register-only entry.
fn declared_installs(entry: &NestedSource) -> Option<Option<Vec<String>>> {
    match &entry.install_items {
        Some(refs) if !refs.is_empty() => Some(Some(refs.clone())),
        Some(_) => None, // an empty list is "offer nothing" (DSC-62)
        None if entry.install => Some(None),
        None => None,
    }
}

/// The members a profile-routed entry would install now (PROF-27): the
/// expansion of its enabled set minus the source's snapshot (PROF-23: a member
/// the consumer forgot stays in the snapshot and is not re-proposed) minus what
/// is installed, plus any `install-items` the entry names that are not
/// installed. `None` when the entry is not routed to profiles; the second
/// element is the enabled profile names.
fn pending_profile_installs(
    paths: &Paths,
    manifest: &Manifest,
    source: &Source,
    entry: &NestedSource,
    curator: &str,
) -> Result<Option<(Vec<String>, Vec<String>)>> {
    let Some((_, enabled)) = commands::curated_profile_route(paths, source, entry, curator)? else {
        return Ok(None);
    };
    let items = catalog::scan(paths, &commands::single(source))?;
    let table = commands::source_profile_table(paths, source)?;
    let expansion = match &table {
        Some(t) if !enabled.is_empty() => {
            // spec: PROF-5 -- an exact member naming no item is BadReference.
            crate::profile::expand(t, &enabled, &items, &source.name)?
        }
        _ => crate::profile::Expansion::default(),
    };
    let snapshot = source.profile_snapshot.clone().unwrap_or_default();
    let diff = crate::profile::diff(&snapshot, &expansion);
    let mut pending: Vec<String> = Vec::new();
    for (key, _) in &diff.additions {
        if let Some(it) = items
            .iter()
            .find(|it| format!("{}:{}", it.kind.as_str(), it.name) == *key)
            && !manifest.items.contains_key(it.key().as_str())
        {
            pending.push(it.display_key());
        }
    }
    if let Some(refs) = entry.install_items.as_ref().filter(|r| !r.is_empty()) {
        pending.extend(pending_installs(
            paths,
            manifest,
            source,
            &Some(refs.clone()),
        )?);
    }
    pending.sort();
    pending.dedup();
    Ok(Some((pending, enabled)))
}

/// Whether two profile-name lists hold the same names, in any order.
fn same_names(a: &[String], b: &[String]) -> bool {
    let a: std::collections::BTreeSet<&String> = a.iter().collect();
    let b: std::collections::BTreeSet<&String> = b.iter().collect();
    a == b
}

/// The recorded profile names `enabled` leaves out, comma-joined (PROF-41).
fn disabled_names(recorded: Option<&[String]>, enabled: &[String]) -> String {
    recorded
        .unwrap_or_default()
        .iter()
        .filter(|p| !enabled.contains(p))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Apply a profile-routed entry (PROF-27): the profile install with
/// `only_missing_from_snapshot` and the entry's selection, recording the
/// entry's profiles on the source. `only_missing` is false at first
/// registration, when there is no snapshot to honor. Returns whether the
/// install was applied; the PROF-40 leftovers note is the caller's, printed
/// after the run's upgrade pass so it never names items that pass pruned.
fn install_entry_profiles(
    paths: &Paths,
    source: &Source,
    selection: &crate::profile::Selection,
    install_items: Option<&Vec<String>>,
    flow: InstallFlow,
    only_missing: bool,
) -> Result<bool> {
    // `install-items` joins the batch as bare patterns (DSC-62 silent-skip).
    let mut patterns: Vec<String> = Vec::new();
    if let Some(refs) = install_items.filter(|r| !r.is_empty()) {
        let items = catalog::scan(paths, &commands::single(source))?;
        patterns = crate::resolve::select_by_bare_refs(&items, refs)
            .into_iter()
            .map(|it| format!("{}:{}", it.kind.as_str(), it.name))
            .collect();
    }
    let req = commands::ProfileInstall {
        source_name: &source.name,
        selection,
        learn_patterns: &patterns,
        only_missing_from_snapshot: only_missing,
        // spec: PROF-41 -- the entry's selection is the source's whole set.
        replace: true,
    };
    Ok(commands::install_source_profiles_once(paths, &req, flow)?.applied)
}

// ---------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------

/// A registered curator and what it declares now (see [`curators`]).
struct Curator {
    /// The curator source itself.
    source: Source,
    /// Its `mind.toml` path, for the DSC-59 directives its entries carry.
    toml_path: std::path::PathBuf,
    /// Its `[discover].sources` entries (DSC-38).
    entries: Vec<NestedSource>,
    /// The sub-sources its marketplace catalog names (MKT-7), resolved to the
    /// identities they register under.
    market: Vec<Source>,
}

/// Every registered curator, paired with what it declares now: its
/// `[discover].sources` entries (DSC-38) and the sub-sources of its marketplace
/// catalog, if it ships one (MKT-7).
///
/// A source with neither is not a curator and contributes nothing to the plan.
/// A source that curates ONLY through a marketplace manifest is still a curator:
/// missing that is what would make its entries look unlisted (CUR-7).
///
/// spec: CUR-15 -- a source whose clone is missing, or whose `mind.toml` /
/// marketplace manifest fails to read, is NOT the same as a source with no
/// curator list: the former is reported in the second return value rather than
/// silently read as "curates nothing", which is what would make CUR-7 propose
/// `unlist` for everything it legitimately registered.
fn curators(paths: &Paths, registry: &Registry) -> Result<(Vec<Curator>, HashSet<String>)> {
    let mut out = Vec::new();
    let mut unreadable = HashSet::new();
    for source in &registry.sources {
        // spec: LNK-8 -- an item-link instance curates nothing.
        if source.item_path.is_some() {
            continue;
        }
        let clone = source.clone_dir(paths);
        if !clone.is_dir() {
            // A registered source's clone should exist; if it does not, we
            // cannot tell "never a curator" from "was one, unreadable now".
            // Treat as the latter so CUR-7 does not sweep what it owns.
            unreadable.insert(source.name.clone());
            continue;
        }
        let entries = match MindToml::load(&clone) {
            Ok(Some(m)) => m.discover.map(|d| d.sources).unwrap_or_default(),
            Ok(None) => Vec::new(),
            Err(_) => {
                unreadable.insert(source.name.clone());
                continue;
            }
        };
        // `marketplace_subsources` already applies the MKT-2 suppression (an
        // authoritative mind.toml wins) and each entry's MKT-8 alias. Drop
        // in-repo entries explicitly (MKT-14: they are items of the curator
        // source itself, never separately registered) rather than relying on
        // their synthesized identity never colliding with a real one.
        let market: Vec<Source> = match commands::marketplace_subsources(paths, source) {
            Ok(list) => list
                .into_iter()
                .filter(|(_, in_repo)| !in_repo)
                .map(|(spec, _)| spec)
                .collect(),
            Err(_) => {
                unreadable.insert(source.name.clone());
                continue;
            }
        };
        if entries.is_empty() && market.is_empty() {
            continue;
        }
        out.push(Curator {
            source: source.clone(),
            toml_path: clone.join("mind.toml"),
            entries,
            market,
        });
    }
    Ok((out, unreadable))
}

/// Build the plan (CUR-1). The second element is every per-source or
/// per-entry failure that CUR-15 kept from aborting the whole run.
fn build_plan(paths: &Paths, registry: &Registry) -> Result<(Vec<Change>, Vec<SkippedEntry>)> {
    let manifest = Manifest::load(paths)?;
    let mut plan: Vec<Change> = Vec::new();
    let mut skipped: Vec<SkippedEntry> = Vec::new();
    // Every identity any curator lists, for the CUR-7 unlist pass.
    let mut listed: HashSet<String> = HashSet::new();
    // Curated sources reached this run, for the CUR-6 upgrade pass.
    let mut curated: Vec<String> = Vec::new();
    // Identities already proposed for `register` this run, so two curators
    // listing the same unregistered entry produce one plan line, not two.
    let mut proposed_register: HashSet<String> = HashSet::new();
    // spec: CUR-20 -- `(curator, identity)` pairs already proposed for
    // `adopt`, so a curator that claims a source through BOTH a
    // `[discover].sources` entry and its own marketplace catalog reports one
    // line, not two. Keyed by the pair, not the identity alone: two different
    // curators claiming one identity is an ambiguity the reader must see.
    let mut proposed_adopt: HashSet<(String, String)> = HashSet::new();

    let (curators_list, unreadable) = curators(paths, registry)?;
    for name in &unreadable {
        skipped.push(SkippedEntry::new(name.clone(), "curator_unreadable"));
    }
    // spec: CUR-15 -- every curator whose declarations this run could not read
    // IN FULL: the `curators()` failures above, plus (in the entry loop below)
    // a curator with an entry whose `source` value would not parse. A list read
    // only in part is not evidence that anything was dropped from it, so such a
    // curator proposes no `unlist` -- the same reasoning, one entry down.
    let mut incomplete = unreadable;

    for Curator {
        source: curator,
        toml_path,
        entries,
        market,
    } in curators_list
    {
        for entry in entries {
            // spec: CLI-216 -- resolving an entry to the identity it registers
            // under is a question, not a decision to clone: quiet.
            let mut spec = match parse_spec_quiet(&entry.source) {
                Ok(spec) => spec,
                // spec: CUR-15 -- an entry that stopped parsing (edited into a
                // malformed URL upstream) is a per-entry failure: report it.
                // Dropping it silently would also drop the identity it used to
                // contribute to `listed`, so the source it named would read as
                // "no longer listed by its curator" and `--prune` would
                // uninstall it -- the exact opposite of what a failure to READ
                // a curator's list may cause. Mark the curator incomplete so it
                // proposes no `unlist` this run.
                Err(e) => {
                    // The entry's `source` is curator-controlled free text that
                    // never became an identity, so it is sanitized here rather
                    // than by `Change::new` (CUR-18).
                    let shown = strip_ansi(&entry.source);
                    warn_skip(&shown, "could not read the entry's source", &e);
                    skipped.push(SkippedEntry::new(shown, "entry_spec_unparseable"));
                    incomplete.insert(curator.name.clone());
                    continue;
                }
            };
            // spec: STO-58/DSC-78 -- an entry registers under its effective
            // alias, so compare against that identity.
            spec.apply_alias(entry.effective_alias());

            // spec: CUR-17 -- an entry naming the curator's OWN identity
            // contributes nothing, not even to `listed`: otherwise a source
            // could list itself and stay immune to CUR-7 unlisting forever,
            // even after its actual curator drops it.
            if spec.name == curator.name {
                continue;
            }
            listed.insert(spec.name.clone());

            let Some(registered) = registry.find(&spec.name) else {
                // spec: CUR-8 -- an entry whose identity is not registered but
                // whose REPO is, under this same curator with a different
                // alias, is a namespace change rather than a new entry. The
                // alias is part of identity (STO-58), so applying it would
                // register a second instance and install a second copy of every
                // item beside the first; report it and let the user decide.
                if let Some(existing) = registry.sources.iter().find(|s| {
                    s.base_identity() == spec.base_identity()
                        && s.item_path == spec.item_path
                        && s.curated_by.as_deref() == Some(curator.name.as_str())
                }) {
                    // Still listed, just under a different alias: not an unlist.
                    listed.insert(existing.name.clone());
                    curated.push(existing.name.clone());
                    plan.push(Change::new(
                        "namespace",
                        curator.name.clone(),
                        existing.name.clone(),
                        format!(
                            "{} now declares namespace {}; adopt it with `mind unmeld {} --yes && mind meld {} {}--yes`",
                            strip_ansi(&curator.name),
                            entry
                                .effective_alias()
                                .map(|a| format!("'{}'", strip_ansi(&a)))
                                .unwrap_or_else(|| "none".to_string()),
                            crate::sanitize::shell_quote(&strip_ansi(&existing.name)),
                            crate::sanitize::shell_quote(&strip_ansi(&existing.url)),
                            entry
                                .effective_alias()
                                .map(|a| format!(
                                    "--namespace {} ",
                                    crate::sanitize::shell_quote(&strip_ansi(&a))
                                ))
                                .unwrap_or_default(),
                        ),
                        Action::Advisory,
                    ));
                    continue;
                }
                // Two curators listing the same unregistered identity would
                // otherwise each propose their own `register`; the apply side
                // already tolerates this (the second `meld_curated_entry`
                // call sees it registered and returns `added == 0`), but the
                // plan should say so once.
                if !proposed_register.insert(spec.name.clone()) {
                    continue;
                }
                // spec: CUR-21 -- the same ref allowlist applies before a
                // not-yet-registered entry is proposed for `register`: a
                // curator's `follow-branch`/`ref`/`tag` directive is about to
                // become the pin `meld_curated_entry` clones with, so this is
                // the register-path counterpart of the repin-path check below.
                // Left unchecked here, a curator could point a brand-new
                // entry at `refs/pull/<n>/head` and have it happen to fail
                // only because `git clone --branch` cannot resolve it -- an
                // accident of `git.rs`, not a policy decision. Same CUR-15
                // tolerance as the repin site: no `register` change, a
                // `skipped` entry and a warning, the run continues.
                match entry.pin_directive(&toml_path) {
                    Ok(Some(pin)) => {
                        if let Err(e) = curator_pin_allowed(&pin, &toml_path) {
                            warn_skip(&spec.name, "ignored the pin directive", &e);
                            skipped
                                .push(SkippedEntry::new(spec.name.clone(), "pin_ref_not_allowed"));
                            continue;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        warn_skip(&spec.name, "could not read the pin directive", &e);
                        skipped.push(SkippedEntry::new(
                            spec.name.clone(),
                            "pin_directive_invalid",
                        ));
                        continue;
                    }
                }
                // spec: CUR-3 -- name the resolved URL/path so a reader of the
                // plan (or `--json`'s `detail`) sees what is about to be
                // cloned, not just the curator and the item refs.
                let detail = match declared_installs(&entry) {
                    // spec: PROF-26 -- name the profiles an entry installs through.
                    _ if entry.profiles.as_ref().is_some_and(|p| !p.is_empty()) => format!(
                        "listed by {}; register {} and install profiles {}",
                        strip_ansi(&curator.name),
                        strip_ansi(&spec.url),
                        strip_ansi(&entry.profiles.clone().unwrap_or_default().join(", "))
                    ),
                    Some(Some(refs)) => format!(
                        "listed by {}; register {} and install {}",
                        strip_ansi(&curator.name),
                        strip_ansi(&spec.url),
                        strip_ansi(&refs.join(", "))
                    ),
                    Some(None) => format!(
                        "listed by {}; register {} and install its items",
                        strip_ansi(&curator.name),
                        strip_ansi(&spec.url)
                    ),
                    None => format!(
                        "listed by {}; register {}",
                        strip_ansi(&curator.name),
                        strip_ansi(&spec.url)
                    ),
                };
                plan.push(Change::new(
                    "register",
                    curator.name.clone(),
                    spec.name.clone(),
                    detail,
                    Action::Register {
                        curator: curator.name.clone(),
                        toml_path: toml_path.clone(),
                        entry: Box::new(entry),
                    },
                ));
                continue;
            };
            // spec: CUR-12 -- an entry naming an identity already registered
            // by someone else (a direct meld, or a different curator) must not
            // let THIS entry mutate it: only the curator that actually owns it
            // (STO-82) may propose install/repin, and it joins the CUR-6 sweep
            // only through its owner. The `listed` insert above still stands
            // regardless, so any curator naming it still protects it from
            // CUR-7 unlisting.
            if registered.curated_by.as_deref() != Some(curator.name.as_str()) {
                // spec: CUR-16 -- an identity no one owns yet is an adopt
                // candidate: report it, but only `mind curate --adopt` (never
                // this run, even under --yes) may claim it.
                if registered.curated_by.is_none()
                    && proposed_adopt.insert((curator.name.clone(), registered.name.clone()))
                {
                    plan.push(Change::new(
                        "adopt",
                        curator.name.clone(),
                        registered.name.clone(),
                        adopt_detail(&curator.name, &registered.name),
                        Action::Advisory,
                    ));
                }
                continue;
            }
            curated.push(registered.name.clone());

            // spec: CUR-4 PROF-27 -- an entry routed to profiles proposes its
            // members missing from the snapshot instead of the ordinary rule.
            let profile_result =
                pending_profile_installs(paths, &manifest, registered, &entry, &curator.name);
            let routed = !matches!(profile_result, Ok(None));
            match profile_result {
                Ok(Some((pending, enabled))) if !pending.is_empty() => {
                    let mut detail = format!(
                        "{} declares {} not installed: {} (profiles: {})",
                        strip_ansi(&curator.name),
                        pending.len(),
                        strip_ansi(&pending.join(", ")),
                        strip_ansi(&enabled.join(", "))
                    );
                    // spec: PROF-41
                    let disabled = disabled_names(registered.profiles.as_deref(), &enabled);
                    if !disabled.is_empty() {
                        detail.push_str(&format!("; disables {}", strip_ansi(&disabled)));
                    }
                    plan.push(Change::new(
                        "install",
                        curator.name.clone(),
                        registered.name.clone(),
                        detail,
                        Action::InstallProfiles {
                            source: registered.name.clone(),
                            selection: crate::profile::Selection::from_nested(&entry),
                            install_items: entry.install_items.clone(),
                        },
                    ));
                }
                // spec: PROF-27 PROF-19 PROF-41 -- every member is installed
                // already but the recorded set differs from the entry's: still
                // record the entry's, as `meld` does, disabling any recorded
                // profile the entry no longer lists.
                Ok(Some((_, enabled)))
                    if !same_names(
                        registered.profiles.as_deref().unwrap_or_default(),
                        &enabled,
                    ) =>
                {
                    let disabled = disabled_names(registered.profiles.as_deref(), &enabled);
                    let mut detail = if enabled.is_empty() {
                        format!("{} enables no profile", strip_ansi(&curator.name))
                    } else {
                        format!(
                            "{} records profiles {} (members already installed)",
                            strip_ansi(&curator.name),
                            strip_ansi(&enabled.join(", "))
                        )
                    };
                    if !disabled.is_empty() {
                        detail.push_str(&format!("; disables {}", strip_ansi(&disabled)));
                    }
                    plan.push(Change::new(
                        "install",
                        curator.name.clone(),
                        registered.name.clone(),
                        detail,
                        Action::InstallProfiles {
                            source: registered.name.clone(),
                            selection: crate::profile::Selection::from_nested(&entry),
                            install_items: entry.install_items.clone(),
                        },
                    ));
                }
                Ok(_) => {}
                // spec: CUR-15 PROF-5 -- an undeclared profile or a missing
                // exact member is a per-entry failure: reported and skipped.
                Err(e) => {
                    warn_skip(&registered.name, "could not check the entry's profiles", &e);
                    skipped.push(SkippedEntry::new(
                        registered.name.clone(),
                        "profile_selection_invalid",
                    ));
                }
            }

            // spec: CUR-4 -- declared items that are not installed.
            let ordinary = if routed {
                None
            } else {
                declared_installs(&entry)
            };
            if let Some(declared) = ordinary {
                match pending_installs(paths, &manifest, registered, &declared) {
                    Ok(pending) if !pending.is_empty() => {
                        plan.push(Change::new(
                            "install",
                            curator.name.clone(),
                            registered.name.clone(),
                            format!(
                                "{} declares {} not installed: {}",
                                strip_ansi(&curator.name),
                                pending.len(),
                                strip_ansi(&pending.join(", "))
                            ),
                            Action::Install {
                                source: registered.name.clone(),
                                refs: declared,
                            },
                        ));
                    }
                    Ok(_) => {}
                    // spec: CUR-15 -- one curated source's scan failing (a
                    // renamed upstream file, an oversized manifest) reports
                    // and skips rather than aborting the whole plan.
                    Err(e) => {
                        warn_skip(&registered.name, "could not check declared items", &e);
                        skipped.push(SkippedEntry::new(
                            registered.name.clone(),
                            "declared_items_check_failed",
                        ));
                    }
                }
            }

            // spec: CUR-5 -- the entry's pin directive against the recorded pin.
            match entry.pin_directive(&toml_path) {
                // spec: VER-110 -- a version directive is compared by range.
                Ok(Some(pin)) if !commands::same_declared_pin(&registered.pin, &pin) => {
                    // spec: CUR-21 -- a curator may not point the clone at a
                    // ref outside refs/heads and refs/tags. Treated exactly
                    // like the CUR-15 tolerance cases: no `repin` change, a
                    // `skipped` entry and a warning, and every other change in
                    // the run still planned.
                    if let Err(e) = curator_pin_allowed(&pin, &toml_path) {
                        warn_skip(&registered.name, "ignored the pin directive", &e);
                        skipped.push(SkippedEntry::new(
                            registered.name.clone(),
                            "pin_ref_not_allowed",
                        ));
                    } else {
                        plan.push(Change::new(
                            "repin",
                            curator.name.clone(),
                            registered.name.clone(),
                            format!(
                                "{} declares {}; registered as {}",
                                strip_ansi(&curator.name),
                                strip_ansi(&commands::pin_description(&pin)),
                                strip_ansi(&commands::pin_description(&registered.pin))
                            ),
                            Action::Repin {
                                source: registered.name.clone(),
                                pin,
                            },
                        ));
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    warn_skip(&registered.name, "could not read the pin directive", &e);
                    skipped.push(SkippedEntry::new(
                        registered.name.clone(),
                        "pin_directive_invalid",
                    ));
                }
            }
        }

        // spec: CUR-4 MKT-7 -- a marketplace catalog curates too. Its entries
        // declare no install directive of their own, so they propose no
        // install: what they contribute is membership. An external entry still
        // in the manifest is still listed (so it is not proposed for unlisting,
        // CUR-7), and a registered one joins the CUR-6 upgrade sweep, subject
        // to the same CUR-12 ownership check as any other entry. In-repo
        // plugins are items of the curator source itself (MKT-14), never
        // separately registered sources, so they never appear here.
        for spec in market {
            // spec: CUR-17 -- same self-listing exclusion as the entry loop.
            if spec.name == curator.name {
                continue;
            }
            listed.insert(spec.name.clone());
            let Some(registered) = registry.find(&spec.name) else {
                continue;
            };
            if registered.curated_by.as_deref() == Some(curator.name.as_str()) {
                curated.push(registered.name.clone());
                continue;
            }
            // spec: CUR-20 -- marketplace membership is a claim exactly as a
            // `[discover].sources` entry is: `--adopt` will resolve ownership
            // from it, so it must appear in the plan the consumer reads first.
            // Without this line a catalog could take ownership of a source the
            // reviewed plan never mentioned.
            if registered.curated_by.is_none()
                && proposed_adopt.insert((curator.name.clone(), registered.name.clone()))
            {
                plan.push(Change::new(
                    "adopt",
                    curator.name.clone(),
                    registered.name.clone(),
                    adopt_detail(&curator.name, &registered.name),
                    Action::Advisory,
                ));
            }
        }
    }

    // spec: CUR-6 -- curated sources whose installed items are out of date.
    for source in dedup(curated) {
        match outdated_count(paths, registry, &manifest, &source) {
            Ok(Some(count)) if count > 0 => {
                let curator = registry
                    .find(&source)
                    .and_then(|s| s.curated_by.clone())
                    .unwrap_or_default();
                plan.push(Change::new(
                    "upgrade",
                    curator.clone(),
                    source.clone(),
                    // spec: CUR-1 -- the text report doesn't print `curator`
                    // as its own column, so with several curators registered
                    // the detail is the only place a reader can tell whose
                    // list is behind this line.
                    format!(
                        "{count} installed item(s) out of date ({})",
                        strip_ansi(&curator)
                    ),
                    Action::Upgrade { source },
                ));
            }
            Ok(_) => {}
            // spec: CUR-15 -- likewise for the CUR-6 drift check.
            Err(e) => {
                warn_skip(&source, "could not check for drift", &e);
                skipped.push(SkippedEntry::new(source.clone(), "drift_check_failed"));
            }
        }
    }

    // spec: CUR-7 -- a source whose recorded curator no longer lists it.
    for source in &registry.sources {
        let Some(curator) = source.curated_by.as_deref() else {
            continue; // no provenance: never proposed for unlisting
        };
        if listed.contains(&source.name) {
            continue;
        }
        // spec: CUR-15 -- a curator this run could not read IN FULL contributes
        // nothing, including no `unlist`: a list that could not be read (or an
        // entry within it that could not be parsed) must not read as an empty
        // one.
        if incomplete.contains(curator) {
            continue;
        }
        // A curator that is itself gone takes its entries' provenance with it:
        // report against the recorded name either way, so the line still says
        // where the source came from.
        plan.push(Change::new(
            "unlist",
            curator.to_string(),
            source.name.clone(),
            format!(
                "no longer listed by {}; --prune uninstalls its items and drops it",
                strip_ansi(curator)
            ),
            Action::Unlist {
                source: source.name.clone(),
            },
        ));
    }

    Ok((plan, skipped))
}

/// The `detail` of an `adopt` line (CUR-16, CUR-20). Shared by the entry loop
/// and the marketplace loop so a claim reads the same however it was made.
fn adopt_detail(curator: &str, identity: &str) -> String {
    format!(
        "{} lists this source but does not own it; run `mind curate --adopt {}` to let it manage it",
        strip_ansi(curator),
        crate::sanitize::shell_quote(&strip_ansi(identity))
    )
}

/// Whether a CURATOR-declared pin (CUR-21) names something `curate` will
/// re-pin to. `git.rs`'s `validate_ref_value` decides whether a ref value is
/// *well formed*; this decides whether it is a ref a curator may point a
/// consumer's clone at, which is a narrower question and only asked here.
///
/// A value under `refs/` must be `refs/heads/<x>` or `refs/tags/<x>`. Anything
/// else in that namespace -- `refs/pull/<n>/head` above all, but equally
/// `refs/remotes/*` and Gerrit's `refs/changes/*` -- names content that is not
/// on any branch of the repo: on most forges anyone at all can create a pull
/// request and therefore choose what `refs/pull/<n>/head` resolves to, on a
/// repo the consumer otherwise trusts. A plain branch/tag name (no `refs/`
/// prefix) and a commit sha carry no such namespace and stay allowed.
///
/// This is checked at both points a curator's directive is about to take
/// effect: where it would become a `repin` change on an already-registered
/// source, and where it would become part of a `register` change proposing a
/// brand-new one. It is NOT checked in `validate_ref_value` or
/// `pin_directive`: those are shared with the consumer's own `meld --pin`, the
/// DSC-57 re-walk, and managed policy, where the ref is the user's own
/// one-time choice. A curator's pin is different in kind -- `curate`
/// re-applies it on every run, so it is a standing, repeating channel for
/// substituting content, whether the source is new or already installed.
fn curator_pin_allowed(pin: &Pin, toml_path: &std::path::Path) -> Result<()> {
    let value = match pin {
        // A range names no ref; the tags it resolves to are the source's own
        // releases (VER-110).
        Pin::DefaultBranch | Pin::Version(_) => return Ok(()),
        Pin::FollowBranch(v) | Pin::Tag(v) | Pin::Ref(v) => v.as_str(),
    };
    let Some(rest) = value.strip_prefix("refs/") else {
        return Ok(()); // a plain branch/tag name or a commit sha
    };
    let named = |ns: &str| {
        rest.strip_prefix(ns)
            .is_some_and(|name| !name.trim().is_empty())
    };
    if named("heads/") || named("tags/") {
        return Ok(());
    }
    Err(MindError::MindToml {
        path: toml_path.to_path_buf(),
        msg: format!(
            "curator-declared pin '{}' is not a branch or a tag; a curator may pin only \
             refs/heads/<branch>, refs/tags/<tag>, a plain branch/tag name, or a commit",
            strip_ansi(value)
        ),
    })
}

/// A per-source or per-entry failure CUR-15 kept from aborting the plan:
/// printed as a warning in text mode (mirroring `sync_sources_for_upgrade`'s
/// own per-source failure warning), with the full error detail. The `--json`
/// `skipped` slug carries no free text (CUR-13), so this is the only place a
/// human reads why.
fn warn_skip(source: &str, doing: &str, e: &MindError) {
    if !crate::render::ctx().json {
        eprintln!("  warning: {doing} for {}: {e}", strip_ansi(source));
    }
}

fn dedup(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.dedup();
    names
}

/// The effective names a curator entry declares that are not installed (CUR-4).
fn pending_installs(
    paths: &Paths,
    manifest: &Manifest,
    source: &Source,
    declared: &Option<Vec<String>>,
) -> Result<Vec<String>> {
    let items = catalog::scan(paths, &commands::single(source))?;
    // spec: DSC-62 -- a subset entry declares bare `kind:name` refs, resolved by
    // the same matcher the subset install uses, so the plan and the apply agree
    // on what the entry names.
    let selected: Vec<&catalog::CatalogItem> = match declared {
        Some(refs) => crate::resolve::select_by_bare_refs(&items, refs),
        None => items.iter().collect(),
    };
    let mut pending: Vec<String> = selected
        .into_iter()
        .filter(|it| !manifest.items.contains_key(it.key().as_str()))
        .map(|it| it.display_key())
        .collect();
    pending.sort();
    Ok(pending)
}

/// How many of a source's installed items are out of date, by the CLI-75 test
/// `recall` and `upgrade` share: the source content hash moved, or the
/// effective name did (a rename).
fn outdated_count(
    paths: &Paths,
    registry: &Registry,
    manifest: &Manifest,
    source_name: &str,
) -> Result<Option<usize>> {
    let Some(source) = registry.find(source_name) else {
        return Ok(None);
    };
    let items = catalog::scan(paths, &commands::single(source))?;
    let by_identity: HashMap<(crate::kind::ItemKind, &str), &catalog::CatalogItem> = items
        .iter()
        .map(|it| ((it.kind, it.name.as_str()), it))
        .collect();
    let mut count = 0usize;
    for installed in manifest.items.values() {
        if installed.source != source_name {
            continue;
        }
        let Some(cat) = by_identity.get(&(installed.kind, installed.bare_name.as_str())) else {
            continue; // gone upstream: `upgrade` reports it, `curate` does not
        };
        // spec: CLI-75 -- a hash error counts as drift, erring toward flagging.
        let hash_lag = cat.content_hash().map_or(true, |h| h != installed.hash);
        let rename_lag = cat.effective_name() != installed.name;
        if hash_lag || rename_lag {
            count += 1;
        }
    }
    Ok(Some(count))
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: CUR-18
    // `Change::new` is the only constructor: pin that it sanitizes ALL three
    // curator-controlled string fields, not just `detail`. `curator` and
    // `source` were previously assigned straight from the caller's `String`
    // with no `strip_ansi` pass of their own.
    #[test]
    fn change_new_sanitizes_curator_source_and_detail() {
        let hostile = "evil\u{1b}[31mHIDDEN\u{1b}[0m";
        let change = Change::new(
            "register",
            hostile,
            hostile,
            hostile.to_string(),
            Action::Advisory,
        );
        assert_eq!(change.curator, strip_ansi(hostile));
        assert_eq!(change.source, strip_ansi(hostile));
        assert_eq!(change.detail, strip_ansi(hostile));
        assert!(!change.curator.contains('\u{1b}'));
        assert!(!change.source.contains('\u{1b}'));
        assert!(!change.detail.contains('\u{1b}'));
    }

    // spec: CUR-18
    // The identity validator that gates a repo's `host`/`owner`/`repo`
    // (`validate_identity_part` in source.rs) only rejects Rust's narrow
    // `char::is_control()` set (C0/C1 controls, which is what blocks a raw
    // ANSI escape), not the wider "blocked Unicode" set `strip_ansi` also
    // removes (a bidi override, a zero-width character). So a curator/source
    // identity built from such a directory name can still carry one of those
    // through to a `Change` unless the constructor strips it too.
    #[test]
    fn change_new_strips_invisible_unicode_curator_and_source_never_reach_validate_identity_part() {
        let bidi = "curator\u{202E}evil";
        let zero_width = "lib\u{200B}sneaky";
        let change = Change::new(
            "register",
            bidi.to_string(),
            zero_width.to_string(),
            "detail".to_string(),
            Action::Advisory,
        );
        assert!(!change.curator.contains('\u{202E}'));
        assert!(!change.source.contains('\u{200B}'));
        assert!(change.curator.contains("curator"));
        assert_eq!(change.source, "libsneaky");
    }

    // spec: CUR-9 CUR-7
    // The prompt must say when a `y` also uninstalls and drops sources. With
    // the bare wording, one answer covered an install and a prune-driven
    // unlist identically.
    #[test]
    fn confirm_prompt_names_destructive_unlists_only_when_there_are_some() {
        assert_eq!(
            confirm_prompt(3, 0),
            "apply these 3 change(s) now?",
            "with no prune-driven unlist the wording is unchanged"
        );
        let mixed = confirm_prompt(2, 1);
        assert!(
            mixed.contains("2 change(s)") && mixed.contains("1 `unlist`"),
            "a mixed plan must count both: {mixed}"
        );
        assert!(
            mixed.contains("uninstall") && mixed.contains("--prune"),
            "and say what applying them does: {mixed}"
        );
    }

    fn spec(s: &str) -> Source {
        parse_spec_quiet(s).expect("fixture spec must parse")
    }

    // spec: CUR-20
    // The permissive half of the CUR-20 upstream check: every URL form that
    // names ONE repo must compare equal, or `--adopt` would refuse ordinary,
    // correctly melded sources. A curator entry written `owner/repo` resolves
    // to https, and to `git@host:owner/repo` for a consumer with `ssh = true`
    // (`Source::prefer_ssh`), so the two forms meet constantly in practice.
    #[test]
    fn same_upstream_ignores_url_form_ssh_https_dot_git_and_trailing_slash() {
        let https = spec("https://github.com/acme/agents");
        assert!(same_upstream(
            &https,
            &spec("https://github.com/acme/agents")
        ));
        assert!(
            same_upstream(&spec("git@github.com:acme/agents.git"), &https),
            "the ssh form of a repo is the same upstream as its https form"
        );
        assert!(
            same_upstream(&spec("ssh://git@github.com/acme/agents"), &https),
            "an ssh:// URL with userinfo is the same upstream too"
        );
        assert!(
            same_upstream(&spec("https://github.com/acme/agents/"), &https),
            "a trailing slash does not change the upstream"
        );
        assert!(
            same_upstream(&spec("acme/agents"), &https),
            "the bare owner/repo shorthand resolves to the same upstream"
        );
        // The same shorthand after the consumer's `ssh = true` rewrite.
        let mut ssh_pref = spec("acme/agents");
        ssh_pref.prefer_ssh(true);
        assert_eq!(ssh_pref.url, "git@github.com:acme/agents");
        assert!(
            same_upstream(&ssh_pref, &https),
            "config `ssh = true` rewrites the URL, never the upstream"
        );
    }

    // spec: CUR-20
    // The strict half: a claim that resolves somewhere else is not the same
    // upstream, whatever identity it derives.
    #[test]
    fn same_upstream_rejects_a_different_repo_owner_host_or_item_path() {
        let registered = spec("https://github.com/acme/agents");
        assert!(!same_upstream(
            &spec("https://github.com/acme/other"),
            &registered
        ));
        assert!(!same_upstream(
            &spec("https://github.com/evil/agents"),
            &registered
        ));
        assert!(!same_upstream(
            &spec("https://evil.example/acme/agents"),
            &registered
        ));
        // An item-link instance is a different upstream from the whole repo
        // (LNK-4), and from a link to a different item in it.
        let link = spec("https://github.com/acme/agents/tree/main/skills/review");
        assert!(link.item_path.is_some(), "fixture must be an item link");
        assert!(!same_upstream(&link, &registered));
        assert!(!same_upstream(
            &spec("https://github.com/acme/agents/tree/main/skills/other"),
            &link
        ));
    }

    // spec: CUR-20
    // The case that makes the check load-bearing rather than theoretical: a
    // local source's identity is `local/<parent>/<dir>`, only the last two
    // path segments, so two unrelated directories can derive one identity. A
    // curator claiming `/decoy/proj/lib` must not be able to adopt the source
    // melded from `/real/proj/lib`.
    #[test]
    fn same_upstream_compares_the_whole_path_for_local_sources() {
        let registered = spec("/real/proj/lib");
        assert_eq!(registered.name, "local/proj/lib");
        let decoy = spec("/decoy/proj/lib");
        assert_eq!(
            decoy.name, registered.name,
            "the fixture is only meaningful if the two derive ONE identity"
        );
        assert!(
            !same_upstream(&decoy, &registered),
            "a different directory that derives the same identity is not the same upstream"
        );
        assert!(same_upstream(&spec("/real/proj/lib"), &registered));
        assert!(
            same_upstream(&spec("file:///real/proj/lib"), &registered),
            "the file:// form of a local path is the same upstream"
        );
        // Trailing slash / `.git` normalization, built directly: parse_spec
        // lexically normalizes a path, so these forms are constructed here
        // rather than parsed.
        let mut slashed = registered.clone();
        slashed.url = "/real/proj/lib/".to_string();
        assert!(same_upstream(&slashed, &registered));
        let mut dotgit = registered.clone();
        dotgit.url = "/real/proj/lib.git".to_string();
        assert!(same_upstream(&dotgit, &registered));
    }

    // spec: CUR-20
    // The mixed case the two halves above never meet: a remote claim against a
    // local registration, and the reverse. `host` alone separates the ordinary
    // form, but a URL whose HOST IS the literal `local` derives exactly the
    // `local/<owner>/<repo>` identity a filesystem path does -- so a curator
    // could claim `https://local/proj/lib` and, on a `base_identity`
    // comparison alone, take ownership of the source melded from
    // `/real/proj/lib`. The `is_local()` branch is what refuses it, and it
    // fires when EITHER side is local, not only when both are.
    #[test]
    fn same_upstream_never_matches_a_remote_claim_against_a_local_source() {
        let local = spec("/real/proj/lib");
        assert!(local.is_local());
        let remote = spec("https://github.com/proj/lib");
        assert!(
            !same_upstream(&remote, &local),
            "a remote claim is not the same upstream as a local registration"
        );
        assert!(
            !same_upstream(&local, &remote),
            "nor the reverse: a local claim on a remote registration"
        );

        // The adversarial spelling: same derived identity, different upstream.
        let mut host_local = local.clone();
        host_local.url = "https://local/proj/lib".to_string();
        assert_eq!(
            host_local.base_identity(),
            local.base_identity(),
            "the fixture is only meaningful if the two derive ONE identity"
        );
        assert!(
            !same_upstream(&host_local, &local),
            "a URL that merely derives the `local/...` identity is not the \
             directory the source is registered from"
        );
        assert!(!same_upstream(&local, &host_local));
    }

    fn pin_check(pin: Pin) -> Result<()> {
        curator_pin_allowed(&pin, std::path::Path::new("mind.toml"))
    }

    // spec: CUR-21
    // The permissive half: what a curator legitimately pins to. A plain
    // branch/tag name is by far the common form, and the fully qualified
    // `refs/heads` / `refs/tags` spellings name the same things.
    #[test]
    fn curator_pin_allows_plain_names_shas_and_refs_heads_or_tags() {
        assert!(pin_check(Pin::DefaultBranch).is_ok());
        assert!(pin_check(Pin::FollowBranch("main".into())).is_ok());
        assert!(pin_check(Pin::FollowBranch("release/2.0".into())).is_ok());
        assert!(pin_check(Pin::Tag("v1.2.3".into())).is_ok());
        assert!(
            pin_check(Pin::Ref("0123456789abcdef0123456789abcdef01234567".into())).is_ok(),
            "a commit sha names immutable content and is always allowed"
        );
        assert!(pin_check(Pin::FollowBranch("refs/heads/main".into())).is_ok());
        assert!(pin_check(Pin::Tag("refs/tags/v1.2.3".into())).is_ok());
        assert!(
            pin_check(Pin::Ref("refs/heads/main".into())).is_ok(),
            "the namespace is what is checked, not which directive declared it"
        );
    }

    // spec: CUR-21
    // The strict half, and the reason the rule exists: `refs/pull/<n>/head` is
    // writable by anyone who can open a pull request, on a repo the consumer
    // otherwise trusts, and `curate` re-applies a curator's pin on EVERY run.
    // `git.rs`'s `validate_ref_value` accepts all of these (they are
    // well-formed refs), which is exactly why the check lives here.
    #[test]
    fn curator_pin_rejects_pull_remotes_and_other_ref_namespaces() {
        for bad in [
            "refs/pull/9999/head",
            "refs/pull/9999/merge",
            "refs/remotes/origin/main",
            "refs/changes/12/34/1",
            "refs/notes/commits",
            "refs/stash",
            "refs/heads",      // the namespace itself names no branch
            "refs/tags/",      // ...nor does an empty tag name
            "refs/headsfoo/x", // a prefix match is not a namespace match
        ] {
            assert!(
                crate::git::validate_ref_value(bad).is_ok(),
                "the fixture must be a ref the SHARED validator accepts, or \
                 this narrower rule proves nothing: {bad}"
            );
            assert!(
                pin_check(Pin::FollowBranch(bad.to_string())).is_err(),
                "a curator must not be able to pin {bad}"
            );
            assert!(
                pin_check(Pin::Ref(bad.to_string())).is_err(),
                "nor via pin-ref: {bad}"
            );
            assert!(
                pin_check(Pin::Tag(bad.to_string())).is_err(),
                "nor via pin-tag: {bad}"
            );
        }
    }

    // spec: CUR-21
    // The refusal names the offending value, and sanitizes it: the ref is
    // curator-controlled text that reaches the text-mode `warning:` line
    // through `warn_skip`, which prints the error directly (CUR-18).
    #[test]
    fn curator_pin_refusal_names_the_ref_with_ansi_stripped() {
        let err = pin_check(Pin::FollowBranch(
            "refs/pull/9999/\u{1b}[31mhead\u{1b}[0m".into(),
        ))
        .expect_err("must be refused");
        let text = err.to_string();
        assert!(
            text.contains("refs/pull/9999/head"),
            "the refusal must name the ref: {text}"
        );
        assert!(
            !text.contains('\u{1b}'),
            "curator-controlled text must be sanitized: {text:?}"
        );
    }
}
