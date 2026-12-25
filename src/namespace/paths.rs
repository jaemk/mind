//! Path tokens (`{{self}}`, `{{tools:}}`, `{{resources:}}`, `{{path:}}`) expanded to store paths, and the hardcoded install-path scan that suggests them.

use super::*;

/// A sibling item the path-token expander can resolve a store path for.
#[derive(Debug, Clone)]
pub struct PathSibling {
    pub kind: crate::kind::ItemKind,
    /// Bare name as it appears in the source.
    pub name: String,
    /// Entrypoint relative to the item dir, used by `{{tools:name}}`. Only tools
    /// carry one; `None` when the item is not a tool or declares no entrypoint.
    pub bin: Option<String>,
}

/// Everything [`expand_paths`] needs to turn a path token into a store path.
pub struct PathCtx<'a> {
    /// `~/.mind/store` (honors `MIND_HOME`).
    pub store_root: &'a std::path::Path,
    /// The user's home directory. When the store lies under it, a store path is
    /// rendered with a leading `~` (TOOL-16); `None` renders the absolute path.
    pub home: Option<&'a std::path::Path>,
    /// The source's effective prefix, applied to every referent's effective name.
    pub prefix: &'a Option<String>,
    /// The installing item's own kind and bare name (for `{{self}}`).
    pub self_kind: crate::kind::ItemKind,
    pub self_name: &'a str,
    /// Every item in the same source (including self), for sibling lookups.
    pub siblings: &'a [PathSibling],
}

impl PathCtx<'_> {
    /// The store directory of an item of `kind` with bare name `bare`, rendered
    /// with a leading `~` when it lies under `home` (TOOL-16).
    fn store_path(&self, kind: crate::kind::ItemKind, bare: &str) -> String {
        let abs = self
            .store_root
            .join(kind.as_str())
            .join(apply(bare, self.prefix));
        render_under_home(&abs, self.home)
    }
}

/// Render `path` with a leading `~` when it lies under `home`, else as the path
/// itself. This keeps a store-path token matchable by a Claude `settings.json`
/// permission glob that uses tilde syntax (`Bash(~/.mind/store/**)`), which an
/// absolute path would not match (TOOL-16).
pub(super) fn render_under_home(path: &std::path::Path, home: Option<&std::path::Path>) -> String {
    if let Some(home) = home
        && let Ok(rest) = path.strip_prefix(home)
    {
        return std::path::Path::new("~")
            .join(rest)
            .to_string_lossy()
            .into_owned();
    }
    path.to_string_lossy().into_owned()
}

/// Outcome of resolving one `{{...}}` token's inner text.
pub(super) enum Token {
    /// A path token that resolved to this store path.
    Path(String),
    /// Not a path token (e.g. `{{ns:...}}` or a stray `{{`): leave it verbatim.
    Passthrough,
    /// A path token whose referent does not resolve, tagged with why (miss vs. a
    /// real tool with no entrypoint) so the caller can report the specific cause
    /// (TOOL-17).
    Bad(crate::error::BadRefReason),
}

/// Expand the path tokens `{{self}}`, `{{tools:name}}`, `{{resources:name}}`, and
/// `{{path:ref}}` in `content` to store paths.
///
/// `{{ns:...}}` tokens are left untouched (handled by [`expand`]); any other
/// `{{...}}` span is passed through verbatim. Returns `Err(token)` with the
/// offending token text when a path token's referent does not resolve, so the
/// caller can report it. Whitespace inside a token is trimmed; an unterminated
/// token (no closing `}}`) leaves the remainder verbatim, mirroring [`expand`].
pub fn expand_paths(
    content: &str,
    ctx: &PathCtx,
) -> Result<String, (String, crate::error::BadRefReason)> {
    let mut out = String::with_capacity(content.len());
    let mut closes = NextClose::new(content);
    let mut at = 0;
    while let Some(pos) = content[at..].find("{{") {
        let open = at + pos;
        out.push_str(&content[at..open]);
        let Some(close) = closes.after(open + 2) else {
            // Unterminated token: leave the rest verbatim.
            out.push_str(&content[open..]);
            return Ok(out);
        };
        match resolve_token(&content[open + 2..close], ctx) {
            Token::Path(p) => {
                out.push_str(&p);
                at = close + 2;
            }
            Token::Bad(reason) => {
                // Report the token exactly as written, including the braces, with
                // the specific reason it failed (TOOL-17).
                return Err((content[open..close + 2].to_string(), reason));
            }
            Token::Passthrough => {
                // Leave the `{{` verbatim and resume scanning just after it, so a
                // following `{{ns:}}` or another path token is still seen.
                out.push_str("{{");
                at = open + 2;
            }
        }
    }
    out.push_str(&content[at..]);
    Ok(out)
}

