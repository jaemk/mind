//! Item links: a deep tree/blob URL installed as a single-item source (spec/item-link.md).

use crate::discovery::catalog;
use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::install;
use crate::kind::ItemKind;
use crate::paths::Paths;
use crate::sanitize::strip_ansi;
use crate::source::{Pin, Registry, Source, parse_spec, parse_spec_quiet};

use super::homes::move_to_home;
use super::learn::{InstallFlow, learn, learn_unmelded_preview, set_lobe};
use super::meld::{check_policy, is_melded, meld};
use super::pin::{PinRequest, pin_description, resolve_link_ref, same_link_ref};

/// Every catalog item belonging to `source`, used to validate and expand an
/// item's reference tokens at install (the `{{ns:}}` names plus the `{{self}}` /
/// `{{tools:}}` / `{{path:}}` path tokens, which need each sibling's kind/bin).
pub(super) fn siblings_of(items: &[CatalogItem], source: &str) -> Vec<CatalogItem> {
    items
        .iter()
        .filter(|it| it.source == source)
        .cloned()
        .collect()
}

/// The `--add-root` value that would make a plain meld reach the skill at
/// `item_path` (LNK-18, DSC-84).
///
/// An added root is convention-scanned two ways (`catalog::scan_add_roots`):
/// flat, where a skill is a bare child directory of the root, and containered,
/// where it is `<root>/skills/<name>`. Both are ONE level deep, so the root has
/// to be the skill's own parent, or its grandparent when the parent is the
/// `skills/` container. Always emitting `.` reaches only a skill sitting at
/// `<repo-root>/skills/<name>` (or flat at the repo root); for anything deeper,
/// such as `vendor/pkg/skills/foo`, the meld half of the remedy would fail with
/// `LearnPatternNoMatch` AFTER the unmeld half already succeeded, which is the
/// destroy-then-fail sequence the two-branch remedy exists to prevent.
///
/// The repo root itself is spelled `.`, which is what `validate_scan_root`
/// accepts for "scan the whole clone".
fn link_add_root(item_path: &str, kind: ItemKind) -> String {
    let item = std::path::Path::new(item_path);
    let root = match item.parent() {
        // `<...>/<kind>s/<name>` -> the parent of the container.
        Some(parent) if parent.file_name().is_some_and(|n| n == kind.dir()) => parent.parent(),
        // A flat skill dir -> its own parent.
        other => other,
    };
    let rendered = root
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    if rendered.is_empty() {
        ".".to_string()
    } else {
        rendered
    }
}

/// Validate the consumer's `--kind` flag against the spec it was passed with
/// (CLI-239). The value itself is already a real item kind: clap's
/// `LinkKindArg` (agent/rule/command only) rejects anything else, with real
/// shell completions, before this ever runs.
///
/// The one usage error left to catch here, before any clone: a flag passed
/// with a spec that is not an item link (nothing else about a meld is
/// kind-scoped). Whether the kind FITS the link's shape needs the clone, so
/// it is decided later, by the catalog scan (LNK-21).
pub fn parse_link_kind(
    kind: Option<crate::cli::LinkKindArg>,
    spec: &str,
) -> Result<Option<ItemKind>> {
    let Some(kind) = kind else {
        return Ok(None);
    };
    let parsed = kind.to_kind();
    // spec: CLI-216 -- an identity-only parse to classify the spec, not a
    // decision to clone: quiet. A spec that does not parse at all is left to
    // the meld/learn path, which reports its own error.
    if parse_spec_quiet(spec).is_ok_and(|s| s.item_path.is_none()) {
        return Err(MindError::BadKindFlag {
            value: parsed.as_str().to_string(),
            reason: format!(
                "'{}' is not an item link, and --kind applies to one only \
                 (an item link is '<repo-url>/blob/<ref>/<file>.md' or \
                 '<repo-url>/tree/<ref>/<skill-dir>')",
                strip_ansi(spec)
            ),
        });
    }
    Ok(Some(parsed))
}

