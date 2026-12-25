//! What the managed policy's `[hooks]` table says about a source's hooks
//! (POL-77, POL-78) and about `--accept-hooks` (POL-79).

use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::Result;
use crate::paths::Paths;
use crate::policy::Policy;
use crate::sanitize::strip_ansi;
use crate::source::{Registry, Source};

/// The policy's ruling on the hooks one source supplies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Ruling {
    /// The policy leaves them to the user.
    #[default]
    Unruled,
    /// `[hooks].accept` matches the source.
    Accept,
    /// `[hooks].lock` is on and `accept` does not match the source.
    Forbid,
}

/// Where a hook's consent stands before anyone is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// Nothing settles it: prompt, or skip with no terminal (HOOK-22).
    Ask,
    /// `--accept-hooks` accepts its event.
    Flag,
    /// The managed policy accepts it.
    Policy,
    /// The managed policy forbids it.
    Forbidden,
}

impl Consent {
    /// Whether the hook runs without a prompt.
    pub fn accepted(self) -> bool {
        matches!(self, Consent::Flag | Consent::Policy)
    }
}

/// The rulings on the hooks that run for one source: its own, and those a
/// curator declares for it, whose command is the curator's (DSC-61).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    own: Ruling,
    curated: Ruling,
    /// The source has a curator on record, so it may have curated hooks.
    has_curator: bool,
}

impl Gate {
    /// The gate `policy` puts on `source`.
    // spec: POL-77 POL-78
    pub fn of(policy: Option<&Policy>, registry: &Registry, source: &Source) -> Gate {
        let Some(policy) = policy else {
            return Gate::default();
        };
        let own = policy.hook_ruling(Some(&source.base_identity()));
        // A curated hook needs both to be accepted and either forbids it. A
        // curator that is not on record, or no longer registered, has no
        // identity to match.
        let curator = source.curated_by.as_deref().and_then(|n| registry.find(n));
        let curator = policy.hook_ruling(curator.map(Source::base_identity).as_deref());
        let curated = match (own, curator) {
            (Ruling::Forbid, _) | (_, Ruling::Forbid) => Ruling::Forbid,
            (Ruling::Accept, Ruling::Accept) => Ruling::Accept,
            _ => Ruling::Unruled,
        };
        Gate {
            own,
            curated,
            has_curator: source.curated_by.is_some(),
        }
    }

    /// The consent of one of the source's hooks: `accepted` says whether
    /// `--accept-hooks` accepts its event, `curated` whether a curator
    /// declared it.
    pub fn consent(self, accepted: bool, curated: bool) -> Consent {
        match if curated { self.curated } else { self.own } {
            Ruling::Forbid => Consent::Forbidden,
            Ruling::Accept => Consent::Policy,
            Ruling::Unruled if accepted => Consent::Flag,
            Ruling::Unruled => Consent::Ask,
        }
    }

    /// Whether any hook of the source could need asking about.
    pub fn may_ask(self, accepted: bool) -> bool {
        let asks = |curated| self.consent(accepted, curated) == Consent::Ask;
        asks(false) || (self.has_curator && asks(true))
    }
}

/// The managed policy with the registry its patterns are resolved through, for
/// a pass over several sources' hooks.
pub struct Gates<'a> {
    policy: Option<Policy>,
    pub registry: &'a Registry,
}

