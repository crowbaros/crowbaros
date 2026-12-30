use super::{basic_auth, explicit_marker, private_field, public_option, user_option};

#[derive(Clone, Copy, Default)]
struct Wrapping {
    quote: Option<char>,
    code: bool,
}

impl Wrapping {
    fn through(mut self, text: &str) -> Self {
        let mut opening = true;
        for ch in text.chars() {
            match ch {
                '\n' | '\r' => self = Self::default(),
                '`' => self.code = !self.code,
                '"' | '\'' if self.quote == Some(ch) => self.quote = None,
                '"' | '\'' if opening && self.quote.is_none() => self.quote = Some(ch),
                _ => (),
            }
            opening = !ch.is_alphanumeric();
        }
        self
    }
}

#[derive(Clone, Copy)]
struct Word<'a> {
    raw: &'a str,
    source: &'a str,
    wrapping: Wrapping,
}

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, ',' | '[' | ']')
}

fn list_marker(raw: &str, after: &str) -> bool {
    let marker = matches!(raw, "*" | "-" | "+")
        || raw
            .strip_suffix(['.', ')'])
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    marker
        && after.starts_with([' ', '\t'])
        && after
            .trim_start_matches([' ', '\t'])
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace())
}

fn words(text: &str) -> impl Iterator<Item = Word<'_>> + Clone {
    let mut rest = text;
    let mut start = true;
    let mut context = Wrapping::default();
    text.split_inclusive(separator).filter_map(move |piece| {
        let source = rest;
        let wrapping = context;
        context = context.through(piece);
        rest = &rest[piece.len()..];
        let raw = piece.trim_end_matches(separator);
        let prefix = start && (raw.trim_matches('>').is_empty() || list_marker(raw, &source[raw.len()..]));
        let fence = start
            && raw
                .strip_prefix("```")
                .or_else(|| raw.strip_prefix("~~~"))
                .is_some_and(|language| {
                    language
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'+'))
                });
        start = piece.ends_with(['\n', '\r']) || prefix;
        (!raw.is_empty() && !prefix && !fence).then_some(Word { raw, source, wrapping })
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
    variable_name(name) || matches!(name.as_bytes(), [b'0'..=b'9'])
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
    value == "..."
        || environment_reference(value)
        || reference_end(value).is_some_and(str::is_empty)
        || value
            .strip_prefix("op://")
            .is_some_and(|path| path.split('/').count() >= 3 && path.split('/').all(|part| !part.trim().is_empty()))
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

fn shell_end(rest: &str) -> bool {
    let tail = rest.strip_prefix(';').unwrap_or(rest);
    tail.is_empty() || tail.starts_with(char::is_whitespace)
}

fn field_end(rest: &str) -> bool {
    shell_end(rest) || rest.starts_with(['}', ']', ','])
}

fn marked_reference(raw: &str, wrapping: Wrapping) -> bool {
    if raw
        .strip_suffix(['.', ';', '?', ')'])
        .is_some_and(environment_reference)
    {
        return true;
    }
    let outer = raw.trim_end_matches(['.', ';', '!', '?', ')']);
    let inner = if wrapping.code {
        outer.strip_suffix('`').unwrap_or(outer)
    } else {
        outer
    };
    if let Some(quote) = wrapping.quote
        && let Some(value) = inner.trim_end_matches('}').strip_suffix(quote)
    {
        return reference(value);
    }
    if outer != inner {
        return reference(inner);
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
            wrapping: self.wrapping.through(&self.raw[..bytes]),
        }
    }

    fn ends(self, rest: &str, end: fn(&str) -> bool) -> bool {
        if self.wrapping.code
            && let Some(tail) = rest.strip_prefix('`')
        {
            return end(tail.trim_start_matches(['.', ';', '!', '?', ')']));
        }
        end(rest)
    }

    fn quoted(self, end: fn(&str) -> bool) -> Option<&'a str> {
        let quote = self.raw.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
        let (value, rest) = self.source[1..].split_once(quote)?;
        let rest = if quote == '`' {
            rest.trim_start_matches(['.', ';', '!', '?', ')'])
        } else {
            rest
        };
        (!value.contains(['\r', '\n']) && self.ends(rest, end)).then_some(value)
    }

    fn literal(self, end: fn(&str) -> bool) -> bool {
        if self.raw.starts_with(['"', '\'', '`']) {
            return self
                .quoted(end)
                .is_none_or(|value| !value.is_empty() && !reference(value));
        }
        if let Some(rest) = reference_end(self.source) {
            let rest = if self.raw.starts_with('<') {
                rest.trim_start_matches(['.', '?', ')'])
            } else {
                rest
            };
            return !self.ends(rest, end);
        }
        if let Some((value, next)) = self.raw.split_once('&')
            && environment_reference(value)
            && next.split_once('=').is_some_and(|(key, _)| variable_name(key))
        {
            return false;
        }
        if let Some(tail) = self.source[self.raw.len()..].strip_prefix([',', '[', ']'])
            && !tail.is_empty()
            && !tail.starts_with(char::is_whitespace)
            && !tail.starts_with([',', '.', ';', '!', '?', ')', '}', '`'])
            && environment_reference(self.raw)
        {
            return true;
        }
        !matches!(self.raw, "" | "...") && !reference(self.raw) && !marked_reference(self.raw, self.wrapping)
    }
}

fn authorization(word: &str, value: Word<'_>) -> bool {
    let scheme = word.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if scheme.eq_ignore_ascii_case("bearer") {
        return !matches!(
            unwrapped(value.raw).to_ascii_lowercase().as_str(),
            "token" | "tokens" | "auth" | "authentication" | "header" | "headers"
        ) && value.literal(field_end);
    }
    if !scheme.eq_ignore_ascii_case("basic") || !value.literal(field_end) {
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
    environment_reference(value) || (value.starts_with('<') && reference_end(value).is_some_and(str::is_empty))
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

fn private_value(name: &str, value: Word<'_>, next: Option<Word<'_>>) -> bool {
    let field = unwrapped(name);
    if value.raw.starts_with("//") || public_switch(name, value.raw) {
        return false;
    }
    if field.eq_ignore_ascii_case("access-control-allow-headers")
        && (value.raw == "*" || value.quoted(field_end) == Some("*"))
    {
        return false;
    }
    if field.eq_ignore_ascii_case("headers") && value.raw.starts_with('{') {
        return !header_references(value.source);
    }
    if field.eq_ignore_ascii_case("authorization") {
        if value.raw.starts_with(['"', '\'']) {
            return value
                .quoted(field_end)
                .is_none_or(|s| !s.is_empty() && !header_reference(s));
        }
        if scheme(unwrapped(value.raw)) {
            return next.is_some_and(|v| v.literal(field_end));
        }
    }
    value.literal(field_end)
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
            value = Word {
                raw: parameter,
                source: parameter,
                wrapping: value.wrapping,
            };
        }
        if colon {
            if (inline || !heading(previous, name, value.raw)) && private_value(name, value, after.next()) {
                return true;
            }
        } else if value.literal(shell_end) {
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
        if scheme(unwrapped(label.raw)) && label.quoted(field_end).is_some_and(header_reference) {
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
                    } else if value.literal(shell_end) {
                        return true;
                    }
                }
            } else if word.starts_with("--")
                && !word.contains('=')
                && !argument.raw.starts_with('-')
                && !matches!(argument.raw, "on" | "or" | "and" | "in" | "to" | "<" | ">")
                && argument.literal(if current.raw.starts_with('"') {
                    field_end
                } else {
                    shell_end
                })
            {
                return true;
            }
        }
    }
    false
}
