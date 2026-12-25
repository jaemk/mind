//! The agent homes: default lobes, presets, detection, and atomic writes.

use super::*;

/// The lobes a managed policy names.
pub struct PolicyLobes {
    /// Whether they are the only ones in effect (POL-40).
    pub locked: bool,
    pub homes: Vec<Lobe>,
}

/// The file a write to `target` changes: what a symlink leads to, whether or
/// not that exists yet, else `target` itself.
// spec: STO-100
fn written_through(target: &Path) -> Result<PathBuf> {
    if !target.is_symlink() {
        return Ok(target.to_path_buf());
    }
    match std::fs::canonicalize(target) {
        Ok(real) => Ok(real),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let link = std::fs::read_link(target).map_err(|e| MindError::io(target, e))?;
            Ok(target
                .parent()
                .map_or_else(|| link.clone(), |d| d.join(&link)))
        }
        Err(e) => Err(MindError::io(target, e)),
    }
}

impl Paths {
    /// The default link target for an item, relative to an agent home, or `None`
    /// for a kind that is store-only by default (a `tool`: it carries no symlink
    /// and the harness does not discover it; items reach it by path token).
    pub fn default_link_rel(&self, kind: ItemKind, name: &str) -> Option<String> {
        let dir = kind.dir();
        match kind {
            ItemKind::Skill => Some(format!("{dir}/{name}")),
            // spec: CMD-5 -- a command links like an agent or rule, under its
            // effective name, so a prefixed command reads as `/<prefix>:<name>`.
            ItemKind::Agent | ItemKind::Rule | ItemKind::Command => {
                Some(format!("{dir}/{name}.md"))
            }
            // spec: WF-10 -- a workflow links as `workflows/<effective_name>.js`.
            // The extension is exactly `.js` and the harness compares it
            // case-sensitively (WF-3), so a file installed under any other
            // spelling would never load.
            ItemKind::Workflow => Some(format!("{dir}/{name}.js")),
            // spec: RES-6
            ItemKind::Tool | ItemKind::Resource => None,
        }
    }

