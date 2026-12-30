mod words;

use super::{basic_auth, explicit_marker, private_field, private_label, public_option, user_option};
use words::{Word, unwrapped, words};

fn variable_end(value: &str) -> Option<&str> {
    value
        .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        .then(|| value.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_'))
}

fn bare_key_end(value: &str) -> Option<&str> {
    value
        .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        .then(|| value.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
}

fn environment_end(value: &str) -> Option<&str> {
    let reference = value.strip_prefix('$')?;
    let braced = reference.strip_prefix('{');
    let name = braced.unwrap_or(reference);
    let rest = variable_end(name).or_else(|| name.strip_prefix(|c: char| c.is_ascii_digit()))?;
    if braced.is_some() {
        rest.strip_prefix('}')
    } else {
        Some(rest)
    }
}

fn starts_assignment(text: &str) -> bool {
    variable_end(text).is_some_and(|rest| rest.starts_with('='))
}

fn vault_reference(value: &str) -> bool {
    value.strip_prefix("op://").is_some_and(|path| {
        !path.contains(['"', '\'', '`', '\\', '\r', '\n'])
            && path.split('/').count() >= 3
            && path.split('/').all(|part| !part.trim().is_empty())
    })
}

fn reference_end(source: &str) -> Option<&str> {
    if let Some(rest) = source.strip_prefix("...") {
        return (!rest.starts_with('.')).then_some(rest);
    }
    if source.starts_with("op://") {
        let end = source
            .find(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '`' | '\\' | ',' | '[' | ']' | ')'))
            .unwrap_or(source.len());
        return vault_reference(&source[..end]).then_some(&source[end..]);
    }
    if let Some(body) = source.strip_prefix('<') {
        let end = body.find(['>', '\n', '\r'])?;
        if body[..end].is_empty() || body[..end].contains(['<', '"', '\'']) {
            return None;
        }
        return body[end..].strip_prefix('>');
    }
    if let Some(template) = source.strip_prefix("${{") {
        let (key, rest) = template.split_once("}}")?;
        return key
            .trim_matches([' ', '\t'])
            .strip_prefix("secrets.")
            .filter(|key| variable_end(key).is_some_and(str::is_empty))
            .map(|_| rest);
    }
    source
        .strip_prefix("$(gh auth token)")
        .or_else(|| environment_end(source))
}

fn reference(value: &str) -> bool {
    vault_reference(value) || reference_end(value).is_some_and(str::is_empty)
}

fn scheme(word: &str) -> bool {
    matches!(word.to_ascii_lowercase().as_str(), "basic" | "bearer" | "token")
}

fn header_reference(value: &str) -> bool {
    reference(value)
        || value
            .split_once(' ')
            .is_some_and(|(kind, token)| scheme(kind) && reference(token))
}

fn header_argument(argument: Word<'_>) -> bool {
    let value = if argument.starts_quoted() {
        argument.quoted()
    } else {
        Some(argument.raw)
    };
    value.and_then(|s| s.split_once(':')).is_some_and(|(name, body)| {
        !name.is_empty()
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
            && (!private_label(name) || header_reference(body.trim_start()))
    })
}

fn attached_header(option: Word<'_>, value: Word<'_>) -> bool {
    let body = option.quoted().and_then(|text| text.strip_prefix("--header="));
    header_argument(body.map_or(value, Word::parameter))
}

fn quoted_field(text: &str) -> Option<(&str, &str)> {
    let quote = text.chars().next().filter(|ch| matches!(ch, '"' | '\'' | '`'))?;
    text[1..].split_once(quote)
}

fn public_header(name: &str, value: &str) -> bool {
    if name.eq_ignore_ascii_case("User-Agent") {
        return super::public_label(&value.to_ascii_lowercase());
    }
    if name.eq_ignore_ascii_case("X-GitHub-Api-Version") {
        return value.len() == 10 && value.parse::<jiff::civil::Date>().is_ok();
    }
    if !name.eq_ignore_ascii_case("Accept") && !name.eq_ignore_ascii_case("Content-Type") {
        return false;
    }
    let mut parts = value.split(';').map(str::trim);
    let media = parts.next().unwrap_or_default().to_ascii_lowercase();
    matches!(
        media.as_str(),
        "application/json"
            | "application/x-www-form-urlencoded"
            | "application/vnd.github+json"
            | "text/plain"
            | "text/event-stream"
            | "*/*"
    ) && parts
        .next()
        .is_none_or(|charset| charset.eq_ignore_ascii_case("charset=utf-8"))
        && parts.next().is_none()
}

fn reference_map<'a>(source: &'a str, collection: &str) -> Option<&'a str> {
    let mut rest = source.strip_prefix('{')?.trim_start();
    loop {
        if let Some(tail) = rest.strip_prefix('}') {
            return Some(tail);
        }
        let (name, after) = if let Some(quoted) = quoted_field(rest) {
            quoted
        } else {
            let after = bare_key_end(rest)?;
            (&rest[..rest.len() - after.len()], after)
        };
        let field = after.trim_start().strip_prefix(':')?.trim_start();
        rest = if let Some((value, tail)) = quoted_field(field) {
            let public = match collection {
                "headers" => public_header(name, value),
                "auth" => name.eq_ignore_ascii_case("type") && value.eq_ignore_ascii_case("bearer"),
                _ => false,
            };
            if !public && !header_reference(value) {
                return None;
            }
            tail
        } else {
            reference_end(field)?
        }
        .trim_start();
        if !rest.starts_with('}') {
            rest = rest.strip_prefix(',')?.trim_start();
        }
    }
}

