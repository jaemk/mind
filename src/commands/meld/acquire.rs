//! Phase one of a direct meld: parse the spec, settle its home and pin, and
//! put the source's tree on disk.

use super::*;
use crate::commands::shared::refuse_not_allowed;
use crate::source::Source;
use std::path::{Path, PathBuf};

/// The caller-supplied inputs of [`acquire`], taken from a [`MeldRequest`].
pub(super) struct Acquire<'a> {
    pub(super) repo: &'a str,
    pub(super) alias: Option<String>,
    pub(super) item_kind: Option<ItemKind>,
    pub(super) curated_by: Option<String>,
    pub(super) full_history: bool,
    pub(super) top_level: bool,
    pub(super) curated: Option<CuratedConfig>,
    pub(super) consumer_pin: PinRequest,
}

/// A source whose tree is on disk at its resolved pin, ready to be scanned.
pub(super) struct Acquired {
    pub(super) source: Source,
    pub(super) dir: std::path::PathBuf,
    pub(super) mindfile: Option<MindToml>,
    pub(super) toml_path: std::path::PathBuf,
    pub(super) curated: CuratedConfig,
    pub(super) apply_curated: bool,
    pub(super) curated_hooks: Vec<crate::discovery::mindfile::ResolvedHook>,
    /// Keeps the source's home the default for the sources it curates (HOME-6)
    /// until the whole meld of this source is done.
    pub(super) home_scope: crate::paths::MeldHomeScope,
}

/// Parse, check, clone, and pin one source. `Ok(None)` means there is nothing
/// to do: the source was already visited in this walk or is already melded.
pub(super) fn acquire(st: &mut MeldState<'_>, args: Acquire<'_>) -> Result<Option<Acquired>> {
    let paths = st.paths;
    let policy = st.policy;
    let Acquire {
        repo,
        alias,
        item_kind,
        curated_by,
        full_history,
        top_level,
        curated,
        consumer_pin,
    } = args;
    let out = crate::render::ctx();
    let mut source = parse_source(repo, item_kind)?;
    // spec: DSC-121 -- the consumer's `--full-history`, honored at the clone
    // below and by every later sync.
    source.full_history = full_history;
    // spec: STO-82 -- provenance: which curator's list this registration came
    // from. Recorded unconditionally (it is not curator CONFIGURATION, so the
    // DSC-60 gate that gags roots/hooks/flat-skills does not apply to it), and
    // read back by `curate` to tell an unlisted source from a directly melded
    // one (curate.md CUR-7).
    source.curated_by = curated_by;
    // NS-25: reject a reserved-kind-word prefix at the chokepoint where any alias
    // (top-level `--namespace`, or a nested source's `as =`) is applied. An empty alias
    // ("no prefix") is accepted by validate_prefix.
    if let Some(a) = &alias {
        crate::namespace::validate_prefix(a)?;
    }
    // spec: STO-58 -- the alias is part of the source identity, so applying it
    // folds `@<alias>` into `name` (composing with an item-link `#<path>`). This
    // is what makes `meld <repo> --namespace <prefix>` a distinct instance that coexists
    // with the bare repo and with other aliases.
    source.apply_alias(alias);
    // CLI-19: rewrite an https remote to its SSH form when SSH is preferred, so
    // the clone uses the user's key (no https username/password prompt). Done
    // before the cycle guard so the recorded URL is the one we actually clone.
    source.prefer_ssh(st.prefer_ssh);

    // spec: LNK-3 -- an item link carries its pin in the URL ref; lift it so
    // the standard pin resolution below can layer a consumer flag over it and
    // the pre-pin code sees the default (a link is never a linked local tree).
    let url_pin = if source.item_path.is_some() && source.pin != Pin::DefaultBranch {
        Some(std::mem::replace(&mut source.pin, Pin::DefaultBranch))
    } else {
        None
    };

    if is_already_melded(st, &source, top_level)? {
        return Ok(None);
    }

    let entry_home = curated.as_ref().and_then(|c| c.mind_home.as_deref());
    let meld_home = settle_home(paths, &mut source, entry_home)?;

    // `source.pin` is still the default here, so `clone_dir` resolves a local
    // source to its working tree. A consumer/directive pin (resolved below) can
    // still switch a local source to a cloned snapshot.
    let dir = clone_dir_checked(paths, &source)?;

    if !out.json {
        println!(
            "{} melding {} from {}",
            out.bullet(),
            source.name,
            out.dim(&source.url)
        );
    }

    if let Some(policy) = policy {
        check_policy(paths, policy, &source)?;
    }
    let no_tip = fetch_tree(&source, &dir, top_level)?;
    let refused = source.clone();
    settle_tree(
        paths,
        policy,
        source,
        dir,
        Settle {
            no_tip,
            meld_home,
            top_level,
            curated: curated.unwrap_or_default(),
            url_pin,
            consumer_pin,
        },
    )
    .inspect_err(|_| remove_clone(paths, refused))
    .map(Some)
}