/// Whether a whole-repo meld could discover the linked item at all (LNK-18).
///
/// A skill link always can: a skill is found flat (a bare child directory of a
/// scan root) as well as under a `skills/` container, so the derived
/// `--add-root` reaches it wherever it sits. A FILE link can only when its
/// parent directory is its kind's container (`agents/`, `rules/`, `commands/`):
/// convention discovery has no flat pass for file kinds, so a file anywhere
/// else is reachable only through the link.
fn link_is_conventionally_placed(source: &crate::source::Source, kind: ItemKind) -> bool {
    let Some(item_path) = source.item_path.as_deref() else {
        return true;
    };
    if !catalog::is_file_link(item_path) {
        return true;
    }
    std::path::Path::new(item_path)
        .parent()
        .and_then(|p| p.file_name())
        .is_some_and(|n| n == kind.dir())
}

/// The remedy an item link's unsatisfiable reference points at (LNK-18): drop
/// the link instance, then meld the whole repo and install just this item,
/// which brings the item's dependency closure with it (DEP-30).
///
/// The `unmeld` step is required. The link instance is registered before the
/// install runs, so it is registered on both paths when this is printed -- the
/// warning path goes on to install the item, the error path installs nothing
/// -- and a bare `meld ... --learn` would therefore leave a second source for
/// the same repo, and collide with the name the link already installed on the
/// warning path (NS-43/CLI-33). Removing the instance first is what makes the
/// printed command work when pasted.
///
/// `add_root` emits the `--add-root <dir>` form (DSC-84, [`link_add_root`]),
/// for the repo whose declared inventory does not offer the linked item at all
/// -- the case item links exist for. Without it the meld half of the command
/// would fail with `LearnPatternNoMatch` AFTER the unmeld half already
/// succeeded, leaving the user with the item uninstalled, the link gone, and a
/// stray whole-repo source. The caller decides by scanning the clone
/// ([`plain_meld_reaches_link`]), never by name.
///
/// spec: DSC-95 -- the identity, the clone URL, and the item name are all
/// source-controlled, so each is sanitized and shell-quoted BEFORE being
/// composed into the command line handed to the user.
/// spec: CLI-236 -- `--learn` matches its pattern as a glob when it carries
/// glob metacharacters, and an item name may contain them (`is_safe_item_name`
/// rejects path separators and the DSC-96 blocked classes, not `*`/`?`/`[`).
/// A skill named `pdf[x]` would otherwise make this command install some OTHER
/// item, so the name is glob-escaped and the emitted pattern matches literally.
/// The pattern is also kind-qualified (`<kind>:`), so a bare name cannot also
/// match a same-named item of another kind in the repo.
fn link_meld_remedy(
    identity: &str,
    url: &str,
    item_name: &str,
    kind: ItemKind,
    add_root: Option<&str>,
) -> String {
    // spec: CLI-28 -- `unmeld`'s selector is glob-aware too, and a link
    // identity embeds the skill's repo path (LNK-4), so a skill directory
    // named `pdf[x]` yields the identity `host/o/r#skills/pdf[x]`, which
    // `source_matches_glob` compiles as a PATTERN and matches against nothing:
    // the unmeld half would fail with `no melded source matches ...` and the
    // whole remedy would stop at its first command. Escaping is a no-op for an
    // identity with no metacharacters, so the ordinary form is unchanged.
    let identity = crate::sanitize::shell_quote(&glob::Pattern::escape(&strip_ansi(identity)));
    let url = crate::sanitize::shell_quote(&strip_ansi(url));
    let pattern = crate::sanitize::shell_quote(&format!(
        "{}:{}",
        kind.as_str(),
        glob::Pattern::escape(&strip_ansi(item_name))
    ));
    // spec: CLI-225 -- the root is derived from the source-controlled link path,
    // so it is sanitized and shell-quoted like every other value in this command.
    let add_root = add_root
        .map(|r| {
            format!(
                " --add-root {}",
                crate::sanitize::shell_quote(&strip_ansi(r))
            )
        })
        .unwrap_or_default();
    // `--yes` on both halves: without it a non-TTY run (a script, CI, anything
    // piping output) unmelds and then installs NOTHING while exiting 0, so the
    // printed command would silently do half its job. It skips the install
    // confirmations only; a source install hook keeps its own consent prompt
    // (HOOK-20), which `--yes` does not bypass.
    format!("mind unmeld {identity} --yes && mind meld {url}{add_root} --learn {pattern} --yes")
}

