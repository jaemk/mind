//! The registry of melded sources and its on-disk format.

use super::*;

/// The persisted registry of melded sources.
///
/// The schema version is not a field: `load` checks it on the raw bytes (STO-50,
/// STO-94) and `save` always writes `"version": 1`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default)]
    pub sources: Vec<Source>,
}

/// The `(name, entry)` pairs of a `sources.json` body, verbatim. An absent or
/// unreadable body has none.
pub(super) fn raw_entries(bytes: Option<&[u8]>) -> Vec<(String, serde_json::Value)> {
    let Some(serde_json::Value::Object(mut root)) =
        bytes.and_then(|b| serde_json::from_slice(b).ok())
    else {
        return Vec::new();
    };
    let Some(serde_json::Value::Array(sources)) = root.remove("sources") else {
        return Vec::new();
    };
    sources
        .into_iter()
        .filter_map(|s| Some((s.get("name")?.as_str()?.to_string(), s)))
        .collect()
}

/// The maximum schema version this binary can read.
pub(super) const REGISTRY_VERSION: u32 = 1;

impl Registry {
    /// Load the registry, returning an empty one if the file does not exist.
    ///
    /// Checks the schema version (STO-50), migrates any legacy
    /// `install_hook`/`install_hook_commit` pairs into `install_hooks`
    /// transparently on load (HOOK-55), and revalidates every entry's
    /// identity/prefix/pin fields, dropping (and warning about) any that fail
    /// under the current, possibly-tightened rules (STO-68).
    pub fn load(paths: &Paths) -> Result<Self> {
        // spec: HOME-3 HOME-6 -- the registry is the union of every allowed
        // home's `sources.json`, the default home first. Each source remembers
        // the home it was read from, so a save writes it back there.
        let mut reg = Self::load_file(&paths.sources_file())?;
        for src in &reg.sources {
            paths.set_source_home(&src.name, None);
        }
        for home in paths.extra_homes() {
            let extra = Self::load_file(&home.join("sources.json"))?;
            for src in extra.sources {
                if let Some(first) = reg.find(&src.name) {
                    let first_home = crate::sanitize::display_path(&paths.home_of(&first.name));
                    crate::render::scan_warn(format!(
                        "warning: source '{}' is melded in both {first_home} and {}; using the one in {first_home}",
                        crate::sanitize::strip_ansi(&src.name),
                        crate::sanitize::display_path(&home),
                    ));
                    continue;
                }
                paths.set_source_home(&src.name, Some(&home));
                reg.sources.push(src);
            }
        }
        // spec: LOBE-1 -- where each source's `lobe` is read from when no scan
        // in this run has recorded it.
        // spec: LOBE-7 -- the consumer lobes are exactly the registry's (a
        // `--lobe` in progress lives in its own scope until recorded).
        paths.clear_consumer_lobes();
        for src in &reg.sources {
            paths.set_source_clone(&src.name, &src.clone_dir(paths));
            paths.set_consumer_lobe(&src.name, src.lobe.as_deref());
        }
        Ok(reg)
    }