/// What [`settle_tree`] needs besides the source and its fetched tree.
struct Settle {
    /// The error to report if the meld installs from a default branch with no
    /// files to read.
    no_tip: Option<MindError>,
    meld_home: crate::paths::MeldHome,
    top_level: bool,
    curated: CuratedConfig,
    url_pin: Option<Pin>,
    consumer_pin: PinRequest,
}

/// Settle the fetched source's home, pin, and lobe. The caller removes the
/// clone on error.
fn settle_tree(
    paths: &Paths,
    policy: Option<&Policy>,
    mut source: Source,
    mut dir: PathBuf,
    settle: Settle,
) -> Result<Acquired> {
    let Settle {
        no_tip,
        meld_home,
        top_level,
        curated,
        url_pin,
        consumer_pin,
    } = settle;
    let (mindfile, unreadable_tip) = load_tip(&dir)?;
    apply_declared_home(paths, &source, mindfile.as_ref(), &meld_home, &mut dir)?;
    // spec: HOME-6 -- the sources this one curates default to its home.
    let home_scope = crate::paths::MeldHomeScope::set(crate::paths::MeldHome {
        home: paths.source_home(&source.name),
        explicit: false,
    });
    describe(&mut source, mindfile.as_ref());

    // The curator pin is always extracted (DSC-65: authoritative, not gated).
    let curated_pin = curated.pin.clone();
    let toml_path = dir.join("mind.toml");
    let layers = PinLayers {
        curated: curated_pin,
        url: url_pin,
        consumer: consumer_pin,
    };
    let (checkout_pin, freeze) = choose_pin(&source, &dir, mindfile.as_ref(), layers, policy)?;
    // spec: VER-5 CLI-285 -- only a meld that installs from the tip needs to
    // read it. Freezing a bare repository's tip clones it.
    let no_tip = no_tip.filter(|_| !(freeze && source.is_local()));
    if let Some(e) = no_tip.or(unreadable_tip)
        && checkout_pin == Pin::DefaultBranch
    {
        return Err(e);
    }
    let mut tree = Tree {
        source,
        dir,
        mindfile,
    };
    check_out(paths, &mut tree, checkout_pin, freeze, top_level)?;
    let Tree {
        source,
        dir,
        mindfile,
    } = tree;
    // spec: LOBE-1 DSC-60 -- both read the mind.toml of the commit the clone is
    // on, which a pin can make a different one from the tip's.
    check_lobe(paths, &source, mindfile.as_ref())?;
    let apply_curated = gate_curated(&source, mindfile.as_ref(), &curated);
    let curated_hooks = if apply_curated {
        curated.hooks.clone()
    } else {
        Vec::new()
    };
    // spec: DSC-121 -- deepen before anything (a hook, DSC-121's motivating
    // case) runs against the clone. A linked local source is the user's own
    // working tree: say so rather than silently doing nothing.
    if source.full_history && source.is_linked() {
        eprintln!("{}", full_history_linked_note(&source.name));
    }
    honor_full_history(&source, &dir)?;
    Ok(Acquired {
        source,
        dir,
        mindfile,
        toml_path,
        curated,
        apply_curated,
        curated_hooks,
        home_scope,
    })
}

