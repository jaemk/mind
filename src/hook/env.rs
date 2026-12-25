//! Hook environment, acceptance, and profile scope.

use super::Gate;

/// The profile variables every hook runs with (HOOK-140): the enabled profiles
/// of the hook's source, and for an item or build hook the profiles the item is
/// installed for. Both are always set on the child, empty when there is nothing
/// to report, so a value inherited from mind's own environment never leaks in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HookEnv {
    pub profiles: Vec<String>,
    pub item_profiles: Vec<String>,
    /// The items document an items hook reads (HOOK-193); `None` for every
    /// other hook, which gets the variable set to empty.
    pub items_file: Option<std::path::PathBuf>,
    /// What the managed policy says about the hook's source (POL-77, POL-78).
    /// Not part of the child's environment.
    pub gate: Gate,
}

impl HookEnv {
    /// The `(name, value)` pairs set on the child (HOOK-140, HOOK-193): the
    /// profile lists sorted, deduped, comma-separated, no spaces, and the
    /// items document's path. Every variable is always set, so a value
    /// inherited from mind's own environment never reaches the hook.
    pub fn vars(&self) -> [(&'static str, std::ffi::OsString); 3] {
        let join = |v: &[String]| {
            let set: std::collections::BTreeSet<&str> = v.iter().map(String::as_str).collect();
            set.into_iter().collect::<Vec<_>>().join(",").into()
        };
        [
            ("MIND_PROFILES", join(&self.profiles)),
            ("MIND_ITEM_PROFILES", join(&self.item_profiles)),
            (
                "MIND_ITEMS_FILE",
                self.items_file
                    .as_ref()
                    .map(|p| p.as_os_str().to_owned())
                    .unwrap_or_default(),
            ),
        ]
    }
}

/// The hook events run without the safety prompt (`--accept-hooks`, HOOK-23,
/// HOOK-74, HOOK-83). The default accepts nothing: every hook is prompted on a
/// TTY and skipped without one.
// spec: HOOK-150
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Accept {
    pub install: bool,
    pub update: bool,
    pub uninstall: bool,
    pub build: bool,
    /// Items hooks (HOOK-194).
    pub items: bool,
}

impl Accept {
    /// Every event: what a bare `--accept-hooks` gives.
    pub const ALL: Accept = Accept {
        install: true,
        update: true,
        uninstall: true,
        build: true,
        items: true,
    };

    /// Whether a lifecycle hook for `event` runs without the prompt.
    pub fn event(self, event: crate::discovery::mindfile::HookEvent) -> bool {
        use crate::discovery::mindfile::HookEvent;
        match event {
            HookEvent::Install => self.install,
            HookEvent::Update => self.update,
            HookEvent::Uninstall => self.uninstall,
            HookEvent::Items => self.items,
        }
    }

    /// [`Accept::event`] by the event's `mind.toml` spelling; an unknown
    /// spelling is never accepted.
    pub fn event_str(self, event: &str) -> bool {
        match event {
            "install" => self.install,
            "update" => self.update,
            "uninstall" => self.uninstall,
            "build" => self.build,
            "items" => self.items,
            _ => false,
        }
    }
}

/// The profile state an in-flight profile change leaves behind (HOOK-141),
/// set while a profile install is applied or a profile is disabled, so hooks
/// run deep inside the ordinary install/uninstall path see it before it is
/// recorded.
#[derive(Debug, Clone, Default)]
pub struct ProfileScope {
    /// The registered source identity the change applies to.
    pub source: String,
    /// The enabled set once the change is recorded.
    pub enabled: Vec<String>,
    /// Effective item key -> the profiles it is being installed for.
    pub reasons: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
}

thread_local! {
    static PROFILE_SCOPE: std::cell::RefCell<Option<ProfileScope>> =
        const { std::cell::RefCell::new(None) };
}

/// Holds a [`ProfileScope`] in effect; dropping it restores the previous one.
pub struct ProfileScopeGuard(Option<ProfileScope>);

impl Drop for ProfileScopeGuard {
    fn drop(&mut self) {
        let prev = self.0.take();
        PROFILE_SCOPE.with(|c| *c.borrow_mut() = prev);
    }
}

/// Put `scope` in effect for the lifetime of the returned guard (HOOK-141).
pub fn scope_profiles(scope: ProfileScope) -> ProfileScopeGuard {
    let prev = PROFILE_SCOPE.with(|c| c.borrow_mut().replace(scope));
    ProfileScopeGuard(prev)
}

/// The scoped enabled set for `source`, when a profile change on it is in
/// flight (HOOK-141).
pub fn scoped_profiles(source: &str) -> Option<Vec<String>> {
    PROFILE_SCOPE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|s| s.source == source)
            .map(|s| s.enabled.clone())
    })
}

/// The profiles the in-flight change installs `key` of `source` for.
pub fn scoped_item_reasons(source: &str, key: &str) -> Vec<String> {
    PROFILE_SCOPE.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|s| s.source == source)
            .and_then(|s| s.reasons.get(key))
            .map(|r| r.iter().cloned().collect())
            .unwrap_or_default()
    })
}
