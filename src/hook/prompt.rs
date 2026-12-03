//! The hook prompt and disclosure text.

use super::*;

/// The user's response to the three-way hook prompt (HOOK-20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookChoice {
    RunAndContinue,
    SkipAndContinue,
    Abort,
}

/// The replies of the three-way prompt (HOOK-20, CLI-257): run, skip, abort.
pub(super) const HOOK_CHOICES: [crate::prompt::Choice<HookChoice>; 3] = [
    crate::prompt::Choice {
        keys: &["y", "yes"],
        value: HookChoice::RunAndContinue,
    },
    crate::prompt::Choice {
        keys: &["n", "no"],
        value: HookChoice::SkipAndContinue,
    },
    crate::prompt::Choice {
        keys: &["a", "abort"],
        value: HookChoice::Abort,
    },
];

/// Set for an unattended `auto-update run` (AUP-15): it never prompts, even
/// when started from a terminal, so every consent gate takes its no-TTY path.
pub(super) static NON_INTERACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Make every later [`is_tty`] answer no for the rest of the process.
pub fn force_non_interactive() {
    NON_INTERACTIVE.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether stdin is an interactive terminal (the HOOK-22 gate).
///
/// `$MIND_TTY` overrides the answer (HOOK-109) so the interactive branches are
/// reachable from a headless test, following the `MIND_HOME` / `CLAUDE_HOME` /
/// `MIND_DETECT_HOME` test-isolation precedent (`paths.rs`): the variable is
/// read first and, when set, decides on its own; `is_terminal()` is the
/// fallback consulted only when the variable is absent. Values are read as a
/// boolean by [`tty_override`].
// spec: HOOK-109
pub fn is_tty() -> bool {
    if NON_INTERACTIVE.load(std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    match crate::settings::Env.tty() {
        Some(v) => tty_override(&v),
        None => std::io::stdin().is_terminal(),
    }
}

/// Read a `$MIND_TTY` value as a boolean (HOOK-109). Empty, `0`, `false`, `no`,
/// and `off` (any case, surrounding whitespace ignored) mean "not a terminal";
/// every other value means "a terminal". Pure, so the mapping is unit-testable
/// without mutating the process environment.
pub(super) fn tty_override(value: &std::ffi::OsStr) -> bool {
    !matches!(
        value.to_string_lossy().trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}

/// The HOOK-20 disclosure shown before running a hook. Pure (returns a String)
/// so it is unit-testable. Includes the source identity, the resolved pin
/// description, the commit, the clone path, the exact command, and a clear
/// arbitrary-code warning. When `declared_override` is Some(declared), also
/// shows the declared command and states the user-supplied command replaces it
/// (HOOK-2's loud override). Prepends a `====== hook: {identity} ======`
/// header so the block reads as distinct from surrounding output.
pub fn disclosure_text(
    identity: &str,
    pin_desc: &str,
    commit: &str,
    clone_path: &str,
    command: &str,
    declared_override: Option<&str>,
    browse_url: Option<&str>,
) -> String {
    // Sanitize identity for the header line; disclosure_body sanitizes all body
    // fields independently (HOOK-91).
    let identity_clean = crate::sanitize::strip_ansi(identity);
    let mut out = String::new();
    out.push_str("====== hook: ");
    out.push_str(&identity_clean);
    out.push_str(" ======\n");
    out.push_str(&disclosure_body(
        identity,
        pin_desc,
        commit,
        clone_path,
        command,
        declared_override,
        browse_url,
    ));
    out
}

/// The three-way question line (HOOK-20).
pub(super) const HOOK_QUESTION: &str = "Run this hook? [Y/n/a] (default Y): ";

/// Read replies from `reader` until one is valid (CLI-257); Enter and EOF run
/// the hook, the default (HOOK-20, CLI-258). The test seam for the prompt's
/// reply handling; [`prompt_choice`] asks the same way on the terminal.
#[cfg(test)]
pub(super) fn read_choice<R: BufRead>(mut reader: R) -> Result<HookChoice> {
    crate::prompt::ask_from(
        &mut reader,
        &mut std::io::sink(),
        "",
        &HOOK_CHOICES,
        HookChoice::RunAndContinue,
    )
}

/// Print the disclosure and the three choices, then ask until a valid reply
/// (HOOK-20, CLI-257). Only reached on a TTY (HOOK-22).
pub fn prompt_choice(disclosure: &str) -> Result<HookChoice> {
    // spec: TUI-44
    crate::prompt::guard("running a hook")?;
    // spec: PRG-5
    crate::progress::suspend(|| {
        print!("{disclosure}");
        println!("  [Y] run the hook   [n] skip it   [a] abort - install nothing");
        let stdin = std::io::stdin();
        crate::prompt::ask_from(
            &mut stdin.lock(),
            &mut std::io::stdout(),
            HOOK_QUESTION,
            &HOOK_CHOICES,
            HookChoice::RunAndContinue,
        )
    })
}

/// The user's response to the two-way optional-hook prompt (HOOK-52).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionalChoice {
    Run,
    Skip,
}

/// The replies of the two-way prompt (HOOK-52, CLI-257): run or skip.
pub(super) const OPTIONAL_CHOICES: [crate::prompt::Choice<OptionalChoice>; 2] = [
    crate::prompt::Choice {
        keys: &["y", "yes"],
        value: OptionalChoice::Run,
    },
    crate::prompt::Choice {
        keys: &["n", "no"],
        value: OptionalChoice::Skip,
    },
];

/// [`read_choice`] for the two-way prompt (HOOK-52).
#[cfg(test)]
pub(super) fn read_optional_choice<R: BufRead>(mut reader: R) -> Result<OptionalChoice> {
    crate::prompt::ask_from(
        &mut reader,
        &mut std::io::sink(),
        "",
        &OPTIONAL_CHOICES,
        OptionalChoice::Run,
    )
}

/// Print the disclosure and the two optional-hook choices, then ask until a
/// valid reply (HOOK-52, CLI-257). Mirrors `prompt_choice`.
pub fn prompt_choice_optional(disclosure: &str) -> Result<OptionalChoice> {
    // spec: TUI-44
    crate::prompt::guard("running a hook")?;
    // spec: PRG-5
    crate::progress::suspend(|| {
        print!("{disclosure}");
        println!("  [Y] run   [n] skip");
        let stdin = std::io::stdin();
        crate::prompt::ask_from(
            &mut stdin.lock(),
            &mut std::io::stdout(),
            "Run this optional hook? [Y/n] (default Y): ",
            &OPTIONAL_CHOICES,
            OptionalChoice::Run,
        )
    })
}