/// The pins the layers above the source's own `mind.toml` supply.
struct PinLayers {
    /// The curator's (DSC-65).
    curated: Option<Pin>,
    /// The item-link URL ref (LNK-3).
    url: Option<Pin>,
    /// The consumer's `--pin`.
    consumer: PinRequest,
}

/// Resolve the pin (CLI-17, DSC-41, DSC-65, CLI-200..202) and check it against
/// policy. Returns the point to check out, and whether the commit found there is
/// then frozen.
fn choose_pin(
    source: &Source,
    dir: &Path,
    mindfile: Option<&MindToml>,
    layers: PinLayers,
    policy: Option<&Policy>,
) -> Result<(Pin, bool)> {
    // Lower-precedence layers select a floating base point:
    //   curator pin (DSC-65, authoritative) > item-link URL ref (LNK-3) >
    //   [source] directive (DSC-41) > DefaultBranch.
    let toml_path = dir.join("mind.toml");
    let directive_pin = mindfile
        .map(|m| m.source.pin_directive(&toml_path))
        .transpose()?
        .flatten();
    // The URL's ref is what gets checked out: no curator pin outranks it, and
    // the consumer named no point of their own.
    let from_url = layers.curated.is_none()
        && layers.url.is_some()
        && matches!(layers.consumer, PinRequest::None | PinRequest::Freeze(None));
    let base_pin = layers.curated.or(layers.url).or(directive_pin);

    // spec: VER-50 -- with no pin from any layer, a remote source whose
    // default-branch mind.toml declares release-tags pins the caret of its
    // highest stable release. A local path stays linked to its working tree.
    let mut default_release = false;
    let base_pin = match base_pin {
        Some(p) => p,
        None if layers.consumer == PinRequest::None && !source.is_local() => {
            match default_version_pin(source, mindfile, &toml_path, dir)? {
                Some(p) => {
                    default_release = true;
                    p
                }
                None => Pin::DefaultBranch,
            }
        }
        None => Pin::DefaultBranch,
    };

    // The consumer flag layers over the base: `--pin branch=`/`tag=` overrides
    // the point (follow), a `--pin` freeze value fixes a point to its current
    // commit (CLI-200/201). `checkout_pin` is what we actually check out;
    // `freeze` records whether the resolved commit is then persisted as an
    // immutable ref.
    //   - `--pin HEAD` freezes the base the lower layers chose;
    //   - `--pin <ref>` names its own point (branch, tag, or sha), checked out
    //     via the ref path (`git checkout <ref>` accepts all three) and frozen.
    let (checkout_pin, freeze) = resolve_checkout_pin(layers.consumer, base_pin);
    // spec: CLI-274
    if source.is_local() && (freeze || checkout_pin != Pin::DefaultBranch) {
        git::require_repo_root(Path::new(&source.url))?;
    }

    // spec: LNK-3 -- the ref may name a tag. The branch the clone is on is
    // known to exist, so the usual link asks the remote nothing.
    let checkout_pin = match checkout_pin {
        Pin::FollowBranch(b)
            if from_url && git::current_branch(&source.url, dir).as_deref() != Some(&b) =>
        {
            resolve_link_ref(&source.url, Pin::FollowBranch(b))?
        }
        other => other,
    };

    // spec: VER-42 -- a version pin resolves now, against the default branch's
    // release-tags (VER-3, VER-4), and fails the meld when nothing is in range.
    // The VER-50 default arrives already resolved.
    let checkout_pin = match checkout_pin {
        Pin::Version(vp) if vp.resolved.is_none() => {
            resolve_meld_version(source, vp, mindfile, &toml_path, dir)?
        }
        other => other,
    };

    // spec: POL-20 -- pinned check stays post-clone because it needs the
    // effective pin, which may come from the source's mind.toml. Evaluated on
    // the FINAL persisted kind: a `--pin` freeze persists a ref, so it
    // satisfies require-pinned even when the point it freezes is an
    // otherwise-floating branch.
    // spec: VER-100 -- an exact version is pinned; a range only under
    // `allow-version-ranges`.
    if let Some(policy) = policy
        && !freeze
        && policy.forbids_unpinned(&checkout_pin)
    {
        // POL-20: pinned policy forbids a floating branch (default branch or
        // follow-branch); only a tag / ref / frozen pin is permitted.
        return Err(MindError::UnpinnedSourceForbidden {
            identity: source.name.clone(),
        });
    }

    // spec: VER-52 -- once the policy admits it, say that the meld follows
    // releases rather than the default branch, and how later releases arrive.
    if default_release && let Pin::Version(vp) = &checkout_pin {
        eprintln!(
            "note: {} follows releases {} (now {}); `mind upgrade` takes compatible releases and asks before a new major",
            strip_ansi(&source.name),
            vp.range,
            vp.resolved.as_deref().unwrap_or("?")
        );
    }
    Ok((checkout_pin, freeze))
}

