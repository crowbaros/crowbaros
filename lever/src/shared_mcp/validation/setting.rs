// SPDX-License-Identifier: MIT

use super::{
    credentials::{label, private_field},
    launcher,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Setting {
    Name,
    Transport,
    Level,
    Port,
    Toggle,
    Choice,
}

fn private_label(key: &str) -> bool {
    private_field(key) || key.split('_').any(|part| part.eq_ignore_ascii_case("private"))
}

pub(in crate::shared_mcp) fn ordinary_scalar(key: &str, value: &str, headers: bool) -> bool {
    let key = key.to_ascii_uppercase().replace('-', "_");
    if (headers && !key.starts_with("X_MCP_")) || private_label(&key) {
        return false;
    }
    let words = || key.split('_');
    let switch = key.ends_with("LESS")
        || key.ends_with("ONLY")
        || words().any(|word| {
            matches!(
                word,
                "NO" | "USE" | "ALLOW" | "ENABLE" | "DISABLE" | "ENABLED" | "DISABLED" | "SKIP"
            )
        });
    (switch && matches!(value, "true" | "false" | "1" | "0"))
        || ((1..=5).contains(&value.len())
            && value.bytes().all(|b| b.is_ascii_digit())
            && words().any(|word| matches!(word, "MIN" | "MAX" | "LIMIT" | "SIZE" | "COUNT" | "LENGTH" | "TIMEOUT")))
}

impl Setting {
    pub(super) fn classify(key: &str, value: &str) -> Option<Self> {
        if key.contains('-') || private_label(key) || super::private(value) {
            return None;
        }
        match key.rsplit('_').next()? {
            "TRANSPORT" if matches!(value, "stdio" | "http" | "sse" | "streamable-http") => Some(Self::Transport),
            "LEVEL"
                if matches!(
                    value.to_ascii_lowercase().as_str(),
                    "trace"
                        | "debug"
                        | "info"
                        | "notice"
                        | "warn"
                        | "warning"
                        | "error"
                        | "critical"
                        | "alert"
                        | "emergency"
                        | "fatal"
                        | "off"
                ) =>
            {
                Some(Self::Level)
            }
            "PORT" if value.parse::<u16>().is_ok_and(|port| port != 0) => Some(Self::Port),
            "DEBUG" | "PYTHONUNBUFFERED" | "ENABLED" if matches!(value, "0" | "1" | "true" | "false") => {
                Some(Self::Toggle)
            }
            "NAME" if label(value) => Some(Self::Name),
            "PROTOCOL" if matches!(value, "http" | "https" | "stdio" | "sse" | "streamable-http") => Some(Self::Choice),
            "USER" if value.eq_ignore_ascii_case("user") => Some(Self::Choice),
            "MODE" | "ENV" | "REGION" | "FORMAT" | "BY" | "FIELD" | "FLAG" | "TOOLSET" | "TOOLSETS" | "BRANCH"
                if label(value) =>
            {
                Some(Self::Choice)
            }
            _ => None,
        }
    }

    pub(super) fn permits(self, value: &str, program: &str, args: &[String], index: usize) -> bool {
        let arg = &args[index];
        if matches!(self, Self::Transport) && index == 0 && arg == value {
            return true;
        }
        if self == Self::Toggle
            && let Some(package) = launcher::package(program, args)
            && index == package.index
            && let Some(version) = package.version
        {
            let stem = package.name.strip_suffix(version).unwrap_or(package.name);
            return !super::super::exposes(stem, value) && version.split(['.', '-']).any(|part| part == value);
        }
        let (flag, argument) = match arg.split_once('=') {
            Some(pair) => pair,
            None if index > 0 => (args[index - 1].as_str(), arg.as_str()),
            None => return false,
        };
        argument == value
            && matches!(
                (self, flag),
                (Self::Transport, "--transport")
                    | (Self::Level, "--log-level")
                    | (Self::Port, "--port")
                    | (Self::Toggle, "--headless" | "--debug" | "--enabled")
            )
    }
}
