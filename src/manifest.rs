//! The installed-item manifest: what `mind` has placed into `~/.claude`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::discovery::catalog::CatalogItem;
use crate::error::{MindError, Result};
use crate::kind::ItemKind;
use crate::paths::Paths;
use crate::sanitize::ItemKey;
use crate::source::RecordedHook;

/// `serde` shim so [`ItemKind`] round-trips through JSON as a lowercase string.
mod kind_serde {
    use super::ItemKind;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(kind: &ItemKind, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(kind.as_str())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ItemKind, D::Error> {
        let raw = String::deserialize(d)?;
        ItemKind::parse(&raw).ok_or_else(|| D::Error::custom(format!("unknown item kind '{raw}'")))
    }
}

/// A single installed item, as recorded in the manifest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledItem {
    #[serde(with = "kind_serde")]
    pub kind: ItemKind,
    /// The effective installed name (possibly prefixed); also the manifest key.
    pub name: String,
    /// The bare source name. With `source`, `kind`, and `plugin`, this is the
    /// item's stable identity, which survives a namespace/prefix change
    /// ([`InstalledItem::is_install_of`]).
    pub bare_name: String,
    /// The source `name` this item came from.
    pub source: String,
    /// The plugin that offers the item, for a plugin in the repo of a
    /// marketplace. Omitted for any other item, and absent for items installed
    /// before it was recorded.
    // spec: MKT-23 STO-21
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// The source commit it was installed from.
    pub commit: String,
    /// Content hash of the *source* content (for drift / upgrade detection).
    pub hash: String,
    /// Store copy location, relative to `~/.mind` (the file registry).
    pub store: String,
    /// Absolute symlink paths created for this item, one per agent home.
    pub links: Vec<String>,
    /// One-line description captured at install time, for `recall`.
    #[serde(default)]
    pub description: Option<String>,
    /// The item's install hooks recorded as run or offered (HOOK-110). Mirrors
    /// the source-level mechanism (`RecordedHook`, HOOK-55): a hook that RAN
    /// carries `ran_at = Some(<commit it ran at>)`; a hook that was offered but
    /// skipped (a non-TTY `hooks run`) carries `ran_at = None`. Absent in a
    /// manifest written before HOOK-110 deserializes as empty, so an item
    /// installed by an older binary is treated as having no recorded runs (its
    /// install hooks are re-offered on the next `hooks run`, same as before this
    /// field existed).
    #[serde(default)]
    pub install_hooks: Vec<RecordedHook>,

    /// `requires:` entries (DEP-4) dropped at install because the item came
    /// from a single-item item-link instance, whose catalog cannot contain the
    /// sibling they name (LNK-18). Recorded so the degradation stays
    /// discoverable after the install-time warning scrolls away: `recall` shows
    /// it on the item, `introspect` reports it, and it rides in the `--json`
    /// item shape (LNK-19, STO-21). Empty (and omitted from the file) for every
    /// ordinary install, so an item installed by an older binary, or from a
    /// normal source, deserializes exactly as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped_requires: Vec<String>,

    /// The install profiles this item was installed for (PROF-20), as a
    /// member or as a closure item (PROF-6). Empty (and omitted from the file)
    /// for an item installed by name, and for every item installed before
    /// profiles existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,

    /// Set when the consumer also asked for this item by name while it carries
    /// profile reasons (PROF-20), so disabling its profiles keeps it (PROF-25).
    /// Omitted when false.
    #[serde(default, skip_serializing_if = "crate::source::is_false")]
    pub explicit: bool,

    /// The release version `commit` resolved from, when the source is
    /// version-pinned (VER-60), so `upgrade` can show the version delta.
    /// Omitted for any other pin, and for items installed before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,

    /// The source lobe this item was linked into in place of the default lobe
    /// (LOBE-5), as an absolute path; `None` when its source had none. What
    /// `upgrade` compares against the source's lobe now to tell the links
    /// moved. Omitted when `None`, and absent for items installed before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lobe: Option<String>,
}

impl InstalledItem {
    /// Whether this is an install of the catalog item `item`, under whatever
    /// name: the same source, kind, and bare name, and the same plugin of a
    /// marketplace. An item of another plugin is another item, even when it is
    /// the only one left with that name.
    ///
    /// The plugin does not have to match when the installed name does (the
    /// source changed how it lists the item), nor when none is recorded and the
    /// installed name is what the item's would be with or without its plugin's
    /// own part (an older `mind` installed it, or the source has since become a
    /// marketplace).
    // spec: MKT-23 LIFE-10
    pub fn is_install_of(&self, item: &CatalogItem) -> bool {
        if self.source != item.source || self.kind != item.kind || self.bare_name != item.name {
            return false;
        }
        if self.plugin == item.plugin || self.name == item.effective_name() {
            return true;
        }
        let (None, Some(plugin)) = (&self.plugin, &item.plugin) else {
            return false;
        };
        let installed = self
            .name
            .strip_suffix(&self.bare_name)
            .map_or("", |p| p.trim_end_matches(':'));
        let own = |prefix: &str| prefix.rsplit(':').next() == Some(plugin.as_str());
        if own(installed) {
            return true;
        }
        let prefix = item.prefix.as_deref().unwrap_or_default();
        let outer = if own(prefix) {
            prefix[..prefix.len() - plugin.len()].trim_end_matches(':')
        } else {
            prefix
        };
        installed == outer
    }

