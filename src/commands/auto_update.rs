//! `mind auto-update` and the auto-update state shown by other verbs.

use serde::Serialize;

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::discovery::mindfile::MindToml;
use crate::error::{MindError, Result};
use crate::git;
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::policy::Policy;
use crate::sanitize::strip_ansi;
use crate::source::{Pin, Registry, parse_spec_quiet};

use super::homes::{clone_dir_checked, home_family, move_would_skip_build};
use super::pin::{BreakingMoveJson, recommended_for_breaking, sync_clone_to_pin};
use super::shared::{MutationResult, confirm, confirm_default_yes, policy_admits, print_json};
use super::upgrade::{SourceScope, UpgradeOpts, pending_update_hooks, upgrade_pass};

/// The auto-update level in `recall`'s source header (AUP-11):
/// ` auto-update compatible`. Empty when the level is `off`.
// spec: AUP-11
pub(super) fn auto_update_token(
    source: &crate::source::Source,
    cap: Option<crate::auto_update::Level>,
) -> String {
    match auto_update_level(source, cap) {
        crate::auto_update::Level::Off => String::new(),
        level => format!(" auto-update {level}"),
    }
}

/// A source's auto-update state in `--json` output (AUP-11).
#[derive(Serialize)]
pub(super) struct AutoUpdateStateJson {
    pub(super) declared: Option<crate::auto_update::Level>,
    pub(super) granted: crate::auto_update::Level,
    pub(super) effective: crate::auto_update::Level,
}

pub(super) fn auto_update_json(
    source: &crate::source::Source,
    cap: Option<crate::auto_update::Level>,
) -> AutoUpdateStateJson {
    AutoUpdateStateJson {
        declared: match &source.pin {
            Pin::Version(vp) => vp.auto_update,
            _ => None,
        },
        granted: source.auto_update.unwrap_or(crate::auto_update::Level::Off),
        effective: auto_update_level(source, cap),
    }
}

/// The managed policy, for showing auto-update levels (AUP-30). A policy that
/// fails to load is reported by the verbs that enforce it, not here.
pub(super) fn policy_for_display(paths: &Paths) -> Option<Policy> {
    paths.settings().policy().ok().flatten()
}

/// The managed policy's cap on `source`'s auto-update level (AUP-30): its
/// `[sources].auto-update`, and `compatible` for a source an `auto_meld`
/// entry pins, since `sync` puts that range back (POL-55) and a breaking move
/// would only be undone, and its items downgraded, at the next sync.
// spec: AUP-30
pub(super) fn auto_update_cap(
    policy: Option<&Policy>,
    source: &crate::source::Source,
) -> Option<crate::auto_update::Level> {
    use crate::auto_update::Level;
    let policy = policy?;
    let pinned_by_policy = policy
        .auto_meld()
        .iter()
        .any(|am| parse_spec_quiet(&am.repo).is_ok_and(|spec| spec.is_same_source(source)));
    match (policy.auto_update_cap(), pinned_by_policy) {
        (cap, false) => cap,
        (Some(cap), true) => Some(cap.min(Level::Compatible)),
        (None, true) => Some(Level::Compatible),
    }
}

/// What `meld --auto-update[=<level>]` asks for (AUP-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AutoUpdateGrant {
    /// Bare `--auto-update`: the level the source declares.
    Declared,
    Level(crate::auto_update::Level),
}

pub(super) fn parse_auto_update_grant(value: &str) -> Result<AutoUpdateGrant> {
    if value == "declared" {
        return Ok(AutoUpdateGrant::Declared);
    }
    crate::auto_update::Level::parse(value)
        .map(AutoUpdateGrant::Level)
        .ok_or_else(|| MindError::BadAutoUpdate {
            value: value.to_string(),
        })
}

/// The level `pin` declares, and whether a source pinned so can auto-update at
/// all: only a version range can (AUP-2).
// spec: AUP-2
fn declared_level(pin: &Pin) -> (Option<crate::auto_update::Level>, bool) {
    let Pin::Version(vp) = pin else {
        return (None, false);
    };
    let ranged = !matches!(
        vp.parsed_range(),
        None | Some(crate::version::Range::Exact(_))
    );
    (vp.auto_update, ranged)
}

