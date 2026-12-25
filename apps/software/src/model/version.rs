// SPDX-License-Identifier: MIT

/// The version alone out of what an app or its maker's release says of it:
/// `1.3.4` for `Spotify version 1.3.4, Copyright (c)` and for `1:1.3.4`. Words
/// that hold no such number are kept, their first line alone.
pub fn version_in(words: &str) -> &str {
    let numbers = words.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')'));
    let mut numbers = numbers.map(|word| {
        let word = word.strip_prefix('v').unwrap_or(word);
        match word.split_once(':') {
            Some((epoch, version)) if !epoch.is_empty() && epoch.bytes().all(|b| b.is_ascii_digit()) => version,
            _ => word,
        }
    });
    let version = numbers.find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'));
    version.unwrap_or_else(|| words.lines().next().unwrap_or_default().trim())
}

#[cfg(test)]
mod tests {
    use super::version_in;
    use proptest::prelude::*;

    #[test]
    fn a_version_is_found_in_what_programs_say() {
        for (words, version) in [
            (
                "Spotify version 1.3.4.258.gc60b10b0946a, Copyright (c) 2026, Spotify Ltd",
                "1.3.4.258.gc60b10b0946a",
            ),
            ("1:1.3.4.258.gc60b10b0946a", "1.3.4.258.gc60b10b0946a"),
            ("Google Chrome 159.0.8154.112 ", "159.0.8154.112"),
            ("2.4.1 (Claude Code)", "2.4.1"),
            ("codex-cli 0.177.1", "0.177.1"),
            ("v1.16.2", "1.16.2"),
            ("6.0.5.1_1", "6.0.5.1_1"),
            ("nightly\nbuilt today", "nightly"),
            ("release-7", "release-7"),
            ("", ""),
        ] {
            assert_eq!(version_in(words), version, "{words}");
        }
    }

    proptest! {
        #[test]
        fn a_version_is_a_part_of_the_words_and_is_its_own_version(words in "\\PC{0,40}") {
            let version = version_in(&words);
            prop_assert!(words.contains(version));
            prop_assert_eq!(version_in(version), version);
        }
    }
}
