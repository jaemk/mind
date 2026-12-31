//! Reading the registered curators and building the plan of changes.

use super::*;
use crate::discovery::plugin_manifest::MARKETPLACE_MANIFEST_SUBPATH;

/// A registered curator and what it declares now (see [`curators`]).
pub(super) struct Curator {
    /// The curator source itself.
    pub(super) source: Source,
    /// Its `[discover].sources` entries (DSC-38) and the external plugins of its
    /// marketplace (MKT-7).
    pub(super) listed: Vec<ListedSource>,
}

impl Curator {
    /// The identity keys this curator lists. `None` when an entry's `source` does
    /// not parse: the list is then read only in part (CUR-15).
    fn identities(&self) -> Option<HashSet<String>> {
        self.listed
            .iter()
            .map(|l| Some(l.source().ok()?.identity_key()))
            .collect()
    }
}

/// The sources whose curator list could not be read, each with its error.
pub(super) type Unreadable = Vec<(String, MindError)>;

/// The registered sources their recorded curator (STO-82) gave up: it is no
/// longer registered, or no longer lists them.
// spec: CUR-23 -- a list that could not be read in full gives up nothing.
pub(super) fn given_up(
    registry: &Registry,
    curators: &[Curator],
    unreadable: &Unreadable,
) -> HashSet<String> {
    let lists: HashMap<&str, Option<HashSet<String>>> = curators
        .iter()
        .map(|c| (c.source.name.as_str(), c.identities()))
        .chain(unreadable.iter().map(|(name, _)| (name.as_str(), None)))
        .collect();
    let gave_up = |curator: &str, source: &Source| {
        registry.find(curator).is_none()
            || match lists.get(curator) {
                Some(Some(listed)) => !listed.contains(&source.identity_key()),
                Some(None) => false,
                // Registered, and curates nothing any more.
                None => true,
            }
    };
    registry
        .sources
        .iter()
        .filter(|s| s.curated_by.as_deref().is_some_and(|c| gave_up(c, s)))
        .map(|s| s.name.clone())
        .collect()
}

/// Every registered curator, paired with what it lists now.
///
/// A source that lists nothing is not a curator and contributes nothing to the
/// plan.
/// A source that curates ONLY through a marketplace manifest is still a curator:
/// missing that is what would make its entries look unlisted (CUR-7).
///
/// spec: CUR-15 -- a source whose clone is missing, or whose `mind.toml` /
/// marketplace manifest fails to read, is NOT the same as a source with no
/// curator list: the former is reported in the second return value, with its
/// error, rather than silently read as "curates nothing", which is what would
/// make CUR-7 propose `unlist` for everything it legitimately registered.
pub(super) fn curators(paths: &Paths, registry: &Registry) -> Result<(Vec<Curator>, Unreadable)> {
    let mut out = Vec::new();
    let mut unreadable = Vec::new();
    for source in &registry.sources {
        // spec: LNK-8 MKT-19 -- one item or plugin of a repo curates nothing.
        if !source.is_whole_repo() {
            continue;
        }
        let clone = source.clone_dir(paths);
        if !clone.is_dir() {
            // A registered source's clone should exist; if it does not, we
            // cannot tell "never a curator" from "was one, unreadable now".
            // Treat as the latter so CUR-7 does not sweep what it owns.
            let path = clone.display().to_string();
            let e = if source.is_linked() {
                MindError::LinkedSourceGone {
                    source_name: source.name.clone(),
                    path,
                }
            } else {
                MindError::NotADirectory { path }
            };
            unreadable.push((source.name.clone(), e));
            continue;
        }
        match commands::listed_sources(paths, source) {
            Ok(listed) if listed.is_empty() => {}
            Ok(listed) => out.push(Curator {
                source: source.clone(),
                listed,
            }),
            Err(e) => unreadable.push((source.name.clone(), e)),
        }
    }
    Ok((out, unreadable))
}