/// A source and the tree it is read from.
struct Tree {
    source: Source,
    dir: PathBuf,
    mindfile: Option<MindToml>,
}

impl Tree {
    /// Read from `dir` from now on.
    fn reload(&mut self, dir: PathBuf) -> Result<()> {
        self.dir = dir;
        // The pin may land on a different mind.toml than the working tree /
        // default branch. Reload it so downstream in-memory reads see the
        // pinned content.
        self.mindfile = MindToml::load(&self.dir)?;
        // spec: DSC-94 -- B4: sanitize at every re-read of the pinned mind.toml
        // too.
        describe(&mut self.source, self.mindfile.as_ref());
        Ok(())
    }
}

/// Check out `checkout_pin` and record the source's pin and commit.
fn check_out(
    paths: &Paths,
    tree: &mut Tree,
    checkout_pin: Pin,
    freeze: bool,
    top_level: bool,
) -> Result<()> {
    let is_local = tree.source.is_local();
    // If the checkout point is not DefaultBranch, the source is a clone at that
    // point -- including a *pinned local* source, which is snapshotted into the
    // sources tree (so pinning still works) WITHOUT touching the working tree.
    // A pin that does not resolve is a `Git` error that must leave nothing
    // behind (CLI-18); the clone target is always under the sources tree, never
    // the user's working tree.
    if checkout_pin != Pin::DefaultBranch {
        // Setting the pin makes `clone_dir` resolve to the sources-tree path
        // even for a local source.
        tree.source.pin = checkout_pin.clone();
        let target = empty_clone_target(paths, &tree.source)?;
        if let Err(e) = git::clone_at(&tree.source.url, &target, &checkout_pin) {
            let _ = crate::paths::remove_tree(&target);
            // spec: CLI-177, CLI-178, CLI-180 -- apply the same top-level clone
            // error handling (lead with stderr, auth/proxy hints, strip store
            // path) for the re-clone-at-pin step.
            return Err(clone_error(e, &tree.source, &target, top_level));
        }
        tree.reload(target)?;
    }

    // Resolve the recorded commit at the checkout point. A linked (no-pin) local
    // source records its working-tree HEAD (best-effort; a non-git local dir
    // simply records no commit). Everything else records the cloned commit. A
    // freeze always needs a concrete commit, so it never takes the best-effort
    // path.
    let linked_default = is_local && checkout_pin == Pin::DefaultBranch && !freeze;
    let commit = if linked_default {
        git::head_commit(&tree.source.url, &tree.dir).ok()
    } else {
        Some(git::head_commit(&tree.source.url, &tree.dir)?)
    };

    // A freeze persists the resolved commit as an immutable ref (CLI-200). When
    // the frozen point is a *local* source's default branch, nothing was cloned
    // above (the working tree was read live), so snapshot it into the sources
    // tree now -- a ref-pinned local source is a clone, never a live working
    // tree (CLI-27).
    let final_pin = if freeze {
        let sha = commit.clone().expect("a freeze reads a concrete commit");
        let ref_pin = Pin::Ref(sha);
        if is_local && checkout_pin == Pin::DefaultBranch {
            tree.source.pin = ref_pin.clone();
            let target = empty_clone_target(paths, &tree.source)?;
            // spec: CLI-18 -- a failed snapshot must leave nothing behind, same
            // as the clone above. The source (local) is not a network remote, so
            // the top-level stderr/auth handling does not apply here.
            if let Err(e) = git::clone_at(&tree.source.url, &target, &ref_pin) {
                let _ = crate::paths::remove_tree(&target);
                return Err(e);
            }
            tree.reload(target)?;
        }
        ref_pin
    } else {
        checkout_pin
    };

    tree.source.pin = final_pin;
    tree.source.commit = commit;
    Ok(())
}

