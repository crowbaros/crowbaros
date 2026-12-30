use super::{decode_basic, explicit_marker, opaque, private_field};

fn basic_pair(value: &str) -> bool {
    if !value.bytes().any(|byte| byte.is_ascii_alphabetic()) {
        return false;
    }
    let Some(decoded) = decode_basic(value) else {
        return false;
    };
    let Ok(pair) = std::str::from_utf8(&decoded) else {
        return false;
    };
    let Some((user, _)) = pair.split_once(':') else {
        return false;
    };
    !pair.chars().any(char::is_control)
        && (!user.is_empty() || value.len() >= 8 || value.bytes().any(|byte| !byte.is_ascii_alphabetic()))
}

fn basic_in_prose(text: &str) -> bool {
    let mut basic = false;
    for line in text.lines().map(str::trim) {
        if basic && (line.starts_with("```") || line.starts_with("~~~")) && !line.contains(char::is_whitespace) {
            continue;
        }
        let words = line.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '/' | '='));
        for word in words.filter(|word| !word.is_empty()) {
            if basic && basic_pair(word) {
                return true;
            }
            basic = word
                .rsplit('=')
                .next()
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("basic"));
        }
    }
    false
}

fn placeholder(word: &str) -> bool {
    let word = word.trim_matches(['"', '\'', '`', '.', ',', ';', ')', ']']);
    let angle = word.strip_prefix('<').and_then(|s| s.strip_suffix('>'));
    let name = word
        .strip_prefix("${")
        .and_then(|s| s.strip_suffix('}'))
        .or_else(|| word.strip_prefix('$'))
        .or(angle);
    name.is_some_and(|s| {
        s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && s.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || angle.is_some() && byte == b'-')
    })
}

fn field_example(word: &str, value: &str) -> bool {
    let state = matches!(
        value,
        "null" | "true" | "false" | "none" | "undefined" | "empty" | "optional" | "required"
    );
    let scalar = matches!(value, "str" | "string" | "bool" | "boolean" | "int" | "number");
    let generic = word
        .trim_end_matches([')', ';', ','])
        .strip_suffix('>')
        .and_then(|word| word.split_once('<'))
        .is_some_and(|(name, argument)| {
            !name.is_empty()
                && !argument.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'&' | b'_' | b':'))
        });
    state || scalar || generic
}

fn quoted_initializer(tail: &str) -> bool {
    let Some(expression) = tail.trim_start().strip_prefix('=') else {
        return false;
    };
    let expression = expression.trim_start();
    let literal = expression
        .strip_prefix("some")
        .and_then(|rest| rest.trim_start().strip_prefix('('))
        .unwrap_or(expression)
        .trim_start();
    ['"', '\''].into_iter().any(|quote| {
        literal
            .strip_prefix(quote)
            .and_then(|rest| rest.split_once(quote))
            .is_some_and(|(value, _)| !value.is_empty())
    })
}