/// Build the plan (CUR-1). The second element is every per-source or
/// per-entry failure that CUR-15 kept from aborting the whole run.
pub(super) fn build_plan(
    paths: &Paths,
    registry: &Registry,
) -> Result<(Vec<Change>, Vec<SkippedEntry>)> {
    let mut planner = Planner {
        paths,
        registry,
        manifest: Manifest::load(paths)?,
        plan: Vec::new(),
        skipped: Vec::new(),
        listed: HashSet::new(),
        curated: Vec::new(),
        proposed_register: HashSet::new(),
        proposed_adopt: HashSet::new(),
        incomplete: HashSet::new(),
        unreadable: HashSet::new(),
        given_up: HashSet::new(),
    };
    let (curators_list, unreadable) = curators(paths, registry)?;
    planner.given_up = given_up(registry, &curators_list, &unreadable);
    for (name, e) in &unreadable {
        warn_skip(name, "could not read what it curates", e);
        planner
            .skipped
            .push(SkippedEntry::new(name.clone(), "curator-unreadable"));
    }
    // spec: CUR-15 -- every curator whose declarations this run could not read
    // IN FULL: the `curators()` failures above, plus (in `plan_entry`) a curator
    // with an entry whose `source` value would not parse. A list read only in
    // part is not evidence that anything was dropped from it, so such a curator
    // proposes no `unlist` -- the same reasoning, one entry down.
    planner.unreadable = unreadable.into_iter().map(|(name, _)| name).collect();
    planner.incomplete = planner.unreadable.clone();
    for curator in curators_list {
        planner.plan_curator(curator);
    }
    planner.plan_upgrades();
    planner.plan_unlists();
    Ok((planner.plan, planner.skipped))
}

/// The state `build_plan` accumulates while it walks the curators.
struct Planner<'a> {
    paths: &'a Paths,
    registry: &'a Registry,
    manifest: Manifest,
    plan: Vec<Change>,
    skipped: Vec<SkippedEntry>,
    /// The identity key of everything any curator lists, for the CUR-7 unlist
    /// pass.
    listed: HashSet<String>,
    /// Curated sources reached this run, for the CUR-6 upgrade pass.
    curated: Vec<String>,
    /// Identity keys already proposed for `register` this run, so two curators
    /// listing the same unregistered entry produce one plan line, not two.
    proposed_register: HashSet<String>,
    /// spec: CUR-20 -- `(curator, identity)` pairs already proposed for
    /// `adopt`, so a curator that claims a source through BOTH a
    /// `[discover].sources` entry and its own marketplace catalog reports one
    /// line, not two. Keyed by the pair, not the identity alone: two different
    /// curators claiming one identity is an ambiguity the reader must see.
    proposed_adopt: HashSet<(String, String)>,
    /// Curators whose declarations could not be read in full (CUR-15).
    incomplete: HashSet<String>,
    /// Sources already reported as unreadable, whose items are not scanned
    /// again to report the same error once more (CUR-15).
    unreadable: HashSet<String>,
    /// Sources their recorded curator gave up (CUR-23).
    given_up: HashSet<String>,
}