/// Parse the spec and record the explicit item kind.
fn parse_source(repo: &str, item_kind: Option<ItemKind>) -> Result<Source> {
    let mut source = parse_spec(repo)?;
    // spec: DSC-100 -- a `kind` on an entry whose `source` is not an item link
    // is a mismatch, caught before any clone: `kind` only ever describes a
    // file link's item. The CLI's own `--kind` cannot reach here with a
    // non-link spec (`parse_link_kind` already refused it as `BadKindFlag`);
    // this is what closes the same gap for a curator's `kind =`, which has no
    // such upfront check of its own.
    if let Some(kind) = item_kind
        && source.item_path.is_none()
    {
        return Err(MindError::LinkKindMismatch {
            source_name: source.name.clone(),
            path: repo.to_string(),
            kind: kind.as_str().to_string(),
            reason: "the source is not an item link; `kind` only applies to a deep \
                     tree/blob URL entry"
                .to_string(),
        });
    }
    // spec: LNK-22 CLI-239 DSC-100 -- the consumer's (or curator's) explicit
    // kind for a file link, recorded on the instance and read by every later
    // scan. Applied before the catalog scan, which resolves the kind.
    source.item_kind = item_kind;
    Ok(source)
}

/// Whether there is nothing to meld: the source was already visited in this walk,
/// or is already registered. Registered is an error for a top-level meld.
fn is_already_melded(st: &mut MeldState<'_>, source: &Source, top_level: bool) -> Result<bool> {
    // Cycle guard: don't process the same source twice in one meld run. Keyed
    // on identity + URL: item-link instances share their repo's URL but are
    // distinct sources (LNK-4), while a same-name re-spec still reaches the
    // registry check below for its "already melded" warning.
    if !st.visited.insert(format!("{}|{}", source.name, source.url)) {
        return Ok(true);
    }
    let Some(existing) = st.registry.find(&source.name) else {
        return Ok(false);
    };
    if top_level {
        return Err(MindError::SourceExists {
            name: source.name.clone(),
            url: existing.url.clone(),
        });
    }
    if existing.url != source.url {
        eprintln!(
            "warning: source name '{}' already melded from {}; skipping {}",
            strip_ansi(&source.name),
            strip_ansi(&existing.url),
            strip_ansi(&source.url)
        );
    }
    Ok(true)
}