fn assigned_literal(name: &str, value: Word<'_>) -> bool {
    if value.raw.starts_with('{') {
        let field = unwrapped(name).to_ascii_lowercase();
        if matches!(
            field.as_str(),
            "headers" | "auth" | "credentials" | "tokens" | "secrets" | "cookies" | "keys"
        ) {
            return reference_map(value.source, &field).is_none_or(|rest| !value.ends_at(rest));
        }
    }
    value.literal()
}

fn bearer_type(before: &str, label: Word<'_>) -> bool {
    before
        .strip_prefix('{')
        .unwrap_or(before)
        .strip_suffix(':')
        .is_some_and(|name| unwrapped(name).eq_ignore_ascii_case("type"))
        && quoted_field(label.source).is_some_and(|(value, rest)| {
            let rest = rest.trim_start_matches([' ', '\t']);
            value.eq_ignore_ascii_case("bearer") && (rest.is_empty() || rest.starts_with([',', '}', '\n', '\r']))
        })
}

fn authorization(word: &str, value: Word<'_>) -> bool {
    let scheme = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if scheme.eq_ignore_ascii_case("bearer") {
        return !matches!(
            unwrapped(value.raw).to_ascii_lowercase().as_str(),
            "token" | "tokens" | "auth" | "authentication" | "header" | "headers"
        ) && value.literal();
    }
    if !scheme.eq_ignore_ascii_case("basic") || !value.literal() {
        return false;
    }
    let encoded = value
        .raw
        .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '/' | '='))
        .find(|part| !part.is_empty());
    encoded.is_some_and(|part| basic_auth(scheme, part))
}

fn authority(rest: &str) -> &str {
    rest.split(['/', '?', '#', '"', '`', ']']).next().unwrap_or_default()
}

fn url_reference(value: &str) -> bool {
    environment_end(value).is_some_and(str::is_empty)
        || (value.starts_with('<') && reference_end(value).is_some_and(str::is_empty))
}