/// Record the consumer's auto-update grant for `source_name` (AUP-8). A grant
/// on anything but a version range pin records nothing and says so (AUP-2),
/// except `off`, which always revokes.
// spec: AUP-2 AUP-6 AUP-8
pub(super) fn grant_auto_update(
    paths: &Paths,
    source_name: &str,
    grant: AutoUpdateGrant,
) -> Result<()> {
    use crate::auto_update::Level;
    let mut registry = Registry::load(paths)?;
    let Some(source) = registry.sources.iter_mut().find(|s| s.name == source_name) else {
        return Ok(());
    };
    let (declared, ranged) = declared_level(&source.pin);
    let level = match grant {
        AutoUpdateGrant::Declared => declared.unwrap_or(Level::Compatible),
        AutoUpdateGrant::Level(level) => level,
    };
    if level != Level::Off && !ranged {
        if !crate::render::ctx().json {
            println!(
                "note: auto-update applies only to a version range pin; {} has none, so nothing was granted",
                strip_ansi(source_name)
            );
        }
        return Ok(());
    }
    source.auto_update = Some(level);
    save_level(paths, &registry, source_name, level)
}

/// Ask for the auto-update level a source newly melded at a version range
/// declares, if it declares one.
// spec: AUP-9
pub(super) fn ask_auto_update(paths: &Paths, source_name: &str) -> Result<()> {
    use crate::auto_update::Level;
    let mut registry = Registry::load(paths)?;
    let Some(source) = registry.sources.iter_mut().find(|s| s.name == source_name) else {
        return Ok(());
    };
    let (Some(declared), true) = declared_level(&source.pin) else {
        return Ok(());
    };
    let shown = strip_ansi(source_name);
    let level = if declared == Level::Breaking
        && confirm(&format!(
            "{shown} asks to update automatically, including breaking releases"
        ))? {
        Level::Breaking
    } else if confirm_default_yes(&format!(
        "{shown} asks to update automatically (compatible releases)"
    ))? {
        Level::Compatible
    } else {
        return Ok(());
    };
    source.auto_update = Some(level);
    save_level(paths, &registry, source_name, level)
}

/// Save a registry with a new level for `source_name`, and say so.
fn save_level(
    paths: &Paths,
    registry: &Registry,
    source_name: &str,
    level: crate::auto_update::Level,
) -> Result<()> {
    registry.save(paths)?;
    if !crate::render::ctx().json {
        println!("auto-update: {} {level}", strip_ansi(source_name));
    }
    Ok(())
}

/// `source`'s auto-update level for a run (AUP-1, AUP-2, AUP-10): `off` for
/// anything but a version range pin.
// spec: AUP-2 AUP-10
pub(super) fn auto_update_level(
    source: &crate::source::Source,
    cap: Option<crate::auto_update::Level>,
) -> crate::auto_update::Level {
    use crate::auto_update::Level;
    let Pin::Version(vp) = &source.pin else {
        return Level::Off;
    };
    if matches!(
        vp.parsed_range(),
        None | Some(crate::version::Range::Exact(_))
    ) {
        return Level::Off;
    }
    crate::auto_update::effective(source.auto_update, cap)
}

