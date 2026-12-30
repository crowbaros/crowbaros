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

pub(crate) fn public_label(value: &str) -> bool {
    value.len() <= 48
        && value.starts_with(|c: char| c.is_ascii_lowercase())
        && value.split(['-', '_']).all(|part| {
            !part.is_empty()
                && !private_field(part)
                && part != "private"
                && ((part.len() <= 16 && part.bytes().all(|b| b.is_ascii_lowercase()))
                    || (part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit())))
        })
}

pub(crate) fn public_option(arg: &str, next: Option<&str>) -> bool {
    if matches!(arg, "--no-auth" | "--no-headers") {
        return true;
    }
    let (flag, value) = arg
        .split_once('=')
        .map_or((arg, next.filter(|value| !value.starts_with('-'))), |(flag, value)| {
            (flag, Some(value))
        });
    match flag {
        "--token-limit" | "--max-tokens" | "--header-row" => value.is_none_or(|v| v.parse::<u32>().is_ok()),
        "--primary-key" => value.is_some_and(|column| column.rsplit('_').next() == Some("id") && public_label(column)),
        _ => false,
    }
}

fn explicit_marker(lower: &str) -> bool {
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
        .any(|part| {
            ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-", "eyjh"]
                .iter()
                .any(|marker| part.starts_with(marker))
        })
        || lower.contains("-----begin ")
}

pub(crate) fn credential_marker(lower: &str) -> bool {
    explicit_marker(lower)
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

fn literal_value(word: &str) -> bool {
    let value = word.trim_matches(['"', '\'', '\x60', '*', ',', '.', ';', ')']);
    if value.is_empty() || value.starts_with("op://") || value.starts_with('<') || value.starts_with('>') {
        return false;
    }
    if let Some(reference) = value.strip_prefix('$') {
        let name = reference
            .strip_prefix('{')
            .and_then(|s| s.strip_suffix('}'))
            .unwrap_or(reference);
        if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
    }
    true
}

fn authorization(word: &str, value: &str) -> bool {
    let scheme = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if scheme.eq_ignore_ascii_case("bearer") {
        return !value.eq_ignore_ascii_case("token") && literal_value(value);
    }
    if !scheme.eq_ignore_ascii_case("basic") {
        return false;
    }
    let encoded = value
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '/' | '='))
        .find(|part| !part.is_empty());
    encoded.is_some_and(|part| basic_auth(scheme, part))
}

