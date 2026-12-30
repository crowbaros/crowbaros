use super::{basic_auth, explicit_marker, private_field, public_option, user_option};

#[derive(Clone, Copy)]
struct Word<'a> {
    raw: &'a str,
    source: &'a str,
}

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | '[' | ']')
}

fn words(text: &str) -> impl Iterator<Item = Word<'_>> + Clone {
    let mut rest = text;
    let mut start = true;
    text.split_inclusive(separator).filter_map(move |piece| {
        let source = rest;
        rest = &rest[piece.len()..];
        let raw = piece.trim_end_matches(separator);
        let quote = start && raw.trim_matches('>').is_empty();
        let fence = start
            && raw
                .strip_prefix("```")
                .or_else(|| raw.strip_prefix("~~~"))
                .is_some_and(|language| {
                    language
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'+'))
                });
        start = piece.ends_with(['\n', '\r']) || quote;
        (!raw.is_empty() && !quote && !fence).then_some(Word { raw, source })
    })
}

fn unwrapped(word: &str) -> &str {
    let outer = word.trim_end_matches(['\'', '`', '*', '_', '~', ',', '.', ';', '!', '?', ')']);
    let end = outer.trim_end_matches('}');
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
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn reference_end(source: &str) -> Option<&str> {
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
            .filter(|key| variable_name(key))
            .map(|_| rest);
    }
    source.strip_prefix("$(gh auth token)")
}

fn reference(value: &str) -> bool {
    environment_reference(value)
        || reference_end(value).is_some_and(str::is_empty)
        || (value.starts_with("op://") && !value.contains(char::is_whitespace))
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

struct HeaderReference;

impl<'de> serde::Deserialize<'de> for HeaderReference {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value: &str = serde::Deserialize::deserialize(deserializer)?;
        header_reference(value)
            .then_some(Self)
            .ok_or_else(|| serde::de::Error::custom("Use a reference for each header."))
    }
}

fn header_references(source: &str) -> bool {
    serde_json::Deserializer::from_str(source)
        .into_iter::<std::collections::BTreeMap<&str, HeaderReference>>()
        .next()
        .is_some_and(|map| map.is_ok())
}

fn boundary(rest: &str) -> bool {
    rest.trim_start_matches(['}', ')', '\'', '"', '`', '*', '_', '~', '.', ';', '!', '?'])
        .chars()
        .next()
        .is_none_or(separator)
}

fn marked_reference(raw: &str) -> bool {
    let outer = raw.trim_end_matches(['.', ';', '!', '?', ')']);
    if let Some(value) = outer.trim_end_matches('}').strip_suffix(['"', '\'']) {
        return reference(value);
    }
    if outer.ends_with('`') {
        return reference(outer.trim_matches('`'));
    }
    ["**", "*", "__", "_", "~~"].iter().any(|marker| {
        outer
            .strip_prefix(marker)
            .and_then(|s| s.strip_suffix(marker))
            .is_some_and(reference)
    })
}

impl<'a> Word<'a> {
    fn after(self, bytes: usize) -> Self {
        Self {
            raw: &self.raw[bytes..],
            source: &self.source[bytes..],
        }
    }

    fn quoted(self) -> Option<&'a str> {
        let quote = self.raw.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, rest) = self.source[1..].split_once(quote)?;
        (!value.contains(['\r', '\n']) && boundary(rest)).then_some(value)
    }

    fn literal(self) -> bool {
        if self.raw.starts_with(['"', '\'']) {
            return self.quoted().is_none_or(|value| !value.is_empty() && !reference(value));
        }
        if let Some(rest) = reference_end(self.source) {
            return if self.raw.starts_with('<') || rest.starts_with(['"', '\'', '`']) {
                !boundary(rest)
            } else {
                !rest.is_empty() && !rest.starts_with(char::is_whitespace)
            };
        }
        if let Some((value, next)) = self.raw.split_once('&')
            && environment_reference(value)
            && next.split_once('=').is_some_and(|(key, _)| variable_name(key))
        {
            return false;
        }
        if let Some(tail) = self.source[self.raw.len()..].strip_prefix([',', '['])
            && !tail.is_empty()
            && !tail.starts_with(char::is_whitespace)
            && environment_reference(self.raw)
        {
            return true;
        }
        !self.raw.is_empty() && !reference(self.raw) && !marked_reference(self.raw)
    }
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

fn assignment<'a>(previous: &str, word: Word<'a>, following: impl Iterator<Item = Word<'a>> + Clone) -> bool {
    let mut rest = word;
    let url = word.raw.contains("://");
    let mut parameter = false;
    for part in word.raw.split_inclusive(['?', '#', '&', ';', '{', '=', ':']) {
        rest = rest.after(part.len());
        parameter |= url && part.ends_with(['?', '#']);
        let Some(name) = part.strip_suffix(['=', ':']) else {
            continue;
        };
        if !private_field(name) {
            continue;
        }
        let inline = !rest.raw.trim_matches(['*', '_', '~', '`']).is_empty();
        let mut after = following.clone();
        let Some(mut value) = (if inline { Some(rest) } else { after.next() }) else {
            continue;
        };
        if parameter && inline && !value.raw.starts_with(['"', '\'']) {
            value.raw = value.raw.split(['&', ';', '#']).next().unwrap_or_default();
        }
        if part.ends_with(':') {
            let field = unwrapped(name);
            if value.raw.starts_with("//")
                || (url
                    && !parameter
                    && rest
                        .raw
                        .split_once('@')
                        .is_some_and(|(password, _)| environment_reference(password)))
                || (!inline && heading(previous, name, value.raw))
                || public_switch(name, value.raw)
                || (field.eq_ignore_ascii_case("access-control-allow-headers") && value.raw == "*")
                || (field.eq_ignore_ascii_case("headers")
                    && value.raw.starts_with('{')
                    && header_references(value.source))
            {
                continue;
            }
            if field.eq_ignore_ascii_case("authorization") {
                if value.raw.starts_with(['"', '\'']) {
                    if value.quoted().is_none_or(|s| !s.is_empty() && !header_reference(s)) {
                        return true;
                    }
                    continue;
                }
                if scheme(unwrapped(value.raw)) {
                    if after.next().is_some_and(Word::literal) {
                        return true;
                    }
                    continue;
                }
            }
        }
        if value.literal() {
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
        if user_option(word, next) || argument.is_some_and(|value| authorization(word, value)) {
            return true;
        }
        if public_option(word, next) {
            continue;
        }
        if assignment(before, current, words.clone()) {
            return true;
        }
        if let (Some(next), Some(argument)) = (next, argument)
            && (word.starts_with("--") || next.starts_with(['=', ':']))
            && private_field(word)
        {
            if argument.raw.starts_with(['=', ':']) {
                let value = if argument.raw.len() == 1 {
                    following.next()
                } else {
                    Some(argument.after(1))
                };
                if value.is_some_and(Word::literal) {
                    return true;
                }
            } else if word.starts_with("--")
                && !word.contains('=')
                && !next.starts_with('-')
                && !matches!(next, "on" | "or" | "and" | "in" | "to" | "<" | ">")
                && argument.literal()
            {
                return true;
            }
        }
    }
    false
}
