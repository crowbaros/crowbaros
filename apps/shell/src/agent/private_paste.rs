// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{
    MAX_ATTACHED_SECRET_NAME_BYTES, MAX_SECRET_FIELDS, SecretValue, valid_attached_secret_name,
};
use std::{collections::BTreeMap, fmt::Write as _, ops::Range};

pub(crate) struct PrivatePaste {
    original: SecretValue,
    clipboard: Range<usize>,
    keys: Vec<(Range<usize>, &'static str)>,
}

impl PrivatePaste {
    pub(crate) fn check(text: SecretValue) -> Result<Self, SecretValue> {
        let keys: Vec<_> = matches(text.as_str()).take(MAX_SECRET_FIELDS + 1).collect();
        if keys.is_empty() {
            Err(text)
        } else {
            Ok(Self {
                clipboard: 0..text.as_str().len(),
                original: text,
                keys,
            })
        }
    }

    pub(crate) fn across_boundary(preview: &str, inserted: Range<usize>, replacing: bool) -> Option<Self> {
        if inserted.is_empty() {
            return None;
        }
        let mut covered = inserted.clone();
        for word in words(preview) {
            let pasted = word.start.max(inserted.start)..word.end.min(inserted.end);
            if pasted.is_empty() || pasted == word {
                continue;
            }
            let complete = |span: &Range<usize>| format_name(&preview[span.clone()]).is_some();
            let key = if replacing && complete(&word) {
                Some(word)
            } else if complete(&pasted) {
                None
            } else {
                [word.start..pasted.end, pasted.start..word.end, word]
                    .into_iter()
                    .find(complete)
            };
            if let Some(key) = key {
                covered.start = covered.start.min(key.start);
                covered.end = covered.end.max(key.end);
            }
        }
        if covered == inserted {
            return None;
        }
        let before = &preview[..covered.start];
        if let Some(name) = assignment(before) {
            covered.start = before.rfind(name)?;
        }
        let mut offer = Self::check(SecretValue::new(&preview[covered.clone()])).ok()?;
        offer.clipboard = inserted.start - covered.start..inserted.end - covered.start;
        Some(offer)
    }

    pub(crate) fn edges(&self) -> Option<(&str, &str)> {
        let text = self.original.as_str();
        (self.clipboard.len() != text.len()).then(|| (&text[..self.clipboard.start], &text[self.clipboard.end..]))
    }

    pub(crate) fn original(&self) -> &str {
        &self.original.as_str()[self.clipboard.clone()]
    }

    pub(crate) fn single_value(&self) -> Option<&str> {
        (self.keys.len() == 1).then(|| &self.original.as_str()[self.keys[0].0.clone()])
    }

    pub(crate) fn private(&self, taken: &[&str]) -> Result<(String, BTreeMap<String, SecretValue>), &'static str> {
        if self.keys.len() > MAX_SECRET_FIELDS {
            return Err("Paste up to eight keys at a time.");
        }
        let text = self.original.as_str();
        let mut message = String::new();
        let mut values = BTreeMap::new();
        let mut start = 0;
        for (range, kind) in &self.keys {
            let assigned = assignment(&text[..range.start]);
            let base = assigned.unwrap_or(kind);
            let name = available_name(base, |name| values.contains_key(name) || taken.contains(&name));
            message.push_str(&text[start..range.start]);
            if range.len() != text.len() {
                if assigned == Some(name.as_str()) {
                    message.push_str("[private]");
                } else {
                    let _ = write!(message, "[private {name}]");
                }
            }
            values.insert(name, SecretValue::new(&text[range.clone()]));
            start = range.end;
        }
        message.push_str(&text[start..]);
        if contains_key(&message)
            || values.keys().any(|name| contains_key(name))
            || values.values().any(|value| message.contains(value.as_str()))
        {
            return Err("Paste each key separately.");
        }
        Ok((message, values))
    }
}

pub(crate) fn available_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_owned();
    for i in 2.. {
        if !taken(&name) {
            break;
        }
        let suffix = format!(" {i}");
        base[..base.floor_char_boundary(MAX_ATTACHED_SECRET_NAME_BYTES - suffix.len())].clone_into(&mut name);
        name.push_str(&suffix);
    }
    name
}

pub(crate) fn contains_key(text: &str) -> bool {
    matches(text).next().is_some()
}

