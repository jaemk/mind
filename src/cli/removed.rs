//! Flags `mind` no longer accepts, and what replaced each one.

use clap::error::{ContextKind, ContextValue, ErrorKind};

/// A removed flag: its spelling, the long name of the flag that replaced it,
/// and that flag as the tip shows it.
struct Removed {
    flag: &'static str,
    long: &'static str,
    usage: &'static str,
}

const fn removed(flag: &'static str, long: &'static str, usage: &'static str) -> Removed {
    Removed { flag, long, usage }
}

const REMOVED: &[Removed] = &[
    removed("--as", "namespace", "--namespace <prefix>"),
    removed("--link-only", "register-only", "--register-only"),
    removed("--unlink-only", "keep-items", "--keep-items"),
    removed("--follow-branch", "pin", "--pin branch=<name>"),
    removed("--pin-tag", "pin", "--pin tag=<name>"),
    removed("--pin-ref", "pin", "--pin <commit>"),
    removed("--version", "to", "--to <version>"),
    removed(
        "--dangerously-skip-install-hook-check",
        "accept-hooks",
        "--accept-hooks=install,update,uninstall",
    ),
    removed(
        "--dangerously-skip-hook-check",
        "accept-hooks",
        "--accept-hooks=install,update,uninstall",
    ),
    removed(
        "--dangerously-skip-build-hook-check",
        "accept-hooks",
        "--accept-hooks=build",
    ),
];

/// The replacement for the removed flag `err` rejects, as the tip shows it.
/// `None` when `err` is about anything else, or when `cmd` (the subcommand
/// that was parsed) does not take the replacement either.
// spec: CLI-281
pub fn replacement(err: &clap::Error, cmd: &clap::Command) -> Option<&'static str> {
    if err.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let Some(ContextValue::String(given)) = err.get(ContextKind::InvalidArg) else {
        return None;
    };
    let given = given.split('=').next().unwrap_or(given);
    let found = REMOVED.iter().find(|r| r.flag == given)?;
    cmd.get_arguments()
        .any(|a| a.get_long() == Some(found.long))
        .then_some(found.usage)
}

/// Name the current flag in the error for a removed one, in place of clap's
/// own guess at a similar flag.
// spec: CLI-281
pub fn with_replacement_tip(mut err: clap::Error, cmd: &clap::Command) -> clap::Error {
    if let Some(usage) = replacement(&err, cmd) {
        err.remove(ContextKind::SuggestedArg);
        err.insert(
            ContextKind::Suggested,
            ContextValue::StyledStrs(vec![format!("use '{usage}' instead").into()]),
        );
    }
    err
}

/// The subcommand of `cmd` that `args` (the words after the binary name)
/// names, following nested ones and aliases.
pub fn subcommand_of(
    mut cmd: &clap::Command,
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> &clap::Command {
    for arg in args {
        if let Some(sub) = cmd.find_subcommand(&arg) {
            cmd = sub;
        }
    }
    cmd
}