/// Put a new source into its home: the one `meld --home` named, or its curator's.
/// Its own `[source] mind-home` may move it once the clone is read
/// (`apply_declared_home`).
// spec: HOME-4 HOME-6 -- a curated source follows its curator's home on every
// path that registers it: the first meld, `sync`'s DSC-57 re-walk, and `curate`.
// spec: HOME-10 -- a curator entry's `mind-home` picks the home the way `meld
// --home` does: checked before the clone, outranking the source's own `[source]
// mind-home`.
fn settle_home(
    paths: &Paths,
    source: &mut Source,
    entry_home: Option<&str>,
) -> Result<crate::paths::MeldHome> {
    let meld_home = match (entry_home, source.curated_by.as_deref()) {
        (Some(h), curator) => {
            let origin = format!(
                "the `mind-home` of the entry for {} in {}'s mind.toml",
                strip_ansi(&source.name),
                strip_ansi(curator.unwrap_or("its curator"))
            );
            crate::paths::MeldHome {
                home: paths.declared_home(h, &origin)?,
                explicit: true,
            }
        }
        (None, Some(curator)) => crate::paths::MeldHome {
            home: paths.source_home(curator),
            explicit: false,
        },
        (None, None) => crate::paths::meld_home(),
    };
    paths.set_source_home(&source.name, meld_home.home.as_deref());
    // spec: HOME-15 -- a home the consumer chose is kept on `upgrade`.
    source.chosen_home = meld_home.explicit;
    Ok(meld_home)
}

/// The managed policy checks that need only the parsed source.
// spec: POL-36 -- they run before any clone, so no git network call or directory
// creation occurs for a refused source (E14). The pinned check (POL-20) stays
// post-clone because it needs the effective pin, which may come from the
// source's mind.toml.
pub(in crate::commands) fn check_policy(
    paths: &Paths,
    policy: &crate::policy::Policy,
    source: &Source,
) -> Result<()> {
    // spec: LNK-11 -- allowlist matching uses the base repo identity, so a
    // policy that allows the repo allows links into it.
    let identity = source.base_identity();
    let hint = || {
        if let Some(path) = paths.settings().policy_path() {
            // spec: POL-37
            eprintln!("hint: managed policy at {}", path.display());
        }
    };

    // spec: POL-56 -- when allow-local is false under a lock, local-path and
    // file:// melds are refused regardless of allow patterns. This check
    // precedes the allow-pattern check so the error message names the
    // allow-local reason rather than a pattern miss.
    if policy.lock() && !policy.allow_local() && source.is_local() {
        hint();
        return Err(MindError::LocalMeldForbidden { identity });
    }

    // spec: POL-70 -- a cleartext transport is refused before any clone, with or
    // without `lock`.
    if !policy.allow_insecure_transport()
        && let Some(scheme) = source.insecure_scheme()
    {
        hint();
        return Err(MindError::InsecureTransportForbidden {
            identity,
            scheme: scheme.to_string(),
        });
    }

    let allowed = policy.allow_matches(&identity);
    if policy.lock() && !allowed {
        // spec: POL-11, POL-36 -- refused before any clone or dir creation.
        return Err(refuse_not_allowed(paths, identity));
    }
    if !policy.lock() && !allowed {
        // POL-13: with lock off, allow is advisory; warn but proceed.
        eprintln!(
            "warning: source '{identity}' is not in the managed policy's allowlist (advisory; not enforced because [sources].lock is false)"
        );
    }
    Ok(())
}

/// Clone the source's default branch into `dir`. A local source with no pin is
/// read straight from its working tree (CLI-27): no clone, and `mind` never
/// touches the directory. Returns the error to report if the meld turns out to
/// install from the default branch when there are no files on it to read.
// spec: CLI-285
fn fetch_tree(
    source: &Source,
    dir: &std::path::Path,
    top_level: bool,
) -> Result<Option<MindError>> {
    if source.is_local() {
        if !dir.is_dir() {
            return Err(MindError::NotADirectory {
                path: dir.display().to_string(),
            });
        }
        return Ok(git::is_bare_repo(dir).then(|| MindError::BareRepository {
            path: crate::sanitize::display_path(dir),
        }));
    }
    // The default branch first so mind.toml can be read; re-cloned at the
    // resolved pin if needed.
    if dir.exists() {
        crate::paths::remove_tree(dir).map_err(|e| MindError::io(dir, e))?;
    }
    if let Some(parent) = dir.parent() {
        crate::paths::mkdir_p(parent)?;
    }
    let has_commits =
        git::clone_tip(&source.url, dir).map_err(|e| clone_error(e, source, dir, top_level))?;
    Ok((!has_commits).then(|| MindError::NoCommits {
        url: source.url.clone(),
    }))
}

