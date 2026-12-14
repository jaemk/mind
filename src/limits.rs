//! Size caps on reading source-controlled files: the configurable metadata
//! cap (DSC-91, DSC-103..110) and the fixed item content cap (DSC-125), with the
//! bounded readers that enforce them.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{MindError, Result};

/// Default size cap for a source-controlled metadata file read during
/// discovery: a `mind.toml`, an item's frontmatter block (`SKILL.md`/agent/rule
/// `.md`), or a Claude plugin/marketplace manifest
/// (`.claude-plugin/plugin.json` / `marketplace.json`). DSC-91.
///
/// These are hand-authored text files a maintainer edits directly; the largest
/// legitimate one in this repo's own examples is a few KB. 8 MiB is chosen as a
/// generous ceiling that sits orders of magnitude above any real metadata file
/// while still bounding how much memory a single melded source can force `mind`
/// to allocate while scanning or installing it. This cap covers metadata reads
/// ONLY. Item content text reads have their own fixed limit
/// ([`CONTENT_SIZE_LIMIT`], DSC-125); hashing and copying stay uncapped (see
/// spec/discovery.md DSC-90).
///
/// It is a *default*, not a constant of the format: an operator who has a
/// legitimate metadata file past it raises (or lowers, or removes) the ceiling
/// with `--max-metadata-size`, `MIND_MAX_METADATA_SIZE`, or the
/// `max-metadata-size` config key (DSC-103..106). Only this default changes
/// with the flag; the reader, the refusal, and the bounded-read guarantee are
/// the same either way.
pub const METADATA_SIZE_LIMIT: u64 = 8 * 1024 * 1024;

/// The sentinel [`EFFECTIVE_METADATA_LIMIT`] holds while unresolved. `0` cannot
/// collide with a real limit: every zero-valued spelling of "no ceiling"
/// resolves to [`u64::MAX`] (see [`parse_metadata_size`], DSC-110), never to
/// zero.
const METADATA_LIMIT_UNSET: u64 = 0;

/// The process-wide metadata cap, resolved once at startup from the flag, the
/// environment, and the config file (DSC-104) and read by every metadata read
/// thereafter. Holds [`METADATA_LIMIT_UNSET`] until [`set_metadata_size_limit`]
/// runs, so a library caller that never resolves one (a unit test, the TUI's
/// own entry points) gets [`METADATA_SIZE_LIMIT`].
static EFFECTIVE_METADATA_LIMIT: AtomicU64 = AtomicU64::new(METADATA_LIMIT_UNSET);

/// Install the resolved metadata cap for the rest of the process (DSC-103).
///
/// Called once from `main::run` before any dispatch, so every metadata read in
/// the run sees the same ceiling.
///
/// The `0` mapping here is sentinel protection, NOT the zero-means-unlimited
/// rule: that rule lives in [`parse_metadata_size`] alone (DSC-110), which
/// never hands this function a zero. [`METADATA_LIMIT_UNSET`] IS zero, so a
/// caller passing a literal `0` (only reachable by calling this function
/// directly, not through a parsed cap) would otherwise re-arm the sentinel and
/// silently restore the default rather than setting anything.
pub fn set_metadata_size_limit(limit: u64) {
    let limit = if limit == METADATA_LIMIT_UNSET {
        u64::MAX
    } else {
        limit
    };
    EFFECTIVE_METADATA_LIMIT.store(limit, Ordering::Relaxed);
}

/// The metadata cap in effect: whatever [`set_metadata_size_limit`] installed,
/// else the [`METADATA_SIZE_LIMIT`] default.
pub fn metadata_size_limit() -> u64 {
    match EFFECTIVE_METADATA_LIMIT.load(Ordering::Relaxed) {
        METADATA_LIMIT_UNSET => METADATA_SIZE_LIMIT,
        limit => limit,
    }
}