    /// Whether `later` is this item after an upgrade, under whatever name.
    // spec: MKT-23
    pub fn is_same_item(&self, later: &InstalledItem) -> bool {
        self.source == later.source
            && self.kind == later.kind
            && self.bare_name == later.bare_name
            && (self.plugin == later.plugin || self.plugin.is_none() || self.name == later.name)
    }

    /// The item of `catalog` this is an install of. Where an item of the
    /// same name and a renamed one both could be, it is the first.
    // spec: MKT-23
    pub fn in_catalog<'a>(&self, catalog: &'a [CatalogItem]) -> Option<&'a CatalogItem> {
        best_match(catalog.iter().filter(|c| self.is_install_of(c)), |c| {
            c.effective_name() == self.name
        })
    }

    /// Whether this item was asked for by name (PROF-20): it carries no profile
    /// reason at all, or it was marked explicit on top of them. An explicit
    /// item is never removed by disabling a profile (PROF-25).
    pub fn is_explicit(&self) -> bool {
        self.profiles.is_empty() || self.explicit
    }

    /// Manifest key, using the effective installed name, e.g. `skill:jk:review`.
    ///
    /// Returns an [`ItemKey`] (DSC-95): the installed name is source-derived
    /// and can carry ANSI/control/bidi code points, so the raw and display
    /// readings are distinct types. `.as_str()` for identity (map/set lookups,
    /// the manifest key, path composition); `.display()` at every
    /// human/`--json` print site -- `ItemKey` has no `Display`, so passing it
    /// straight to `println!`/`format!` is a compile error.
    pub fn key(&self) -> ItemKey {
        ItemKey::new(format!("{}:{}", self.kind.as_str(), self.name))
    }

    /// Convenience for [`ItemKey::display`] on `self.key()` (DSC-95).
    pub fn display_key(&self) -> String {
        self.key().display()
    }

    /// A display copy with every source-controlled string sanitized (DSC-95).
    /// Serialize this (not `self`) into a `--json` document so a bidi/ANSI bare
    /// name -- which `name`, `bare_name`, `store`, and each `link` embed -- cannot
    /// ride the document to a terminal (serde escapes ESC but not a bidi
    /// override). The persisted manifest is untouched; this is display-only.
    ///
    /// `install_hooks[].command` is sanitized too (CLI-232): it is fully
    /// source-controlled shell text (the source declared it; HOOK-110 records
    /// it verbatim as offered/run), and `recall <item> --json` serializes this
    /// copy -- a richer payload than the bare name this function was
    /// originally written to defuse, so leaving it out of `s(...)` would have
    /// been an asymmetry inside the very function meant to close DSC-95's gaps.
    /// `ran_at` (a commit hash) is not source-*controlled* text in the same
    /// sense and is left as-is.
    pub fn sanitized_for_display(&self) -> InstalledItem {
        let s = |v: &str| crate::sanitize::strip_ansi(v);
        InstalledItem {
            kind: self.kind,
            name: s(&self.name),
            bare_name: s(&self.bare_name),
            source: s(&self.source),
            plugin: self.plugin.as_deref().map(s),
            commit: self.commit.clone(),
            hash: self.hash.clone(),
            store: s(&self.store),
            links: self.links.iter().map(|l| s(l)).collect(),
            description: self.description.as_deref().map(s),
            install_hooks: self
                .install_hooks
                .iter()
                .map(|h| crate::source::RecordedHook {
                    command: s(&h.command),
                    ran_at: h.ran_at.clone(),
                })
                .collect(),
            // A dropped entry is raw `requires:` frontmatter text (LNK-19), so
            // it is source-controlled exactly like `description` and is
            // sanitized on the same terms.
            dropped_requires: self.dropped_requires.iter().map(|e| s(e)).collect(),
            // Profile names pass PROF-2 before they are recorded, so they are
            // safe to print as-is.
            profiles: self.profiles.clone(),
            explicit: self.explicit,
            version: self.version.as_deref().map(s),
            lobe: self.lobe.as_deref().map(s),
        }
    }
}

/// The first of `matches` that is `exact`, else the first.
fn best_match<T: Copy>(matches: impl Iterator<Item = T>, exact: impl Fn(T) -> bool) -> Option<T> {
    let mut first = None;
    for m in matches {
        if exact(m) {
            return Some(m);
        }
        first = first.or(Some(m));
    }
    first
}

/// Source, kind, and bare name: the identity all but a marketplace's items have
/// to themselves.
type Identity<'a> = (&'a str, ItemKind, &'a str);

/// A catalog by identity, for looking up many installed items in it
/// ([`InstalledItem::in_catalog`]).
pub struct CatalogIndex<'a> {
    items: Vec<&'a CatalogItem>,
    by_identity: HashMap<Identity<'a>, Vec<usize>>,
}

impl<'a> CatalogIndex<'a> {
    pub fn new(items: impl IntoIterator<Item = &'a CatalogItem>) -> Self {
        let items: Vec<&CatalogItem> = items.into_iter().collect();
        let mut by_identity: HashMap<Identity, Vec<usize>> = HashMap::new();
        for (i, c) in items.iter().enumerate() {
            by_identity
                .entry((&c.source, c.kind, &c.name))
                .or_default()
                .push(i);
        }
        CatalogIndex { items, by_identity }
    }

    /// The position in the catalog of the item `installed` is an install of.
    // spec: MKT-23
    pub fn position(&self, installed: &InstalledItem) -> Option<usize> {
        let identity: Identity = (&installed.source, installed.kind, &installed.bare_name);
        best_match(
            self.by_identity
                .get(&identity)
                .into_iter()
                .flatten()
                .copied()
                .filter(|&i| installed.is_install_of(self.items[i])),
            |i| self.items[i].effective_name() == installed.name,
        )
    }