impl Planner<'_> {
    /// Plan every source one curator lists.
    fn plan_curator(&mut self, curator: Curator) {
        let Curator {
            source: curator,
            listed,
        } = curator;
        let identities: HashSet<String> = listed
            .iter()
            .filter_map(|l| Some(l.source().ok()?.identity_key()))
            .collect();
        for entry in listed {
            self.plan_entry(&curator, entry, &identities);
        }
    }

    /// Plan one listed source: register it when new, otherwise propose its
    /// installs and re-pin. `identities` are the keys of everything the curator
    /// lists.
    fn plan_entry(&mut self, curator: &Source, listed: ListedSource, identities: &HashSet<String>) {
        let entry = &listed.entry;
        let spec = match listed.source() {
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
                // spec: MKT-29
                let reason = match e {
                    MindError::Manifest { .. } => "entry-invalid",
                    _ => "entry-spec-unparseable",
                };
                self.skipped.push(SkippedEntry::new(shown, reason));
                self.incomplete.insert(curator.name.clone());
                return;
            }
        };
        // spec: CUR-17 -- an entry naming the curator's OWN identity
        // contributes nothing, not even to `listed`: otherwise a source
        // could list itself and stay immune to CUR-7 unlisting forever,
        // even after its actual curator drops it.
        if spec.is_same_source(curator) {
            return;
        }
        self.listed.insert(spec.identity_key());

        let Some(registered) = self.registry.listed_by(&curator.name, &spec) else {
            self.plan_unregistered(curator, listed, spec, identities);
            return;
        };
        // spec: CUR-20 -- marketplace membership is a claim exactly as a
        // `[discover].sources` entry is.
        if registered.curated_by.as_deref() != Some(curator.name.as_str()) {
            self.plan_adopt(curator, registered);
            return;
        }
        self.curated.push(registered.name.clone());

        if !self.unreadable.contains(&registered.name) {
            let routed = self.plan_profile_installs(curator, registered, entry);
            self.plan_declared_installs(curator, registered, entry, routed);
            self.skipped.extend(report_unoffered_items(
                self.paths,
                &curator.name,
                registered,
                entry,
            ));
        }
        self.plan_repin(curator, registered, &listed, &spec);
    }

    /// An entry whose identity is not registered: a namespace change, a
    /// `register`, or nothing when it is already proposed or its pin is refused.
    fn plan_unregistered(
        &mut self,
        curator: &Source,
        listed: ListedSource,
        mut spec: Source,
        identities: &HashSet<String>,
    ) {
        let entry = &listed.entry;
        // spec: STO-105 -- the name the entry will be registered under, which
        // the apply side installs from.
        if let Err(e) = commands::meld::take_recorded_spelling(self.paths, self.registry, &mut spec)
        {
            warn_skip(&spec.name, "could not use the entry", &e);
            self.skipped
                .push(SkippedEntry::new(spec.name.clone(), e.kind()));
            return;
        }
        // spec: CUR-8 -- an entry whose identity is not registered but
        // whose REPO is, under this same curator with a different
        // alias, is a namespace change rather than a new entry. The
        // alias is part of identity (STO-58), so applying it would
        // register a second instance and install a second copy of every
        // item beside the first; report it and let the user decide. When
        // the other alias is still listed too, this entry IS a new one.
        if let Some(existing) = self.registry.sources.iter().find(|s| {
            !identities.contains(&s.identity_key())
                && !self.listed.contains(&s.identity_key())
                && s.repo_key() == spec.repo_key()
                && s.item_path == spec.item_path
                // spec: MKT-19 -- another plugin of the repo is another source.
                && s.plugin_path == spec.plugin_path
                && s.curated_by.as_deref() == Some(curator.name.as_str())
        }) {
            // Still listed, just under a different alias: not an unlist.
            self.listed.insert(existing.identity_key());
            self.curated.push(existing.name.clone());
            self.plan.push(Change::new(
                        "namespace",
                        curator.name.clone(),
                        existing.name.clone(),
                        // Registering the entry again, not a `meld` of its URL,
                        // keeps its pin, install directive, and curator.
                        // spec: CLI-28 -- `unmeld` takes a glob.
                        format!(
                            "{} now declares namespace {}; adopt it with `mind unmeld {} --yes && mind curate`",
                            strip_ansi(&curator.name),
                            entry
                                .namespace.clone()
                                .map(|a| format!("'{}'", strip_ansi(&a)))
                                .unwrap_or_else(|| "none".to_string()),
                            crate::sanitize::shell_quote(&glob::Pattern::escape(&strip_ansi(
                                &existing.name
                            ))),
                        ),
                        Action::Advisory,
                    ));
            return;
        }
        // Two curators listing the same unregistered identity would
        // otherwise each propose their own `register`; the apply side
        // already tolerates this (the second `meld_curated_entry`
        // call sees it registered and returns `added == 0`), but the
        // plan should say so once.
        if !self.proposed_register.insert(spec.identity_key()) {
            return;
        }
        // spec: CUR-21 -- the same ref allowlist applies before a
        // not-yet-registered entry is proposed for `register`: a
        // curator's `follow-branch`/`ref`/`tag` directive is about to
        // become the pin `meld_curated_entry` clones with, so this is
        // the register-path counterpart of the repin-path check below.
        // Left unchecked here, a curator could point a brand-new
        // entry at `refs/pull/<n>/head` and have it happen to fail
        // only because `git clone --branch` cannot resolve it -- an
        // accident of `git/`, not a policy decision. Same CUR-15
        // tolerance as the repin site: no `register` change, a
        // `skipped` entry and a warning, the run continues.
        match entry.pin_directive(&listed.manifest) {
            Ok(Some(pin)) => {
                if let Err(e) = curator_pin_allowed(&pin, &listed.manifest) {
                    warn_skip(&spec.name, "ignored the pin directive", &e);
                    self.skipped
                        .push(SkippedEntry::new(spec.name.clone(), "pin-ref-not-allowed"));
                    return;
                }
            }
            Ok(None) => {}
            Err(e) => {
                warn_skip(&spec.name, "could not read the pin directive", &e);
                self.skipped.push(SkippedEntry::new(
                    spec.name.clone(),
                    "pin-directive-invalid",
                ));
                return;
            }
        }
        // spec: CUR-15 NS-28 -- nor one whose namespace the meld would refuse.
        if let Some(Err(e)) = entry
            .namespace
            .as_deref()
            .map(crate::namespace::validate_prefix)
        {
            warn_skip(&spec.name, "could not use the entry", &e);
            self.skipped
                .push(SkippedEntry::new(spec.name.clone(), e.kind()));
            return;
        }
        // spec: CUR-15 -- an entry a meld of the curator would refuse.
        if let Err(e) = listed.check() {
            warn_skip(&spec.name, "could not use the entry", &e);
            self.skipped
                .push(SkippedEntry::new(spec.name.clone(), "entry-invalid"));
            return;
        }
        // spec: CUR-3 -- name the resolved URL/path so a reader of the
        // plan (or `--json`'s `detail`) sees what is about to be
        // cloned, not just the curator and the item refs.
        let detail = match declared_installs(entry) {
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
        self.plan.push(Change::new(
            "register",
            curator.name.clone(),
            spec.name.clone(),
            detail,
            Action::Register {
                curator: curator.name.clone(),
                listed: Box::new(listed),
            },
        ));
    }

    /// CUR-4 PROF-27: propose the profile members of an entry routed to
    /// profiles. Returns whether the entry is routed, which replaces the
    /// ordinary declared-installs rule.
    fn plan_profile_installs(
        &mut self,
        curator: &Source,
        registered: &Source,
        entry: &NestedSource,
    ) -> bool {
        let profile_result =
            pending_profile_installs(self.paths, &self.manifest, registered, entry, &curator.name);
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
                self.plan.push(Change::new(
                    "install",
                    curator.name.clone(),
                    registered.name.clone(),
                    detail,
                    Action::InstallProfiles {
                        source: registered.name.clone(),
                        selection: crate::profile::Selection::from_nested(entry),
                        install_items: entry.install_items.clone(),
                    },
                ));
            }
            // spec: PROF-27 PROF-19 PROF-41 -- every member is installed
            // already but the recorded set differs from the entry's: still
            // record the entry's, as `meld` does, disabling any recorded
            // profile the entry no longer lists.
            Ok(Some((_, enabled)))
                if !same_names(registered.profiles.as_deref().unwrap_or_default(), &enabled) =>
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
                self.plan.push(Change::new(
                    "install",
                    curator.name.clone(),
                    registered.name.clone(),
                    detail,
                    Action::InstallProfiles {
                        source: registered.name.clone(),
                        selection: crate::profile::Selection::from_nested(entry),
                        install_items: entry.install_items.clone(),
                    },
                ));
            }
            Ok(_) => {}
            // spec: CUR-15 PROF-5 -- an undeclared profile or a missing
            // exact member is a per-entry failure: reported and skipped.
            Err(e) => {
                warn_skip(&registered.name, "could not check the entry's profiles", &e);
                self.skipped.push(SkippedEntry::new(
                    registered.name.clone(),
                    "profile-selection-invalid",
                ));
            }
        }
        routed
    }

    /// CUR-4: propose the entry's declared items that are not installed.
    fn plan_declared_installs(
        &mut self,
        curator: &Source,
        registered: &Source,
        entry: &NestedSource,
        routed: bool,
    ) {
        let ordinary = if routed {
            None
        } else {
            declared_installs(entry)
        };
        if let Some(declared) = ordinary {
            match pending_installs(self.paths, &self.manifest, registered, &declared) {
                Ok(pending) if !pending.is_empty() => {
                    self.plan.push(Change::new(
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
                    self.skipped.push(SkippedEntry::new(
                        registered.name.clone(),
                        "declared-items-check-failed",
                    ));
                }
            }
        }
    }

    /// CUR-5: propose a re-pin when the entry's pin directive, or without one
    /// the ref of its link URL, differs from the recorded pin.
    fn plan_repin(
        &mut self,
        curator: &Source,
        registered: &Source,
        listed: &ListedSource,
        spec: &Source,
    ) {
        match listed.entry.pin_directive(&listed.manifest) {
            // spec: CUR-5 LNK-3 MKT-25 -- a branch or a tag is told apart when
            // the change is applied, so an offline plan still sees it.
            Ok(None)
                if spec.pin != Pin::DefaultBranch
                    && !commands::same_link_ref(&registered.pin, &spec.pin) =>
            {
                let named = match &spec.pin {
                    Pin::FollowBranch(r) | Pin::Ref(r) => r.as_str(),
                    _ => return,
                };
                self.plan.push(Change::new(
                    "repin",
                    curator.name.clone(),
                    registered.name.clone(),
                    format!(
                        "{} lists it at {}; registered as {}",
                        strip_ansi(&curator.name),
                        strip_ansi(named),
                        strip_ansi(&commands::pin_description(&registered.pin))
                    ),
                    Action::Repin {
                        source: registered.name.clone(),
                        pin: spec.pin.clone(),
                        url: Some(registered.url.clone()),
                    },
                ));
            }
            // spec: VER-110 -- a version directive is compared by range.
            Ok(Some(pin)) if !commands::same_declared_pin(&registered.pin, &pin) => {
                // spec: CUR-21 -- a curator may not point the clone at a
                // ref outside refs/heads and refs/tags. Treated exactly
                // like the CUR-15 tolerance cases: no `repin` change, a
                // `skipped` entry and a warning, and every other change in
                // the run still planned.
                if let Err(e) = curator_pin_allowed(&pin, &listed.manifest) {
                    warn_skip(&registered.name, "ignored the pin directive", &e);
                    self.skipped.push(SkippedEntry::new(
                        registered.name.clone(),
                        "pin-ref-not-allowed",
                    ));
                } else {
                    self.plan.push(Change::new(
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
                            url: None,
                        },
                    ));
                }
            }
            Ok(_) => {}
            Err(e) => {
                warn_skip(&registered.name, "could not read the pin directive", &e);
                self.skipped.push(SkippedEntry::new(
                    registered.name.clone(),
                    "pin-directive-invalid",
                ));
            }
        }
    }

    /// CUR-16: report `curator`'s claim on a registered source it does not own,
    /// when no curator owns it. Only `mind curate --adopt` (never this run, even
    /// under `--yes`) applies it.
    fn plan_adopt(&mut self, curator: &Source, registered: &Source) {
        // spec: CUR-23
        let owned = registered.curated_by.is_some() && !self.given_up.contains(&registered.name);
        let claim = (curator.name.clone(), registered.name.clone());
        if owned || !self.proposed_adopt.insert(claim) {
            return;
        }
        self.plan.push(Change::new(
            "adopt",
            curator.name.clone(),
            registered.name.clone(),
            adopt_detail(curator, registered),
            Action::Advisory,
        ));
    }

    /// CUR-6: curated sources whose installed items are out of date.
    fn plan_upgrades(&mut self) {
        for source in dedup(std::mem::take(&mut self.curated)) {
            if self.unreadable.contains(&source) {
                continue;
            }
            match outdated_count(self.paths, self.registry, &self.manifest, &source) {
                Ok(Some(count)) if count > 0 => {
                    let curator = self
                        .registry
                        .find(&source)
                        .and_then(|s| s.curated_by.clone())
                        .unwrap_or_default();
                    self.plan.push(Change::new(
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
                    self.skipped
                        .push(SkippedEntry::new(source.clone(), "drift-check-failed"));
                }
            }
        }
    }

    /// CUR-7: sources whose recorded curator no longer lists them.
    fn plan_unlists(&mut self) {
        for source in &self.registry.sources {
            let Some(curator) = source.curated_by.as_deref() else {
                continue; // no provenance: never proposed for unlisting
            };
            if self.listed.contains(&source.identity_key()) {
                continue;
            }
            // spec: CUR-15 -- a curator this run could not read IN FULL contributes
            // nothing, including no `unlist`: a list that could not be read (or an
            // entry within it that could not be parsed) must not read as an empty
            // one.
            if self.incomplete.contains(curator) {
                continue;
            }
            // A curator that is itself gone takes its entries' provenance with it:
            // report against the recorded name either way, so the line still says
            // where the source came from.
            self.plan.push(Change::new(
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
    }
}

/// The `detail` of an `adopt` line (CUR-16, CUR-20).
fn adopt_detail(curator: &Source, registered: &Source) -> String {
    let state = match &registered.curated_by {
        // spec: CUR-23
        Some(former) => format!("which {} no longer curates", strip_ansi(former)),
        None => "which no curator manages".to_string(),
    };
    format!(
        "{} lists this source, {state}; run `mind curate --adopt {}` to let it manage it",
        strip_ansi(&curator.name),
        crate::sanitize::shell_quote(&strip_ansi(&registered.name))
    )
}

/// Whether a CURATOR-declared pin (CUR-21) names something `curate` will
/// re-pin to. `git/`'s `validate_ref_value` decides whether a ref value is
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
pub(super) fn curator_pin_allowed(pin: &Pin, manifest: &std::path::Path) -> Result<()> {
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
    let path = manifest.to_path_buf();
    let msg = format!(
        "curator-declared pin '{}' is not a branch or a tag; a curator may pin only \
         refs/heads/<branch>, refs/tags/<tag>, a plain branch/tag name, or a commit",
        strip_ansi(value)
    );
    Err(if manifest.ends_with(MARKETPLACE_MANIFEST_SUBPATH) {
        MindError::Manifest { path, msg }
    } else {
        MindError::MindToml { path, msg }
    })
}

/// A per-source or per-entry failure CUR-15 kept from aborting the plan:
/// printed as a warning in text mode (mirroring `sync_sources_for_upgrade`'s
/// own per-source failure warning), with the full error detail. The `--json`
/// `skipped` slug carries no free text (CUR-13), so this is the only place a
/// human reads why.
pub(super) fn warn_skip(source: &str, doing: &str, e: &MindError) {
    if !crate::render::ctx().json {
        eprintln!("  warning: {doing} for {}: {e}", strip_ansi(source));
    }
}

/// Report the entry's `install-items` that `source` does not offer. A failed
/// scan is reported by the check for its declared items.
// spec: CUR-15 DSC-63
pub(super) fn report_unoffered_items(
    paths: &Paths,
    curator: &str,
    source: &Source,
    entry: &NestedSource,
) -> Option<SkippedEntry> {
    let refs = entry.install_items.as_ref().filter(|r| !r.is_empty())?;
    let unoffered = commands::unoffered_install_items(paths, source, refs, curator).ok()?;
    for e in &unoffered {
        warn_skip(&source.name, "skipped an item the entry lists", e);
    }
    (!unoffered.is_empty())
        .then(|| SkippedEntry::new(source.name.clone(), "install-item-not-offered"))
}

pub(super) fn dedup(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.dedup();
    names
}

/// The effective names a curator entry declares that are not installed (CUR-4).
pub(super) fn pending_installs(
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
    let installed = InstalledIndex::new(manifest, &items);
    let mut pending: Vec<String> = selected
        .into_iter()
        .filter(|it| installed.holder(it).is_none())
        .map(|it| it.display_key())
        .collect();
    pending.sort();
    Ok(pending)
}

/// How many of a source's installed items are out of date, by the CLI-75 test
/// `recall` and `upgrade` share.
pub(super) fn outdated_count(
    paths: &Paths,
    registry: &Registry,
    manifest: &Manifest,
    source_name: &str,
) -> Result<Option<usize>> {
    let Some(source) = registry.find(source_name) else {
        return Ok(None);
    };
    let items = catalog::scan(paths, &commands::single(source))?;
    let index = crate::manifest::CatalogIndex::new(&items);
    let mut count = 0usize;
    for installed in manifest.items.values() {
        if installed.source != source_name {
            continue;
        }
        let Some(cat) = index.get(installed) else {
            continue; // gone upstream: `upgrade` reports it, `curate` does not
        };
        // spec: CLI-75
        if commands::recall::lags(paths, cat, installed) {
            count += 1;
        }
    }
    Ok(Some(count))
}
