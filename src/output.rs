//! Writing to stdout and stderr when the reader may be gone (`mind recall |
//! head -1`) or the output has nowhere to go (a full disk): what is not taken
//! is dropped, and `main` reports a stdout error that is not a closed pipe.
//!
//! The macros replace the standard ones for the whole crate. Those panic on a
//! failed write, which would also stop a change partway. This module is declared
//! first in `main.rs`, so they shadow the prelude's in every other one. Unit
//! tests keep the standard macros, whose output the test harness captures.
// spec: CLI-287 CLI-294

use std::io::{ErrorKind, Write};
use std::sync::Mutex;

use crate::error::MindError;

/// Write a whole document to stdout.
pub fn document(document: &[u8]) {
    note_stdout(std::io::stdout().write_all(document));
}

/// The first error writing to stdout, other than a closed pipe.
static STDOUT_ERROR: Mutex<Option<std::io::Error>> = Mutex::new(None);

/// Note the result of a write to stdout for [`take_stdout_error`].
// spec: CLI-294
pub fn note_stdout(result: std::io::Result<()>) {
    if let Err(e) = result
        && e.kind() != ErrorKind::BrokenPipe
    {
        let mut first = STDOUT_ERROR.lock().unwrap_or_else(|e| e.into_inner());
        first.get_or_insert(e);
    }
}

/// Flush stdout and return the first error of this run's writes to it.
pub fn take_stdout_error() -> Option<MindError> {
    note_stdout(std::io::stdout().flush());
    let error = STDOUT_ERROR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()?;
    Some(MindError::io("<stdout>", error))
}

/// What `print!` does, noting an error rather than panicking.
#[cfg(not(test))]
pub fn stdout(args: std::fmt::Arguments<'_>) {
    note_stdout(std::io::stdout().write_fmt(args));
}

/// What `eprint!` does, dropping what is not taken: there is nowhere left to
/// report it.
#[cfg(not(test))]
pub fn stderr(args: std::fmt::Arguments<'_>) {
    let _ = std::io::stderr().write_fmt(args);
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