/// Why moving `source` (already at its new commit in `dir`) would need hook
/// consent a run cannot give (AUP-17): a pending source-level hook, or an
/// installed item whose new content declares an install, update, or build
/// hook. `None` when the move runs no hook, or the managed policy settles each
/// one (POL-77, POL-78).
// spec: AUP-17
fn auto_update_hold_reason(
    paths: &Paths,
    source: &crate::source::Source,
    dir: &std::path::Path,
    manifest: &Manifest,
) -> Result<Option<String>> {
    let registry = Registry::load(paths)?;
    let gate = crate::hook::Gates::load(paths, &registry)?.source(source);
    let asks = |curated| gate.consent(false, curated) == crate::hook::Consent::Ask;
    let pending = pending_update_hooks(source, dir);
    if pending.hooks.iter().any(|h| asks(h.curated)) {
        return Ok(Some(format!("its {} hook needs consent", pending.event)));
    }
    let mut catalog: Vec<CatalogItem> = Vec::new();
    catalog::scan_source(paths, source, &mut catalog)?;
    for installed in manifest.items.values().filter(|i| i.source == source.name) {
        let Some(cat) = installed.in_catalog(&catalog) else {
            continue;
        };
        let has_hook = cat.build.is_some()
            || cat.hooks.iter().any(|h| {
                matches!(
                    h.event,
                    crate::discovery::mindfile::HookEvent::Install
                        | crate::discovery::mindfile::HookEvent::Update
                )
            });
        if has_hook && asks(false) && cat.content_hash()? != installed.hash {
            return Ok(Some(format!(
                "{} has a hook that needs consent",
                installed.display_key()
            )));
        }
    }
    // spec: HOME-16 -- a release whose `mind-home` moves the source would
    // rebuild its built items, and a run cannot consent to their build hooks.
    if !source.chosen_home
        && let Some(declared) = MindToml::load(dir)
            .ok()
            .flatten()
            .and_then(|m| m.source.mind_home)
        && let Ok(target) = paths.declared_home(&declared, "the `mind-home`")
    {
        use crate::paths::normalize_home;
        let to = normalize_home(target.as_deref().unwrap_or(&paths.mind_home));
        if to != normalize_home(&paths.home_of(&source.name)) {
            let family = home_family(paths, &registry, &source.name);
            if let Some(item) = move_would_skip_build(
                paths,
                &registry,
                &family,
                target.as_deref(),
                crate::hook::Accept::default(),
            )? {
                return Ok(Some(format!(
                    "moving it to {} would rebuild {item}, whose build hook needs consent",
                    to.display()
                )));
            }
        }
    }
    Ok(None)
}

/// At `breaking`, move `source` to its recommended range when that range
/// admits its breaking release (AUP-12). Returns the new commit and pin, or
/// `None` when nothing breaking is recommended or the recommended range
/// selects nothing (the source then stays at its compatible resolution).
// spec: AUP-12
fn auto_update_breaking_move(
    source: &crate::source::Source,
    dir: &std::path::Path,
) -> Result<Option<(String, Pin)>> {
    let Pin::Version(vp) = &source.pin else {
        return Ok(None);
    };
    let Some(recommended) = recommended_for_breaking(&source.pin) else {
        return Ok(None);
    };
    let Some(range) = crate::version::Range::parse(&recommended) else {
        return Ok(None);
    };
    let mut moved = source.clone();
    moved.pin = Pin::Version(crate::source::VersionPin {
        range: range.to_string(),
        resolved: None,
        tag: None,
        yanked: false,
        ..vp.clone()
    });
    let (commit, pin) = sync_clone_to_pin(&moved, dir)?;
    match &pin {
        Pin::Version(v) if v.resolved.is_some() => Ok(Some((commit, pin))),
        _ => Ok(None),
    }
}

/// Put `source`'s clone back on the commit the registry records (AUP-17), so a
/// held or failed move leaves the source and its items agreeing.
fn auto_update_restore_clone(source: &crate::source::Source, dir: &std::path::Path) -> Result<()> {
    match source.commit.as_deref() {
        Some(sha) => git::reset_to_commit(&source.url, dir, sha),
        None => git::sync_to_pin(&source.url, dir, &source.pin),
    }
}

/// A version pin's resolved version, for a run report line.
fn resolved_version(pin: &Pin) -> String {
    match pin {
        Pin::Version(v) => v.resolved.clone().unwrap_or_else(|| "?".into()),
        _ => "?".into(),
    }
}

/// `mind auto-update run`'s `--json` result (AUP-13, AUP-21).
#[derive(Serialize)]
struct AutoUpdateJson {
    // spec: CLI-153 CLI-168 -- the mutating-verb envelope.
    pub(super) schema: u8,
    pub(super) action: &'static str,
    pub(super) target: &'static str,
    pub(super) outcome: &'static str,
    pub(super) moved: Vec<String>,
    pub(super) pruned: Vec<String>,
    pub(super) held: Vec<String>,
    pub(super) failed: Vec<String>,
    pub(super) breaking: Vec<BreakingMoveJson>,
}

/// The display keys of the items in `before` that are gone from `after`: what
/// an upgrade pass pruned (LIFE-57). A renamed item is still there.
fn removed_identities(before: &Manifest, after: &Manifest) -> Vec<String> {
    let mut keys: Vec<String> = before
        .items
        .values()
        .filter(|b| !after.items.values().any(|a| b.is_same_item(a)))
        .map(|b| b.display_key())
        .collect();
    keys.sort();
    keys
}

