//! Where sources and homes live: extra and restricted homes, recorded lobes, and lobe resolution.

use super::*;

impl Paths {
    /// The additional mind homes (HOME-2): `$MIND_HOMES` (a `:`-separated list)
    /// followed by the `mind-homes` config key, each with a leading `~`
    /// expanded and made absolute, deduplicated, and never the default home.
    /// A config that will not parse contributes nothing here; the verbs that
    /// read config report the parse error themselves.
    /// With none set, the homes mind recorded for sources (`source-homes`,
    /// HOME-17) take their place.
    // spec: HOME-2 HOME-17
    pub fn extra_homes(&self) -> Vec<PathBuf> {
        let cfg = self.settings().config().ok();
        let user = self.user_homes_in(cfg.as_ref());
        if !user.is_empty() {
            return user;
        }
        let recorded = cfg.map(|c| c.source_homes).unwrap_or_default();
        self.dedup_homes(
            recorded
                .iter()
                .map(|s| PathBuf::from(s.trim()))
                .filter(|p| p.is_absolute())
                .collect(),
        )
    }

    /// The extra homes the user set (HOME-2): `$MIND_HOMES`, then the
    /// `mind-homes` config key.
    pub fn user_homes(&self) -> Vec<PathBuf> {
        self.user_homes_in(self.settings().config().ok().as_ref())
    }