/// Whether an ordinary `meld` of the linked repo would discover the linked
/// skill by itself, deciding which [`link_meld_remedy`] form to print (LNK-18).
///
/// Decided by PATH, not by name: the clone already on disk is scanned as if it
/// were an ordinary whole-repo source (the same `Source`, with `item_path`
/// cleared), and the answer is yes only when that scan yields a `Skill` at the
/// very directory the link points at. Matching on the bare name instead would
/// call a repo reachable when its inventory declares a DIFFERENT `review`
/// (say `vendor/review`) than the one the link installed, and the remedy would
/// then quietly install the wrong skill.
///
/// A hint, not a gate: any error from the scan (an unreadable clone, a
/// malformed `mind.toml`, a version gate) answers "not reachable", so the
/// caller falls back to the `--add-root .` form, which also works on a repo
/// that would have been discovered anyway (DSC-85 drops the duplicate). It is
/// called only when a remedy is about to be printed, so an ordinary link
/// install never pays for a whole-clone scan.
fn plain_meld_reaches_link(paths: &Paths, source: &crate::source::Source, kind: ItemKind) -> bool {
    let Some(item_path) = source.item_path.as_deref() else {
        return true;
    };
    let clone_dir = source.clone_dir(paths);
    let whole = crate::source::Source {
        item_path: None,
        item_kind: None,
        curated_by: None,
        ..source.clone()
    };
    let mut items: Vec<CatalogItem> = Vec::new();
    if catalog::scan_source_at(&clone_dir, &whole, &mut items).is_err() {
        return false;
    }
    let canon = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let target = canon(&clone_dir.join(item_path));
    items
        .iter()
        .any(|it| it.kind == kind && canon(&it.path) == target)
}

/// Whether a `requires` entry (DEP-4) can resolve inside a single-item
/// link instance, whose only sibling is the linked skill itself (LNK-7).
///
/// A malformed or source-qualified entry returns `true` so it stays with the
/// item and install raises its specific DEP-7 cause; only an entry that is
/// well-formed and intra-source but names something other than the linked
/// skill is unsatisfiable by construction.
fn requires_resolves_alone(entry: &str, item: &CatalogItem) -> bool {
    let Ok(r) = crate::resolve::parse_item_ref(entry) else {
        return true; // InvalidRef: install reports the specific cause
    };
    if r.source.is_some() {
        return true; // CrossSource: same
    }
    r.name == item.name && r.kind.is_none_or(|k| k == item.kind)
}

/// Whether a token naming a sibling could resolve in a catalog whose only item
/// is `item` itself (LNK-7).
///
/// Mirrors the two expanders' own resolution rules: `{{ns:name}}` matches a
/// sibling of any kind by bare name (NS-11), `{{tools:name}}` matches only a
/// `Tool` (TOOL-15), and `{{path:[kind:]name}}` matches by bare name with an
/// optional kind narrowing (TOOL-18). With one item in the catalog, all three
/// reduce to "names this item, under a kind this item has".
fn sibling_token_resolves_alone(r: &crate::namespace::SiblingRef, item: &CatalogItem) -> bool {
    r.name == item.name && r.kind.is_none_or(|k| k == item.kind)
}

