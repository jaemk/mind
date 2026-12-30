//! Adopting a source a curator claims.

use super::*;
use crate::discovery::mindfile::ResolvedHook;

/// `mind curate --adopt <identity>` (CUR-16): stamp `curated_by` on a source
/// that is registered, unowned (or given up by the curator recorded for it,
/// CUR-23), and currently claimed by exactly one curator whose claim resolves
/// to the same upstream (CUR-20) -- the only state `--adopt` accepts, so a
/// stale or mistyped identity fails loudly rather than silently doing nothing.
///
/// `check` is the CUR-9 `--check` flag: every validation below still runs (so
/// a bad, ambiguous, or mismatched identity errors exactly as it would without
/// it), the resolution is reported, and the function returns before the
/// registry is written.
pub(super) fn run_adopt(paths: &Paths, identity: &str, check: bool) -> Result<()> {
    let out = crate::render::ctx();
    let mut registry = Registry::load(paths)?;
    let Some(registered) = registry.find(identity).cloned() else {
        return Err(MindError::NotAnAdoptCandidate {
            name: identity.to_string(),
            reason: "no melded source has that identity".to_string(),
        });
    };
    let (curators_list, unreadable) = curators(paths, &registry)?;
    if let Some(owner) = &registered.curated_by
        // spec: CUR-23
        && !given_up(&registry, &curators_list, &unreadable).contains(identity)
    {
        return Err(MindError::NotAnAdoptCandidate {
            name: identity.to_string(),
            reason: format!("already curated by {}", strip_ansi(owner)),
        });
    }
    let claims: Vec<Claim> = curators_list
        .iter()
        .flat_map(|c| entry_claims(c, &registry, identity))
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
                upstream(&bad.source),
                upstream(&registered)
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
    let mut dropped = Vec::new();
    if let Some(source) = registry.sources.iter_mut().find(|s| s.name == identity) {
        source.curated_by = Some(curator_name.clone());
        // spec: CUR-16 -- a recorded curated hook is judged by the curator on
        // record (POL-77), so none that this one does not declare may stay.
        dropped = source.keep_curated_hooks(|command, event| {
            claims
                .iter()
                .flat_map(|c| &c.hooks)
                .any(|h| h.run == command && h.event == event)
        });
    }
    registry.save(paths)?;
    for command in &dropped {
        crate::render::note(format!(
            "note: dropped the hook '{}' of {}: {} does not declare it",
            strip_ansi(command),
            strip_ansi(identity),
            strip_ansi(&curator_name)
        ));
    }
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
pub(super) struct Claim {
    /// The claiming curator's registered identity.
    pub(super) curator: String,
    /// The mechanism, for the refusal message.
    pub(super) via: &'static str,
    /// What the claim resolves to (its URL/path is the CUR-20 comparison).
    pub(super) source: Source,
    /// The hooks the claim declares for the source (DSC-61).
    pub(super) hooks: Vec<ResolvedHook>,
}

/// Every claim a curator's entries or marketplace catalog make on `target`
/// (CUR-20), excluding a self-listed entry (CUR-17). A curator may claim one
/// identity more than once (an entry and its own catalog naming the same
/// repo); all of them are yielded, so no claim is validated away unseen.
pub(super) fn entry_claims<'a>(
    curator: &'a Curator,
    registry: &'a Registry,
    target: &'a str,
) -> impl Iterator<Item = Claim> + 'a {
    curator.listed.iter().filter_map(move |listed| {
        let source = listed.source().ok()?;
        let named = registry.listed_by(&curator.source.name, &source)?;
        (named.name == target && !source.is_same_source(&curator.source)).then(|| Claim {
            curator: curator.source.name.clone(),
            via: match listed.plugin {
                None => "a [discover].sources entry",
                Some(_) => "its marketplace catalog",
            },
            source,
            // Hooks that do not parse are declared by nobody.
            hooks: listed
                .entry
                .resolved_hooks(&listed.manifest)
                .unwrap_or_default(),
        })
    })
}

/// What a source is melded from, as the refusal names it: the URL, and the
/// directory of the plugin it is (MKT-19).
fn upstream(source: &Source) -> String {
    let url = strip_ansi(&source.url);
    match &source.plugin_path {
        Some(path) => format!("{url} (the plugin in '{}')", strip_ansi(path)),
        None => url,
    }
}

/// Whether a curator's claim resolves to the same upstream as the registered
/// source (CUR-20).
///
/// Compares the identity parts a URL derives -- `host`/`owner`/`repo` and an
/// item-link `#path` -- and the plugin's directory (MKT-19), never the URL
/// text: an entry written `owner/repo`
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
pub(super) fn same_upstream(claim: &Source, registered: &Source) -> bool {
    if claim.repo_key() != registered.repo_key()
        || claim.item_path != registered.item_path
        || claim.plugin_path != registered.plugin_path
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
pub(super) fn local_path_key(source: &Source) -> String {
    let path = source.url.strip_prefix("file://").unwrap_or(&source.url);
    let path = path.trim_end_matches('/');
    path.strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/')
        .to_string()
}
