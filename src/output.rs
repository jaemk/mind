//! Writing to stdout and stderr when the reader may be gone (`mind recall |
//! head -1`): what a closed pipe does not take is dropped.
//!
//! The macros replace the standard ones for the whole crate. Those panic on a
//! closed pipe, which would also stop a change partway. This module is declared
//! first in `main.rs`, so they shadow the prelude's in every other one. Unit
//! tests keep the standard macros, whose output the test harness captures.
// spec: CLI-287

use std::io::{ErrorKind, Write};

use crate::error::{MindError, Result};

/// Write a whole document to stdout.
pub fn document(document: &[u8]) -> Result<()> {
    let mut out = std::io::stdout().lock();
    match out.write_all(document).and_then(|()| out.flush()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(MindError::io("<stdout>", e)),
        _ => Ok(()),
    }
}

/// What `print!` does, panicking on any other error as the standard one does.
#[cfg(not(test))]
pub fn stdout(args: std::fmt::Arguments<'_>) {
    check("stdout", std::io::stdout().write_fmt(args));
}

/// What `eprint!` does, as [`stdout`].
#[cfg(not(test))]
pub fn stderr(args: std::fmt::Arguments<'_>) {
    check("stderr", std::io::stderr().write_fmt(args));
}

#[cfg(not(test))]
fn check(stream: &str, result: std::io::Result<()>) {
    if let Err(e) = result
        && e.kind() != ErrorKind::BrokenPipe
    {
        panic!("failed printing to {stream}: {e}");
    }
}

#[cfg(not(test))]
macro_rules! print {
    ($($arg:tt)*) => { $crate::output::stdout(format_args!($($arg)*)) };
}

#[cfg(not(test))]
macro_rules! println {
    () => { $crate::output::stdout(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::output::stdout(format_args!("{}\n", format_args!($($arg)*))) };
}

#[cfg(not(test))]
macro_rules! eprint {
    ($($arg:tt)*) => { $crate::output::stderr(format_args!($($arg)*)) };
}

#[cfg(not(test))]
macro_rules! eprintln {
    () => { $crate::output::stderr(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::output::stderr(format_args!("{}\n", format_args!($($arg)*))) };
}