/// The files an item's tokens are expanded in, mirroring
/// `install::expand_references` by asking the same gate it does
/// (`namespace::item_expands_tokens`): every markdown file (NS-53), a
/// workflow's own `.js` (WF-25), and any other file the item lists in its
/// `expand:` frontmatter (NS-57). Scanning a narrower set than install expands
/// would let a reference slip past the LNK-18 check and fail later with the
/// blunt error LNK-18 exists to replace.
///
/// spec: LIFE-52 -- the tree walk is `install::collect_files`, the same capped
/// walker the install path itself uses, so this pre-install scan hits the same
/// depth cap and reports the same structured error instead of recursing
/// unbounded on a crafted source.
fn expandable_files(item: &CatalogItem) -> Result<Vec<std::path::PathBuf>> {
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    if item.path.is_dir() {
        install::collect_files(&item.path, &mut files)?;
        files.sort();
    } else {
        files.push(item.path.clone());
    }
    Ok(files
        .into_iter()
        // A single-file item (agent/rule/command/workflow) has no bundled
        // files, so only its own path applies and its markdown-ness is read
        // from that path -- which the shared gate does, given the item's root.
        // spec: NS-53 NS-57 WF-25
        .filter(|file| crate::namespace::item_expands_tokens(item, &item.path, file))
        .collect())
}

/// spec: LNK-18 -- reconcile a single-item item-link instance's intra-source
/// references before it is installed.
///
/// A link instance's catalog is exactly the linked skill (LNK-7), so a
/// reference to any other name can never resolve however the repo is laid out.
/// The two reference FORMS are treated differently, following DEP-4's own
/// distinction between them:
///
/// - A token (`{{ns:}}`, `{{tools:}}`, `{{path:}}`) is rewritten into the item's
///   text at install (NS-10/TOOL-15/TOOL-18), so it cannot be left dangling: it
///   stays a hard error, with the remedy attached (`LinkRefUnsatisfiable`)
///   instead of the blunt DEP-6/TOOL-17 `BadReference`.
/// - A `requires:` entry is pure metadata (DEP-4). It is dropped from the item,
///   recorded on the installed record, and warned about, so the skill still
///   installs rather than being unreachable by link at all.
///
/// Returns the item unchanged (borrowed) plus an empty drop list for any source
/// that is not a link instance, so the ordinary install path is untouched. The
/// drop list rides back to the caller (rather than onto the catalog item) so it
/// can be recorded on the INSTALLED record, which is what survives the command
/// (LNK-19).
pub(super) fn link_reconciled<'a>(
    paths: &Paths,
    registry: &Registry,
    item: &'a CatalogItem,
) -> Result<(std::borrow::Cow<'a, CatalogItem>, Vec<String>)> {
    let Some(source) = registry.find(&item.source) else {
        return Ok((std::borrow::Cow::Borrowed(item), Vec::new()));
    };
    if source.item_path.is_none() {
        return Ok((std::borrow::Cow::Borrowed(item), Vec::new()));
    }
    // Computed lazily: the reachability probe scans the whole clone, and most
    // link installs never print a remedy at all.
    let remedy = || {
        // spec: LNK-18 -- a file link outside its kind's container directory is
        // reachable only as a link (convention discovery finds a file item only
        // at `<root>/<kind>s/<name>.md`, and there is no flat pass for file
        // kinds), so no command is printed: one would unmeld and then fail.
        if !link_is_conventionally_placed(source, item.kind) {
            return format!(
                "this item cannot be installed any other way than as a link: the linked file \
                 sits outside a conventional {}/ directory, so no whole-repo meld discovers it. \
                 Drop the reference; or, if you can push upstream, move the file under {}/ and \
                 re-link it; or fork the repo, move the file there, and link the fork instead",
                item.kind.dir(),
                item.kind.dir()
            );
        }
        // The added root is derived from the link's own path, not fixed at `.`:
        // an added root is scanned only one level deep, so an item nested under
        // `vendor/pkg/skills/` needs that directory named (LNK-18).
        let add_root = (!plain_meld_reaches_link(paths, source, item.kind))
            .then(|| {
                source
                    .item_path
                    .as_deref()
                    .map(|p| link_add_root(p, item.kind))
            })
            .flatten();
        let command = link_meld_remedy(
            &source.name,
            &source.url,
            &item.name,
            item.kind,
            add_root.as_deref(),
        );
        format!("meld the whole repo and install just this item: `{command}`")
    };

    // A token naming anything but the linked skill is a hard stop. Scan exactly
    // the files install expands (markdown plus `expand:`-listed, NS-53/NS-57).
    for file in expandable_files(item)? {
        let Ok(text) = crate::limits::read_text_capped(&file) else {
            continue;
        };
        for r in crate::namespace::sibling_reference_tokens(&text) {
            if sibling_token_resolves_alone(&r, item) {
                continue;
            }
            // spec: DSC-95 -- the token text is source-controlled and is the
            // whole `referent` field, so sanitize it here, at the boundary,
            // before it reaches the error's verbatim interpolation.
            return Err(MindError::LinkRefUnsatisfiable {
                item: item.display_key(),
                referent: strip_ansi(&r.token),
                in_source: strip_ansi(&item.source),
                remedy: remedy(),
            });
        }
    }

    // An unsatisfiable `requires` entry is metadata: record, warn, drop, install.
    let (keep, dropped): (Vec<String>, Vec<String>) = item
        .requires
        .iter()
        .cloned()
        .partition(|e| requires_resolves_alone(e, item));
    if dropped.is_empty() {
        return Ok((std::borrow::Cow::Borrowed(item), Vec::new()));
    }
    // spec: DSC-95 -- sanitize each raw entry BEFORE the join, so one entry's
    // dangling escape cannot swallow the entries after it.
    let dropped: Vec<String> = dropped.iter().map(|e| strip_ansi(e)).collect();
    let listed = dropped.join(", ");
    // spec: LNK-19 -- the warning is transient; the durable record on the
    // installed item is what `recall`/`introspect`/`--json` surface later.
    let remedy = remedy();
    crate::render::warn(format!(
        "{} declares requires {listed}, which was dropped: source {} is a single-item \
         link with no siblings, so the requirement cannot resolve. To install this item \
         together with what it requires, {remedy}",
        item.display_key(),
        strip_ansi(&item.source)
    ));
    let mut reconciled = item.clone();
    reconciled.requires = keep;
    Ok((std::borrow::Cow::Owned(reconciled), dropped))
}