/// For a top-level meld, lead a clone failure with git's stderr and add
/// auth/proxy hints.
// spec: CLI-177, CLI-178, CLI-180
fn clone_error(e: MindError, source: &Source, dir: &std::path::Path, top_level: bool) -> MindError {
    if !top_level {
        return e;
    }
    let ssh = (!source.is_local()).then(|| source.ssh_url());
    handle_top_level_clone_err(e, ssh, dir, crate::render::ctx())
}

/// Remove the clone of a source that is not registered after all, in the home it
/// was settled in. Only the sources tree is touched, never a local source's own
/// working tree.
// spec: CLI-296
pub(super) fn remove_clone(paths: &Paths, mut source: Source) {
    // A pinned source resolves to its clone, a local one included.
    source.pin = Pin::Ref(String::new());
    if let Ok(dir) = clone_dir_checked(paths, &source) {
        let _ = crate::paths::remove_tree(&dir);
    }
}

/// The empty directory to clone a pinned source into, with its parent made. Set
/// `source.pin` first.
fn empty_clone_target(paths: &Paths, source: &Source) -> Result<std::path::PathBuf> {
    let target = clone_dir_checked(paths, source)?;
    if target.exists() {
        crate::paths::remove_tree(&target).map_err(|e| MindError::io(&target, e))?;
    }
    if let Some(parent) = target.parent() {
        crate::paths::mkdir_p(parent)?;
    }
    Ok(target)
}

/// Move the source to its own `[source] mind-home`, unless `meld --home` named
/// one.
// spec: HOME-5 -- it must be an allowed home; otherwise the meld is refused and
// the clone removed.
fn apply_declared_home(
    paths: &Paths,
    source: &Source,
    mindfile: Option<&MindToml>,
    meld_home: &crate::paths::MeldHome,
    dir: &mut std::path::PathBuf,
) -> Result<()> {
    let declared_home = mindfile.and_then(|m| m.source.mind_home.clone());
    let Some(declared) = declared_home.filter(|_| !meld_home.explicit) else {
        return Ok(());
    };
    let origin = format!(
        "the `mind-home` in {}'s mind.toml",
        strip_ansi(&source.name)
    );
    let target = paths.declared_home(&declared, &origin)?;
    if target != meld_home.home {
        paths.set_source_home(&source.name, target.as_deref());
        if !source.is_local() {
            *dir = relocate_clone(paths, source, dir)?;
        }
    }
    Ok(())
}

/// Refuse a lobe that is not allowed.
// spec: LOBE-2 -- before anything is registered or installed. Checked against the
// home just settled: the consumer's `--lobe`, which outranks the source's own
// (LOBE-7), else the source's `lobe`.
fn check_lobe(paths: &Paths, source: &Source, mindfile: Option<&MindToml>) -> Result<()> {
    let consumer_lobe = paths.consumer_lobe_decl(&source.name);
    let in_effect = match consumer_lobe.as_deref() {
        Some(l) => Some((l, true)),
        None => mindfile
            .and_then(|m| m.source.lobe.as_deref())
            // An empty `lobe` declares none, as everywhere else (LOBE-1).
            .filter(|l| !l.trim().is_empty())
            .map(|l| (l, false)),
    };
    if let Some((declared, consumer)) = in_effect {
        paths.resolve_lobe(
            &source.name,
            declared,
            &crate::paths::lobe_origin(&source.name, consumer),
        )?;
    }
    Ok(())
}

/// The `mind.toml` of the default-branch tip at `dir`. When it is written for a
/// newer mind, its release keys alone, beside the error to report if the meld
/// turns out to install from the tip (VER-5).
// spec: VER-5
fn load_tip(dir: &Path) -> Result<(Option<MindToml>, Option<MindError>)> {
    match MindToml::load(dir) {
        Err(e @ MindError::MindTomlTooNew { .. }) => match MindToml::load_tip(dir) {
            Ok(tip) => Ok((tip, Some(e))),
            Err(_) => Err(e),
        },
        loaded => Ok((loaded?, None)),
    }
}

