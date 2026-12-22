//! The schema-version gate for the files that hold `mind`'s state (STO-50).

/// The only field every schema version is sure to share.
#[derive(serde::Deserialize)]
struct Probe {
    #[serde(default)]
    version: Option<u64>,
}

/// The `version` a state file declares when it is above `supported`, else
/// `None`. Read on its own, before the rest of the file is parsed: a newer
/// schema may have changed the shape of everything else, and the parse error
/// that shape gives would hide the version (STO-94). A file with no readable
/// version is left for the full parse to accept or report.
// spec: STO-94
pub(crate) fn newer_than(bytes: &[u8], supported: u32) -> Option<u32> {
    let version = serde_json::from_slice::<Probe>(bytes).ok()?.version?;
    (version > u64::from(supported)).then(|| u32::try_from(version).unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: STO-50 STO-94
    #[test]
    fn only_a_version_above_the_supported_one_is_reported() {
        assert_eq!(newer_than(br#"{"version":2,"items":[1,"x"]}"#, 1), Some(2));
        assert_eq!(
            newer_than(br#"{"version":99999999999}"#, 1),
            Some(u32::MAX),
            "a version past u32 is still newer"
        );
        for same_or_unreadable in [
            r#"{"version":1}"#,
            r#"{"items":{}}"#,
            r#"{"version":"2"}"#,
            "not json",
        ] {
            assert_eq!(newer_than(same_or_unreadable.as_bytes(), 1), None);
        }
    }
}