/// Refuse cleanly on a platform that cannot support mind's symlink-based install
/// model (LIFE-50). On a non-unix platform the copy fallback used in place of a
/// symlink is not recognized as mind's own on a later reinstall/upgrade, which
/// surfaces as a `LinkOccupied` error; rather than that best-effort breakage, 1.0
/// refuses up front at the single item-install chokepoint. A no-op on unix.
#[cfg(unix)]
pub(super) fn require_link_platform(_paths: &Paths) -> Result<()> {
    Ok(())
}

/// See the `#[cfg(unix)]` sibling. This branch is not compiled on unix and so
/// cannot be exercised by the CI test suite; its spec ID (LIFE-50) is cited by
/// the unix-branch unit test, which pins the supported-platform half of the
/// contract.
#[cfg(not(unix))]
pub(super) fn require_link_platform(paths: &Paths) -> Result<()> {
    Err(MindError::io(
        &paths.mind_home,
        std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "mind requires a Unix-like platform: it links installed items with symlinks, \
             and the non-unix copy fallback is not recognized as mind's own on a later \
             reinstall or upgrade; this platform is not supported",
        ),
    ))
}

/// Say that a link already melded as `name` stays on its recorded pin when
/// `url` carries another ref, with the command that moves it.
// spec: LNK-24
pub(super) fn note_ignored_link_ref(paths: &Paths, name: &str, url: &str) -> Result<()> {
    let spec = parse_spec_quiet(url)?;
    let registry = Registry::load(paths)?;
    let Some(source) = registry.find(name) else {
        return Ok(());
    };
    if spec.item_path.is_none() || same_link_ref(&source.pin, &spec.pin) {
        return Ok(());
    }
    let (named, form, tag_form) = match &spec.pin {
        Pin::FollowBranch(r) => (r, "branch=", " (`tag=` in place of `branch=` for a tag)"),
        Pin::Ref(sha) => (sha, "", ""),
        _ => return Ok(()),
    };
    let quote = |s: &str| crate::sanitize::shell_quote(&strip_ansi(s));
    println!(
        "note: the ref '{}' in the URL is ignored; {} is already melded at {}. To move it, run \
         `mind meld {} --pin {form}{}`{tag_form}",
        strip_ansi(named),
        strip_ansi(name),
        strip_ansi(&pin_description(&source.pin)),
        quote(name),
        quote(named),
    );
    Ok(())
}