fn password_url(word: &str) -> bool {
    word.match_indices("://").any(|(at, separator)| {
        let host = authority(&word[at + separator.len()..]);
        let protocol = word[..at]
            .rsplit(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or_default();
        host.rsplit_once('@')
            .is_some_and(|(user, _)| match user.split_once(':') {
                Some((_, password)) => !url_reference(password),
                None => !protocol.eq_ignore_ascii_case("ssh") && !url_reference(user),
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
        && !value.starts_with(['"', '\'', '{'])
        && !value.contains(['_', '-', '='])
        && !value.bytes().any(|c| c.is_ascii_digit())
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

fn private_value(name: &str, value: Word<'_>, next: Option<Word<'_>>) -> bool {
    let field = unwrapped(name);
    if value.raw.starts_with("//") || public_switch(name, value.raw) {
        return false;
    }
    if field.eq_ignore_ascii_case("access-control-allow-headers") && (value.raw == "*" || value.quoted() == Some("*")) {
        return false;
    }
    if field.eq_ignore_ascii_case("authorization") {
        if value.starts_quoted() {
            return value.quoted().is_none_or(|s| !s.is_empty() && !header_reference(s));
        }
        if scheme(unwrapped(value.raw)) {
            return next.is_some_and(Word::literal);
        }
    }
    assigned_literal(name, value)
}

fn assignment<'a>(previous: &str, word: Word<'a>, following: impl Iterator<Item = Word<'a>> + Clone) -> bool {
    let mut rest = word;
    let host = word.raw.split_once("://").map(|(_, tail)| {
        let start = word.raw.len() - tail.len();
        start..start + authority(tail).len()
    });
    let mut parameter = false;
    for part in word.raw.split_inclusive(['?', '#', '&', ';', '{', '=', ':']) {
        rest = rest.after(part.len());
        parameter |= host.is_some() && part.ends_with(['?', '#']);
        let Some(name) = part.strip_suffix(['=', ':']) else {
            continue;
        };
        if !private_field(name) {
            continue;
        }
        let colon = part.ends_with(':');
        if colon
            && host
                .as_ref()
                .is_some_and(|range| range.contains(&(word.raw.len() - rest.raw.len() - 1)))
        {
            continue;
        }
        let closing_quote = colon && matches!(rest.raw, "\"" | "'") && name.starts_with(rest.raw);
        let inline = !closing_quote && !rest.raw.trim_matches(['*', '_', '~', '`']).is_empty();
        let mut after = following.clone();
        let Some(mut value) = (if inline { Some(rest) } else { after.next() }) else {
            continue;
        };
        if parameter
            && inline
            && !value.raw.starts_with(['"', '\''])
            && let Some((parameter, _)) = value.raw.split_once(['&', ';', '#'])
        {
            value = Word::parameter(parameter);
        }
        if colon {
            if (inline || !heading(previous, name, value.raw)) && private_value(name, value, after.next()) {
                return true;
            }
            continue;
        }
        let form = inline
            && reference_end(value.source)
                .and_then(|rest| rest.strip_prefix('&'))
                .is_some_and(starts_assignment)
            && word.form(name);
        if form || unwrapped(name) == "--header" && attached_header(word, value) {
            continue;
        }
        if assigned_literal(name, value) {
            return true;
        }
    }
    false
}

pub(crate) fn in_definition(text: &str) -> bool {
    if explicit_marker(&text.to_ascii_lowercase()) || text.split_whitespace().any(password_url) {
        return true;
    }
    let mut words = words(text);
    let mut previous = "";
    while let Some(current) = words.next() {
        let mut following = words.clone();
        let argument = following.next().filter(|_| !current.raw.ends_with(['.', '!', '?']));
        let next = argument.map(|value| unwrapped(value.raw));
        let word = unwrapped(current.raw);
        let before = std::mem::replace(&mut previous, word);
        let label = if current.raw.starts_with(':') {
            current.after(1)
        } else {
            current
        };
        if scheme(unwrapped(label.raw))
            && label
                .quoted()
                .is_some_and(|value| header_reference(value) || bearer_type(before, label))
        {
            continue;
        }
        if user_option(word, next) || argument.is_some_and(|value| authorization(word, value)) {
            return true;
        }
        if public_option(word, next) {
            continue;
        }
        if assignment(before, current, words.clone()) {
            return true;
        }
        if let Some(argument) = argument
            && (word.starts_with("--") || argument.raw.starts_with(['=', ':']))
            && private_field(word)
        {
            if argument.raw.starts_with(['=', ':']) {
                let value = if argument.raw.len() == 1 {
                    following.next()
                } else {
                    Some(argument.after(1))
                };
                if let Some(value) = value {
                    let name = current.raw.rsplit('{').next().unwrap_or_default();
                    if argument.raw.starts_with(':') {
                        if private_value(name, value, following.next()) {
                            return true;
                        }
                    } else if assigned_literal(name, value) {
                        return true;
                    }
                }
            } else if word.starts_with("--")
                && !word.contains('=')
                && !argument.raw.starts_with('-')
                && !matches!(argument.raw, "on" | "or" | "and" | "in" | "to" | "<" | ">")
            {
                if word == "--header" && header_argument(argument) {
                    continue;
                }
                if argument.literal() {
                    return true;
                }
            }
        }
    }
    false
}