    fn load_file(file: &Path) -> Result<Self> {
        let file = file.to_path_buf();
        match std::fs::read(&file) {
            Ok(bytes) => {
                // spec: STO-50 STO-51 STO-94
                if let Some(found) = crate::state_version::newer_than(&bytes, REGISTRY_VERSION) {
                    return Err(MindError::StateTooNew {
                        what: "sources.json",
                        found,
                        supported: REGISTRY_VERSION,
                    });
                }
                // spec: STO-31 -- the path, so an extra home's file is told
                // apart from the default home's.
                let mut reg: Registry = serde_json::from_slice(&bytes)
                    .map_err(|e| MindError::json(file.display().to_string(), e))?;
                for src in &mut reg.sources {
                    src.migrate_legacy_hook();
                    src.migrate_empty_commit();
                }
                // spec: STO-68 DSC-102 -- drop (not hard-error) any entry that
                // fails revalidation, warning on stderr. `Registry::load` runs
                // on the TUI's poll tick too, so the warning is muted while the
                // TUI owns the terminal.
                reg.sources =
                    revalidate_sources(reg.sources, |msg: &str| crate::render::scan_warn(msg));
                // spec: STO-73 -- migrate a relative local `url` to an absolute
                // form when it still resolves, so a later `cd` cannot make an
                // already-registered local source unreachable (U40). Rewrites
                // `url` only, and only in memory here; it persists the next
                // time `Registry::save` runs, same as any other mutation.
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                for src in &mut reg.sources {
                    migrate_relative_local_url(&cwd, src);
                }
                Ok(reg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(e) => Err(MindError::io(&file, e)),
        }
    }

    /// Write each source back to its own home's `sources.json` (HOME-3). A
    /// home whose file would not change is not written at all, so a command
    /// that touches only sources in one home writes nothing in another.
    // spec: HOME-3
    pub fn save(&self, paths: &Paths) -> Result<()> {
        use crate::paths::normalize_home;
        let default = normalize_home(&paths.mind_home);
        let mut homes = vec![paths.mind_home.clone()];
        for h in paths.extra_homes() {
            homes.push(h);
        }
        for src in &self.sources {
            let h = paths.home_of(&src.name);
            if !homes
                .iter()
                .any(|x| normalize_home(x) == normalize_home(&h))
            {
                // spec: HOME-17 -- a home new to this run is recorded before
                // anything is written there, so the next run reads it.
                paths.record_source_home(&src.name, &h)?;
                homes.push(h);
            }
        }
        // spec: HOME-3 -- every home's file as it is before this save writes
        // any. An entry `load` skipped because an earlier home holds the same
        // name is written back unchanged, not dropped.
        let on_disk: Vec<Option<Vec<u8>>> = homes
            .iter()
            .map(|h| std::fs::read(h.join("sources.json")).ok())
            .collect();
        let entries: Vec<Vec<(String, serde_json::Value)>> =
            on_disk.iter().map(|b| raw_entries(b.as_deref())).collect();
        for (i, home) in homes.iter().enumerate() {
            let is_default = normalize_home(home) == default;
            let in_home = |name: &str| normalize_home(&paths.home_of(name)) == normalize_home(home);
            let mut subset: Vec<serde_json::Value> = Vec::new();
            for s in self.sources.iter().filter(|s| in_home(&s.name)) {
                subset
                    .push(serde_json::to_value(s).map_err(|e| MindError::json("sources.json", e))?);
            }
            for (name, raw) in &entries[i] {
                let shadowed = entries[..i]
                    .iter()
                    .any(|earlier| earlier.iter().any(|(n, _)| n == name));
                if shadowed && !self.find(name).is_some_and(|s| in_home(&s.name)) {
                    subset.push(raw.clone());
                }
            }
            let file = home.join("sources.json");
            // Always write the current version (STO-50).
            let versioned = serde_json::json!({
                "version": REGISTRY_VERSION,
                "sources": subset,
            });
            let json = serde_json::to_vec_pretty(&versioned)
                .map_err(|e| MindError::json("sources.json", e))?;
            match &on_disk[i] {
                Some(existing) if *existing == json => continue,
                None if subset.is_empty() => continue,
                _ => {}
            }
            if is_default {
                paths.ensure_layout()?;
            } else {
                crate::paths::mkdir_p(home)?;
            }
            Paths::atomic_write(&file, &json)?;
        }
        Ok(())
    }

    pub fn find(&self, name: &str) -> Option<&Source> {
        self.sources.iter().find(|s| s.name == name)
    }

    /// The registered source that `source` names, under its own spelling or one
    /// that differs only in letter case ([`Source::is_same_source`]).
    // spec: STO-105
    pub fn find_same(&self, source: &Source) -> Option<&Source> {
        self.find(&source.name)
            .or_else(|| self.sources.iter().find(|s| s.is_same_source(source)))
    }

    /// The registered source that `source`, an entry in the list of `curator`,
    /// names. A state from before STO-105 can hold two spellings of one repo:
    /// the one this curator manages is then its entry's.
    // spec: STO-105
    pub fn listed_by(&self, curator: &str, source: &Source) -> Option<&Source> {
        let mut managed = self
            .sources
            .iter()
            .filter(|s| s.curated_by.as_deref() == Some(curator) && s.is_same_source(source));
        let first = managed.next();
        first
            .into_iter()
            .chain(managed)
            .find(|s| s.name == source.name)
            .or(first)
            .or_else(|| self.find_same(source))
    }

    /// `source` under the identity it is registered with, so a later lookup by
    /// name finds it. Unchanged when it is not registered.
    // spec: STO-105
    pub fn as_registered(&self, mut source: Source) -> Source {
        if let Some(registered) = self.find_same(&source) {
            source.host.clone_from(&registered.host);
            source.owner.clone_from(&registered.owner);
            source.repo.clone_from(&registered.repo);
            source.name.clone_from(&registered.name);
        }
        source
    }

    /// The indices of the sources a `selector` names as a filter: the one with
    /// exactly that name, else each one it matches by trailing suffix or as a
    /// glob. Naming none is an error.
    // spec: CLI-231 CLI-320
    pub fn select(&self, selector: &str) -> Result<Vec<usize>> {
        if let Some(i) = self.sources.iter().position(|s| s.name == selector) {
            return Ok(vec![i]);
        }
        crate::resolve::validate_source_selector(selector)?;
        let matched = self.positions(|s| crate::resolve::source_matches_glob(&s.name, selector));
        if matched.is_empty() {
            return Err(self.not_found(selector));
        }
        Ok(matched)
    }

    /// The index of the one source `name` names as a ref: the one with exactly
    /// that name, else the only one with that trailing suffix.
    // spec: CLI-20 CLI-320
    pub fn select_one(&self, name: &str) -> Result<usize> {
        if let Some(i) = self.sources.iter().position(|s| s.name == name) {
            return Ok(i);
        }
        let matched = self.positions(|s| crate::resolve::source_matches(&s.name, name));
        match matched.as_slice() {
            [] => Err(self.not_found(name)),
            [only] => Ok(*only),
            many => Err(MindError::AmbiguousSource {
                query: name.to_string(),
                candidates: many
                    .iter()
                    .map(|i| crate::sanitize::strip_ansi(&self.sources[*i].name))
                    .collect(),
            }),
        }
    }

    fn positions(&self, matches: impl Fn(&Source) -> bool) -> Vec<usize> {
        let matching = self.sources.iter().enumerate().filter(|(_, s)| matches(s));
        matching.map(|(i, _)| i).collect()
    }

    /// The error for a `selector` that matches no source. It suggests the
    /// sources whose repo it matches, melded under a namespace or as an item
    /// link: `agents` for `github.com/owner/agents@jk`.
    // spec: CLI-291
    pub fn not_found(&self, selector: &str) -> MindError {
        MindError::SourceNotFound {
            name: selector.to_string(),
            near: self
                .sources
                .iter()
                .filter(|s| crate::resolve::source_matches_glob(&s.base_identity(), selector))
                .map(|s| crate::sanitize::strip_ansi(&s.name))
                .take(3)
                .collect(),
        }
    }

    /// Whether `home`'s own `sources.json` lists `name`, whether or not `load`
    /// used that entry (HOME-3: a shadowed copy is kept in its file).
    pub fn home_lists(home: &Path, name: &str) -> bool {
        let bytes = std::fs::read(home.join("sources.json")).ok();
        raw_entries(bytes.as_deref()).iter().any(|(n, _)| n == name)
    }
}