    pub fn get(&self, installed: &InstalledItem) -> Option<&'a CatalogItem> {
        self.position(installed).map(|i| self.items[i])
    }
}

/// An installed item, and the one catalog item it is an install of. An install
/// that does not record its plugin matches the item of that name in each plugin
/// of a marketplace, and is still one install.
#[derive(Clone, Copy)]
pub struct Install<'a> {
    pub item: &'a InstalledItem,
    /// `None` when the catalog does not have it.
    of: Option<&'a CatalogItem>,
}

impl<'a> Install<'a> {
    pub fn new(item: &'a InstalledItem, catalog: &CatalogIndex<'a>) -> Self {
        let of = catalog.get(item);
        Install { item, of }
    }

    /// Whether this is an install of `item`, under whatever name.
    // spec: MKT-23
    pub fn is_of(&self, item: &CatalogItem) -> bool {
        self.item.is_install_of(item) && self.of.is_none_or(|of| of.plugin == item.plugin)
    }
}

/// The installed items by identity, for looking up the items of a catalog in
/// them.
pub struct InstalledIndex<'a> {
    manifest: &'a Manifest,
    by_identity: HashMap<Identity<'a>, Vec<Install<'a>>>,
}

impl<'a> InstalledIndex<'a> {
    /// `catalog` has every item of the sources to look items up of.
    pub fn new(manifest: &'a Manifest, catalog: impl IntoIterator<Item = &'a CatalogItem>) -> Self {
        let catalog = CatalogIndex::new(catalog);
        let mut by_identity: HashMap<Identity, Vec<Install>> = HashMap::new();
        for m in manifest.items.values() {
            by_identity
                .entry((&m.source, m.kind, &m.bare_name))
                .or_default()
                .push(Install::new(m, &catalog));
        }
        InstalledIndex {
            manifest,
            by_identity,
        }
    }

    /// The install of `item`, under whatever name.
    pub fn get(&self, item: &CatalogItem) -> Option<&'a InstalledItem> {
        let identity: Identity = (&item.source, item.kind, &item.name);
        best_match(
            self.by_identity
                .get(&identity)
                .into_iter()
                .flatten()
                .filter(|install| install.is_of(item))
                .map(|install| install.item),
            |m| m.name == item.effective_name(),
        )
    }

    /// The install that makes `item` count as installed for `learn`: its own,
    /// under whatever name, else the one of another source that has its name.
    // spec: DEP-23 CLI-275 CLI-321
    pub fn holder(&self, item: &CatalogItem) -> Option<&'a InstalledItem> {
        self.get(item)
            .or_else(|| self.manifest.items.get(item.key().as_str()))
    }
}

/// The persisted set of installed items, keyed by `kind:name`.
///
/// The `version` field (STO-50) carries the schema version. A reader that finds
/// a version greater than `MANIFEST_VERSION` fails with `StateTooNew`. A missing
/// field is treated as version 1 for backward compatibility with pre-version files.
#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    /// Schema version (STO-50). Absent => 1 (backward compatibility).
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub items: std::collections::BTreeMap<String, InstalledItem>,
}

/// The maximum schema version this binary can read.
const MANIFEST_VERSION: u32 = 1;

type ManifestWrite = (std::path::PathBuf, Vec<u8>, bool, std::path::PathBuf);

/// Where each home's manifest journal is, whether or not one is there.
pub(crate) fn manifest_journal_files(paths: &Paths) -> Vec<std::path::PathBuf> {
    std::iter::once(paths.mind_home.clone())
        .chain(paths.extra_homes())
        .map(|home| crate::paths::normalize_home(&home).join(".manifest-journal.json"))
        .collect()
}

/// Recover interrupted per-home manifest saves while holding state locks.
pub(crate) fn recover_manifest_journal(paths: &Paths) -> Result<()> {
    for file in manifest_journal_files(paths) {
        recover_one_manifest_journal(&file)?;
    }
    Ok(())
}

/// Check the manifest bytes a journal would publish (STO-87, LIFE-61): a
/// manifest this binary can read.
pub(crate) fn check_journal_payload(contents: &[u8]) -> std::result::Result<(), String> {
    // spec: STO-94
    if let Some(found) = crate::state_version::newer_than(contents, MANIFEST_VERSION) {
        return Err(format!(
            "the recorded manifest uses schema version {found} but this mind only supports up to version {MANIFEST_VERSION}; run `mind evolve`"
        ));
    }
    serde_json::from_slice::<Manifest>(contents)
        .map(drop)
        .map_err(|error| format!("the recorded manifest is invalid: {error}"))
}

/// A journal that fails validation (STO-87): fail closed, keep the file.
fn invalid_journal(file: &std::path::Path, reason: impl ToString) -> MindError {
    MindError::ManifestJournal {
        path: file.to_path_buf(),
        reason: reason.to_string(),
    }
}

