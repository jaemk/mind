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
mod tests {
    use super::*;
    use std::path::PathBuf;

    // ---- DSC-91: shared metadata size cap ----------------------------------

    use std::sync::atomic::{AtomicU32, Ordering};
    static CAP_N: AtomicU32 = AtomicU32::new(0);

    fn cap_tmp(label: &str) -> PathBuf {
        let n = CAP_N.fetch_add(1, Ordering::SeqCst);
        std::env::temp_dir().join(format!("mind-metacap-{}-{label}-{n}", std::process::id()))
    }

    #[test]
    fn read_capped_metadata_reads_a_normal_file() {
        // spec: DSC-91
        let path = cap_tmp("ok");
        std::fs::write(&path, "hello metadata").unwrap();
        let text = read_capped_metadata(&path).expect("small file must read fine");
        assert_eq!(text, "hello metadata");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_capped_metadata_refuses_an_oversized_file_naming_it() {
        // spec: DSC-91
        // A file at (limit + 1) bytes must be refused with MetadataTooLarge
        // naming the path and the limit. Built as a sparse file (`set_len`) so
        // the test itself never allocates/writes METADATA_SIZE_LIMIT bytes.
        let path = cap_tmp("big");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(METADATA_SIZE_LIMIT + 1).unwrap();
        drop(file);
        let err = read_capped_metadata(&path).expect_err("oversized file must be refused");
        match &err {
            MindError::MetadataTooLarge { path: p, limit } => {
                assert_eq!(p, &path, "error must name the offending file");
                assert_eq!(*limit, METADATA_SIZE_LIMIT, "error must name the limit");
            }
            other => panic!("expected MetadataTooLarge, got: {other:?}"),
        }
        let msg = err.to_string();
        assert!(
            msg.contains(&path.display().to_string()),
            "message must name the file: {msg}"
        );
        assert!(msg.contains("8 MiB"), "message must name the limit: {msg}");
        assert!(
            msg.contains("trim the file, move large content out of it, or raise the cap with --max-metadata-size"),
            "message must say what to do: {msg}"
        );
        assert_eq!(err.kind(), "metadata-too-large", "kind slug must be stable");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_text_capped_skips_an_oversized_or_non_utf8_file_and_reads_the_rest() {
        // spec: DSC-125
        let ok = cap_tmp("text-ok");
        std::fs::write(&ok, "a {{ns:b}} c").unwrap();
        assert_eq!(read_text_capped(&ok).unwrap(), "a {{ns:b}} c");

        // Exactly at the limit passes; one byte over is refused, without the
        // whole file being read (the sparse file is never materialized).
        let at = cap_tmp("text-at");
        let f = std::fs::File::create(&at).unwrap();
        f.set_len(CONTENT_SIZE_LIMIT).unwrap();
        drop(f);
        assert_eq!(
            read_text_capped(&at).unwrap().len() as u64,
            CONTENT_SIZE_LIMIT
        );
        let over = cap_tmp("text-over");
        let f = std::fs::File::create(&over).unwrap();
        f.set_len(CONTENT_SIZE_LIMIT + 1).unwrap();
        drop(f);
        let e = read_text_capped(&over).expect_err("over the limit");
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
        // A small limit through the same reader, for the boundary itself.
        let small = cap_tmp("text-small");
        std::fs::write(&small, "12345").unwrap();
        assert_eq!(read_text_capped_with(&small, 5).unwrap(), "12345");
        assert!(read_text_capped_with(&small, 4).is_err());

        let bin = cap_tmp("text-bin");
        std::fs::write(&bin, [0xff, 0xfe, 0x00]).unwrap();
        assert!(read_text_capped(&bin).is_err());
        assert!(read_text_capped(&cap_tmp("text-missing")).is_err());
        for p in [ok, at, over, small, bin] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn read_capped_metadata_a_file_exactly_at_the_limit_is_accepted() {
        // spec: DSC-91 -- the cap is exclusive: exactly `limit` bytes must pass.
        let path = cap_tmp("exact");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(METADATA_SIZE_LIMIT).unwrap();
        drop(file);
        let text = read_capped_metadata(&path).expect("a file exactly at the cap must be OK");
        assert_eq!(text.len() as u64, METADATA_SIZE_LIMIT);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_capped_metadata_missing_file_is_plain_io_error() {
        // spec: DSC-91 -- a nonexistent file surfaces as a plain Io error, not
        // MetadataTooLarge, so callers that treat "absent" specially still can.
        let path = cap_tmp("missing");
        let err = read_capped_metadata(&path).unwrap_err();
        assert!(
            matches!(err, MindError::Io { .. }),
            "missing file must be a plain Io error: {err:?}"
        );
    }

    // ---- DSC-103..107: the configurable cap --------------------------------
    //
    // These exercise `read_capped_metadata_with` rather than the process-wide
    // limit: every test in this binary shares that one atomic, so a test that
    // set it would change the cap under whatever else is running concurrently.
    // The wiring from flag/env/config into the atomic is covered end-to-end
    // through the real binary in tests/cli_install_items.rs (the metadata-cap
    // cluster: the flag, `MIND_MAX_METADATA_SIZE`, the config key, their
    // precedence, and the zero/unlimited spellings).

    #[test]
    fn a_raised_cap_admits_a_file_the_default_refuses() {
        // spec: DSC-103
        let path = cap_tmp("raised");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(METADATA_SIZE_LIMIT + 1).unwrap();
        drop(file);
        read_capped_metadata_with(&path, METADATA_SIZE_LIMIT)
            .expect_err("the default cap must still refuse it");
        let text = read_capped_metadata_with(&path, METADATA_SIZE_LIMIT * 2)
            .expect("a raised cap must admit it");
        assert_eq!(text.len() as u64, METADATA_SIZE_LIMIT + 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_lowered_cap_refuses_a_file_the_default_admits() {
        // spec: DSC-103 -- the knob tightens as well as loosens, which is why it
        // takes a size rather than being an allow-large boolean.
        let path = cap_tmp("lowered");
        std::fs::write(&path, "0123456789").unwrap();
        read_capped_metadata_with(&path, METADATA_SIZE_LIMIT).expect("the default admits 10 bytes");
        let err = read_capped_metadata_with(&path, 9).expect_err("a 9-byte cap must refuse it");
        match &err {
            MindError::MetadataTooLarge { limit, .. } => assert_eq!(*limit, 9),
            other => panic!("expected MetadataTooLarge, got: {other:?}"),
        }
        assert!(
            err.to_string().contains("9 bytes"),
            "a sub-KiB cap must not render as '0 MiB': {err}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_unlimited_cap_reads_the_whole_file() {
        // spec: DSC-107 -- u64::MAX is the no-ceiling value, and `limit + 1`
        // must not wrap to a zero-byte read.
        let path = cap_tmp("unlimited");
        std::fs::write(&path, "every byte of it").unwrap();
        let text = read_capped_metadata_with(&path, u64::MAX).expect("unlimited must read");
        assert_eq!(text, "every byte of it");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_too_large_message_names_the_flag_that_raises_the_cap() {
        // spec: DSC-106 -- the refusal has to name the remedy, or the cap reads
        // as a hard limit of the format.
        let err = MindError::MetadataTooLarge {
            path: PathBuf::from("/src/mind.toml"),
            limit: METADATA_SIZE_LIMIT,
        };
        let msg = err.to_string();
        assert!(
            msg.contains("--max-metadata-size"),
            "message must name the flag: {msg}"
        );
        assert!(msg.contains("8 MiB"), "message must name the cap: {msg}");
    }

    #[test]
    fn parse_metadata_size_accepts_every_documented_form() {
        // spec: DSC-105
        for (raw, want) in [
            ("16777216", 16_777_216u64),
            ("512B", 512),
            ("32MiB", 32 * 1024 * 1024),
            ("32mib", 32 * 1024 * 1024),
            ("32M", 32 * 1024 * 1024),
            ("32 MiB", 32 * 1024 * 1024),
            ("512KiB", 512 * 1024),
            ("512K", 512 * 1024),
            ("2GiB", 2 * 1024 * 1024 * 1024),
            ("2G", 2 * 1024 * 1024 * 1024),
            // decimal suffixes are decimal, not a second spelling of binary
            ("16MB", 16_000_000),
            ("16KB", 16_000),
            ("1GB", 1_000_000_000),
            // no ceiling
            ("unlimited", u64::MAX),
            ("none", u64::MAX),
            ("0", u64::MAX),
            // spec: DSC-110 -- and every other spelling of zero, unit or not
            ("00", u64::MAX),
            ("0B", u64::MAX),
            ("0KiB", u64::MAX),
            ("0MiB", u64::MAX),
            ("0GB", u64::MAX),
            ("0 mib", u64::MAX),
        ] {
            assert_eq!(
                parse_metadata_size(raw),
                Ok(want),
                "'{raw}' must parse as {want}"
            );
        }
    }

    #[test]
    fn parse_metadata_size_refuses_what_it_cannot_represent_exactly() {
        // spec: DSC-105 -- a fraction is refused rather than rounded, and an
        // unknown unit is refused rather than read as bytes: silently using a
        // different cap than the one written is the failure worth avoiding.
        for raw in ["", "   ", "1.5MiB", "MiB", "16PB", "16 tons", "-1", "1e6"] {
            assert!(
                parse_metadata_size(raw).is_err(),
                "'{raw}' must not parse to a size"
            );
        }
        let err = parse_metadata_size("18446744073709551615GiB")
            .expect_err("an overflowing size must be refused, not wrapped");
        assert!(err.contains("overflow"), "message must say why: {err}");
    }

    #[test]
    fn parse_metadata_size_names_a_fraction_as_a_fraction() {
        // spec: DSC-105 -- the digit scan stops at the `.`, which used to leave
        // the refusal blaming `.5mib` as an unknown *unit*: a token the
        // operator never wrote, sending them to the unit table instead of to
        // the decimal point. Say what is actually wrong and what to write.
        let err = parse_metadata_size("1.5MiB").expect_err("a fraction must be refused");
        assert!(
            err.contains("fractional"),
            "the message must name the fraction as the problem: {err}"
        );
        assert!(
            !err.contains("is not a known size unit"),
            "the message must not blame an invented unit token: {err}"
        );
        assert!(
            err.contains("1536KiB"),
            "the message must show the whole-unit equivalent to write: {err}"
        );
    }

    #[test]
    fn parse_metadata_size_reads_every_zero_spelling_as_unlimited() {
        // spec: DSC-110 -- the rule is the parser's, not a caller's: a library
        // caller and the CLI both get "no ceiling" for `0B`, where previously
        // only the CLI did (its setter rescued the literal 0) and a direct
        // caller got a cap of zero bytes, which refuses every metadata file.
        for raw in ["0", "00", "0b", "0B", "0KiB", "0MiB", "0GB", " 0 mib "] {
            assert_eq!(
                parse_metadata_size(raw),
                Ok(u64::MAX),
                "'{raw}' must read as unlimited"
            );
        }
        // A non-zero count is unaffected: the fold-in is about zero alone.
        assert_eq!(parse_metadata_size("1B"), Ok(1));
        assert_eq!(parse_metadata_size("10MiB"), Ok(10 * 1024 * 1024));
    }

    #[test]
    fn format_metadata_size_uses_the_largest_exact_unit() {
        // spec: DSC-106 -- the same rendering serves the refusal and `config
        // show`, so a cap reads back the way it was written.
        assert_eq!(format_metadata_size(8 * 1024 * 1024), "8 MiB");
        assert_eq!(format_metadata_size(512 * 1024), "512 KiB");
        assert_eq!(format_metadata_size(2 * 1024 * 1024 * 1024), "2 GiB");
        assert_eq!(format_metadata_size(1500), "1500 bytes");
        assert_eq!(format_metadata_size(0), "0 bytes");
        assert_eq!(format_metadata_size(u64::MAX), "unlimited");
    }

    #[test]
    fn the_unresolved_limit_is_the_documented_default() {
        // spec: DSC-104 -- with none of the three origins set, the cap is
        // METADATA_SIZE_LIMIT, so a library caller that never resolves one
        // behaves exactly as before the knob existed.
        //
        // Nothing here writes the process-wide limit: every test in this binary
        // shares that atomic, and a test that set it would change the cap under
        // whatever else is running. `0` mapping to "no ceiling" is asserted
        // end-to-end against the real binary instead.
        assert_eq!(metadata_size_limit(), METADATA_SIZE_LIMIT);
    }
}