fn password_url(word: &str) -> bool {
    let Some((scheme, url)) = word.split_once("://") else {
        return false;
    };
    let host = url.split(['/', '?', '#']).next().unwrap_or_default();
    host.rsplit_once('@').is_some_and(|(user, _)| {
        let protocol = scheme
            .rsplit(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or_default();
        user.contains(':') || !protocol.eq_ignore_ascii_case("ssh")
    })
}

fn assignment(word: &str, next: Option<&str>) -> bool {
    let mut rest = word;
    for part in word.split_inclusive(['?', '#', '&', ',', ';', '{', '=', ':']) {
        rest = &rest[part.len()..];
        let Some(name) = part.strip_suffix(['=', ':']) else {
            continue;
        };
        if !private_field(name) {
            continue;
        }
        let Some(value) = (if rest.is_empty() { next } else { Some(rest) }) else {
            continue;
        };
        if part.ends_with(':') {
            if value.starts_with("//") || matches!(value.trim_end_matches([',', '}']), "true" | "false" | "null") {
                continue;
            }
            if rest.is_empty()
                && !name.ends_with(['"', '\''])
                && !name.contains(['_', '-'])
                && !matches!(
                    name.to_ascii_lowercase().as_str(),
                    "password" | "passwd" | "passphrase" | "token" | "secret" | "authorization"
                )
                && !value.starts_with(['"', '\''])
                && !value.contains(['_', '-', '='])
                && !value.bytes().any(|c| c.is_ascii_digit())
            {
                continue;
            }
        }
        if literal_value(value) {
            return true;
        }
    }
    false
}

pub(crate) fn in_definition(text: &str) -> bool {
    if explicit_marker(&text.to_ascii_lowercase()) {
        return true;
    }
    let mut words = text.split_whitespace();
    while let Some(word) = words.next() {
        let mut following = words.clone();
        let next = following.next();
        if user_option(word, next) || next.is_some_and(|value| authorization(word, value)) || password_url(word) {
            return true;
        }
        if public_option(word, next) {
            continue;
        }
        if assignment(word, next) {
            return true;
        }
        if let Some(next) = next
            && (word.starts_with("--") || next.starts_with(['=', ':']))
            && private_field(word)
        {
            if let Some(value) = next.strip_prefix(['=', ':']) {
                let value = if value.is_empty() {
                    following.next()
                } else {
                    Some(value)
                };
                if value.is_some_and(literal_value) {
                    return true;
                }
            } else if word.starts_with("--")
                && !word.contains('=')
                && !next.starts_with('-')
                && !matches!(next, "on" | "or" | "and" | "in" | "to")
                && literal_value(next)
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn shared_prose_references_and_public_identifiers_are_not_credentials() {
        let blocked: Vec<_> = [
            "Headers: use level-2 headings.",
            "Shortcut keys: Ctrl+K",
            "Secrets: keep them in the password manager.",
            "Never put a bearer token in a URL.",
            "Never share a bearer token.",
            "Use bearer tokens.",
            "Refer to bearer auth or bearer authentication.",
            "Authorization: Bearer $TOKEN",
            "Authorization: Basic \x60${AUTH}\x60",
            "A standard-bearer for the team.",
            "https://git.example.org",
            "Never pass --password on the command line.",
            "gh auth login --with-token < \"$file\"",
            "KEY=op://vault/item/field op run -- program",
            "TOKEN=$TOKEN",
            "Use --password <password>.",
            "Use --no-auth or --no-headers.",
            "Usage: --token-limit 10 --max-tokens 100 --header-row 1 --primary-key user_id",
            "ssh://git@example.org/org/repo.git",
            "https://example.org/commit/0123456789abcdef0123456789abcdef01234567",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "machine/agent1234567890123456789012345678900/instructions/style.md",
            "0123456789012345678901234567890123456789012",
            r#"{"switches": {"show_headers": true, "fast_pass": false}}"#,
            r#"{"switches":{"fast_pass":true,"show_headers":false}}"#,
        ]
        .into_iter()
        .filter(|text| in_definition(text))
        .collect();
        assert!(blocked.is_empty(), "{blocked:?}");
    }

    #[test]
    fn shared_prose_still_rejects_values_and_password_urls() {
        for text in [
            "Bearer example-private",
            "Set password: example-private",
            "Set password: example",
            "Set service_token: example",
            "email: private; password=example-private",
            "Use --password example-private",
            "Use --user=person:example-private",
            "Use --token-limit example-private",
            "https://example.org/#access_token=example-private",
            "https://example-private@example.org/repo",
            "ssh://git:example-private@example.org/org/repo.git",
            "Authorization: Bearer example-private",
            "alias deploy='TOKEN=example-private ./deploy'",
            "TOKEN = 0123456789abcdef0123456789abcdef01234567",
        ] {
            assert!(in_definition(text), "{text}");
        }
    }

    #[test]
    fn shared_private_values_stay_private_when_the_label_is_formatted() {
        for marker in ["**", "*", "_", "__", "\x60", "~~"] {
            for label in ["Password", "service_token", "Authorization"] {
                for field in [format!("{marker}{label}:{marker}"), format!("{marker}{label}{marker}:")] {
                    for value in ["example-private", "example"] {
                        let text = format!("{field} {value}");
                        assert!(in_definition(&text), "{text}");
                    }
                }
            }
        }
    }

    #[test]
    fn shared_tokens_with_recognized_prefixes_need_no_label() {
        let missed: Vec<_> = ["gho_", "ghu_", "ghs_", "ghr_", "glpat-", "npm_"]
            .into_iter()
            .filter(|prefix| !in_definition(&format!("Sign in with {prefix}{}.", "abc123".repeat(6))))
            .collect();
        assert!(missed.is_empty(), "{missed:?}");
    }

    #[test]
    fn shared_url_parameters_and_documented_options_are_checked_individually() {
        let blocked: Vec<_> = [
            "https://example.org/api?token=$TOKEN&page=1",
            "https://example.org/api?token=&page=1",
            "https://example.org/api?token=${TOKEN}&page=1",
            "Authorization: Bearer <token>",
            "Authorization: Bearer op://vault/item/field",
            "Use Bearer headers.",
            "Use --token-limit=10.",
            "Pass \x60--token-limit=10\x60.",
            "Use --primary-key user_id.",
            "Use NPM_TOKEN=$NPM_TOKEN and npm_config_registry.",
        ]
        .into_iter()
        .filter(|text| in_definition(text))
        .collect();
        assert!(blocked.is_empty(), "{blocked:?}");
    }

    #[test]
    fn shared_camel_case_labels_and_individual_url_parameters_do_not_hide_credentials() {
        let missed: Vec<_> = [
            "serviceApiKey: example",
            "AccessToken: example",
            "APIKey: example",
            "https://example.org/api?token=example-private&page=1",
            "https://example.org/api?token=$TOKEN&otherToken=example-private",
            "https://example.org/api?token=&page=1#access_token=example-private",
            "Use \x60--token-limit=example-private\x60.",
        ]
        .into_iter()
        .filter(|text| !in_definition(text))
        .collect();
        assert!(missed.is_empty(), "{missed:?}");
    }

    #[test]
    fn shared_options_links_and_labelled_values_are_checked_inside_markdown_and_json() {
        let missed: Vec<_> = [
            "**Password:** example2",
            "**API key:** 8f3a91c2",
            "**password**: example",
            "\x60password: example\x60",
            "\x60--password example2\x60",
            r#""args": ["--token", "example2"]"#,
            r#"{"args":["--token","example2"]}"#,
            "[https://git.example.org](https://person:example-private@git.example.org/a)",
            "Authorization: Bearer example-private",
            "Authorization: Basic YTpi",
        ]
        .into_iter()
        .filter(|text| !in_definition(text))
        .collect();
        assert!(missed.is_empty(), "{missed:?}");
    }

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
        fn shared_labelled_passwords_cannot_be_hidden_by_emphasis(value in "[a-zA-Z0-9]{1,64}") {
            for marker in ["*", "**", "\x60"] {
                prop_assert!(in_definition(&format!("{marker}Password:{marker} {value}")), "value after emphasis");
                prop_assert!(in_definition(&format!("{marker}Password{marker}: {value}")), "emphasized label");
            }
        }

        #[test]
        fn shared_assignments_stay_private_after_a_delimiter(prefix in r"\S{0,64}") {
            for delimiter in ['=', ':', '#'] {
                let text = format!("{prefix}{delimiter}TOKEN=example-private");
                prop_assert!(in_definition(&text));
            }
        }
    }
}