fn recover_one_manifest_journal(file: &std::path::Path) -> Result<()> {
    let Some(mut journal) = crate::transaction::open_journal(file, invalid_journal)? else {
        return Ok(());
    };
    // A journal may authorize writes only to the manifest in its own home.
    // In particular, a shared extra home cannot authorize changes to another
    // configured home even if both are locked by this process.
    let allowed = file
        .parent()
        .expect("journal has a home")
        .join("manifest.json");
    if journal.intents.len() > 1 {
        return Err(invalid_journal(
            file,
            "the journal records more than one operation",
        ));
    }
    for intent in &mut journal.intents {
        let crate::transaction::Intent::Manifest {
            destination,
            contents,
            ..
        } = intent
        else {
            return Err(invalid_journal(
                file,
                "the journal records a non-manifest operation",
            ));
        };
        if crate::paths::normalize_home(destination) != allowed {
            return Err(invalid_journal(
                file,
                format!(
                    "destination '{}' is not this home's manifest",
                    destination.display()
                ),
            ));
        }
        // Older saves could have recorded a relative destination. Once it is
        // validated against this journal's own home, replay it in normalized
        // form so a stranded journal can be recovered too.
        *destination = allowed.clone();
        check_journal_payload(contents).map_err(|reason| invalid_journal(file, reason))?;
    }
    if journal.decision == crate::transaction::Decision::Commit {
        journal
            .finish_prevalidated_manifests()
            .map_err(|error| crate::transaction::journal_error(file, error, invalid_journal))?;
    }
    std::fs::remove_file(file).map_err(|error| MindError::io(file, error))?;
    crate::transaction::sync_parent(file).map_err(|error| MindError::io(file, error))?;
    Ok(())
}

fn default_version() -> u32 {
    1
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest {
            version: MANIFEST_VERSION,
            items: Default::default(),
        }
    }
}

impl Manifest {
    /// Load the union of every allowed home's `manifest.json`, the default
    /// home first (HOME-3). An item in an extra home records its `store` as an
    /// absolute path (HOME-7), which is how `save` routes it back.
    // spec: HOME-3 HOME-7
    pub fn load(paths: &Paths) -> Result<Self> {
        let mut m = Self::load_file(&paths.manifest_file())?;
        for home in paths.extra_homes() {
            let extra = Self::load_file(&home.join("manifest.json"))?;
            for (key, item) in extra.items {
                if m.items.contains_key(&key) {
                    crate::render::scan_warn(format!(
                        "warning: {} is installed from more than one mind home; ignoring the one in {}",
                        crate::sanitize::strip_ansi(&key),
                        home.display()
                    ));
                    continue;
                }
                m.items.insert(key, item);
            }
        }
        Ok(m)
    }

    pub(crate) fn load_file(file: &std::path::Path) -> Result<Self> {
        let file = file.to_path_buf();
        match std::fs::read(&file) {
            Ok(bytes) => {
                // spec: STO-50 STO-51 STO-94
                if let Some(found) = crate::state_version::newer_than(&bytes, MANIFEST_VERSION) {
                    return Err(MindError::StateTooNew {
                        what: "manifest.json",
                        found,
                        supported: MANIFEST_VERSION,
                    });
                }
                // spec: STO-31 -- the path, so an extra home's file is told
                // apart from the default home's.
                serde_json::from_slice(&bytes)
                    .map_err(|e| MindError::json(file.display().to_string(), e))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Manifest::default()),
            Err(e) => Err(MindError::io(&file, e)),
        }
    }

    /// Write each item back to the manifest of the home its store copy lives
    /// in (HOME-3, HOME-7). A home whose file would not change is not written.
    // spec: HOME-3 HOME-7
    pub fn save(&self, paths: &Paths) -> Result<()> {
        let writes = self.prepare_writes(paths)?;
        if writes.is_empty() {
            return Ok(());
        }
        for (_, _, is_default, home) in &writes {
            if *is_default {
                paths.ensure_layout()?;
            } else {
                crate::paths::mkdir_p(home)?;
            }
        }
        // spec: LIFE-60 -- inside a command transaction, every home's manifest
        // commits at once with the item changes it describes.
        let manifests: Vec<(std::path::PathBuf, Vec<u8>)> = writes
            .iter()
            .map(|(file, json, _, _)| (file.clone(), json.clone()))
            .collect();
        if crate::transaction::commit_manifests(&manifests)? {
            return Ok(());
        }
        // spec: STO-87 -- otherwise each home commits separately. A journal is
        // discoverable from its own home and never grants one home authority
        // over another. An interrupted save may therefore leave later homes at
        // their previous versions.
        for (file, json, _, home) in writes {
            let journal_file = home.join(".manifest-journal.json");
            // spec: LIFE-64
            let prior =
                crate::transaction::Prior::of(&file).map_err(|e| MindError::io(&file, e))?;
            let mut journal = crate::transaction::Journal::begin(&journal_file)
                .map_err(|e| MindError::io(&journal_file, e))?;
            journal
                .record(crate::transaction::Intent::Manifest {
                    staged: file.clone(),
                    destination: file,
                    contents: json,
                    prior: Some(prior),
                })
                .map_err(|e| MindError::io(&journal_file, e))?;
            journal
                .commit()
                .map_err(|e| MindError::io(&journal_file, e))?;
            recover_one_manifest_journal(&journal_file)?;
        }
        Ok(())
    }

