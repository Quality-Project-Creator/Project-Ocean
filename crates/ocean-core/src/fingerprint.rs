//! Stable fingerprints behind the two no-progress breakers.
//!
//! The breakers only count a repeat when the fingerprint is identical, so the
//! hash must not depend on the run: FNV-1a 64 is implemented here instead of
//! `DefaultHasher`, whose output changes between Rust versions.

/// FNV-1a 64-bit offset basis.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a 64-bit prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    })
}

/// Gaps in the form the breaker compares them: trimmed, whitespace runs
/// collapsed to one space, empties dropped, duplicates removed, sorted.
pub fn normalize_gaps(gaps: &[String]) -> Vec<String> {
    let mut normalized: Vec<String> = gaps
        .iter()
        .map(|gap| collapse_whitespace(gap))
        .filter(|gap| !gap.is_empty())
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

/// Fingerprint of the normalised gap set, as 16 hex digits. Two attempts that
/// phrase the same gaps differently share it; one changed gap does not.
pub fn gap_fingerprint(gaps: &[String]) -> String {
    let serialized =
        serde_json::to_string(&normalize_gaps(gaps)).unwrap_or_else(|_| "[]".to_string());
    format!("{:016x}", fnv1a64(serialized.as_bytes()))
}

/// Fingerprint of a reply: whitespace normalised, lowercased, then hashed. A
/// reply that only reformats itself keeps its fingerprint, so the
/// repeated-reply breaker sees through it.
pub fn reply_fingerprint(text: &str) -> String {
    let normalized = collapse_whitespace(text).to_lowercase();
    format!("{:016x}", fnv1a64(normalized.as_bytes()))
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gaps(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn the_hash_is_the_published_fnv1a_64_vector() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn normalisation_trims_collapses_drops_dedups_and_sorts() {
        assert_eq!(
            normalize_gaps(&gaps(&[
                "  b gap  ",
                "a   gap",
                "",
                "   ",
                "b gap",
                "a gap\nwith\tnewline",
            ])),
            gaps(&["a gap", "a gap with newline", "b gap"])
        );
        assert!(normalize_gaps(&[]).is_empty());
    }

    #[test]
    fn a_gap_fingerprint_ignores_order_duplicates_and_whitespace() {
        let baseline = gap_fingerprint(&gaps(&["missing test", "parser panics"]));
        assert_eq!(baseline.len(), 16);
        assert!(baseline.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            gap_fingerprint(&gaps(&[
                "  parser   panics ",
                "missing test",
                "parser panics",
            ])),
            baseline
        );
        assert_ne!(gap_fingerprint(&gaps(&["missing test"])), baseline);
    }

    #[test]
    fn a_real_gap_change_changes_the_fingerprint() {
        let baseline = gap_fingerprint(&gaps(&["missing test", "parser panics"]));
        assert_ne!(
            gap_fingerprint(&gaps(&["missing test", "parser panics on empty input"])),
            baseline
        );
        assert_ne!(gap_fingerprint(&[]), gap_fingerprint(&gaps(&["x"])));
    }

    #[test]
    fn a_reply_fingerprint_ignores_whitespace_and_case_but_not_content() {
        let baseline = reply_fingerprint("All tests pass");
        assert_eq!(baseline.len(), 16);
        assert_eq!(reply_fingerprint("  all   tests\npass  "), baseline);
        assert_ne!(reply_fingerprint("all tests failed"), baseline);
        assert_ne!(reply_fingerprint("all tests pass."), baseline);
    }
}
