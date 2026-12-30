use super::Frame;

pub(super) enum Content {
    Value,
    Command,
    Connection,
}

pub(super) fn continued(before: &str) -> bool {
    let prefix = before.strip_suffix('\r').unwrap_or(before);
    prefix.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1
}

fn command(before: &str) -> &str {
    let mut quote = None;
    for (at, ch) in before.rmatch_indices(['\n', '\r', ';', '|', '&', '\'', '"', '`']) {
        let prefix = &before[..at];
        if continued(prefix)
            || (ch == "'"
                && prefix.ends_with(char::is_alphanumeric)
                && before[at + 1..].starts_with(char::is_alphanumeric))
        {
            continue;
        }
        if matches!(ch, "\n" | "\r") {
            return &before[at + 1..];
        }
        if let Some(mark) = quote {
            if mark == ch {
                quote = None;
            }
        } else if matches!(ch, "'" | "\"" | "`") {
            quote = Some(ch);
        } else {
            return &before[at + 1..];
        }
    }
    before
}

fn previous_arguments(before: &str) -> impl Iterator<Item = &str> + Clone {
    command(before)
        .rsplit(|c: char| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '(' | ',' | '[' | ':'))
        .filter(|s| !s.is_empty() && *s != "\\")
}

fn form_program(program: &str) -> bool {
    program.rsplit('/').next() == Some("curl")
}

fn data_option(option: &str) -> bool {
    matches!(option, "-d" | "--data" | "--data-raw")
}

fn command_prefix(arg: &str) -> bool {
    matches!(
        arg,
        "env"
            | "command"
            | "sudo"
            | "$"
            | ">"
            | "-"
            | "*"
            | "+"
            | "run:"
            | "RUN"
            | "if"
            | "then"
            | "elif"
            | "else"
            | "do"
            | "while"
            | "until"
            | "!"
            | "time"
    ) || arg
        .strip_suffix(['.', ')'])
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || super::starts_assignment(arg)
}

fn runs_form_program<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    while let Some(arg) = args.next() {
        if arg == "timeout" {
            if !args
                .next()
                .is_some_and(|duration| duration.trim_end_matches(['s', 'm', 'h', 'd']).parse::<u32>().is_ok())
            {
                return false;
            }
        } else if !command_prefix(arg) {
            return form_program(arg) && !args.any(|word| word == "--");
        }
    }
    false
}

pub(super) fn form_option(before: &str) -> bool {
    let prefix = command(before.strip_suffix('=').unwrap_or(before)).trim_start();
    let prefix = prefix.strip_prefix("# ").unwrap_or(prefix);
    let joined;
    let prefix = if prefix.contains("\\\n") || prefix.contains("\\\r\n") {
        joined = prefix.replace("\\\r\n", "").replace("\\\n", "");
        &joined
    } else {
        prefix
    };
    let Some(words) = shlex::split(prefix) else {
        return false;
    };
    let mut args = words.iter().map(String::as_str);
    args.next_back().is_some_and(data_option) && runs_form_program(args)
}

#[derive(serde::Deserialize)]
struct Invocation<'a> {
    command: &'a str,
}

pub(super) fn list_form(text: &str, start: usize, end: usize, outer: Frame) -> bool {
    let Some(prefix) = text[start + 1..end].trim_end().strip_suffix(',') else {
        return false;
    };
    let array = format!("[{prefix}]");
    let Ok(args) = serde_json::from_str::<Vec<&str>>(&array) else {
        return false;
    };
    let Some((option, words)) = args.split_last() else {
        return false;
    };
    if !data_option(option) || words.contains(&"--") {
        return false;
    }
    if let Frame::Object(at) = outer
        && text[at..start]
            .trim_end()
            .strip_suffix(':')
            .is_some_and(|key| key.trim_end().ends_with(r#""args""#))
    {
        return serde_json::Deserializer::from_str(&text[at..])
            .into_iter::<Invocation<'_>>()
            .next()
            .is_some_and(|entry| entry.is_ok_and(|invocation| form_program(invocation.command)));
    }
    words.first().is_some_and(|word| form_program(word))
}

fn shell_command<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    while let Some(arg) = args.next() {
        if matches!(arg.rsplit('/').next(), Some("sh" | "bash" | "dash" | "zsh" | "ksh")) {
            return true;
        }
        if !arg.starts_with('-')
            && !args
                .next()
                .is_some_and(|option| option.starts_with('-') && option.ends_with('o'))
        {
            return false;
        }
    }
    false
}

fn remote_command<'a>(mut args: impl Iterator<Item = &'a str>) -> bool {
    while let Some(arg) = args.next() {
        if arg.rsplit('/').next() == Some("ssh") {
            return true;
        }
        if !arg.starts_with('-') && !matches!(args.next(), Some("-p" | "-i" | "-o" | "-F" | "-J" | "-l" | "-L" | "-R"))
        {
            return false;
        }
    }
    false
}

pub(super) fn content(before: &str, outer: Frame) -> Content {
    if matches!(outer, Frame::Object(_))
        && let Some(key) = before.trim_end().strip_suffix(':')
        && key.trim_end().ends_with(r#""command""#)
    {
        return Content::Command;
    }
    let mut args = previous_arguments(before);
    let first = args.next().unwrap_or_default();
    let second = args
        .clone()
        .next()
        .unwrap_or_default()
        .rsplit('/')
        .next()
        .unwrap_or_default();
    if (first.starts_with('-') && first.ends_with('c') && shell_command(args.clone()))
        || (second == "alias" && first.ends_with('='))
        || (!first.starts_with('-') && remote_command(args))
    {
        return Content::Command;
    }
    if first == "psql" || (first == "-d" && second == "psql") {
        return Content::Connection;
    }
    Content::Value
}