    /// Prepare all per-home manifest payloads before writing any of them. The
    /// caller must hold the state lock throughout.
    fn prepare_writes(&self, paths: &Paths) -> Result<Vec<ManifestWrite>> {
        use crate::paths::normalize_home;
        let default = normalize_home(&paths.mind_home);
        // An entry naming no allowed home stays in the default manifest, so a
        // save never creates a manifest outside the allowed homes.
        let extra = paths.extra_homes();
        let home_of = |item: &InstalledItem| match crate::paths::home_of_store(&item.store)
            .map(|h| normalize_home(&h))
        {
            Some(h) if extra.contains(&h) => h,
            _ => default.clone(),
        };
        let mut homes = vec![default.clone()];
        homes.extend(extra.iter().cloned());
        // Journal destinations and journal discovery must use the same
        // normalized home, including when MIND_HOME is relative.
        let file_of = |home: &std::path::Path| home.join("manifest.json");
        // spec: HOME-3 -- every home's file as it is before this save writes
        // any. An entry `load` skipped because an earlier home holds the same
        // key is written back unchanged, not dropped.
        let on_disk: Vec<Option<Vec<u8>>> = homes
            .iter()
            .map(|h| std::fs::read(file_of(h)).ok())
            .collect();
        let entries: Vec<Manifest> = on_disk
            .iter()
            .map(|b| {
                b.as_deref()
                    .and_then(|b| serde_json::from_slice(b).ok())
                    .unwrap_or_default()
            })
            .collect();
        let mut writes = Vec::new();
        for (i, home) in homes.iter().enumerate() {
            let is_default = *home == default;
            let mut subset = Manifest {
                version: self.version,
                items: self
                    .items
                    .iter()
                    .filter(|(_, it)| home_of(it) == *home)
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            };
            for (key, item) in &entries[i].items {
                let shadowed = entries[..i].iter().any(|e| e.items.contains_key(key));
                if shadowed && !subset.items.contains_key(key) {
                    subset.items.insert(key.clone(), item.clone());
                }
            }
            let file = file_of(home);
            let json = serde_json::to_vec_pretty(&subset)
                .map_err(|e| MindError::json("manifest.json", e))?;
            match &on_disk[i] {
                Some(existing) if *existing == json => continue,
                None if subset.items.is_empty() => continue,
                _ => {}
            }
            writes.push((file, json, is_default, home.clone()));
        }
        Ok(writes)
    }

