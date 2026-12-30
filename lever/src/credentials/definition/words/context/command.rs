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

fn command_prefix(arg: &str) -> bool {
    matches!(
        arg,
        "command"
            | "$"
            | ">"
            | ">>"
            | "-"
            | "*"
            | "+"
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
    ) || arg.eq_ignore_ascii_case("run:")
        || arg.eq_ignore_ascii_case("command:")
        || arg
            .strip_suffix(['.', ')'])
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        || super::starts_assignment(arg)
}

fn skip_options<'a>(mut words: &'a [String], flags: &[&str], options: &[&str]) -> Option<&'a [String]> {
    while let Some((arg, rest)) = words.split_first() {
        if !arg.starts_with('-') {
            break;
        }
        if arg == "--" {
            return Some(rest);
        }
        words = rest;
        if arg.starts_with("--") {
            let (name, value) = arg
                .split_once('=')
                .map_or((arg.as_str(), None), |(name, v)| (name, Some(v)));
            if options.contains(&name) {
                if value.is_none() {
                    words = rest.get(1..)?;
                }
            } else if !flags.contains(&arg.as_str()) {
                return None;
            }
        } else {
            let mut short = arg.strip_prefix('-')?.chars().peekable();
            short.peek()?;
            while let Some(ch) = short.next() {
                let flag = format!("-{ch}");
                if options.contains(&flag.as_str()) {
                    if short.peek().is_none() {
                        words = rest.get(1..)?;
                    }
                    break;
                }
                if !flags.contains(&flag.as_str()) {
                    return None;
                }
            }
        }
    }
    Some(words)
}

fn invocation(mut words: &[String]) -> Option<(&str, &[String])> {
    while let Some((arg, rest)) = words.split_first() {
        words = match arg.rsplit('/').next()? {
            _ if command_prefix(arg) => rest,
            "timeout" => {
                let (duration, command) = rest.split_first()?;
                duration.trim_end_matches(['s', 'm', 'h', 'd']).parse::<u32>().ok()?;
                command
            }
            "sudo" => skip_options(
                rest,
                &["-H", "-n", "-E", "-i", "-S", "--non-interactive", "--preserve-env"],
                &["-u", "-g", "--user", "--group"],
            )?,
            "env" => skip_options(
                rest,
                &["-i", "--ignore-environment"],
                &["-u", "--unset", "-C", "--chdir"],
            )?,
            "docker" => {
                let rest = match rest {
                    [compose, op, args @ ..] if compose == "compose" && op == "exec" => args,
                    [op, args @ ..] if matches!(op.as_str(), "exec" | "run") => args,
                    _ => return None,
                };
                let args = skip_options(
                    rest,
                    &["-i", "-t", "-T", "--interactive", "--tty", "--rm"],
                    &["-u", "--user", "-w", "--workdir", "-e", "--env"],
                )?;
                args.get(1..)?
            }
            "kubectl" => {
                let rest = skip_options(rest, &[], &["-n", "--namespace", "--context", "--kubeconfig"])?;
                if !rest.first().is_some_and(|op| op == "exec") {
                    return None;
                }
                let separator = rest.iter().position(|arg| arg == "--").filter(|&at| at >= 2)?;
                &rest[separator + 1..]
            }
            "ssh" => {
                let command = remote_arguments(rest)?;
                if command.is_empty() {
                    return Some(("ssh", rest));
                }
                command
            }
            program => return Some((program, rest)),
        };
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

fn form_data(words: &[String]) -> bool {
    let Some(("curl", args)) = invocation(words) else {
        return false;
    };
    matches!(args.last().map(String::as_str), Some("-d" | "--data" | "--data-raw"))
        && !args.iter().any(|word| word == "--")
}

pub(super) fn form_option(before: &str) -> bool {
    arguments(before.strip_suffix('=').unwrap_or(before)).is_some_and(|words| form_data(&words))
}

#[derive(serde::Deserialize)]
struct Invocation {
    command: Option<String>,
}

fn list_arguments(text: &str, start: usize, end: usize, outer: Frame) -> Option<Vec<String>> {
    let mut words = Vec::new();
    if let Frame::Object(at) = outer
        && text[at..start]
            .trim_end()
            .strip_suffix(':')
            .is_some_and(|key| key.trim_end().ends_with(r#""args""#))
    {
        let invocation = serde_json::Deserializer::from_str(&text[at..])
            .into_iter::<Invocation>()
            .next()?
            .ok()?;
        words.extend(invocation.command);
    }
    let mut rest = text[start + 1..end].trim_start();
    while !rest.is_empty() {
        let (word, tail) = if let Some(body) = rest.strip_prefix('\'') {
            let (word, tail) = body.split_once('\'')?;
            (word.to_owned(), tail)
        } else {
            let mut values = serde_json::Deserializer::from_str(rest).into_iter::<String>();
            let word = values.next()?.ok()?;
            (word, &rest[values.byte_offset()..])
        };
        words.push(word);
        rest = tail.trim_start().strip_prefix(',')?.trim_start();
    }
    Some(words)
}

pub(super) fn list_form(text: &str, start: usize, end: usize, outer: Frame) -> bool {
    list_arguments(text, start, end, outer).is_some_and(|words| form_data(&words))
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

fn remote_arguments(args: &[String]) -> Option<&[String]> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            return Some(args.as_slice());
        }
        if matches!(arg.as_str(), "-p" | "-i" | "-o" | "-F" | "-J" | "-l" | "-L" | "-R") {
            args.next()?;
        }
    }
    None
}

pub(super) fn content(text: &str, end: usize, frames: &[Frame]) -> Content {
    let outer = frames.first().copied().unwrap_or_default();
    let before = &text[..end];
    if matches!(outer, Frame::Object(_))
        && let Some(key) = before.trim_end().strip_suffix(':')
        && key.trim_end().ends_with(r#""command""#)
    {
        return Content::Command;
    }
    let words = match outer {
        Frame::List(at) => list_arguments(text, at, end, frames.get(1).copied().unwrap_or_default()),
        Frame::Quoted(mark, at) => arguments(&before[at + mark.mark().len()..]),
        Frame::Parentheses(at) | Frame::Substitution(at) => arguments(&before[at..]),
        _ => arguments(before),
    };
    match words.as_deref().and_then(invocation) {
        Some(("sh" | "bash" | "dash" | "zsh" | "ksh", args)) if shell_command(args) => Content::Command,
        Some(("alias", [name])) if name.ends_with('=') => Content::Command,
        Some(("ssh", _)) => Content::Command,
        Some(("psql", args)) if args.is_empty() || args.last().is_some_and(|flag| flag == "-d") => Content::Connection,
        _ => Content::Value,
    }
}