/// The path tokens in `content` that [`expand_paths`] would refuse, as written,
/// each once, in document order, with the reason.
pub fn bad_path_tokens(content: &str, ctx: &PathCtx) -> Vec<(String, crate::error::BadRefReason)> {
    let mut bad: Vec<(String, crate::error::BadRefReason)> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut closes = NextClose::new(content);
    let mut at = 0;
    while let Some(pos) = content[at..].find("{{") {
        let open = at + pos;
        let Some(close) = closes.after(open + 2) else {
            break;
        };
        at = match resolve_token(&content[open + 2..close], ctx) {
            Token::Path(_) => close + 2,
            Token::Passthrough => open + 2,
            Token::Bad(reason) => {
                let token = &content[open..close + 2];
                if seen.insert(token) {
                    bad.push((token.to_string(), reason));
                }
                close + 2
            }
        };
    }
    bad
}

/// Whether a token's inner text, its leading whitespace taken off, is `self`.
///
/// The trailing whitespace is looked at only once `self` matched. Trimming it
/// first would walk back over the same run from every unrecognized `{{` that
/// shares the closing `}}` (NS-76).
pub(super) fn is_self(inner: &str) -> bool {
    inner
        .strip_prefix("self")
        .is_some_and(|rest| rest.trim_start().is_empty())
}

/// Resolve one token's inner text to a store path. Whitespace around it is
/// ignored.
pub(super) fn resolve_token(inner: &str, ctx: &PathCtx) -> Token {
    let inner = inner.trim_start();
    if is_self(inner) {
        return Token::Path(ctx.store_path(ctx.self_kind, ctx.self_name));
    }
    if let Some(name) = inner.strip_prefix("tools:") {
        let name = name.trim();
        return match ctx
            .siblings
            .iter()
            .find(|s| s.kind == crate::kind::ItemKind::Tool && s.name == name)
        {
            Some(tool) => match &tool.bin {
                Some(bin) => Token::Path(
                    std::path::Path::new(&ctx.store_path(crate::kind::ItemKind::Tool, name))
                        .join(bin)
                        .to_string_lossy()
                        .into_owned(),
                ),
                // The tool exists but has no resolvable entrypoint: a distinct
                // cause from a plain miss (TOOL-17).
                None => Token::Bad(crate::error::BadRefReason::ToolNoBin),
            },
            None => Token::Bad(crate::error::BadRefReason::NoMatch),
        };
    }
    // spec: RES-10 RES-11 -- a sibling resource's store path: the file for a
    // file resource, the directory for a directory resource.
    if let Some(name) = inner.strip_prefix("resources:") {
        let name = name.trim();
        return match ctx
            .siblings
            .iter()
            .any(|s| s.kind == crate::kind::ItemKind::Resource && s.name == name)
        {
            true => Token::Path(ctx.store_path(crate::kind::ItemKind::Resource, name)),
            false => Token::Bad(crate::error::BadRefReason::NoMatch),
        };
    }
    if let Some(reference) = inner.strip_prefix("path:") {
        let reference = reference.trim();
        let (want_kind, name) = match reference.split_once(':') {
            Some((k, n)) => match crate::kind::ItemKind::parse(k) {
                Some(kind) => (Some(kind), n.trim()),
                None => return Token::Bad(crate::error::BadRefReason::NoMatch),
            },
            None => (None, reference),
        };
        let mut hits = ctx
            .siblings
            .iter()
            .filter(|s| s.name == name && want_kind.is_none_or(|k| s.kind == k));
        return match (hits.next(), hits.next()) {
            (Some(s), None) => Token::Path(ctx.store_path(s.kind, name)),
            // Two matches (only possible for a bare `{{path:name}}` with no
            // qualifier) is a distinct cause from a plain miss (TOOL-18).
            (Some(_), Some(_)) => Token::Bad(crate::error::BadRefReason::AmbiguousKind),
            // No match at all.
            (None, _) => Token::Bad(crate::error::BadRefReason::NoMatch),
        };
    }
    Token::Passthrough
}