fn url_credentials(text: &str) -> bool {
    text.split("://").skip(1).any(|rest| {
        rest.split(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#'))
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

fn token_limit(field: &str, value: &str) -> bool {
    (field.ends_with("tokens") || matches!(field, "token_limit" | "token-limit"))
        && !value.is_empty()
        && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn list_item(line: &str) -> Option<&str> {
    let (marker, item) = line.trim_start().split_once(char::is_whitespace)?;
    let numbered = marker
        .strip_suffix(['.', ')'])
        .is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()));
    (numbered || matches!(marker, "-" | "+" | "*")).then(|| item.trim_start())
}

fn starts_comment(word: &str) -> bool {
    word.strip_prefix('#')
        .is_some_and(|tail| !tail.starts_with(|ch: char| ch.is_ascii_digit()))
}

fn field_value<'a>(label: &str, field: &str, in_code: bool, rest: &'a str) -> (&'a str, bool) {
    let quote = label
        .strip_suffix(field)
        .and_then(|before| before.chars().next_back())
        .filter(|ch| matches!(ch, '"' | '\''))
        .or(in_code.then_some('`'));
    match quote.and_then(|ch| rest.split_once(ch)) {
        Some((value, after)) if value.trim().is_empty() => (after, false),
        Some((value, _)) => (value, true),
        None => (rest, false),
    }
}

fn credential_assignment(line: &str, following: Option<&str>) -> bool {
    let mut in_code = false;
    line.match_indices(['=', ':', '`']).any(|(at, separator)| {
        if separator == "`" {
            in_code = !in_code;
            return false;
        }
        let label = line[..at].trim_end();
        let quotes = ['"', '\''];
        let plain = label.trim_matches(['"', '\'', '*', '_', '`']).trim();
        let field = plain
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_'))
            .next()
            .unwrap_or_default()
            .trim_start_matches(['-', '_']);
        if matches!(field, "key" | "header" | "headers") || !private_field(field) {
            return false;
        }
        let decoration = |c: char| c.is_whitespace() || matches!(c, '*' | '_' | '`');
        let (rest, quoted) = field_value(label, field, in_code, &line[at + 1..]);
        let mut rest = rest.trim_start_matches(decoration);
        if rest.is_empty() {
            rest = following.unwrap_or_default().trim_start_matches(decoration);
        }
        if rest.is_empty() || rest.starts_with('=') {
            return false;
        }
        let punctuation = |c: char| !c.is_ascii_alphanumeric();
        let mut words = rest.split_whitespace();
        let first = words.next().unwrap_or_default();
        let value = first.trim_matches(punctuation);
        let next = words.next().filter(|word| !starts_comment(word));
        let authorization = field.ends_with("authorization");
        let scheme = authorization && matches!(value, "basic" | "bearer" | "token" | "apikey" | "api-key" | "digest");
        if token_limit(field, value) || placeholder(first) || scheme && next.is_some_and(placeholder) {
            return false;
        }
        if separator == "=" || label.ends_with(quotes) || rest.starts_with(quotes) {
            return true;
        }
        let prose = !quoted && plain != field;
        if prose && value.contains('/') && !value.bytes().any(|byte| byte.is_ascii_digit()) {
            return false;
        }
        if authorization {
            let more = next.is_some() && words.next().is_some_and(|word| !starts_comment(word));
            let sentence = prose || more || rest.ends_with(['.', '!', '?']);
            let header = !sentence && (!quoted || next.is_some());
            if !more && (scheme || header) {
                return true;
            }
            if let Some(raw) = next {
                let word = raw.trim_matches(punctuation);
                let status = word.len() == 3 && matches!(word.parse::<u16>(), Ok(100..=599));
                let issue = raw.strip_prefix('#').is_some_and(|number| {
                    let digits = number.trim_end_matches(punctuation);
                    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
                });
                let reference = !scheme && sentence && (status || issue);
                if !reference && looks_like_value(word) {
                    return true;
                }
            }
        }
        let api_key = field.ends_with("api-key") || field.ends_with("api_key") || field.ends_with("apikey");
        let named_secret = matches!(field, "password" | "passwd" | "passphrase" | "secret" | "token");
        if named_secret || api_key {
            let (annotation, tail) = rest.split_at(first.find('=').unwrap_or(first.len()));
            if field_example(annotation, annotation.trim_matches(punctuation)) {
                return quoted_initializer(tail);
            }
        }
        looks_like_value(value) || next.is_none() && (api_key || named_secret && !prose)
    })
}

fn looks_like_value(value: &str) -> bool {
    value.len() >= 16 || value.bytes().any(|b| b.is_ascii_digit())
}

fn bearer_label(line: &str) -> bool {
    let label = line.trim_end_matches(['*', '_', '`']);
    if label.ends_with(['.', '!', '?']) {
        return false;
    }
    let mut words = label
        .rsplit(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    match words.next() {
        Some("bearer") => true,
        Some("token" | "tokens") => words.next() == Some("bearer"),
        _ => false,
    }
}

fn following_line<'a>(line: &str, mut lines: std::str::Lines<'a>) -> Option<&'a str> {
    let mut next = lines.next()?;
    if bearer_label(line) {
        let mut blank = false;
        let mut fenced = false;
        loop {
            let text = next.trim();
            if text.is_empty() {
                blank = true;
            } else if text.starts_with("```") || text.starts_with("~~~") {
                if fenced {
                    return None;
                }
                fenced = true;
            } else {
                if blank && !fenced && !next.starts_with(char::is_whitespace) {
                    return None;
                }
                if (blank || fenced) && !bearer_value(text) {
                    return None;
                }
                break;
            }
            next = lines.next()?;
        }
    }
    (!next.trim().is_empty() && list_item(next).is_none() && !next.trim_start().starts_with('#')).then_some(next)
}

fn bearer_value(text: &str) -> bool {
    let value = text.trim_end_matches('=');
    let opaque_word = value.len() >= 16 && value.bytes().all(|byte| byte.is_ascii_alphabetic());
    opaque_word
        || value.bytes().any(|byte| byte.is_ascii_digit())
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/'))
}

pub(crate) fn credential_in_prose(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if explicit_marker(&lower) || url_credentials(text) || basic_in_prose(text) {
        return true;
    }
    let mut lines = lower.lines();
    while let Some(line) = lines.next() {
        let line = list_item(line).unwrap_or(line).trim();
        let following = following_line(line, lines.clone());
        let indented = following.filter(|next| next.starts_with(char::is_whitespace));
        if credential_assignment(line, indented) || credential_words(line, following) {
            return true;
        }
    }
    false
}

fn credential_words(line: &str, following: Option<&str>) -> bool {
    let mut previous = "";
    let mut after_bearer_token = false;
    let wrapped = following.filter(|_| !line.ends_with(['.', '!', '?']));
    let values = std::iter::once(line)
        .chain(wrapped)
        .flat_map(|line| line.split(|c: char| c.is_whitespace() || matches!(c, ':' | '=')));
    for value in values {
        if placeholder(value) {
            previous = "";
            after_bearer_token = false;
            continue;
        }
        let value = value.trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if value.is_empty() {
            continue;
        }
        if (previous == "bearer" || after_bearer_token) && looks_like_value(value) {
            return true;
        }
        after_bearer_token = previous == "bearer" && matches!(value, "token" | "tokens");
        for word in value
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
        {
            if opaque(word) && (!crowbar_protocol::lever::is_definition_revision(word) || private_field(previous)) {
                return true;
            }
            previous = word;
        }
    }
    false
}
