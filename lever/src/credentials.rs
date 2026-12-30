mod definition;
mod prose;

use base64::{Engine, engine::general_purpose::STANDARD_NO_PAD};
pub(crate) use definition::in_definition;
pub(crate) use prose::credential_in_prose;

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
            let part = part.trim_start_matches('_');
            [
                "sk-",
                "ghp_",
                "github_pat_",
                "gho_",
                "ghu_",
                "ghs_",
                "ghr_",
                "glpat-",
                "xoxb-",
                "xoxp-",
                "eyjh",
                "eyj0",
            ]
            .iter()
            .any(|marker| part.starts_with(marker))
                || part
                    .trim_end_matches('_')
                    .strip_prefix("npm_")
                    .is_some_and(|value| value.len() >= 20 && value.bytes().all(|c| c.is_ascii_alphanumeric()))
        })
        || lower.contains("-----begin ")
}

fn opaque(part: &str) -> bool {
    part.len() >= 32 && part.bytes().any(|b| b.is_ascii_digit())
}

pub(crate) fn credential_marker(lower: &str) -> bool {
    explicit_marker(lower) || lower.contains("bearer ") || lower.split(|c: char| !c.is_ascii_alphanumeric()).any(opaque)
}

fn decode_basic(value: &str) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    STANDARD_NO_PAD
        .decode(value.trim().trim_end_matches('='))
        .ok()
        .map(zeroize::Zeroizing::new)
}

pub(crate) fn basic_auth(scheme: &str, value: &str) -> bool {
    scheme.eq_ignore_ascii_case("basic") && decode_basic(value).is_some_and(|decoded| decoded.contains(&b':'))
}

pub(crate) fn user_option(arg: &str, next: Option<&str>) -> bool {
    ((arg.starts_with("-u") || arg.starts_with("--user=")) && arg.contains(':'))
        || (matches!(arg, "-u" | "--user") && next.is_some_and(|value| value.contains(':')))
}

#[cfg(test)]
mod tests;