/// The home-root spellings a hardcoded reference can start with. A reference is
/// only a hardcoded install path once one of the three install layouts
/// (`.mind/store/`, `.claude/`, `.agents/`) follows the home root, checked in
/// [`canonical_install_path`]. `~/` covers the literal tilde, `$HOME/` /
/// `${HOME}/` the env-var spellings, and `/home/` / `/Users/` an absolute home.
pub(super) const HOME_MARKERS: [&str; 5] = ["~/", "$HOME/", "${HOME}/", "/home/", "/Users/"];

/// What a hardcoded install path names, which sets the advisory's wording
/// (CLI-145).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardcodedKind {
    /// The item's own resources (`{{self}}`).
    OwnResource(Reach),
    /// A sibling `tool`.
    SharedTool(Reach),
    /// Any other recognized install path (a sibling item, or a foreign/unparsed
    /// name): reached by a token, not by a literal install path.
    OtherItem,
}

/// Where a hardcoded path to an installed item resolves (CLI-145).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Through the link in an agent home, until a prefix renames the item or a
    /// second home is configured.
    AgentHome,
    /// In the store of the default mind home, until a prefix renames the item
    /// or `MIND_HOME` names another one.
    Store,
    /// Nowhere: an agent-home path of a kind that is not linked there (TOOL-3,
    /// RES-6).
    Nowhere(crate::kind::ItemKind),
}

/// One hardcoded install-path occurrence found in an item's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardcodedPath {
    /// The offending path substring as written.
    pub matched: String,
    /// The token that should replace it, when it maps confidently; else `None`
    /// (the path is still flagged, just without a concrete suggestion).
    pub suggestion: Option<String>,
    /// What the path resolves to, for the advisory's wording (CLI-145).
    pub kind: HardcodedKind,
}

/// Reduce a hardcoded path to its canonical `~/<layout>/...` form, or `None` when
/// it is not a mind install path. Accepts the home root written as `~`, `$HOME`,
/// `${HOME}`, or an absolute `/home/<user>` / `/Users/<user>` path, and requires
/// one of the install layouts (`.mind/store/`, `.claude/`, `.agents/`) to follow.
pub(super) fn canonical_install_path(path: &str) -> Option<String> {
    let rest = if let Some(r) = path.strip_prefix("~/") {
        r
    } else if let Some(r) = path.strip_prefix("$HOME/") {
        r
    } else if let Some(r) = path.strip_prefix("${HOME}/") {
        r
    } else {
        let r = path
            .strip_prefix("/home/")
            .or_else(|| path.strip_prefix("/Users/"))?;
        // Drop the `<user>` segment of an absolute home path.
        r.split_once('/').map(|(_user, rest)| rest)?
    };
    if rest.starts_with(".mind/store/")
        || rest.starts_with(".claude/")
        || rest.starts_with(".agents/")
    {
        Some(format!("~/{rest}"))
    } else {
        None
    }
}

/// Whether `c` ends a path token in prose (so the scanner knows where the path
/// substring stops).
pub(super) fn is_path_terminator(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '`' | ')' | ']' | '}' | ',' | ';' | '<' | '>'
        )
}