/// The flags of `learn <url>` that shape the link instance it registers.
pub struct LinkOpts<'a> {
    /// `--pin`: freeze the link's ref while registering (CLI-200).
    pub pin: bool,
    /// `--kind` for a file link (CLI-239).
    pub item_kind: Option<ItemKind>,
    pub home: Option<&'a str>,
    pub lobe: Option<&'a str>,
}

/// `mind learn <url>` (LNK-6): the one-shot form for an item link. Registers
/// the link instance when it is not yet melded, exactly as `meld <url>` would
/// (clone, hook consent, prompts), then installs its skill through the
/// standard learn path (the source-qualified `<instance>#*` selector).
pub fn learn_link(
    paths: &Paths,
    url: &str,
    opts: LinkOpts<'_>,
    dry_run: bool,
    flow: InstallFlow,
) -> Result<()> {
    let LinkOpts {
        pin,
        item_kind,
        home,
        lobe,
    } = opts;
    let spec = parse_spec(url)?;
    if spec.item_path.is_none() {
        // A plain repo URL names a source, not an item.
        return Err(MindError::InvalidItemRef {
            name: url.to_string(),
        });
    }
    // spec: HOME-12 -- `--home` places the link instance as `meld --home`
    // does: an allowed home, checked before the clone, and moving an
    // instance already melded in another home (HOME-8).
    let home = home.map(|h| paths.allowed_home(h, "--home")).transpose()?;
    let _home_scope = home.clone().map(|h| {
        crate::paths::MeldHomeScope::set(crate::paths::MeldHome {
            home: h,
            explicit: true,
        })
    });
    // spec: LOBE-2 LOBE-7 -- a `--lobe` that is not allowed is refused before
    // the clone; recorded now so the meld below already honors it.
    // A relative one is taken against the `--home` given with it.
    let mut _lobe_scope = None;
    if let Some(l) = lobe.map(str::trim).filter(|l| !l.is_empty()) {
        let lobe_home = match &home {
            Some(h) => h.clone().unwrap_or_else(|| paths.mind_home.clone()),
            None => paths.home_of(&spec.name),
        };
        paths.resolve_lobe_in(&lobe_home, l, "--lobe")?;
        if !dry_run {
            _lobe_scope = Some(crate::paths::PendingLobeScope::set(&spec.name, l));
        }
    }
    let melded = is_melded(paths, url, None)?;
    if !melded && dry_run {
        return preview_link(paths, spec, item_kind);
    }
    if melded
        && !dry_run
        && let Some(requested) = &home
    {
        move_to_home(
            paths,
            &spec.name,
            requested.as_deref(),
            flow.yes,
            flow.accept,
        )?;
    }
    if !melded {
        // spec: CLI-200, LNK-3 -- `--pin` freezes the link's branch ref to its
        // current commit; without it the instance tracks the URL's ref.
        let pin_req = if pin {
            PinRequest::Freeze(None)
        } else {
            PinRequest::None
        };
        // spec: LNK-6 -- same registration as `meld <url> --register-only`;
        // the direct install below replaces the CLI-23 offer.
        meld(
            paths,
            url,
            crate::commands::MeldOptions {
                pin: pin_req,
                accept: flow.accept,
                item_kind, // spec: CLI-239
                ..Default::default()
            },
        )?;
    } else {
        // spec: CLI-203 CLI-239 -- the link instance is already melded, so
        // neither `--pin` nor `--kind` has anything left to apply: both only
        // take effect at meld/registration time. Say so rather than silently
        // dropping the flag (suppressed under --json, consistent with the
        // neighboring meld notes).
        let out = crate::render::ctx();
        if !out.json {
            if pin {
                println!(
                    "note: --pin ignored; {} is already melded (pin applies only at meld time)",
                    spec.name
                );
            }
            if item_kind.is_some() {
                println!(
                    "note: --kind ignored; {} is already melded (kind applies only at meld time)",
                    spec.name
                );
            }
            note_ignored_link_ref(paths, &spec.name, url)?;
        }
    }
    // spec: LOBE-7 -- `--lobe` names the instance's lobe, as `meld --lobe`.
    if let Some(lobe) = lobe
        && !dry_run
    {
        set_lobe(paths, &spec.name, lobe, flow.yes, flow.accept)?;
    }
    learn(paths, &format!("{}#*", spec.name), dry_run, flow)
}