/// Record the description of the mind.toml just read.
// spec: DSC-94 -- B4: a `mind.toml [source].description` is source-controlled
// text, sanitized here at the store point exactly like the plugin-manifest path.
fn describe(source: &mut Source, mindfile: Option<&MindToml>) {
    source.description = mindfile
        .and_then(|m| m.source.description.clone())
        .map(|d| strip_ansi(&d));
}

/// Whether the curator-supplied configuration applies, warning when the source
/// suppresses values the curator set.
// DSC-60: the curator-supplied roots, add-roots, flat-skills, and hooks apply
// only while the nested source's own mind.toml (if any) declares none of its own
// discovery or hooks. A mind.toml that does suppresses all four. `as` (DSC-39)
// and `install` (DSC-58) are not gated. DSC-65: the curator's pin directive is
// NOT gated -- it is authoritative regardless of the nested mind.toml.
fn gate_curated(source: &Source, mindfile: Option<&MindToml>, curated: &CuratedConfig) -> bool {
    let apply_curated = !mindfile.is_some_and(|m| m.gates_curated_config());
    if !apply_curated && curated.has_gated_values() {
        // spec: DSC-60/DSC-88 — warn only when gated fields (roots/
        // add-roots/flat-skills/hooks) are present and suppressed. A pin-only
        // entry must NOT trigger this warning. `add-roots` specifically has a
        // consumer-side escape (`meld --add-root`, DSC-84) that is NOT gated,
        // so a curator's suppressed `add-roots` need not silently install
        // fewer items than before: point the consumer at applying it
        // themselves.
        let add_root_hint = if curated.add_roots.is_some() {
            // The flag counts only when a source is first melded (CLI-206),
            // and this meld registers it.
            // spec: CLI-225 -- `source.name` and `source.url` are
            // source-influenced and land in a pasteable remedy, so they are
            // shell-quoted before printing.
            let namespace = source
                .as_alias
                .as_deref()
                .map(|a| format!(" --namespace {}", crate::sanitize::shell_quote(a)))
                .unwrap_or_default();
            format!(
                "; to apply add-roots yourself, run `mind unmeld {} --yes && mind meld \
                 {}{namespace} --add-root <dir>` (that flag is not gated by a nested mind.toml)",
                crate::sanitize::shell_quote(&source.name),
                crate::sanitize::shell_quote(&source.url)
            )
        } else {
            String::new()
        };
        eprintln!(
            "warning: {} declares its own discovery or hooks in its mind.toml; curator-supplied roots/add-roots/flat-skills/hooks are ignored{add_root_hint}",
            source.name
        );
    }
    apply_curated
}

/// Resolve an unresolved version pin against the default branch's release-tags.
fn resolve_meld_version(
    source: &Source,
    vp: crate::source::VersionPin,
    mindfile: Option<&MindToml>,
    toml_path: &std::path::Path,
    dir: &std::path::Path,
) -> Result<Pin> {
    let meta = mindfile
        .map(|m| crate::discovery::mindfile::ReleaseMeta::from_source(&m.source, toml_path))
        .transpose()?
        .unwrap_or_default();
    let template = meta.template.unwrap_or(crate::version::Template::Default);
    let yanked = meta.yanked;
    let vp = crate::source::VersionPin {
        recommended: meta.recommended,
        auto_update: meta.auto_update,
        ..vp
    };
    let mut res = resolve_version(&source.name, &source.url, &vp, &template, &yanked)?;
    fit_min_mind_version(&source.name, &source.url, dir, !source.is_local(), &mut res)?;
    match &res.selected {
        Some(rel) => Ok(Pin::Version(filled_version_pin(&vp, rel, &res))),
        None => Err(no_matching_release(&source.name, &vp, &res)),
    }
}