/// Parse a hardcoded install path into `(kind, bare_name, rest)`, where `rest`
/// is the remainder after the item name (no leading slash). Recognizes the
/// `~/.mind/store/<kind>/...`, `~/.claude/<kinddir>/...`, and `~/.agents/<kinddir>/...`
/// layouts. Returns `None` for anything that does not name a kind + item.
pub(super) fn parse_install_path(path: &str) -> Option<(crate::kind::ItemKind, String, String)> {
    let after_kind = if let Some(rest) = path.strip_prefix("~/.mind/store/") {
        let mut it = rest.splitn(2, '/');
        let kind = crate::kind::ItemKind::parse(it.next()?)?;
        (kind, it.next()?.to_string())
    } else {
        let rest = path
            .strip_prefix("~/.claude/")
            .or_else(|| path.strip_prefix("~/.agents/"))?;
        let mut it = rest.splitn(2, '/');
        let kind = crate::kind::ItemKind::from_dir(it.next()?)?;
        (kind, it.next()?.to_string())
    };
    let (kind, tail) = after_kind;
    let mut seg = tail.splitn(2, '/');
    let first = seg.next()?;
    let rest = seg.next().unwrap_or("").to_string();
    // An agent/rule/command file is `<name>.md` and a workflow `<name>.js`; the
    // store copies either as a bare `<name>`, so stripping the kind's extension
    // is correct for both layouts and a no-op for the store form.
    let name = match kind {
        crate::kind::ItemKind::Agent
        | crate::kind::ItemKind::Rule
        | crate::kind::ItemKind::Command => first.strip_suffix(".md").unwrap_or(first).to_string(),
        // spec: WF-10
        crate::kind::ItemKind::Workflow => first.strip_suffix(".js").unwrap_or(first).to_string(),
        _ => first.to_string(),
    };
    if name.is_empty() {
        return None;
    }
    Some((kind, name, rest))
}

/// [`parse_install_path`] with the source's own prefix taken off the item
/// name: an installed item's directory carries the effective name
/// (`jk:review`), which is what an author copying the path from disk writes.
pub(super) fn parse_ctx_path(
    path: &str,
    ctx: &PathCtx,
) -> Option<(crate::kind::ItemKind, String, String)> {
    let (kind, name, rest) = parse_install_path(path)?;
    let name = match ctx.prefix.as_deref().filter(|p| !p.is_empty()) {
        Some(p) => name
            .strip_prefix(p)
            .and_then(|n| n.strip_prefix(':'))
            .map_or(name.clone(), str::to_string),
        None => name,
    };
    Some((kind, name, rest))
}

/// Join a token with a path remainder: `{{self}}` + `resources/x` -> `{{self}}/resources/x`.
pub(super) fn join_token(token: &str, rest: &str) -> String {
    if rest.is_empty() {
        token.to_string()
    } else {
        format!("{token}/{rest}")
    }
}

/// The token that should replace a hardcoded `path`, or `None` when it does not
/// map confidently (a foreign name, an unrecognized layout like `~/.agents/resources/...`).
pub(super) fn token_for_path(path: &str, ctx: &PathCtx) -> Option<String> {
    let (kind, name, rest) = parse_ctx_path(path, ctx)?;
    // The item's own directory -> {{self}}.
    if kind == ctx.self_kind && name == ctx.self_name {
        return Some(join_token("{{self}}", &rest));
    }
    // Otherwise it must name a real sibling of that kind.
    let sib = ctx
        .siblings
        .iter()
        .find(|s| s.kind == kind && s.name == name)?;
    if kind == crate::kind::ItemKind::Tool {
        // A tool's entrypoint -> {{tools:name}}; anything else in the tool dir ->
        // {{path:tool:name}}/rest.
        if let Some(bin) = &sib.bin
            && rest == *bin
        {
            return Some(format!("{{{{tools:{name}}}}}"));
        }
        return Some(join_token(&format!("{{{{path:tool:{name}}}}}"), &rest));
    }
    // spec: RES-13 -- a resource has its own token family.
    if kind == crate::kind::ItemKind::Resource {
        return Some(join_token(&format!("{{{{resources:{name}}}}}"), &rest));
    }
    Some(join_token(
        &format!("{{{{path:{}:{}}}}}", kind.as_str(), name),
        &rest,
    ))
}

