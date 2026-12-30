use super::{basic_auth, explicit_marker, private_field, public_option, user_option};

fn unwrapped(word: &str) -> &str {
    let end = word.trim_end_matches('}');
    let word = if end.ends_with('"') { end } else { word };
    word.trim_matches([
        '"', '\'', '`', '*', '_', '~', ',', '.', ';', '!', '?', '(', ')', '[', ']',
    ])
}

fn environment_reference(value: &str) -> bool {
    let Some(reference) = value.strip_prefix('$') else {
        return false;
    };
    let name = reference
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(reference);
    variable_name(name)
}

fn variable_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn reference_expression<'a>(value: &str, mut following: impl Iterator<Item = &'a str>) -> bool {
    match value.trim_start_matches(['"', '\'', '`']) {
        "$(gh" => {
            following.next() == Some("auth")
                && following
                    .next()
                    .is_some_and(|end| end.trim_end_matches(['"', '\'', '`']) == "token)")
        }
        "${{" => {
            following
                .next()
                .and_then(|s| s.strip_prefix("secrets."))
                .is_some_and(variable_name)
                && following
                    .next()
                    .is_some_and(|end| end.trim_end_matches(['"', '\'', '`']) == "}}")
        }
        _ => false,
    }
}

fn literal_value(word: &str) -> bool {
    let value = unwrapped(word);
    !value.is_empty()
        && !value.starts_with("op://")
        && value != "<"
        && !(value.starts_with('<') && value.ends_with('>'))
        && !environment_reference(value)
}

fn authorization(word: &str, value: &str) -> bool {
    let scheme = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if scheme.eq_ignore_ascii_case("bearer") {
        return !matches!(
            unwrapped(value).to_ascii_lowercase().as_str(),
            "token" | "tokens" | "auth" | "authentication" | "header" | "headers"
        ) && literal_value(value);
    }
    if !scheme.eq_ignore_ascii_case("basic") || environment_reference(value) {
        return false;
    }
    let encoded = value
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '/' | '='))
        .find(|part| !part.is_empty());
    encoded.is_some_and(|part| basic_auth(scheme, part))
}

fn password_url(word: &str) -> bool {
    word.match_indices("://").any(|(at, separator)| {
        let host = word[at + separator.len()..]
            .split(['/', '?', '#', '"', '`', ']'])
            .next()
            .unwrap_or_default();
        let protocol = word[..at]
            .rsplit(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or_default();
        host.rsplit_once('@')
            .is_some_and(|(user, _)| match user.split_once(':') {
                Some((_, password)) => !environment_reference(password),
                None => !protocol.eq_ignore_ascii_case("ssh"),
            })
    })
}

fn heading(previous: &str, name: &str, value: &str) -> bool {
    let label = name
        .trim_matches(|c: char| !c.is_ascii_alphanumeric())
        .to_ascii_lowercase();
    if label == "key"
        && matches!(
            previous.to_ascii_lowercase().as_str(),
            "api" | "access" | "private" | "secret"
        )
    {
        return false;
    }
    matches!(
        label.as_str(),
        "key"
            | "keys"
            | "header"
            | "headers"
            | "tokens"
            | "secrets"
            | "credentials"
            | "pass"
            | "auth"
            | "passwords"
            | "passphrases"
            | "cookies"
    ) && !name.ends_with(['"', '\''])
        && !value.starts_with(['"', '\''])
        && !value.contains(['_', '-', '='])
        && !value.bytes().any(|c| c.is_ascii_digit())
}

fn inline_value(rest: &str, parameter: bool) -> Option<&str> {
    if matches!(rest, "\"\"" | "''") {
        return Some("");
    }
    if rest.trim_matches(['*', '_', '~', '`', '"', '\'']).is_empty() {
        return None;
    }
    if parameter && !rest.starts_with(['"', '\'']) {
        return rest.split(['&', ';', '#']).next();
    }
    Some(rest)
}

fn public_switch(name: &str, value: &str) -> bool {
    if !matches!(value.trim_end_matches(['}', '`']), "true" | "false" | "null") {
        return false;
    }
    let field = unwrapped(name);
    name.ends_with(['"', '\''])
        || field == "secret"
        || field.split_once(['_', '-']).is_some_and(|(prefix, _)| {
            matches!(
                prefix,
                "show" | "enable" | "disable" | "allow" | "require" | "requires" | "use"
            )
        })
}

fn header_references(value: &str) -> bool {
    let mut objects = serde_json::Deserializer::from_str(value).into_iter::<std::collections::BTreeMap<&str, &str>>();
    let Some(Ok(headers)) = objects.next() else {
        return false;
    };
    value[objects.byte_offset()..].trim_matches('}').is_empty()
        && headers.values().all(|entry| environment_reference(entry))
}

fn assignment<'a>(previous: &str, word: &str, following: impl Iterator<Item = &'a str> + Clone) -> bool {
    let mut rest = word;
    let url = word.contains("://");
    let mut parameter = false;
    for part in word.split_inclusive(['?', '#', '&', ',', ';', '{', '=', ':']) {
        rest = &rest[part.len()..];
        parameter |= url && part.ends_with(['?', '#']);
        let Some(name) = part.strip_suffix(['=', ':']) else {
            continue;
        };
        if !private_field(name) {
            continue;
        }
        let inline = inline_value(rest, parameter);
        let mut after = following.clone();
        let Some(value) = inline.or_else(|| after.next()) else {
            continue;
        };
        if part.ends_with(':') {
            let field = unwrapped(name);
            if value.starts_with("//")
                || (url
                    && !parameter
                    && rest
                        .split_once('@')
                        .is_some_and(|(password, _)| environment_reference(password)))
                || (inline.is_none() && heading(previous, name, value))
                || public_switch(name, value)
                || (field.eq_ignore_ascii_case("headers") && value.starts_with('{') && header_references(value))
            {
                continue;
            }
            if field.eq_ignore_ascii_case("authorization")
                && matches!(
                    unwrapped(value).to_ascii_lowercase().as_str(),
                    "basic" | "bearer" | "token"
                )
            {
                if after.next().is_some_and(literal_value) {
                    return true;
                }
                continue;
            }
        }
        if literal_value(value) && !reference_expression(value, after) {
            return true;
        }
    }
    false
}

pub(crate) fn in_definition(text: &str) -> bool {
    if explicit_marker(&text.to_ascii_lowercase()) || text.split_whitespace().any(password_url) {
        return true;
    }
    let mut words = text
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '[' | ']'))
        .filter(|s| !matches!(*s, "\"" | "'") && !s.trim_matches(['>', '*', '_', '~', '`']).is_empty());
    let mut previous = "";
    while let Some(raw) = words.next() {
        let mut following = words.clone();
        let raw_next = following.next().filter(|_| !raw.ends_with(['.', '!', '?']));
        let next = raw_next.map(unwrapped);
        let word = unwrapped(raw);
        let before = std::mem::replace(&mut previous, word);
        if user_option(word, next) || next.is_some_and(|value| authorization(word, value)) {
            return true;
        }
        if public_option(word, next) {
            continue;
        }
        if assignment(before, raw, words.clone()) {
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