    pub(super) fn user_homes_in(&self, cfg: Option<&Config>) -> Vec<PathBuf> {
        let mut raw: Vec<PathBuf> = Vec::new();
        if let Some(v) = Env.mind_homes() {
            raw.extend(
                std::env::split_paths(&v)
                    .map(|p| p.to_string_lossy().into_owned())
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| crate::commands::expand_tilde(s.trim())),
            );
        }
        // A relative config entry is relative to the default home, where the
        // config file lives, so it names the same home from any directory.
        if let Some(cfg) = cfg {
            raw.extend(
                cfg.mind_homes
                    .iter()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| self.mind_home.join(crate::commands::expand_tilde(s.trim()))),
            );
        }
        self.dedup_homes(raw)
    }

    pub(super) fn dedup_homes(&self, raw: Vec<PathBuf>) -> Vec<PathBuf> {
        let default = normalize_home(&self.mind_home);
        let mut out: Vec<PathBuf> = Vec::new();
        for entry in raw {
            let home = normalize_home(&entry);
            if home != default && !out.contains(&home) {
                out.push(home);
            }
        }
        out
    }

    /// Whether the user set extra homes (`MIND_HOMES` or `mind-homes`,
    /// HOME-2). Then a home and a lobe must be among the allowed homes
    /// (HOME-17, LOBE-2); otherwise any home and lobe directory may be used.
    pub fn homes_restricted(&self) -> bool {
        !self.user_homes().is_empty()
    }

    /// Record `home`, where `source` is being written, in the `source-homes`
    /// config key (HOME-17) so every later run reads it, and call it out. A
    /// home already allowed is left alone.
    // spec: HOME-17
    pub fn record_source_home(&self, source: &str, home: &Path) -> Result<()> {
        let home = normalize_home(home);
        if home == normalize_home(&self.mind_home) || self.extra_homes().contains(&home) {
            return Ok(());
        }
        if self.homes_restricted() {
            return Err(MindError::HomeNotAllowed {
                home: home.display().to_string(),
                origin: format!("the home of {}", crate::sanitize::strip_ansi(source)),
                why: self.restricted_why(),
            });
        }
        let mut cfg = self.settings().config()?;
        cfg.source_homes.push(home.display().to_string());
        self.settings().save_config(&cfg)?;
        let out = crate::render::ctx();
        let line = format!(
            "{} is melded into {}, a new mind home, recorded under source-homes in {}",
            crate::sanitize::strip_ansi(source),
            crate::sanitize::display_path(&home),
            crate::sanitize::display_path(&self.config_file())
        );
        crate::render::note(format!("{} {}", out.warn(), out.bold(&line)));
        Ok(())
    }

    /// The lobes recorded under `known-lobes` (LIFE-61), normalized. Only
    /// absolute entries are read.
    // spec: LIFE-61
    pub fn known_lobes(&self) -> Vec<PathBuf> {
        let cfg = self.settings().config().ok();
        cfg.map(|c| c.known_lobes)
            .unwrap_or_default()
            .iter()
            .map(|s| PathBuf::from(s.trim()))
            .filter(|p| p.is_absolute())
            .map(|p| normalize_home(&p))
            .collect()
    }

    /// Record `lobe`, the lobe of `source`, under `known-lobes` (LIFE-61)
    /// before an install links into it. This applies only to a source in an
    /// extra home: recovery reads a default-home source's lobe directly.
    /// A lobe that is already configured or recorded is left alone.
    // spec: LIFE-61
    pub fn record_known_lobe(&self, source: &str, lobe: &Path) -> Result<()> {
        if normalize_home(&self.home_of(source)) == normalize_home(&self.mind_home) {
            return Ok(());
        }
        let lobe = normalize_home(lobe);
        if self.known_lobes().contains(&lobe)
            || self
                .agent_homes()?
                .iter()
                .any(|l| normalize_home(&l.path) == lobe)
        {
            return Ok(());
        }
        let mut cfg = self.settings().config()?;
        cfg.known_lobes.push(lobe.display().to_string());
        self.settings().save_config(&cfg)
    }

    pub(super) fn restricted_why(&self) -> String {
        format!(
            "with MIND_HOMES or the `mind-homes` config key set, the allowed homes are {} (add it to MIND_HOMES or the `mind-homes` config key)",
            self.allowed_list()
        )
    }

    /// Every allowed mind home: the default first, then [`Self::extra_homes`].
    // spec: HOME-1 HOME-2
    pub fn all_homes(&self) -> Vec<PathBuf> {
        let mut homes = vec![self.mind_home.clone()];
        homes.extend(self.extra_homes());
        homes
    }

    /// [`Self::allowed_home`] for a `mind-home` written in a `mind.toml`, which
    /// must be absolute or start with `~`: a relative one would name another
    /// home from each directory `mind` runs in.
    // spec: HOME-5 HOME-10
    pub fn declared_home(&self, declared: &str, origin: &str) -> Result<Option<PathBuf>> {
        if !crate::commands::expand_tilde(declared.trim()).is_absolute() {
            return Err(MindError::HomeNotAllowed {
                home: declared.to_string(),
                origin: origin.to_string(),
                why: "it is not an absolute path or one starting with ~".to_string(),
            });
        }
        self.allowed_home(declared, origin)
    }

    /// Resolve a requested mind home (`meld --home`, or through
    /// [`Self::declared_home`] a `mind-home`) (HOME-4, HOME-17). `None` when it
    /// is the default home, `Some(home)` for an extra home or, with no extra
    /// homes set by the user, any other free directory (HOME-17); an error
    /// naming the reason otherwise.
    // spec: HOME-4 HOME-5 HOME-17
    pub fn allowed_home(&self, requested: &str, origin: &str) -> Result<Option<PathBuf>> {
        let refuse = |home: String, why: String| MindError::HomeNotAllowed {
            home,
            origin: origin.to_string(),
            why,
        };
        if requested.trim().is_empty() {
            return Err(refuse(requested.to_string(), "it is empty".to_string()));
        }
        let home = normalize_home(&crate::commands::expand_tilde(requested.trim()));
        if home == normalize_home(&self.mind_home) {
            return Ok(None);
        }
        if self.extra_homes().contains(&home) {
            return Ok(Some(home));
        }
        if self.homes_restricted() {
            return Err(refuse(home.display().to_string(), self.restricted_why()));
        }
        let reserved = self.all_homes().iter().any(|h| {
            let h = normalize_home(h);
            ["store", "sources", ".tmp"]
                .iter()
                .any(|d| home.starts_with(h.join(d)))
        });
        if reserved {
            return Err(refuse(
                home.display().to_string(),
                "it lies under a mind home's store, sources, or .tmp".to_string(),
            ));
        }
        let mut lobes: Vec<PathBuf> = self
            .agent_homes()
            .map(|ls| ls.into_iter().map(|l| l.path).collect())
            .unwrap_or_default();
        lobes.extend(self.default_lobe_path().ok());
        if lobes.iter().any(|l| home.starts_with(normalize_home(l))) {
            return Err(refuse(
                home.display().to_string(),
                "it is a lobe or lies under one".to_string(),
            ));
        }
        // A directory holding something else (`~`, a project) is not taken
        // over: a new home is missing, empty, or already a mind tree.
        if let Ok(mut entries) = std::fs::read_dir(&home)
            && entries.next().is_some()
            && !home.join("sources.json").exists()
            && !home.join("manifest.json").exists()
        {
            return Err(refuse(
                home.display().to_string(),
                "it is a directory with other contents, not a mind home".to_string(),
            ));
        }
        Ok(Some(home))
    }

    pub(super) fn allowed_list(&self) -> String {
        self.all_homes()
            .iter()
            .map(|h| h.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The root a source's clone and store copies live under: its recorded
    /// extra home (HOME-6), else the default home.
    // spec: HOME-6
    pub fn home_of(&self, source: &str) -> PathBuf {
        self.source_home(source)
            .unwrap_or_else(|| self.mind_home.clone())
    }

    /// Resolve a source lobe (LOBE-2): a leading `~` is expanded and a
    /// relative path is taken against the source's home. It may not be a mind
    /// home or lie under one's `store`, `sources`, or `.tmp`. When extra mind
    /// homes are set (`MIND_HOMES` or `mind-homes`, not `source-homes`), it
    /// must also lie under an allowed home; otherwise it may be any
    /// directory. `origin` names where it was given, for the
    /// `lobe-not-allowed` message.
    // spec: LOBE-2
    pub fn resolve_lobe(&self, source: &str, declared: &str, origin: &str) -> Result<PathBuf> {
        self.resolve_lobe_in(&self.home_of(source), declared, origin)
    }

    /// [`Self::resolve_lobe`] against mind home `home`: for a `--lobe` checked
    /// before the source is in the home given with it (`--home`).
    pub fn resolve_lobe_in(&self, home: &Path, declared: &str, origin: &str) -> Result<PathBuf> {
        let refuse = |why: String| MindError::LobeNotAllowed {
            lobe: declared.to_string(),
            origin: origin.to_string(),
            why,
        };
        let trimmed = declared.trim();
        if trimmed.is_empty() {
            return Err(refuse("it is empty".to_string()));
        }
        let expanded = crate::commands::expand_tilde(trimmed);
        let lobe = normalize_home(&home.join(expanded));
        // The source's own home counts even before it is recorded (HOME-17).
        let mut homes: Vec<PathBuf> = self.all_homes().iter().map(|h| normalize_home(h)).collect();
        homes.push(normalize_home(home));
        let reserved = homes.iter().any(|home| {
            lobe == *home
                || ["store", "sources", ".tmp"]
                    .iter()
                    .any(|d| lobe.starts_with(home.join(d)))
        });
        if reserved {
            return Err(refuse(
                "it is a mind home, or lies under one's store, sources, or .tmp".to_string(),
            ));
        }
        if self.homes_restricted() && self.lobe_outside_homes(&lobe) {
            return Err(refuse(format!(
                "with MIND_HOMES or the `mind-homes` config key set, a lobe must lie under an allowed mind home ({})",
                self.allowed_list()
            )));
        }
        Ok(lobe)
    }

    /// Whether a resolved lobe lies under none of the allowed mind homes
    /// (LOBE-8): the install confirmation calls it out.
    pub fn lobe_outside_homes(&self, lobe: &Path) -> bool {
        !self
            .all_homes()
            .iter()
            .any(|h| lobe.starts_with(normalize_home(h)))
    }

    /// The lobe `source` installs into in place of the default lobe (LOBE-3):
    /// the consumer's `--lobe` (LOBE-7), else the `[source] lobe` of its
    /// last-scanned `mind.toml`, or `None` when neither names one.
    // spec: LOBE-1 LOBE-2 LOBE-7
    pub fn source_lobe(&self, source: &str) -> Result<Option<PathBuf>> {
        if let Some(d) = self.consumer_lobe_decl(source) {
            return self
                .resolve_lobe(source, &d, &lobe_origin(source, true))
                .map(Some);
        }
        self.source_lobe_decl(source)
            .map(|d| self.resolve_lobe(source, &d, &lobe_origin(source, false)))
            .transpose()
    }

    /// [`Self::source_lobe`], unless a managed policy's lobe lock (POL-40)
    /// overrides it (LOBE-4): the lobe the source's items belong in.
    // spec: LOBE-4
    pub fn effective_source_lobe(&self, source: &str) -> Result<Option<PathBuf>> {
        let Some(root) = self.source_lobe(source)? else {
            return Ok(None);
        };
        if self.settings().policy()?.is_some_and(|p| p.lobes_lock()) {
            return Ok(None);
        }
        Ok(Some(root))
    }

    /// The default lobe (`~/.claude`, or what a variable names in its place,
    /// [`Self::resolve`]) as an absolute path.
    pub fn default_lobe_path(&self) -> Result<PathBuf> {
        make_absolute(self.claude_home.clone())
    }

    /// The lobes an item of `source` links into (LOBE-3): [`Self::agent_homes`]
    /// with the default lobe replaced by the source's own `lobe`, when it
    /// declares one. Every other lobe stays. A `--local` scope (HARN-20) and a
    /// managed policy's lobe lock (POL-40) are left as they are.
    // spec: LOBE-3 LOBE-4
    pub fn agent_homes_for(&self, source: &str) -> Result<Vec<Lobe>> {
        let homes = self.agent_homes()?;
        if local_lobe_override().is_some() {
            return Ok(homes);
        }
        let Some(root) = self.effective_source_lobe(source)? else {
            return Ok(homes);
        };
        self.agent_homes_with_lobe(homes, root)
    }

    /// `homes` with the default lobe replaced by `root` (LOBE-3), which
    /// admits every kind and comes first.
    pub fn agent_homes_with_lobe(&self, homes: Vec<Lobe>, root: PathBuf) -> Result<Vec<Lobe>> {
        let default = normalize_home(&self.default_lobe_path()?);
        let mut out = vec![Lobe::all_kinds(root)];
        out.extend(
            homes
                .into_iter()
                .filter(|l| normalize_home(&l.path) != default),
        );
        Ok(dedup_lobes(out))
    }
}