/// Parse a metadata size cap as written on the command line, in the
/// environment, or in `config.toml` (DSC-105).
///
/// Accepts a bare byte count (`16777216`), a binary-suffixed size (`16MiB`,
/// and the bare `16M`/`16K`/`16G` spellings, which are binary), a
/// decimal-suffixed size (`16MB` = 16_000_000), an explicit `512B`, `unlimited`
/// or `none`, or ANY zero-valued size (`0`, `00`, `0B`, `0MiB`, ...) for no
/// ceiling at all. Case and internal whitespace are not significant. A fraction
/// (`1.5MiB`) is refused rather than rounded, so a value that cannot be
/// represented exactly is never silently changed.
///
/// spec: DSC-110 -- zero means "unlimited" HERE, once, for every spelling of
/// it. A cap of literally zero bytes would refuse every metadata file including
/// the source's own `mind.toml`, so no operator can mean it; reading only the
/// bare `0` that way and letting `0B`/`0MiB` through as a real zero split the
/// rule between this parser and whoever installed the result, so a library
/// caller and the CLI disagreed on what `0B` meant. Every origin (flag,
/// environment, config key) resolves through this one function, so folding the
/// rule in here is what makes them agree.
///
/// Returns the byte count, with "no ceiling" as [`u64::MAX`]. The error is a
/// bare message: the caller knows which of the three origins it came from and
/// wraps it in [`MindError::BadMetadataSize`] accordingly.
pub fn parse_metadata_size(raw: &str) -> std::result::Result<u64, String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        return Err("the value is empty".to_string());
    }
    if matches!(cleaned.as_str(), "unlimited" | "none") {
        return Ok(u64::MAX);
    }

    let digits_end = cleaned
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(cleaned.len());
    let (digits, suffix) = cleaned.split_at(digits_end);
    if digits.is_empty() {
        return Err(format!("'{raw}' does not start with a number"));
    }
    // A fractional size stops the digit scan at the `.`, leaving a suffix like
    // `.5mib` that is not a unit at all. Naming it as an unknown unit sent the
    // operator looking for a unit they never wrote, so say what is actually
    // wrong.
    if suffix.starts_with('.') {
        return Err(format!(
            "'{raw}' is a fractional size, which is not accepted (write a whole number of a \
             smaller unit instead, e.g. 1536KiB rather than 1.5MiB)"
        ));
    }
    let multiplier: u64 = match suffix {
        "" | "b" => 1,
        "k" | "kib" => 1024,
        "kb" => 1_000,
        "m" | "mib" => 1024 * 1024,
        "mb" => 1_000_000,
        "g" | "gib" => 1024 * 1024 * 1024,
        "gb" => 1_000_000_000,
        other => {
            return Err(format!(
                "'{other}' is not a known size unit (use B, KiB/KB, MiB/MB, GiB/GB, or no unit \
                 for bytes)"
            ));
        }
    };
    let count: u64 = digits
        .parse()
        .map_err(|_| format!("'{digits}' is not a whole number of units"))?;
    // spec: DSC-110 -- every zero-valued spelling, with or without a unit, is
    // "no ceiling", exactly as the bare `0` and the words are.
    if count == 0 {
        return Ok(u64::MAX);
    }
    count
        .checked_mul(multiplier)
        .ok_or_else(|| format!("'{raw}' overflows a 64-bit byte count"))
}

/// Render a byte count the way [`MindError::MetadataTooLarge`] and
/// `config show` report it: the largest binary unit that divides it exactly, so
/// the 8 MiB default reads as `8 MiB` and a 1500-byte cap reads as `1500 bytes`
/// rather than `0 MiB`.
pub fn format_metadata_size(bytes: u64) -> String {
    if bytes == u64::MAX {
        return "unlimited".to_string();
    }
    for (unit, scale) in [
        ("GiB", 1024 * 1024 * 1024),
        ("MiB", 1024 * 1024),
        ("KiB", 1024u64),
    ] {
        if bytes >= scale && bytes.is_multiple_of(scale) {
            return format!("{} {unit}", bytes / scale);
        }
    }
    format!("{bytes} bytes")
}