/// `mind learn <url> --dry-run` for a link that is not melded: list what would
/// be installed.
// spec: LNK-25
fn preview_link(paths: &Paths, mut link: Source, item_kind: Option<ItemKind>) -> Result<()> {
    link.item_kind = item_kind;
    let offer = unmelded_items(paths, &mut link, None)?;
    if !crate::render::ctx().json {
        println!(
            "would meld {} from {}",
            strip_ansi(&link.name),
            strip_ansi(&link.url)
        );
    }
    learn_unmelded_preview(paths, &format!("{}#*", link.name), &offer.items)
}

/// See [`unmelded_items`].
pub(crate) struct UnmeldedItems {
    pub items: Vec<CatalogItem>,
    /// The throwaway clone the items' paths point into, removed on drop.
    _tree: Option<crate::paths::ScratchTree>,
}

/// What a source that is not melded offers, read at `pin` (`None` takes the
/// point the spec names) from a throwaway clone, or from the working tree of a
/// local source a meld would link. The checks a meld makes before it clones
/// apply. Nothing is registered and no hook runs.
// spec: LNK-25 TUI-31
pub(crate) fn unmelded_items(
    paths: &Paths,
    source: &mut Source,
    pin: Option<Pin>,
) -> Result<UnmeldedItems> {
    let settings = paths.settings();
    source.prefer_ssh(settings.config()?.ssh);
    if let Some(policy) = settings.policy()? {
        check_policy(paths, &policy, source)?;
    }
    let mut items: Vec<CatalogItem> = Vec::new();
    if source.is_local() {
        let dir = std::path::Path::new(&source.url);
        if !dir.is_dir() {
            return Err(MindError::NotADirectory {
                path: source.url.clone(),
            });
        }
        // spec: CLI-27
        if pin.is_none() && source.item_path.is_none() {
            catalog::scan_source_at(dir, source, &mut items)?;
            return Ok(UnmeldedItems { items, _tree: None });
        }
    }
    let pin = match pin {
        Some(pin) => pin,
        None => resolve_link_ref(&source.url, source.pin.clone())?,
    };
    let tree = paths.scratch_tree("preview")?;
    crate::git::clone_shallow_at(&source.url, &tree, &pin)?;
    catalog::scan_source_at(&tree, source, &mut items)?;
    Ok(UnmeldedItems {
        items,
        _tree: Some(tree),
    })
}

/// Whether `repo` is an item link (spec/item-link.md): a deep tree/blob URL
/// that registers a single-item source, which has no profiles (PROF-8).
pub fn is_item_link_spec(repo: &str) -> bool {
    parse_spec_quiet(repo).is_ok_and(|s| s.item_path.is_some())
}

#[cfg(test)]
mod tests;
