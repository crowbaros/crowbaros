use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};

fn credential(word: &str) -> bool {
    let stem = ["file", "value", "path", "env", "variable", "hash", "data", "raw"]
        .iter()
        .find_map(|postfix| word.strip_suffix(postfix))
        .unwrap_or(word);
    let label = stem.strip_suffix('s').filter(|_| !stem.ends_with("ss")).unwrap_or(stem);
    if matches!(
        label,
        "compat" | "bypass" | "compass" | "hotkey" | "monkey" | "hockey" | "donkey" | "turkey"
    ) {
        return false;
    }
    [
        "pass",
        "pwd",
        "pat",
        "jwt",
        "cred",
        "auth",
        "authorization",
        "header",
        "cookie",
        "password",
        "passwd",
        "passcode",
        "passphrase",
        "secret",
        "token",
        "credential",
        "bearer",
        "key",
    ]
    .iter()
    .any(|suffix| label.ends_with(suffix))
}

fn labelled(field: &str, sensitive: impl Fn(&str) -> bool) -> bool {
    field.split(|c: char| !c.is_ascii_alphabetic()).any(|part| {
        let lower = part.to_ascii_lowercase();
        if sensitive(&lower) {
            return true;
        }
        let bytes = part.as_bytes();
        let mut start = 0;
        for at in 1..bytes.len() {
            if bytes[at].is_ascii_uppercase()
                && (bytes[at - 1].is_ascii_lowercase() || bytes.get(at + 1).is_some_and(u8::is_ascii_lowercase))
            {
                if sensitive(&lower[start..at]) {
                    return true;
                }
                start = at;
            }
        }
        start != 0 && sensitive(&lower[start..])
    })
}

pub(crate) fn private_field(field: &str) -> bool {
    labelled(field, credential)
}

pub(crate) fn private_label(field: &str) -> bool {
    labelled(field, |word| word == "private" || credential(word))
}

pub(crate) fn credential_marker(lower: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
        .any(|part| {
            ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-", "eyjh"]
                .iter()
                .any(|marker| part.starts_with(marker))
        })
        || lower.contains("-----begin ")
        || lower.contains("bearer ")
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.len() >= 32 && part.bytes().any(|b| b.is_ascii_digit()))
}

pub(crate) fn basic_auth(scheme: &str, value: &str) -> bool {
    scheme.eq_ignore_ascii_case("basic")
        && STANDARD_NO_PAD
            .decode(value.trim().trim_end_matches('='))
            .is_ok_and(|decoded| zeroize::Zeroizing::new(decoded).contains(&b':'))
}

pub(crate) fn user_option(arg: &str, next: Option<&str>) -> bool {
    ((arg.starts_with("-u") || arg.starts_with("--user=")) && arg.contains(':'))
        || (matches!(arg, "-u" | "--user") && next.is_some_and(|value| value.contains(':')))
}

pub(crate) fn in_definition(text: &str) -> bool {
    if credential_marker(&text.to_ascii_lowercase()) {
        return true;
    }
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let next = words.peek().copied();
        if user_option(word, next)
            || next.is_some_and(|value| basic_auth(word, value))
            || word
                .split_once("://")
                .is_some_and(|(_, url)| url.split(['/', '?', '#']).next().is_some_and(|host| host.contains('@')))
            || word.split(['?', '&', ',', ';', '{']).any(|piece| {
                piece
                    .split_once(['=', ':'])
                    .is_some_and(|(name, _)| private_field(name))
            })
            || ((word.starts_with("--") || next.is_some_and(|next| next.starts_with(['=', ':'])))
                && private_field(word))
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn shared_basic_credentials_stay_private_in_prose_and_markdown() {
        for text in [
            "Use Basic YTpi.",
            "Use (Basic YTpi), then stop.",
            "Use \x60Basic YTpi\x60.",
            "Use **Basic** _YTpi_.",
            "Use Basic YTpiZQ==!",
            "Use Basic YTpi…",
        ] {
            assert!(in_definition(text), "{text}");
        }
        assert!(!in_definition("Review the Basic steps and run the check."));
    }

    proptest! {
        #[test]
        fn shared_assignments_stay_private_after_a_delimiter(prefix in r"\S{0,64}") {
            for delimiter in ['=', ':', '#'] {
                let text = format!("{prefix}{delimiter}TOKEN=example-private");
                prop_assert!(in_definition(&text));
            }
        }
    }
}
