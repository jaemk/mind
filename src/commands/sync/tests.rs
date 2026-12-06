#![cfg(test)]

use crate::commands::refresh::parse_max_parallel_fetches;

#[test]
fn max_parallel_fetches_parses_a_positive_integer_else_defaults() {
    // spec: CLI-249
    assert_eq!(parse_max_parallel_fetches(None), 8);
    assert_eq!(parse_max_parallel_fetches(Some("")), 8);
    assert_eq!(parse_max_parallel_fetches(Some("0")), 8);
    assert_eq!(parse_max_parallel_fetches(Some("-2")), 8);
    assert_eq!(parse_max_parallel_fetches(Some("many")), 8);
    assert_eq!(parse_max_parallel_fetches(Some("1")), 1);
    assert_eq!(parse_max_parallel_fetches(Some(" 32 ")), 32);
}
