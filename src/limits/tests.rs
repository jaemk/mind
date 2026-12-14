#![cfg(test)]

use super::*;
use std::path::PathBuf;

// ---- DSC-91: shared metadata size cap ----------------------------------

use std::sync::atomic::{AtomicU32, Ordering};
static CAP_N: AtomicU32 = AtomicU32::new(0);

fn cap_tmp(label: &str) -> PathBuf {
    let n = CAP_N.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("mind-metacap-{}-{label}-{n}", std::process::id()))
}

// DSC-126: a manifest symlink is read only when it resolves inside the
// directory it describes; outside and dangling get the same refusal.
#[cfg(unix)]
#[test]
fn read_capped_manifest_follows_a_link_only_inside_its_dir() {
    // spec: DSC-126
    let base = cap_tmp("manifest");
    let dir = base.join("src");
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/real.toml"), "inside").unwrap();
    std::fs::write(base.join("secret.toml"), "outside").unwrap();
    let file = dir.join("mind.toml");

    std::fs::write(&file, "plain").unwrap();
    assert_eq!(read_capped_manifest(&dir, &file).unwrap(), "plain");

    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("config/real.toml", &file).unwrap();
    assert_eq!(read_capped_manifest(&dir, &file).unwrap(), "inside");

    let refusal = |target: &std::path::Path| {
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(target, &file).unwrap();
        let err = read_capped_manifest(&dir, &file).unwrap_err();
        let MindError::Io { source, .. } = &err else {
            panic!("expected Io, got {err:?}");
        };
        assert_eq!(source.kind(), std::io::ErrorKind::InvalidInput);
        source.to_string()
    };
    let outside = refusal(&base.join("secret.toml"));
    let dangling = refusal(&base.join("absent.toml"));
    assert_eq!(outside, dangling, "the two refusals must not differ");
    let _ = std::fs::remove_dir_all(&base);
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
        msg.contains(
            "trim the file, move large content out of it, or raise the cap with --max-metadata-size"
        ),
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
// through the real binary in tests/cli/install_items.rs (the metadata-cap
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
