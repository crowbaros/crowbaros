// SPDX-License-Identifier: MIT

use super::{credentials::label, launcher};
use crate::credentials::private_label;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::shared_mcp) enum Setting {
    Name,
    Service,
    Transport,
    Level,
    Port,
    Toggle,
    Choice,
}

pub(in crate::shared_mcp) fn ordinary_scalar(key: &str, value: &str, headers: bool) -> bool {
    if private_label(key) {
        return false;
    }
    let key = key.to_ascii_uppercase().replace('-', "_");
    if headers && !key.starts_with("X_MCP_") {
        return false;
    }
    let words = || key.split('_');
    let switch = words().any(|word| {
        matches!(
            word,
            "HEADLESS"
                | "READONLY"
                | "ONLY"
                | "NO"
                | "USE"
                | "ALLOW"
                | "ENABLE"
                | "DISABLE"
                | "ENABLED"
                | "DISABLED"
                | "SKIP"
        )
    });
    (switch && matches!(value, "true" | "false" | "1" | "0"))
        || ((1..=5).contains(&value.len())
            && value.bytes().all(|b| b.is_ascii_digit())
            && words().any(|word| matches!(word, "MIN" | "MAX" | "LIMIT" | "SIZE" | "COUNT" | "LENGTH" | "TIMEOUT")))
}

impl Setting {
    pub(in crate::shared_mcp) fn classify(key: &str, value: &str) -> Option<Self> {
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
            "USER" if label(value) && key.split('_').any(|word| word.eq_ignore_ascii_case(value)) => {
                Some(Self::Service)
            }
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
        if self == Self::Service {
            return launcher::package(program, args).is_some_and(|package| {
                let base = package.stem.find('/').map_or(0, |index| index + 1);
                let (scope, name) = package.stem.split_at(base);
                package.index == index
                    && !super::super::exposes(arg.strip_suffix(package.name).unwrap_or(arg), value)
                    && super::complete_components(scope, value)
                    && !package
                        .version
                        .is_some_and(|version| super::super::exposes(version, value))
                    && super::complete_components(name, value)
            });
        }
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