fn assignment(prefix: &str) -> Option<&str> {
    let before = prefix
        .rsplit('\n')
        .next()?
        .trim_end()
        .trim_end_matches(['"', '\''])
        .trim_end();
    let lhs = before.strip_suffix('=')?.trim_end();
    let name = lhs.split_whitespace().next_back()?;
    (valid_attached_secret_name(name) && !contains_key(name)).then_some(name)
}

fn matches(text: &str) -> impl Iterator<Item = (Range<usize>, &'static str)> {
    words(text).filter_map(|range| {
        let name = format_name(&text[range.clone()])?;
        Some((range, name))
    })
}

fn words(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut offset = 0;
    text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
        .map(move |word| {
            let start = offset;
            let end = start + word.len();
            offset = end + text[end..].chars().next().map_or(0, char::len_utf8);
            start..end
        })
}

fn format_name(word: &str) -> Option<&'static str> {
    let alphanumeric = |s: &str| s.bytes().all(|c| c.is_ascii_alphanumeric());
    if let Some(body) = word.strip_prefix("ghp_") {
        return (body.len() == 36 && alphanumeric(body)).then_some("GitHub key");
    }
    if let Some(body) = word.strip_prefix("github_pat_") {
        let (first, second) = body.split_once('_')?;
        return (first.len() == 22 && second.len() == 59 && alphanumeric(first) && alphanumeric(second))
            .then_some("GitHub key");
    }
    if let Some(body) = word.strip_prefix("AIza") {
        return (body.len() == 35).then_some("Google API key");
    }
    if let Some(body) = word.strip_prefix("sk-proj-") {
        return (40..=256).contains(&body.len()).then_some("OpenAI project key");
    }
    if let Some(body) = word.strip_prefix("sk-ant-api03-") {
        return (40..=160).contains(&body.len()).then_some("Anthropic API key");
    }
    let body = word
        .strip_prefix("sk_live_")
        .or_else(|| word.strip_prefix("sk_test_"))?;
    ((24..=128).contains(&body.len()) && alphanumeric(body)).then_some("Stripe key")
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_complete_clipboard_key_never_extends_into_adjacent_words() {
        for (prefix, min, max) in [
            ("sk_test_", 24, 128),
            ("sk_live_", 24, 128),
            ("sk-proj-", 40, 256),
            ("sk-ant-api03-", 40, 160),
        ] {
            for length in min..=max {
                let key = format!("{prefix}{}", "a".repeat(length));
                let preview = format!("{key}notes");
                assert!(PrivatePaste::across_boundary(&preview, 0..key.len(), false).is_none());
            }
        }
    }

    #[test]
    fn completing_a_key_at_the_cursor_keeps_the_words_that_follow_it() {
        for key in [
            format!("ghp_{}", "a".repeat(36)),
            format!("github_pat_{}_{}", "a".repeat(22), "b".repeat(59)),
            format!("AIza{}", "b".repeat(35)),
            format!("sk_test_{}", "c".repeat(24)),
            format!("sk_live_{}", "d".repeat(128)),
            format!("sk-proj-{}", "e".repeat(40)),
            format!("sk-ant-api03-{}", "f".repeat(160)),
        ] {
            for split in 1..key.len() {
                let prefix = format!("TOKEN={}", &key[..split]);
                let tail = &key[split..];
                let preview = format!("{prefix}{tail}notes");
                let inserted = prefix.len()..prefix.len() + tail.len();
                let offer = PrivatePaste::across_boundary(&preview, inserted, false).unwrap();
                assert!(offer.single_value() == Some(key.as_str()));
                assert_eq!(offer.edges(), Some((prefix.as_str(), "")));
                let (public, values) = offer.private(&[]).unwrap();
                assert_eq!(public, "TOKEN=[private]");
                assert!(values["TOKEN"].as_str() == key);
            }
        }
    }

    #[test]
    fn a_complete_clipboard_key_stays_intact_beside_a_partial_one() {
        let prefix = "FIRST=ghp_";
        let tail = "a".repeat(36);
        let second = format!("sk_test_{}", "b".repeat(24));
        let clipboard = format!("{tail}\nSECOND={second}");
        let preview = format!("{prefix}{clipboard}notes");
        let inserted = prefix.len()..prefix.len() + clipboard.len();
        let offer = PrivatePaste::across_boundary(&preview, inserted, false).unwrap();
        let (public, values) = offer.private(&[]).unwrap();
        assert_eq!(public, "FIRST=[private]\nSECOND=[private]");
        assert!(values["FIRST"].as_str() == format!("ghp_{tail}"));
        assert!(values["SECOND"].as_str() == second);
        assert_eq!(offer.edges(), Some((prefix, "")));
    }

    #[test]
    fn each_supported_shape_is_quarantined_and_never_used_as_a_name() {
        for (value, label) in [
            (format!("ghp_{}", "a".repeat(36)), "GitHub key"),
            (
                format!("github_pat_{}_{}", "a".repeat(22), "b".repeat(59)),
                "GitHub key",
            ),
            (format!("AIza{}", "a".repeat(35)), "Google API key"),
            (format!("sk-proj-{}", "a_b-".repeat(35)), "OpenAI project key"),
            (format!("sk-ant-api03-{}", "a_b-".repeat(24)), "Anthropic API key"),
            (format!("sk_live_{}", "a".repeat(24)), "Stripe key"),
            (format!("sk_test_{}", "a".repeat(99)), "Stripe key"),
        ] {
            let offer = PrivatePaste::check(SecretValue::new(&value)).unwrap();
            assert_eq!(offer.single_value(), Some(value.as_str()));
            let (text, values) = offer.private(&[]).unwrap();
            assert_eq!(text, "");
            assert_eq!(values[label].as_str(), value);
            assert_eq!(offer.original(), value);
        }
    }

    #[test]
    fn ordinary_prose_identifiers_and_hashes_pass_through() {
        for text in [
            "Read GitHub and Google API documentation. Be careful with sk-proj- keys.".to_owned(),
            "a".repeat(40),
            "0".repeat(64),
            format!("TOKEN={}", "b".repeat(128)),
            "e828cd12-9762-4d55-8ad3-7fa992d813ca".into(),
            format!("id_ghp_{}", "a".repeat(36)),
            format!("ghp_{}x", "a".repeat(36)),
            format!("ghp_{}", "b".repeat(35)),
            "sk_test_example".into(),
            "sk-ant-api03-EXAMPLE".into(),
            "github_pat_Example".into(),
            "AIzaExample".into(),
        ] {
            assert!(PrivatePaste::check(SecretValue::new(text)).is_err());
        }
    }

    #[test]
    fn multiple_keys_get_distinct_names_without_losing_a_line_or_overwriting_a_chip() {
        let first = format!("ghp_{}", "a".repeat(36));
        let second = format!("ghp_{}", "b".repeat(36));
        let text = format!("First\r\n  export TOKEN = '{first}'\r\nTOKEN={second}\nDone");
        let offer = PrivatePaste::check(SecretValue::new(text.clone())).unwrap();
        assert!(offer.single_value().is_none());
        let (public, values) = offer.private(&["TOKEN"]).unwrap();
        assert_eq!(
            public,
            "First\r\n  export TOKEN = '[private TOKEN 2]'\r\nTOKEN=[private TOKEN 3]\nDone"
        );
        assert_eq!(values["TOKEN 2"].as_str(), first);
        assert_eq!(values["TOKEN 3"].as_str(), second);
        assert_eq!(offer.original(), text);
        let too_many =
            PrivatePaste::check(SecretValue::new(format!("{first}\n").repeat(MAX_SECRET_FIELDS + 1))).unwrap();
        assert!(too_many.private(&[]).is_err());
    }

    #[test]
    fn a_second_copy_inside_an_identifier_cannot_reach_public_text() {
        let key = format!("ghp_{}", "b".repeat(36));
        for text in [
            format!("TOKEN={key}\nrequest_{key}_end"),
            format!("{key}\nNAME_{key}={key}"),
        ] {
            let offer = PrivatePaste::check(SecretValue::new(text)).unwrap();
            assert!(offer.private(&[]).is_err());
        }
    }

    proptest! {
        #[test]
        fn private_replacement_preserves_surrounding_lines_and_the_assignment_name(
            before in ".{0,64}", name in "[A-Z_][A-Z_0-9]{0,30}", body in "[A-Za-z0-9]{36}", after in ".{0,64}"
        ) {
            let key = format!("ghp_{body}");
            let text = format!("{before}\n{name}={key}\n{after}");
            let offer = PrivatePaste::check(SecretValue::new(text.clone())).unwrap();
            let (public, values) = offer.private(&[]).unwrap();
            prop_assert_eq!(public, format!("{}\n{}=[private]\n{}", before, name, after));
            prop_assert_eq!(values[&name].as_str(), key);
            prop_assert_eq!(offer.original(), text);
        }
    }
}