/// Read `path` into a `String`, refusing (with [`MindError::MetadataTooLarge`])
/// a file above the cap in effect ([`metadata_size_limit`]) -- WITHOUT first
/// allocating the whole file. Reads at most `limit + 1` bytes via `Read::take`,
/// so an oversized file's cost is bounded by the cap, not by its actual size.
///
/// Shared by every metadata reader (`mindfile.rs`, `frontmatter.rs`,
/// `plugin_manifest.rs`) so the limit and the error are defined exactly once.
/// A non-UTF-8 file surfaces as a plain [`MindError::Io`] (matching
/// `std::fs::read_to_string`'s behavior); other I/O failures (e.g. not found)
/// also surface as `MindError::Io`, leaving the caller to decide how to treat
/// them (several metadata readers treat a NotFound source as "absent", not an
/// error).
pub fn read_capped_metadata(path: &Path) -> Result<String> {
    read_capped_metadata_with(path, metadata_size_limit())
}

/// [`read_capped_metadata`] for a source's own manifest `file` describing `dir`
/// (DSC-126): a symlink is followed only when it resolves inside `dir`. One
/// that resolves elsewhere, or to nothing, gets the same refusal, so the result
/// says nothing about a file outside the source. A missing (non-link) file is
/// still a `NotFound` I/O error the caller may read as "no manifest".
pub fn read_capped_manifest(dir: &Path, file: &Path) -> Result<String> {
    // spec: DSC-126
    if std::fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_symlink()) {
        let inside = match (file.canonicalize(), dir.canonicalize()) {
            (Ok(target), Ok(dir)) => target.starts_with(&dir),
            _ => false,
        };
        if !inside {
            return Err(MindError::io(
                file,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "is a symlink that does not resolve inside the source; a source manifest \
                     must be the source's own file",
                ),
            ));
        }
    }
    read_capped_metadata(file)
}

/// [`read_capped_metadata`] against an explicit cap rather than the process
/// one, so a test can exercise the bound without touching global state that
/// every other test in the binary shares.
pub(crate) fn read_capped_metadata_with(path: &Path, limit: u64) -> Result<String> {
    use std::io::Read as _;

    let file = std::fs::File::open(path).map_err(|e| MindError::io(path, e))?;
    let mut buf = Vec::new();
    // saturating: an unlimited cap is u64::MAX, where `+ 1` would wrap to 0 and
    // read nothing at all.
    file.take(limit.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| MindError::io(path, e))?;
    if buf.len() as u64 > limit {
        return Err(MindError::MetadataTooLarge {
            path: path.to_path_buf(),
            limit,
        });
    }
    String::from_utf8(buf).map_err(|e| {
        MindError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::InvalidData, e),
        )
    })
}

/// The most of one item content file `mind` reads as text (DSC-125). Fixed, not
/// the metadata knob (DSC-103): a lowered metadata cap must not hide a
/// workflow's `{{ns:}}` edge, and 16 MiB is far above any real skill file.
pub const CONTENT_SIZE_LIMIT: u64 = 16 * 1024 * 1024;

/// Read an item's own content file as text, at most [`CONTENT_SIZE_LIMIT`].
///
/// `read_to_string` allocates the file's whole size, and a git repo packs a
/// multi-GB file of repeated bytes into a few MB, so a scan, expansion, or
/// review of a hostile source could exhaust memory. An oversized file, like a
/// non-UTF-8 one, is an `Err` the caller skips as "not text mind reads".
pub fn read_text_capped(path: &Path) -> std::io::Result<String> {
    read_text_capped_with(path, CONTENT_SIZE_LIMIT)
}

pub(crate) fn read_text_capped_with(path: &Path, limit: u64) -> std::io::Result<String> {
    use std::io::Read as _;

    let mut buf = Vec::new();
    std::fs::File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file exceeds the size cap",
        ));
    }
    String::from_utf8(buf).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests;