/// `mind auto-update run` (AUP-15..21): sync and upgrade every source whose
/// effective level is not `off`, never prompting.
// spec: AUP-15 AUP-18 AUP-19
pub fn auto_update_run(
    paths: &Paths,
    if_stale: Option<&str>,
    background: bool,
    json: bool,
) -> Result<()> {
    use crate::auto_update::State;
    let every = if_stale
        .map(crate::auto_update::parse_duration)
        .transpose()?;
    let stale = |state: &State| every.is_none_or(|e| state.is_stale(e, crate::auto_update::now()));
    if background {
        // spec: AUP-20 -- the trigger must never hold a session up: check the
        // throttle here, then hand off to a detached child and return.
        if !stale(&State::load(paths)) {
            return Ok(());
        }
        return spawn_detached_run(if_stale);
    }
    if !stale(&State::load(paths)) {
        if !json {
            println!("auto-update: the last run is more recent than --if-stale; nothing to do");
        }
        return report_skipped(json);
    }
    // spec: AUP-18 -- never queue behind another mind.
    let mut lock = crate::lock::open(paths)?;
    let Some(_guard) = lock.try_write() else {
        if !json {
            println!("auto-update: another mind command is running; nothing to do");
        }
        return report_skipped(json);
    };
    crate::transaction::recover(paths)?;
    // spec: LIFE-62 -- the unattended run is one transaction like a verb.
    let tx = crate::transaction::begin(paths);
    let result = run_unattended(paths, json);
    tx.settle(&result)?;
    result
}

/// The `--json` result of a run that did nothing; text mode prints nothing here.
fn report_skipped(json: bool) -> Result<()> {
    if !json {
        return Ok(());
    }
    print_json(&AutoUpdateJson {
        schema: 1,
        action: "auto-update-run",
        target: "*",
        outcome: "skipped",
        moved: Vec::new(),
        pruned: Vec::new(),
        held: Vec::new(),
        failed: Vec::new(),
        breaking: Vec::new(),
    })
}

/// The body of a run, under the lock and its transaction: move the sources,
/// upgrade what moved, record the run, and report it.
fn run_unattended(paths: &Paths, json: bool) -> Result<()> {
    // spec: AUP-15 -- every consent gate takes its no-TTY path, and git never
    // asks for credentials.
    crate::hook::force_non_interactive();
    git::set_noninteractive(true);

    let policy = paths.settings().policy()?;
    let manifest = Manifest::load(paths)?;
    let mut registry = Registry::load(paths)?;
    let mut report = crate::auto_update::Report {
        time: crate::auto_update::now(),
        ..Default::default()
    };
    let mut breaking: Vec<BreakingMoveJson> = Vec::new();
    let mut moved_names: Vec<String> = Vec::new();
    let mut allowed = false;
    for source in &mut registry.sources {
        let level = auto_update_level(source, auto_update_cap(policy.as_ref(), source));
        if level == crate::auto_update::Level::Off {
            continue;
        }
        allowed = true;
        // POL-12: a source the locked allowlist no longer admits is not moved.
        if !policy_admits(policy.as_ref(), source) {
            continue;
        }
        let shown = strip_ansi(&source.name);
        match plan_source_move(paths, source, level, &manifest) {
            Ok(Step::Unchanged(pin)) => source.pin = *pin,
            Ok(Step::Moved(commit, pin, took_breaking)) => {
                let from = resolved_version(&source.pin);
                let to = resolved_version(&pin);
                report.moved.push(format!("{shown} {from} -> {to}"));
                if took_breaking {
                    // spec: AUP-13
                    breaking.push(BreakingMoveJson {
                        source: shown.clone(),
                        from: from.clone(),
                        to: to.clone(),
                        applied: true,
                        recommended: true,
                    });
                }
                source.pin = *pin;
                source.commit = Some(commit);
                moved_names.push(source.name.clone());
            }
            Ok(Step::Held(why)) => report.held.push(format!("{shown} {why}")),
            Err(e) => report
                .failed
                .push(format!("{shown}: {}", strip_ansi(&e.to_string()))),
        }
    }
    registry.save(paths)?;

    if !moved_names.is_empty() {
        upgrade_moved(paths, &moved_names, &mut report)?;
    }
    record_run(paths, &report);
    if !allowed && !json {
        println!(
            "auto-update: no source auto-updates; allow one with \
             `mind meld <source> --auto-update`"
        );
        return Ok(());
    }
    print_run(report, breaking, json)
}