    /// The agent homes items are linked into. Without a managed policy this is,
    /// in order: `$MIND_AGENT_HOMES` (a `:`-separated path list), else `lobes`
    /// from `~/.mind/config.toml`, else `[claude_home]`.
    ///
    /// When a managed policy is in effect:
    /// - `[lobes].lock = true` (POL-40): the effective homes are exactly
    ///   `[lobes].targets`; `$MIND_AGENT_HOMES` and config `lobes` are ignored.
    ///   An empty `targets` under a lock falls back to the default (`claude_home`).
    /// - `[lobes].lock = false` (POL-41): `[lobes].targets` is a base set that is
    ///   unioned with the user's normally-resolved homes (deduped; targets first).
    ///
    /// A leading `~` is expanded, and a relative path is resolved to absolute
    /// against the current directory, so the link paths recorded in the manifest
    /// never depend on the working directory at a later uninstall.
    ///
    /// Each returned [`Lobe`] carries its `kinds` filter (HARN-1): config entries
    /// carry the filter they declared; `$MIND_AGENT_HOMES` entries and managed
    /// policy targets resolve to `kinds: None` (all kinds), preserving current
    /// behavior. Lobes are deduplicated by path (first-seen kinds win).
    pub fn agent_homes(&self) -> Result<Vec<Lobe>> {
        // spec: HARN-20 -- an active `--local` scope narrows the fan-out to the
        // single project lobe it holds. That lobe was drawn from this same
        // effective set by `detect_local_lobe` before the scope was set (the
        // override is None during detection), so returning it here is a subset of
        // the normally-resolved homes and does not bypass managed-policy filtering.
        if let Some(lobe) = local_lobe_override() {
            return Ok(vec![lobe]);
        }
        // Compute the user's normal homes (pre-policy).
        let user_homes: Vec<Lobe> = {
            let mut h: Vec<Lobe> = Vec::new();
            if let Some(raw) = Env.agent_homes() {
                // Env-var homes are all-kinds (HARN-2): they preserve the
                // pre-feature behavior of `$MIND_AGENT_HOMES`.
                let parsed = raw
                    .to_string_lossy()
                    .split(':')
                    .filter(|p| !p.is_empty())
                    .map(|p| Ok(Lobe::all_kinds(absolute_home(p)?)))
                    .collect::<Result<Vec<_>>>()?;
                if !parsed.is_empty() {
                    h = parsed;
                }
            }
            if h.is_empty() {
                let configured = self.settings().config()?.lobes;
                if !configured.is_empty() {
                    h = configured
                        .iter()
                        .map(|e| {
                            Ok(Lobe {
                                path: absolute_home(e.path())?,
                                kinds: e.kinds().map(<[ItemKind]>::to_vec),
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                }
            }
            if h.is_empty() {
                h = vec![Lobe::all_kinds(make_absolute(self.claude_home.clone())?)];
            }
            h
        };

        // Apply managed-policy lobe rules when a policy is in effect.
        // spec: POL-40
        // spec: POL-41
        match self.policy_lobes()? {
            // POL-40: locked - use exactly the policy's lobes, ignoring user homes.
            Some(policy) if policy.locked => Ok(policy.homes),
            Some(policy) => {
                // POL-41: not locked - union policy targets with user homes (targets first,
                // deduped). The whole result is deduped to collapse duplicate targets and
                // targets that equal a user home.
                // spec: POL-41
                let mut result = policy.homes;
                result.extend(user_homes);
                Ok(dedup_lobes(result))
            }
            None => {
                // POL-4 inert: no policy. Dedup by path (first-seen kinds win),
                // honoring the documented contract so two same-path config lobes
                // (e.g. the codex + universal presets both at ~/.agents) collapse
                // to one, exactly as the policy branches already do.
                Ok(dedup_lobes(user_homes))
            }
        }
    }

    /// The lobes the managed policy names, or `None` without a policy. A lock
    /// without `targets` pins the default lobe.
    // spec: POL-40 POL-41
    pub fn policy_lobes(&self) -> Result<Option<PolicyLobes>> {
        let Some(policy) = self.settings().policy()? else {
            return Ok(None);
        };
        let locked = policy.lobes_lock();
        let mut homes = policy
            .lobes_targets()
            .iter()
            .map(|p| Ok(Lobe::all_kinds(absolute_home(p)?)))
            .collect::<Result<Vec<_>>>()?;
        if locked && homes.is_empty() {
            homes.push(Lobe::all_kinds(make_absolute(self.claude_home.clone())?));
        }
        Ok(Some(PolicyLobes {
            locked,
            homes: dedup_lobes(homes),
        }))
    }

    /// The lobe a `--preset <name>` resolves to (HARN-4): the preset's lobe
    /// path (with `~` expanded to absolute, STO-16) and its kinds filter. Errors
    /// with [`MindError::UnknownPreset`] on a bad name.
    ///
    /// For `Global` presets the base is the home directory (`~`). For `Project`
    /// presets the base is the current working directory (a project-local lobe).
    pub fn preset_lobe(name: &str) -> Result<Lobe> {
        let (lobe, _preset) = resolve_lobe(None, Some(name), None)?;
        Ok(lobe)
    }

    /// Restrict the install fan-out to `lobe` for the lifetime of the returned
    /// guard (HARN-20). While the guard is held, [`Paths::agent_homes`] returns
    /// exactly `lobe`; dropping it restores the normal resolution.
    pub fn scope_to_local_lobe(lobe: Lobe) -> LocalLobeGuard {
        LOCAL_LOBE.with(|c| *c.borrow_mut() = Some(lobe));
        LocalLobeGuard(())
    }

    /// Detect the registered project lobe the current working directory sits
    /// inside (HARN-21): a configured lobe whose directory lives under the cwd
    /// (e.g. a `<project>/.windsurf` windsurf lobe, or a `<project>/<subdir>`
    /// lobe). A global home lives under `~`, not under an arbitrary project cwd,
    /// so it does not match. When several configured lobes qualify, the deepest
    /// (closest to the cwd) wins. Returns `None` when the cwd is not inside any
    /// registered project lobe, which is what makes `--local` an error there.
    ///
    /// Paths are canonicalized for the containment test so a symlinked cwd or
    /// lobe directory still matches; a path that does not exist yet falls back to
    /// its lexical form.
    ///
    /// A global home never qualifies as the project lobe an invocation is
    /// "inside", even when the containment test would otherwise match it (HARN-21:
    /// "A global home lives under `~`, not under an arbitrary project cwd, so it
    /// does not qualify"). Two things count as a global home and are excluded:
    /// - the resolved default home (`claude_home`: `~/.claude`, or what a
    ///   variable names in its place): it is always the global fan-out target
    ///   (HARN-20 says the default `~/.claude` is not written under `--local`), so
    ///   it can never be a project lobe. Without this, running `--local` from the
    ///   default home's PARENT (e.g. `$HOME`, with only `~/.claude` configured)
    ///   would see `~/.claude` satisfy `starts_with(cwd)` and be wrongly narrowed
    ///   to, instead of the install being refused.
    /// - any home-rooted lobe (a global preset such as `~/.gemini/config` or
    ///   `~/.agents`) when the cwd sits at or above `~`: its containment under the
    ///   cwd is then an artifact of the cwd being the home directory or an ancestor
    ///   of it, not of the lobe being a genuine project lobe.
    ///
    /// A real project lobe placed under `~` (e.g. `~/dev/proj/.windsurf` with cwd
    /// `~/dev/proj`) is unaffected: the cwd is below `~`, not at or above it, so
    /// the home-rooted exclusion does not fire.
    // spec: HARN-21
    pub fn detect_local_lobe(&self) -> Result<Option<Lobe>> {
        let cwd = std::env::current_dir().map_err(|e| MindError::io(".", e))?;
        let cwd_c = canonicalize_existing(&cwd);
        // The resolved default/global home: never a `--local` target (HARN-20/21).
        let global_home = make_absolute(self.claude_home.clone())?;
        let global_home_c = canonicalize_existing(&global_home);
        // The home directory, for the home-rooted global-preset exclusion below.
        // Absent (no home dir) means the exclusion is simply not applied.
        let home_c = home().ok().map(|h| canonicalize_existing(&h));
        let mut best: Option<(usize, Lobe)> = None;
        for lobe in self.agent_homes()? {
            // A registered project lobe often does not exist on disk yet (it is
            // created on the first link into it), so `Path::canonicalize` would
            // fail and leave the path unresolved. Resolve the deepest existing
            // ancestor instead, so a symlinked ancestor (e.g. macOS `/var` ->
            // `/private/var`) matches the likewise-resolved cwd.
            let lp = canonicalize_existing(&lobe.path);
            if lp == cwd_c || !lp.starts_with(&cwd_c) {
                continue;
            }
            // Exclude the default/global home outright (HARN-21).
            if lp == global_home_c {
                continue;
            }
            // Exclude a home-rooted global lobe when the cwd is at or above `~`:
            // the match is only an artifact of the cwd sitting at/above home.
            if let Some(home_c) = &home_c
                && lp.starts_with(home_c)
                && home_c.starts_with(&cwd_c)
            {
                continue;
            }
            let depth = lp.components().count();
            if best.as_ref().is_none_or(|(d, _)| depth > *d) {
                best = Some((depth, lobe));
            }
        }
        Ok(best.map(|(_, l)| l))
    }

    /// The base directory detection scans under (HARN-5): `$MIND_DETECT_HOME` if
    /// set (so tests stay hermetic without mutating process HOME), else the home
    /// directory.
    pub fn detect_base() -> Result<PathBuf> {
        match Env.detect_home() {
            Some(p) => Ok(p),
            None => home(),
        }
    }

    /// Report which known harness preset dirs exist under the detection base
    /// (HARN-5). A preset is reported when its marker dir exists; each entry is
    /// the preset name and the [`Lobe`] (path under the base, plus kinds) to add.
    /// Detection never mutates config on its own; the caller decides.
    pub fn detect_homes() -> Result<Vec<(&'static str, Lobe)>> {
        let base = Self::detect_base()?;
        let mut found = Vec::new();
        for preset in PRESETS {
            if preset.markers.iter().any(|m| base.join(m).is_dir()) {
                found.push((
                    preset.name,
                    Lobe {
                        path: base.join(preset.rel_path),
                        kinds: Some(preset.kinds.to_vec()),
                    },
                ));
            }
        }
        Ok(found)
    }

    /// The default lobe written into a fresh config: `claude_home`, which
    /// already holds the `$MIND_DEFAULT_LOBE` / `$CLAUDE_HOME` /
    /// `$CLAUDE_CONFIG_DIR` override (CLI-170, CLI-307), spelled `~/.claude` when it is that directory. Taken from
    /// these paths and not the environment, so paths rooted elsewhere (a test's)
    /// never write a config that links into the real home.
    pub fn default_lobe(&self) -> String {
        if home().is_ok_and(|h| self.claude_home == h.join(".claude")) {
            return "~/.claude".to_string();
        }
        self.claude_home.to_string_lossy().into_owned()
    }

    /// Create `config.toml` with default values if it does not exist yet.
    pub fn ensure_config(&self) -> Result<()> {
        if !self.config_file().exists() {
            self.settings().save_config(&Config {
                lobes: vec![crate::config::LobeEntry::bare(self.default_lobe())],
                ..Default::default()
            })?;
        }
        Ok(())
    }

    /// Create the `~/.mind` scaffolding (and a default config) if absent.
    pub fn ensure_layout(&self) -> Result<()> {
        mkdir_p(&self.mind_home)?;
        mkdir_p(&self.sources_dir())?;
        mkdir_p(&self.store_dir())?;
        self.ensure_config()?;
        Ok(())
    }

    /// Write `bytes` to `target` atomically by writing a sibling temp file and
    /// renaming it over the target. Callers see either the old file or the new
    /// file, never a partial write.
    ///
    /// The temp file is placed in the same directory as `target` (required for
    /// `rename` to be atomic within one filesystem). Named
    /// `.<filename>.tmp.<pid>` so it is identifiable on crash.
    ///
    /// A `target` that is a symlink (a dotfiles checkout) is written through,
    /// and an existing file keeps its mode.
    // spec: STO-43 STO-100
    pub fn atomic_write(target: &std::path::Path, bytes: &[u8]) -> Result<()> {
        Self::atomic_write_with(target, bytes, false)
    }

    /// [`Self::atomic_write`] for a file only its owner may read: the temp file
    /// is mode 0600 on Unix before any byte is written, so the target never
    /// exists with wider permissions, even for a moment.
    pub fn atomic_write_private(target: &std::path::Path, bytes: &[u8]) -> Result<()> {
        Self::atomic_write_with(target, bytes, true)
    }

    pub(super) fn atomic_write_with(
        target: &std::path::Path,
        bytes: &[u8],
        private: bool,
    ) -> Result<()> {
        let target = &written_through(target)?;
        let dir = target
            .parent()
            .ok_or_else(|| MindError::io(target, std::io::Error::other("no parent directory")))?;
        let file_name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".into());
        let tmp_name = format!(".{}.tmp.{}", file_name, std::process::id());
        let tmp_path = dir.join(&tmp_name);

        // Write to temp and fsync it before the rename, so a crash after the
        // rename cannot leave the target pointing at an inode whose data never
        // reached disk (a truncated/zero-length manifest.json/sources.json). The
        // sync_all flushes both the file contents and its length. Clean up on error.
        use std::io::Write as _;
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create(true).truncate(true);
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt as _;
            if private {
                Some(0o600)
            } else {
                std::fs::metadata(target)
                    .ok()
                    .map(|m| m.permissions().mode() & 0o777)
            }
        };
        // The temp file is created with the final mode, so no other user can
        // open it in the moment before the `set_permissions` below and keep
        // the descriptor.
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::OpenOptionsExt as _;
            open.mode(mode);
        }
        let write_result = open
            .open(&tmp_path)
            .and_then(|mut f| {
                // On the open file, so the umask does not apply and a leftover
                // temp from a crashed run is narrowed before the new bytes go in.
                #[cfg(unix)]
                if let Some(mode) = mode {
                    use std::os::unix::fs::PermissionsExt as _;
                    f.set_permissions(std::fs::Permissions::from_mode(mode))?;
                }
                #[cfg(not(unix))]
                let _ = private;
                f.write_all(bytes)?;
                f.sync_all()
            })
            .map_err(|e| MindError::io(&tmp_path, e));
        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }

        // Rename over the target; clean up temp on error.
        std::fs::rename(&tmp_path, target).map_err(|e| {
            let _ = std::fs::remove_file(&tmp_path);
            MindError::io(target, e)
        })
    }
}