    pub fn insert(&mut self, item: InstalledItem) {
        self.items.insert(item.key().into(), item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static N: AtomicU32 = AtomicU32::new(0);

    fn tmp_paths() -> (std::path::PathBuf, Paths) {
        let n = N.fetch_add(1, Ordering::SeqCst);
        let base =
            std::env::temp_dir().join(format!("mind-manifest-ver-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let paths = Paths::new(base.clone(), base.join("claude"));
        (base, paths)
    }

    /// The skill `setup` as a source offers it, and as it is installed.
    fn offered(plugin: Option<&str>, prefix: Option<&str>) -> CatalogItem {
        CatalogItem {
            kind: ItemKind::Skill,
            name: "setup".to_string(),
            source: "local/test".to_string(),
            plugin: plugin.map(str::to_string),
            prefix: prefix.map(str::to_string),
            path: std::path::PathBuf::from("/nonexistent"),
            description: None,
            when_to_use: None,
            link_rel: None,
            bin: None,
            build: None,
            requires: Vec::new(),
            expand: Vec::new(),
            hooks: Vec::new(),
            ignore: None,
        }
    }

    fn installed(plugin: Option<&str>, name: &str) -> InstalledItem {
        InstalledItem {
            bare_name: "setup".to_string(),
            plugin: plugin.map(str::to_string),
            ..stub_item(name)
        }
    }

    #[test]
    fn an_install_is_matched_with_its_own_plugins_item() {
        // spec: MKT-23 LIFE-10
        let (a, b) = (offered(Some("a"), Some("a")), offered(Some("b"), Some("b")));
        // Recorded: only the plugin counts, not the namespace.
        assert!(installed(Some("a"), "a:setup").is_install_of(&a));
        assert!(installed(Some("a"), "z:a:setup").is_install_of(&a));
        assert!(!installed(Some("a"), "a:setup").is_install_of(&b));

        // Not recorded: the installed name tells the plugin, with the source's
        // own namespace or without.
        assert!(installed(None, "a:setup").is_install_of(&a));
        assert!(installed(None, "z:a:setup").is_install_of(&a));
        assert!(!installed(None, "a:setup").is_install_of(&b));

        // A repo that became a marketplace: the namespace it had, or none.
        assert!(installed(None, "setup").is_install_of(&a));
        let za = offered(Some("a"), Some("z:a"));
        assert!(installed(None, "z:setup").is_install_of(&za));
        assert!(!installed(None, "y:setup").is_install_of(&za));

        // An ordinary source, and another source's item of the name.
        assert!(installed(None, "jk:setup").is_install_of(&offered(None, None)));
        let elsewhere = CatalogItem {
            source: "local/other".to_string(),
            ..offered(None, None)
        };
        assert!(!installed(None, "setup").is_install_of(&elsewhere));
    }

    #[test]
    fn an_item_is_held_by_its_own_install_or_by_its_name() {
        // spec: DEP-23 CLI-275 CLI-321
        let mut manifest = Manifest::default();
        let item = offered(None, Some("new"));
        assert!(
            InstalledIndex::new(&manifest, [&item])
                .holder(&item)
                .is_none()
        );

        // Another source's item under the name.
        let other = InstalledItem {
            source: "local/other".to_string(),
            ..installed(None, "new:setup")
        };
        manifest.insert(other);
        let held = |m: &Manifest| {
            let index = InstalledIndex::new(m, [&item]);
            index
                .holder(&item)
                .map(|m| (m.source.clone(), m.name.clone()))
        };
        assert_eq!(held(&manifest).unwrap().0, "local/other");

        // Its own, under an older name, comes first.
        manifest.insert(installed(None, "old:setup"));
        assert_eq!(
            held(&manifest).unwrap(),
            (item.source.clone(), "old:setup".to_string())
        );

        // The older name does not hold an item of another source that has it now.
        let elsewhere = CatalogItem {
            source: "local/third".to_string(),
            ..offered(None, None)
        };
        let index = InstalledIndex::new(&manifest, [&item, &elsewhere]);
        assert!(index.holder(&elsewhere).is_none());
    }

    #[test]
    fn lookups_prefer_the_item_of_the_same_name() {
        // spec: MKT-23
        let catalog = [
            offered(Some("a"), Some("a")),
            offered(Some("b"), Some("b")),
            offered(None, None),
        ];
        let index = CatalogIndex::new(&catalog);
        for (item, at) in [
            (installed(Some("b"), "b:setup"), Some(1)),
            (installed(None, "b:setup"), Some(1)),
            // Each of the three could be this one, and one has its name.
            (installed(None, "setup"), Some(2)),
            (installed(Some("c"), "c:setup"), None),
        ] {
            assert_eq!(index.position(&item), at, "{}", item.name);
            assert!(
                match (item.in_catalog(&catalog), at) {
                    (Some(c), Some(i)) => std::ptr::eq(c, &catalog[i]),
                    (None, None) => true,
                    _ => false,
                },
                "{}",
                item.name
            );
        }

        let mut manifest = Manifest::default();
        manifest.insert(installed(None, "setup"));
        manifest.insert(installed(Some("a"), "a:setup"));
        let index = InstalledIndex::new(&manifest, &catalog);
        for (item, name) in [(&catalog[0], "a:setup"), (&catalog[2], "setup")] {
            assert_eq!(index.get(item).unwrap().name, name);
        }
    }

    #[test]
    fn an_install_counts_for_one_item() {
        // spec: MKT-23
        let marketplace = [offered(Some("a"), Some("a")), offered(Some("b"), Some("b"))];
        let mut manifest = Manifest::default();
        manifest.insert(installed(None, "setup"));
        let index = InstalledIndex::new(&manifest, &marketplace);
        assert_eq!(index.get(&marketplace[0]).unwrap().name, "setup");
        assert!(index.get(&marketplace[1]).is_none());
        assert!(index.holder(&marketplace[1]).is_none());

        // Of two installs that could be one item's, it is the one of its name.
        manifest.insert(installed(Some("a"), "a:setup"));
        let index = InstalledIndex::new(&manifest, &marketplace);
        assert_eq!(index.get(&marketplace[0]).unwrap().name, "a:setup");
        assert!(index.get(&marketplace[1]).is_none());

        // With no catalog to tell, any item it may be an install of has it.
        manifest.items.remove("skill:a:setup");
        let index = InstalledIndex::new(&manifest, []);
        assert!(index.get(&marketplace[1]).is_some());
    }

    // STO-31: a malformed manifest is a `Json` error naming the file, not a
    // silent empty manifest (which would read as "nothing installed" and let a
    // later save drop every recorded item). Normal tests only ever write valid
    // JSON, so this branch needs a hand-built document to reach.
    // spec: STO-31
    #[test]
    fn malformed_manifest_json_is_a_json_error_naming_the_file() {
        let (base, paths) = tmp_paths();
        std::fs::write(base.join("manifest.json"), "{\"items\": [ truncated").unwrap();
        match Manifest::load(&paths) {
            Err(MindError::Json { what, .. }) => {
                assert_eq!(what, base.join("manifest.json").display().to_string())
            }
            other => panic!("expected a Json error naming manifest.json, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn manifest_missing_version_is_treated_as_one() {
        // spec: STO-50 -- a manifest.json with no "version" field must be read
        // as version 1 (backward compatibility with pre-version files).
        let (base, paths) = tmp_paths();
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("manifest.json"), r#"{"items":{}}"#).unwrap();
        let m = Manifest::load(&paths).expect("must load without version field");
        assert_eq!(m.version, 1, "missing version must default to 1");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn manifest_version_one_loads_ok() {
        // spec: STO-50 -- version 1 is the maximum supported version; loading it
        // must succeed.
        let (base, paths) = tmp_paths();
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("manifest.json"), r#"{"version":1,"items":{}}"#).unwrap();
        let m = Manifest::load(&paths).expect("version 1 must load");
        assert_eq!(m.version, 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn manifest_too_new_version_is_state_too_new_error() {
        // spec: STO-50 STO-51 STO-94 -- a version > 1 must be a StateTooNew
        // error naming manifest.json, the found version, and the supported
        // version, whatever shape the rest of the file has.
        let (base, paths) = tmp_paths();
        std::fs::create_dir_all(&base).unwrap();
        let newer = r#"{"version":99,"items":[{"kind":"later"}]}"#;
        std::fs::write(base.join("manifest.json"), newer).unwrap();
        let reason = check_journal_payload(newer.as_bytes()).unwrap_err();
        assert!(reason.contains("schema version 99"), "{reason}");
        let err = Manifest::load(&paths).unwrap_err();
        match err {
            MindError::StateTooNew {
                what,
                found,
                supported,
            } => {
                assert_eq!(what, "manifest.json");
                assert_eq!(found, 99);
                assert_eq!(supported, MANIFEST_VERSION);
            }
            other => panic!("expected StateTooNew, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    fn stub_item(name: &str) -> InstalledItem {
        InstalledItem {
            kind: ItemKind::Skill,
            name: name.to_string(),
            bare_name: name.to_string(),
            source: "local/test".to_string(),
            plugin: None,
            commit: "abc123".to_string(),
            hash: "deadbeef".to_string(),
            store: format!("store/skill/{name}"),
            links: Vec::new(),
            description: None,
            install_hooks: Vec::new(),
            dropped_requires: Vec::new(),
            profiles: Vec::new(),
            explicit: false,
            version: None,
            lobe: None,
        }
    }

    #[test]
    fn preparation_does_not_write_and_matches_persisted_manifest() {
        let (base, paths) = tmp_paths();
        let mut manifest = Manifest::default();
        manifest.insert(stub_item("prepared"));
        let writes = manifest.prepare_writes(&paths).unwrap();
        assert_eq!(writes.len(), 1);
        assert!(!paths.manifest_file().exists());
        manifest.save(&paths).unwrap();
        assert_eq!(std::fs::read(&writes[0].0).unwrap(), writes[0].1);
        assert!(manifest.prepare_writes(&paths).unwrap().is_empty());
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Install reasons (PROF-20) round-trip through `manifest.json`; an entry
    /// without them (by-name or pre-feature) omits both keys, reads back
    /// explicit, and an older manifest without the keys still loads.
    // spec: PROF-20
    #[test]
    fn profile_reasons_round_trip_and_default_absent() {
        let (base, paths) = tmp_paths();
        let mut tagged = stub_item("tagged");
        tagged.profiles = vec!["default".into(), "full".into()];
        tagged.explicit = true;
        let mut member = stub_item("member");
        member.profiles = vec!["full".into()];
        let plain = stub_item("plain");
        let mut manifest = Manifest::default();
        manifest.insert(tagged.clone());
        manifest.insert(member.clone());
        manifest.insert(plain.clone());
        manifest.save(&paths).expect("save manifest");

        let raw = std::fs::read_to_string(base.join("manifest.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let plain_obj = &v["items"]["skill:plain"];
        assert!(plain_obj.get("profiles").is_none(), "{plain_obj}");
        assert!(plain_obj.get("explicit").is_none(), "{plain_obj}");
        assert!(v["items"]["skill:member"].get("explicit").is_none());

        let loaded = Manifest::load(&paths).expect("load manifest");
        let t = &loaded.items["skill:tagged"];
        assert_eq!(t.profiles, tagged.profiles);
        assert!(t.explicit && t.is_explicit());
        let m = &loaded.items["skill:member"];
        assert_eq!(m.profiles, vec!["full"]);
        assert!(
            !m.explicit && !m.is_explicit(),
            "profile-only item is not explicit"
        );
        let p = &loaded.items["skill:plain"];
        assert!(p.profiles.is_empty() && !p.explicit && p.is_explicit());

        // The display copy keeps both.
        let d = t.sanitized_for_display();
        assert_eq!(d.profiles, tagged.profiles);
        assert!(d.explicit);

        // A manifest written before profiles existed has neither key.
        std::fs::write(
            base.join("manifest.json"),
            r#"{"version":1,"items":{"skill:old":{
                "kind":"skill","name":"old","bare_name":"old",
                "source":"local/test","commit":"abc123","hash":"deadbeef",
                "store":"store/skill/old","links":[]
            }}}"#,
        )
        .unwrap();
        let old = Manifest::load(&paths).expect("must load a pre-profile manifest");
        let o = &old.items["skill:old"];
        assert!(o.profiles.is_empty() && !o.explicit && o.is_explicit());
        let _ = std::fs::remove_dir_all(&base);
    }

    // spec: PROF-20
    #[test]
    fn is_explicit_truth_table_and_display_copy() {
        let mut i = stub_item("x");
        assert!(i.is_explicit(), "no reasons: asked for by name");
        i.explicit = true;
        assert!(i.is_explicit(), "explicit with no reasons");
        i.explicit = false;
        i.profiles = vec!["full".into()];
        assert!(!i.is_explicit(), "reasons, not explicit");
        i.explicit = true;
        assert!(i.is_explicit(), "reasons plus explicit");

        // The display copy sanitizes source text but leaves reasons verbatim
        // and keeps the flag.
        i.description = Some("d\u{1b}[31m".into());
        let d = i.sanitized_for_display();
        assert!(!d.description.as_ref().unwrap().contains('\u{1b}'));
        assert_eq!(d.profiles, vec!["full"]);
        assert!(d.explicit && d.is_explicit());
        let mut plain = stub_item("y");
        plain.profiles = vec!["a".into()];
        let d = plain.sanitized_for_display();
        assert!(!d.explicit && !d.is_explicit());
    }

    /// An item's `install_hooks` record (STO-75) survives a save/load
    /// round-trip through `manifest.json`, including both a hook that ran
    /// (`ran_at = Some(commit)`) and one that was offered and skipped
    /// (`ran_at = None`).
    // spec: STO-75 HOOK-110
    #[test]
    fn install_hooks_record_round_trips_through_save_and_load() {
        let (base, paths) = tmp_paths();
        let mut item = stub_item("scanner");
        item.install_hooks = vec![
            RecordedHook {
                command: "touch ran.sentinel".to_string(),
                ran_at: Some("abc123".to_string()),
            },
            RecordedHook {
                command: "touch skipped.sentinel".to_string(),
                ran_at: None,
            },
        ];
        let mut manifest = Manifest::default();
        manifest.insert(item.clone());
        manifest.save(&paths).expect("save manifest");

        let loaded = Manifest::load(&paths).expect("load manifest");
        let back = loaded.items.get(item.key().as_str()).expect("item present");
        assert_eq!(
            back.install_hooks, item.install_hooks,
            "install_hooks must round-trip unchanged"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A `manifest.json` written before `install_hooks` existed (STO-75) has no
    /// such key on its item objects. It must deserialize as an empty set rather
    /// than fail to load, so an item installed by an older binary is simply
    /// treated as having no recorded install-hook runs.
    // spec: STO-75 HOOK-110
    #[test]
    fn install_hooks_missing_from_an_older_manifest_deserializes_as_empty() {
        let (base, paths) = tmp_paths();
        std::fs::write(
            base.join("manifest.json"),
            r#"{"version":1,"items":{"skill:scanner":{
                "kind":"skill","name":"scanner","bare_name":"scanner",
                "source":"local/test","commit":"abc123","hash":"deadbeef",
                "store":"store/skill/scanner","links":[]
            }}}"#,
        )
        .unwrap();
        let m = Manifest::load(&paths).expect("must load a pre-HOOK-110 manifest");
        let item = m.items.get("skill:scanner").expect("item present");
        assert!(
            item.install_hooks.is_empty(),
            "a missing install_hooks field must default to empty, got {:?}",
            item.install_hooks
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// DSC-95 format-pin: `Manifest.items` is `BTreeMap<String, InstalledItem>`
    /// -- `ItemKey` never appears as a field type anywhere in the persisted
    /// shape, only as a transient value built by `key()`/`display_key()` and
    /// immediately converted back to a plain `String` (`.into()`, at
    /// `insert`). So the `ItemKey` newtype is a compile-time discipline on
    /// call sites, not a change to what gets written to disk. This test pins
    /// that plain fact: a `manifest.json` written in the pre-`ItemKey` shape
    /// (a bare `kind:name` object key, ordinary string fields) must still
    /// load, and a manifest saved back out must still key `items` by that
    /// same bare string, byte-for-byte the same shape as before this type
    /// existed.
    // spec: DSC-95 STO-50
    #[test]
    fn manifest_format_is_unchanged_by_the_itemkey_refactor() {
        let (base, paths) = tmp_paths();
        let before = r#"{"version":1,"items":{"skill:review":{
            "kind":"skill","name":"review","bare_name":"review",
            "source":"local/test","commit":"abc123","hash":"deadbeef",
            "store":"store/skill/review","links":["/home/x/.claude/skills/review"],
            "description":"a review skill"
        }}}"#;
        std::fs::write(base.join("manifest.json"), before).unwrap();

        let loaded = Manifest::load(&paths).expect("load pre-refactor-shaped manifest");
        // The map is still keyed by the bare `kind:name` string, not by an
        // ItemKey wrapper object or anything else -- a plain `&str` lookup
        // resolves it directly.
        let item = loaded
            .items
            .get("skill:review")
            .expect("bare `kind:name` string key must resolve directly");
        assert_eq!(item.key().as_str(), "skill:review");

        // Re-save and inspect the raw bytes: the round trip must still be a
        // bare-string-keyed items object, byte-for-byte the same shape.
        loaded.save(&paths).expect("save");
        let raw = std::fs::read_to_string(paths.manifest_file()).expect("read back");
        let value: serde_json::Value = serde_json::from_str(&raw).expect("valid json");
        let items = value
            .get("items")
            .and_then(|v| v.as_object())
            .expect("items must be a JSON object");
        match items.get("skill:review") {
            Some(serde_json::Value::Object(obj)) => {
                assert_eq!(
                    obj.get("name").and_then(|v| v.as_str()),
                    Some("review"),
                    "the item object's own fields must be unaffected: {raw}"
                );
            }
            other => panic!(
                "expected 'skill:review' to key the item object directly (not a wrapper), got {other:?}: {raw}"
            ),
        }

        // A fresh load of the round-tripped file resolves the same item the
        // same way.
        let reloaded = Manifest::load(&paths).expect("reload");
        let reloaded_item = reloaded.items.get("skill:review").expect("item present");
        assert_eq!(reloaded_item.name, item.name);
        assert_eq!(reloaded_item.key().as_str(), item.key().as_str());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `sanitized_for_display` (DSC-95) must sanitize `install_hooks[].command`,
    /// not just the name/path fields: it is fully source-controlled shell text
    /// that `recall <item> --json` serializes from this exact copy (M9 -- a
    /// richer payload than the bare name this function exists to defuse).
    // spec: CLI-232 DSC-95
    #[test]
    fn sanitized_for_display_strips_ansi_from_install_hook_commands() {
        let mut item = stub_item("evil");
        item.install_hooks = vec![
            RecordedHook {
                command: "echo \x1b[31mran\x1b[0m".to_string(),
                ran_at: Some("abc123".to_string()),
            },
            RecordedHook {
                command: "echo \x1b]0;evil\x07skipped".to_string(),
                ran_at: None,
            },
        ];
        let display = item.sanitized_for_display();
        assert_eq!(display.install_hooks.len(), 2);
        for hook in &display.install_hooks {
            assert!(
                !hook.command.contains('\x1b'),
                "sanitized_for_display must strip ANSI/escape bytes from a hook \
                 command, got {:?}",
                hook.command
            );
        }
        assert_eq!(display.install_hooks[0].command, "echo ran");
        assert_eq!(display.install_hooks[0].ran_at, Some("abc123".to_string()));
        assert_eq!(display.install_hooks[1].ran_at, None);
        // The persisted item is untouched -- this is display-only.
        assert!(item.install_hooks[0].command.contains('\x1b'));
    }
}