/// What an unattended run does with one source's fetched commit.
enum Step {
    /// Nothing moved; carries the pin with refreshed release metadata.
    Unchanged(Box<Pin>),
    /// The new commit, its pin, and whether it took a breaking release.
    Moved(String, Box<Pin>, bool),
    /// Why the source stays where it is.
    Held(String),
}

/// Move one source's clone to what its pin (and level) resolves to, or put it
/// back when the move is held or fails.
fn plan_source_move(
    paths: &Paths,
    current: &crate::source::Source,
    level: crate::auto_update::Level,
    manifest: &Manifest,
) -> Result<Step> {
    let dir = clone_dir_checked(paths, current)?;
    let moving = || -> Result<Step> {
        let (mut commit, mut pin) = sync_clone_to_pin(current, &dir)?;
        let mut took_breaking = false;
        if level == crate::auto_update::Level::Breaking {
            let mut probe = current.clone();
            probe.pin = pin.clone();
            if let Some((c, p)) = auto_update_breaking_move(&probe, &dir)? {
                commit = c;
                pin = p;
                took_breaking = true;
            }
        }
        if current.commit.as_deref() == Some(commit.as_str()) {
            // Nothing moved; keep the refreshed release metadata.
            return Ok(Step::Unchanged(Box::new(pin)));
        }
        let mut next = current.clone();
        next.pin = pin.clone();
        next.commit = Some(commit.clone());
        if let Some(why) = auto_update_hold_reason(paths, &next, &dir, manifest)? {
            // spec: AUP-17 -- put the clone back where the source is
            // recorded, so the source and its items do not disagree.
            auto_update_restore_clone(current, &dir)?;
            return Ok(Step::Held(format!("{}: {why}", resolved_version(&pin))));
        }
        // spec: LOBE-2 -- a lobe the new commit names that is refused
        // fails the move (the hold scan above read it), so the clone
        // goes back and the run reports it.
        paths.source_lobe(&next.name)?;
        Ok(Step::Moved(commit, Box::new(pin), took_breaking))
    };
    let step = moving();
    if step.is_err() {
        // A failure after the clone moved (a breaking resolution, the
        // hold scan) must not leave it ahead of the registry.
        let _ = auto_update_restore_clone(current, &dir);
    }
    step
}

/// Run the upgrade pass over the sources that moved, recording what it pruned.
fn upgrade_moved(
    paths: &Paths,
    moved_names: &[String],
    report: &mut crate::auto_update::Report,
) -> Result<()> {
    // spec: LIFE-57 AUP-21 -- the pass may prune; record what it removed,
    // since a background run has no one watching.
    let before = Manifest::load(paths)?;
    // The ordinary pass, scoped to what moved, with --yes and no prompts.
    let pass = upgrade_pass(
        paths,
        UpgradeOpts {
            no_sync: true,
            sources: SourceScope::Names(moved_names, None),
            ..UpgradeOpts::new(true, crate::hook::Accept::default())
        },
    );
    if let Ok(after) = Manifest::load(paths) {
        report.pruned = removed_identities(&before, &after);
    }
    if let Err(e) = pass {
        report
            .failed
            .push(format!("upgrade: {}", strip_ansi(&e.to_string())));
    }
    Ok(())
}

/// Append the run to the log and update the throttle and unshown reports.
// spec: AUP-19 AUP-21
fn record_run(paths: &Paths, report: &crate::auto_update::Report) {
    crate::auto_update::append_log(paths, report);
    let mut state = crate::auto_update::State::load(paths);
    state.last_run = Some(crate::auto_update::now());
    if !report.is_empty() {
        state.unshown.push(report.clone());
    }
    // spec: HOME-1 -- the state lives in the default home, which a sandbox
    // that allows writes only to an extra home cannot write. It throttles and
    // reports; losing it must not fail a run whose updates already applied.
    if let Err(e) = state.save(paths) {
        eprintln!(
            "warning: auto-update state not saved: {}",
            strip_ansi(&e.to_string())
        );
    }
}

