//! `meld` (spec/cli.md).

use super::*;

/// Find the line containing "run `mind ...`" (or "hint: run `mind ...`"),
/// pull the backtick-fenced command out of it, and return it tokenized (with
/// the leading `mind` dropped) ready to hand to [`Sandbox::mind`]. Panics if
/// no such line is found, so a round-trip test can never pass by quietly
/// finding nothing to run.
fn remedy_argv(text: &str) -> Vec<String> {
    let line = text
        .lines()
        .find(|l| l.contains("run `mind ") || l.contains("run\n`mind "))
        .unwrap_or_else(|| panic!("no `run \\`mind ...\\`` remedy line in: {text:?}"));
    let start = line.find("`mind ").expect("checked above") + 1;
    let rest = &line[start..];
    let end = rest.find('`').unwrap_or(rest.len());
    let cmd = &rest[..end];
    let mut argv = shell_split(cmd);
    assert_eq!(
        argv.first().map(String::as_str),
        Some("mind"),
        "the remedy must be a `mind` invocation: {cmd:?}"
    );
    argv.remove(0);
    argv
}

mod add_roots;
mod ansi;
mod basics;
mod gone;
mod json_errors;
mod pins;
mod prefix;
mod quoting;
mod repin;
mod unresolvable;
