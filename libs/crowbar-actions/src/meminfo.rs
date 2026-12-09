// SPDX-License-Identifier: MIT
//! Reader for `/proc/meminfo` byte counters.

use std::collections::BTreeMap;

/// Parses the `kB`-scaled counters of `/proc/meminfo` text into a map from
/// counter name to bytes.
///
/// Lines without a `:` delimiter, without a `kB` unit, with an unparseable
/// value, or whose byte value would overflow `u64` are skipped.
pub fn parse_counters(text: &str) -> BTreeMap<&str, u64> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            let mut words = value.split_whitespace();
            let n = words.next()?.parse::<u64>().ok()?;
            (words.next()? == "kB").then_some((key, n.checked_mul(1024)?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kb_counters_and_skips_missing_wrong_unit_or_overflow() {
        let text = "\
MemTotal:       4194304 kB\n\
MemAvailable:   3145728 kB\n\
HugePages_Total:       0\n\
WrongUnit:          100 MB\n\
BadNum:            nope kB\n\
Overflow: 18446744073709551615 kB\n\
NoColon\n";
        let counters = parse_counters(text);
        assert_eq!(counters.get("MemTotal"), Some(&(4_194_304 * 1024)));
        assert_eq!(counters.get("MemAvailable"), Some(&(3_145_728 * 1024)));
        assert_eq!(counters.get("HugePages_Total"), None);
        assert_eq!(counters.get("WrongUnit"), None);
        assert_eq!(counters.get("BadNum"), None);
        assert_eq!(counters.get("Overflow"), None);
        assert_eq!(counters.len(), 2);
        assert!(parse_counters("").is_empty());
    }
}