/// Classify a canonical install path by what it resolves to (CLI-145), returning
/// the class and the token that should replace it (if it maps confidently).
pub(super) fn classify_path(canonical: &str, ctx: &PathCtx) -> (HardcodedKind, Option<String>) {
    let suggestion = token_for_path(canonical, ctx);
    let kind = match parse_ctx_path(canonical, ctx) {
        Some((k, name, _)) => {
            let reach = if canonical.starts_with("~/.mind/store/") {
                Reach::Store
            } else if crate::kind::ItemKind::LINKABLE.contains(&k) {
                Reach::AgentHome
            } else {
                Reach::Nowhere(k)
            };
            if k == ctx.self_kind && name == ctx.self_name {
                HardcodedKind::OwnResource(reach)
            } else if k == crate::kind::ItemKind::Tool
                && ctx.siblings.iter().any(|s| s.kind == k && s.name == name)
            {
                HardcodedKind::SharedTool(reach)
            } else {
                HardcodedKind::OtherItem
            }
        }
        None => HardcodedKind::OtherItem,
    };
    (kind, suggestion)
}

/// Find every hardcoded install path in `content`, in order, as
/// `(start, end, HardcodedPath)` byte spans. A candidate is a [`HOME_MARKERS`]
/// span that reduces to an install layout via [`canonical_install_path`]; other
/// uses of those markers (an ordinary `/home/<user>/projects/...` path) are
/// skipped.
pub(super) fn scan_hardcoded(content: &str, ctx: &PathCtx) -> Vec<(usize, usize, HardcodedPath)> {
    let mut out = Vec::new();
    // Where each marker next occurs, searched for again only once the scan has
    // passed it: a marker the text lacks is looked for once (NS-76).
    let mut next: [Option<usize>; HOME_MARKERS.len()] = HOME_MARKERS.map(|m| content.find(m));
    let mut i = 0;
    while i < content.len() {
        for (at, m) in next.iter_mut().zip(HOME_MARKERS) {
            if at.is_some_and(|p| p < i) {
                *at = content[i..].find(m).map(|off| i + off);
            }
        }
        let Some((start, marker)) = next
            .iter()
            .zip(HOME_MARKERS)
            .filter_map(|(at, m)| at.map(|pos| (pos, m)))
            .min_by_key(|(pos, _)| *pos)
        else {
            break;
        };
        // Scan for the path terminator from after the marker, so a `}` inside a
        // `${HOME}` spelling is not mistaken for the end of the path.
        let scan_from = start + marker.len();
        let mut end = content.len();
        for (idx, c) in content[scan_from..].char_indices() {
            if is_path_terminator(c) {
                end = scan_from + idx;
                break;
            }
        }
        // Punctuation closing the sentence the path ends is not part of it.
        end = scan_from
            + content[scan_from..end]
                .trim_end_matches(['.', ':', '!', '?'])
                .len();
        let matched = content[start..end].to_string();
        if let Some(canonical) = canonical_install_path(&matched) {
            let (kind, suggestion) = classify_path(&canonical, ctx);
            out.push((
                start,
                end,
                HardcodedPath {
                    matched,
                    suggestion,
                    kind,
                },
            ));
        }
        i = end.max(start + 1);
    }
    out
}

/// Report every hardcoded install path in `content` that a path token should
/// replace (CLI-136). Read-only: suggests but does not rewrite.
pub fn detect_hardcoded_paths(content: &str, ctx: &PathCtx) -> Vec<HardcodedPath> {
    scan_hardcoded(content, ctx)
        .into_iter()
        .map(|(_, _, hp)| hp)
        .collect()
}

/// Rewrite the confidently-mapped hardcoded install paths in `content` into their
/// tokens (CLI-138). Paths with no confident mapping are left untouched. Returns
/// the new content and the number of rewrites.
pub fn rewrite_hardcoded_paths(content: &str, ctx: &PathCtx) -> (String, usize) {
    let mut out = String::with_capacity(content.len());
    let mut last = 0;
    let mut count = 0;
    for (start, end, hp) in scan_hardcoded(content, ctx) {
        if let Some(token) = hp.suggestion {
            out.push_str(&content[last..start]);
            out.push_str(&token);
            last = end;
            count += 1;
        }
    }
    out.push_str(&content[last..]);
    (out, count)
}