/// Print what a run did, as lines or one `--json` document.
fn print_run(
    report: crate::auto_update::Report,
    breaking: Vec<BreakingMoveJson>,
    json: bool,
) -> Result<()> {
    if json {
        return print_json(&AutoUpdateJson {
            schema: 1,
            action: "auto-update-run",
            target: "*",
            outcome: if report.failed.is_empty() {
                "ok"
            } else {
                "partial"
            },
            moved: report.moved,
            pruned: report.pruned,
            held: report.held,
            failed: report.failed,
            breaking,
        });
    }
    for line in &report.moved {
        println!("auto-update: moved {line}");
    }
    for line in &report.pruned {
        println!("auto-update: pruned {line}");
    }
    for line in &report.held {
        println!("auto-update: held {line}");
    }
    for line in &report.failed {
        eprintln!("auto-update: failed {line}");
    }
    if report.is_empty() {
        println!("auto-update: everything is up to date");
    }
    Ok(())
}

/// Start `mind auto-update run` in a new session with no terminal and return
/// (AUP-20). The child inherits nothing it could print to.
fn spawn_detached_run(if_stale: Option<&str>) -> Result<()> {
    use std::os::unix::process::CommandExt as _;
    let exe = std::env::current_exe().map_err(|e| MindError::io("current_exe", e))?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["auto-update", "run"]);
    if let Some(d) = if_stale {
        cmd.args(["--if-stale", d]);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    // SAFETY: `setsid` is async-signal-safe and touches no Rust state; it
    // only detaches the child from the parent's session and terminal.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    cmd.spawn().map_err(|e| MindError::io(&exe, e))?;
    Ok(())
}

/// `mind config auto-update on|off`'s `--json` result (AUP-20): the
/// `settings.json` files it changed and, for `on`, the lobes it skipped.
#[derive(Serialize)]
struct ConfigAutoUpdateJson {
    #[serde(flatten)]
    result: MutationResult,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    skipped_lobes: Vec<String>,
}

/// `mind config auto-update on|off` (AUP-20): add or remove the
/// `SessionStart` trigger in each Claude lobe's `settings.json`.
// spec: AUP-20 AUP-30
pub fn config_auto_update(paths: &Paths, on: bool, every: &str) -> Result<()> {
    let out = crate::render::ctx();
    if on {
        crate::auto_update::parse_duration(every)?;
        if paths.settings().policy()?.and_then(|p| p.auto_update_cap())
            == Some(crate::auto_update::Level::Off)
        {
            return Err(MindError::AutoUpdateForbidden);
        }
    }
    let mut changed: Vec<String> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for lobe in paths.agent_homes()? {
        let shown = strip_ansi(&lobe.path.display().to_string());
        // A Claude home admits every kind; a harness preset lobe is skill-only.
        if lobe.kinds.is_some() {
            if on {
                skipped.push(shown);
            }
            continue;
        }
        let file = lobe.path.join("settings.json");
        let did = if on {
            crate::auto_update::install_trigger(&file, every)?
        } else {
            crate::auto_update::remove_trigger(&file)?
        };
        if did {
            changed.push(strip_ansi(&file.display().to_string()));
        }
    }
    if out.json {
        let mut result = MutationResult::new(
            "config-auto-update",
            if on { "on" } else { "off" },
            if changed.is_empty() { "no-op" } else { "ok" },
        );
        result.count = Some(changed.len());
        return print_json(&ConfigAutoUpdateJson {
            result,
            files: changed,
            skipped_lobes: skipped,
        });
    }
    for file in &changed {
        if on {
            println!("{} added the auto-update trigger to {file}", out.ok());
        } else {
            println!("{} removed the auto-update trigger from {file}", out.ok());
        }
    }
    if changed.is_empty() {
        println!(
            "auto-update trigger already {}",
            if on { "installed" } else { "absent" }
        );
    }
    for lobe in &skipped {
        println!(
            "note: {lobe} is not a Claude lobe, so it gets no trigger; schedule `mind auto-update run --if-stale {every}` from cron instead"
        );
    }
    Ok(())
}
