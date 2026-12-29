// SPDX-License-Identifier: MIT

use super::private;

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

pub(super) fn private_field(field: &str) -> bool {
    labelled(field, credential)
}

pub(super) fn private_label(field: &str) -> bool {
    labelled(field, |word| word == "private" || credential(word))
}

pub(super) fn label(value: &str) -> bool {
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

fn public_option(arg: &str, next: Option<&str>) -> bool {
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
        "--primary-key" => value.is_some_and(|column| column.rsplit('_').next() == Some("id") && label(column)),
        _ => false,
    }
}

fn private_argument(arg: &str, next: Option<&str>) -> bool {
    if private(arg) {
        return true;
    }
    if public_option(arg, next) {
        return false;
    }
    if arg.split_inclusive(['=', ':', ' ', ';', ',', '&']).any(|word| {
        let assignment = word.ends_with('=');
        let option = !word.contains('/') && (word.starts_with('-') || word.ends_with([':', ' ']));
        (assignment || option) && private_field(word)
    }) {
        return true;
    }
    arg.starts_with("-H")
        || arg.split_once('=').is_some_and(|(_, value)| value.starts_with("-H"))
        || arg.to_ascii_lowercase().contains("basic ")
        || ((arg.starts_with("-u") || arg.starts_with("--user=")) && arg.contains(':'))
        || (matches!(arg, "-u" | "--user") && next.is_some_and(|value| value.contains(':')))
}

pub(super) fn private_arguments(args: &[String]) -> bool {
    args.iter()
        .enumerate()
        .any(|(index, arg)| private_argument(arg, args.get(index + 1).map(String::as_str)))
}