impl<'a> Gates<'a> {
    pub fn load(paths: &Paths, registry: &'a Registry) -> Result<Gates<'a>> {
        Ok(Gates {
            policy: paths.settings().policy()?,
            registry,
        })
    }

    pub fn source(&self, source: &Source) -> Gate {
        Gate::of(self.policy.as_ref(), self.registry, source)
    }

    /// The gate of a recorded source name. One that is no longer registered
    /// has no identity, so nothing accepts its hooks (POL-68).
    pub fn named(&self, name: &str) -> Gate {
        match (self.registry.find(name), &self.policy) {
            (Some(source), _) => self.source(source),
            (None, Some(policy)) => {
                let ruling = policy.hook_ruling(None);
                Gate {
                    own: ruling,
                    curated: ruling,
                    has_curator: false,
                }
            }
            (None, None) => Gate::default(),
        }
    }
}

/// Whether the managed policy turns `--accept-hooks` off, so no message
/// recommends it.
static ACCEPT_HOOKS_OFF: AtomicBool = AtomicBool::new(false);

pub fn set_accept_hooks_off(off: bool) {
    ACCEPT_HOOKS_OFF.store(off, Ordering::Relaxed);
}

pub fn accept_hooks_off() -> bool {
    ACCEPT_HOOKS_OFF.load(Ordering::Relaxed)
}

/// How to run a hook that was skipped for want of a terminal: the words that
/// lead in to the command, and the command. `target` is already shell-quoted.
// spec: HOOK-106 POL-79
pub fn rerun(target: &str, event: &str) -> (&'static str, String) {
    rerun_command(accept_hooks_off(), target, event)
}

fn rerun_command(flag_off: bool, target: &str, event: &str) -> (&'static str, String) {
    let command = format!("mind hooks run {target} --event {event}");
    if flag_off {
        ("from a terminal with", command)
    } else {
        (
            "unattended with",
            format!("{command} --accept-hooks={event}"),
        )
    }
}

/// The note for a hook the policy keeps from running. `what` names the hook
/// (`install hook 'setup'`), `target` the source or item it belongs to.
// spec: POL-78
pub fn forbidden_note(what: &str, target: &str) -> String {
    format!(
        "note: skipped {what} for {}: the managed policy does not allow it",
        strip_ansi(target)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCEPT: Gate = Gate {
        own: Ruling::Accept,
        curated: Ruling::Unruled,
        has_curator: true,
    };

    /// A policy file's `[hooks]` table, parsed as `mind` reads it.
    fn policy(hooks: &str) -> Policy {
        crate::policy::parse_for_test(&format!("[hooks]\n{hooks}"))
    }

    /// A registry of `acme/lib`, curated by `curator` when given, next to
    /// `acme/index` and `other/index`.
    fn registry(curator: Option<&str>) -> Registry {
        let mut lib = crate::source::parse_spec("acme/lib").unwrap();
        lib.curated_by = curator.map(str::to_string);
        Registry {
            sources: vec![
                lib,
                crate::source::parse_spec("acme/index").unwrap(),
                crate::source::parse_spec("other/index").unwrap(),
            ],
        }
    }

    /// The consent of `acme/lib`'s own hook and of a curated one, with no flag.
    fn consents(hooks: &str, curator: Option<&str>) -> (Consent, Consent) {
        let registry = registry(curator);
        let gate = Gate::of(Some(&policy(hooks)), &registry, &registry.sources[0]);
        (gate.consent(false, false), gate.consent(false, true))
    }

    // spec: POL-77
    #[test]
    fn a_curated_hook_is_accepted_with_both_its_source_and_its_curator() {
        use Consent::{Ask, Policy};
        let acme = "accept = [\"github.com/acme/*\"]\n";
        assert_eq!(
            consents(acme, Some("github.com/acme/index")),
            (Policy, Policy)
        );
        assert_eq!(
            consents(acme, Some("github.com/other/index")),
            (Policy, Ask)
        );
        // The curator alone is not enough.
        let other = "accept = [\"github.com/other/*\"]\n";
        assert_eq!(consents(other, Some("github.com/other/index")), (Ask, Ask));
        // Unmelded since, or never recorded.
        assert_eq!(consents(acme, Some("github.com/acme/gone")), (Policy, Ask));
        assert_eq!(consents(acme, None), (Policy, Ask));
    }

    // spec: POL-78
    #[test]
    fn a_curated_hook_is_forbidden_with_either_its_source_or_its_curator() {
        use Consent::{Forbidden, Policy};
        let acme = "lock = true\naccept = [\"github.com/acme/*\"]\n";
        assert_eq!(
            consents(acme, Some("github.com/acme/index")),
            (Policy, Policy)
        );
        assert_eq!(
            consents(acme, Some("github.com/other/index")),
            (Policy, Forbidden)
        );
        assert_eq!(
            consents(acme, Some("github.com/acme/gone")),
            (Policy, Forbidden)
        );
        let other = "lock = true\naccept = [\"github.com/other/*\"]\n";
        assert_eq!(
            consents(other, Some("github.com/other/index")),
            (Forbidden, Forbidden)
        );
        assert_eq!(consents("lock = true\n", None), (Forbidden, Forbidden));
    }

    // spec: POL-77
    #[test]
    fn no_policy_leaves_every_hook_to_the_user() {
        let registry = registry(Some("github.com/acme/index"));
        let gate = Gate::of(None, &registry, &registry.sources[0]);
        assert_eq!(gate, Gate::default());
        assert!(gate.may_ask(false));
        assert!(!gate.may_ask(true));
    }

    // spec: POL-79 HOOK-106
    #[test]
    fn a_rerun_command_leaves_out_a_flag_the_policy_turns_off() {
        assert_eq!(
            rerun_command(false, "'a'", "install"),
            (
                "unattended with",
                "mind hooks run 'a' --event install --accept-hooks=install".to_string()
            )
        );
        assert_eq!(
            rerun_command(true, "'a'", "install"),
            (
                "from a terminal with",
                "mind hooks run 'a' --event install".to_string()
            )
        );
    }

    // spec: POL-77 POL-78
    #[test]
    fn a_ruling_outranks_the_flag() {
        assert_eq!(Gate::default().consent(false, false), Consent::Ask);
        assert_eq!(Gate::default().consent(true, false), Consent::Flag);
        assert_eq!(ACCEPT.consent(true, false), Consent::Policy);
        let forbid = Gate {
            own: Ruling::Forbid,
            curated: Ruling::Forbid,
            has_curator: false,
        };
        assert_eq!(forbid.consent(true, false), Consent::Forbidden);
        assert_eq!(forbid.consent(true, true), Consent::Forbidden);
    }

    // spec: POL-77
    #[test]
    fn a_curated_hook_may_need_asking_when_the_sources_own_do_not() {
        assert!(ACCEPT.may_ask(false));
        assert!(!ACCEPT.may_ask(true));
        let all = Gate {
            curated: Ruling::Accept,
            ..ACCEPT
        };
        assert!(!all.may_ask(false));
        // With no curator on record there is no curated hook to ask about.
        let own = Gate {
            has_curator: false,
            ..ACCEPT
        };
        assert!(!own.may_ask(false));
    }
}
