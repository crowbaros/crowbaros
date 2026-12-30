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
            | ">>"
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
            | "exec"
            | "nohup"
    ) || arg
        .strip_suffix(['.', ')'])
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || super::starts_assignment(arg)
}

fn invocation(mut words: &[String]) -> Option<(&str, &[String])> {
    while let Some((arg, rest)) = words.split_first() {
        words = rest;
        if arg == "timeout" {
            let (duration, rest) = words.split_first()?;
            duration.trim_end_matches(['s', 'm', 'h', 'd']).parse::<u32>().ok()?;
            words = rest;
        } else if !command_prefix(arg) {
            return Some((arg.rsplit('/').next()?, words));
        }
    }
    None
}

fn arguments(before: &str) -> Option<Vec<String>> {
    let prefix = command(before).trim_start();
    let prefix = prefix.strip_prefix("# ").unwrap_or(prefix);
    let joined;
    let prefix = if prefix.contains("\\\n") || prefix.contains("\\\r\n") {
        joined = prefix.replace("\\\r\n", "").replace("\\\n", "");
        &joined
    } else {
        prefix
    };
    shlex::split(prefix)
}

pub(super) fn form_option(before: &str) -> bool {
    let Some(words) = arguments(before.strip_suffix('=').unwrap_or(before)) else {
        return false;
    };
    let Some((program, args)) = invocation(&words) else {
        return false;
    };
    form_program(program) && args.last().is_some_and(|arg| data_option(arg)) && !args.iter().any(|word| word == "--")
}

#[derive(serde::Deserialize)]
struct Invocation<'a> {
    command: Option<&'a str>,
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
        let Some(Ok(invocation)) = serde_json::Deserializer::from_str(&text[at..])
            .into_iter::<Invocation<'_>>()
            .next()
        else {
            return false;
        };
        if let Some(program) = invocation.command {
            return form_program(program);
        }
    }
    words.first().is_some_and(|word| form_program(word))
}

fn shell_command(args: &[String]) -> bool {
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        if !flag.starts_with('-') {
            return false;
        }
        if flag.ends_with('c') {
            return args.len() == 0;
        }
        if flag.ends_with('o') && args.next().is_none() {
            return false;
        }
    }
    false
}

fn remote_command(args: &[String]) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            return args.len() == 0;
        }
        if matches!(arg.as_str(), "-p" | "-i" | "-o" | "-F" | "-J" | "-l" | "-L" | "-R") && args.next().is_none() {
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
    let start = match outer {
        Frame::Quoted(mark, at) => at + mark.mark().len(),
        Frame::Parentheses(at) | Frame::Substitution(at) => at,
        _ => 0,
    };
    let Some(words) = arguments(&before[start..]) else {
        return Content::Value;
    };
    match invocation(&words) {
        Some(("sh" | "bash" | "dash" | "zsh" | "ksh", args)) if shell_command(args) => Content::Command,
        Some(("alias", [name])) if name.ends_with('=') => Content::Command,
        Some(("ssh", args)) if remote_command(args) => Content::Command,
        Some(("psql", args)) if args.is_empty() || args.last().is_some_and(|flag| flag == "-d") => Content::Connection,
        _ => Content::Value,
    }
}
