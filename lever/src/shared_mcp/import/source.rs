// SPDX-License-Identifier: MIT

use super::{Candidate, Catalog, MAX_ENTRIES, MAX_INPUT_BYTES, McpSetup, McpTarget, Result, Values, validation};
use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
use crowbar_protocol::lever::SecretValue;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use zeroize::Zeroizing;

const FILE_LIMIT: u64 = 2 * 1024 * 1024;
const FILE_ERROR: &str = "Could not read this configuration. Check the file and its permissions. Links are skipped.";
const TOO_LARGE: &str = "This configuration exceeds the import limit. Add the server manually.";
const REFERENCE: &str = "This entry refers to another file or variable. Enter its values manually.";
const FIELDS: &str = "This entry needs options Lever cannot copy. Keep it in the harness or set it up manually.";
const SHAPE: &str = "Check the command, address and values in the harness configuration.";

pub(crate) struct Source<'a> {
    pub(super) catalog: &'a mut Catalog,
    pub(super) label: String,
}

impl Source<'_> {
    pub(crate) fn scope(&mut self, description: &str) -> Source<'_> {
        self.catalog.source(format!("{} · {description}", self.label))
    }

    pub(crate) fn problem(&mut self, reason: &'static str) {
        self.catalog.add(&self.label, "", Err(reason));
    }

    pub(crate) fn file(&mut self, path: &Path, parse: fn(&str) -> Option<Value>) -> Option<Value> {
        if self.catalog.inspected > MAX_ENTRIES || self.catalog.bytes > MAX_INPUT_BYTES {
            return None;
        }
        let Ok(relative) = path.strip_prefix("/") else {
            self.problem("This settings path is relative. Use an absolute path or add the server manually.");
            return None;
        };
        let mut bytes = Zeroizing::new(Vec::new());
        match open_regular_beneath_nofollow(Path::new("/"), relative, Some(FILE_LIMIT)) {
            Ok((file, _)) => {
                if file.take(FILE_LIMIT + 1).read_to_end(&mut bytes).is_err() {
                    self.problem(FILE_ERROR);
                    return None;
                }
            }
            Err(ReadError::NotFound(_)) => return None,
            Err(ReadError::TooLarge { .. }) => {
                self.problem(TOO_LARGE);
                return None;
            }
            Err(_) => {
                self.problem(FILE_ERROR);
                return None;
            }
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            self.problem("This file is not UTF-8. Check it in the harness.");
            return None;
        };
        self.inline(text, parse)
    }

    pub(crate) fn inline(&mut self, text: &str, parse: fn(&str) -> Option<Value>) -> Option<Value> {
        self.catalog.bytes += text.len();
        if text.len() as u64 > FILE_LIMIT || self.catalog.bytes > MAX_INPUT_BYTES {
            self.problem(TOO_LARGE);
            return None;
        }
        if text.trim().is_empty() {
            return None;
        }
        let document = parse(text).filter(Value::is_object);
        if document.is_none() {
            self.problem("Could not read the entries. Check the syntax in the harness configuration.");
        }
        document
    }

    pub(crate) fn servers(&mut self, document: &Value, section: &str, parse: impl Fn(&Value) -> Result<Definition>) {
        let Some(map) = document.get(section) else { return };
        let Some(entries) = map.as_object() else {
            self.problem("The server list has the wrong format. Check it in the harness.");
            return;
        };
        for (name, entry) in entries {
            if self.catalog.inspected > MAX_ENTRIES {
                break;
            }
            let candidate = parse(entry).and_then(|definition| definition.candidate(name));
            let private_name = candidate.is_err()
                && ["env", "environment", "headers", "http_headers"]
                    .iter()
                    .filter_map(|key| entry.get(key).and_then(Value::as_object))
                    .flat_map(|map| map.iter())
                    .filter_map(|(key, value)| value.as_str().map(|text| (key, text)))
                    .flat_map(|(key, value)| super::super::credential_parts(key, value))
                    .any(|part| super::super::exposes(name, part));
            self.catalog
                .add(&self.label, if private_name { "" } else { name }, candidate);
        }
    }
}

pub(crate) struct Definition {
    target: McpTarget,
    values: Values,
    enabled: bool,
}

fn literal(value: &Value) -> Result<&str> {
    let text = value.as_str().ok_or(SHAPE)?;
    if text.contains("{env:") || text.contains("{file:") || text.contains("${") || text.starts_with('$') {
        return Err(REFERENCE);
    }
    Ok(text)
}

fn values(map: Option<&Value>) -> Result<Values> {
    let Some(map) = map else { return Ok(Values::new()) };
    map.as_object()
        .ok_or(SHAPE)?
        .iter()
        .map(|(key, value)| Ok((key.clone(), SecretValue::new(literal(value)?))))
        .collect()
}

impl Definition {
    pub(crate) fn only(entry: &Value, fields: &[&str]) -> Result<()> {
        let keys = entry.as_object().ok_or(SHAPE)?.keys();
        for key in keys {
            if !fields.contains(&key.as_str()) {
                return Err(match key.as_str() {
                    "bearer_token_env_var" | "env_vars" | "env_http_headers" => REFERENCE,
                    "oauth" | "oauth_scopes" => "This server needs the harness’s sign-in. Keep it in the harness.",
                    "cwd" => "This program needs a working folder. Set it up manually.",
                    "allowed_tools" | "disabled_tools" | "enabled_tools" | "excludeTools" | "includeTools"
                    | "trust" => "This entry restricts or approves tools. Keep these rules in the harness.",
                    _ => FIELDS,
                });
            }
        }
        Ok(())
    }

    pub(crate) fn command(program: &Value, args: Option<&Value>, environment: Option<&Value>) -> Result<Self> {
        let args = args.map(|args| args.as_array().ok_or(SHAPE)).transpose()?;
        Self::local(program, args.map_or(&[], Vec::as_slice), environment)
    }

    pub(crate) fn argv(command: &Value, environment: Option<&Value>) -> Result<Self> {
        let (program, args) = command.as_array().and_then(|args| args.split_first()).ok_or(SHAPE)?;
        Self::local(program, args, environment)
    }

    fn local(program: &Value, args: &[Value], environment: Option<&Value>) -> Result<Self> {
        let args = args
            .iter()
            .map(|arg| literal(arg).map(str::to_owned))
            .collect::<Result<Vec<_>>>()?;
        let program = literal(program)?;
        if Path::new(program).file_name().is_some_and(|name| name == "docker")
            && args
                .iter()
                .any(|arg| arg.starts_with("-e") || matches!(arg.split('=').next(), Some("--env" | "--env-file")))
        {
            return Err("This Docker command supplies environment variables. Check them and set it up manually.");
        }
        if args
            .iter()
            .any(|arg| matches!(arg.as_str(), "-c" | "--command" | "-e" | "--eval"))
        {
            return Err("This command runs inline code. Check it and set it up manually.");
        }
        Ok(Self {
            target: McpTarget::Command {
                program: program.to_owned(),
                args,
            },
            values: values(environment)?,
            enabled: true,
        })
    }

    pub(crate) fn http(url: &Value, headers: Option<&Value>) -> Result<Self> {
        Ok(Self {
            target: McpTarget::Http {
                address: literal(url)?
                    .split_once("://")
                    .map(|(scheme, rest)| format!("{}://{rest}", scheme.to_ascii_lowercase()))
                    .ok_or(SHAPE)?,
            },
            values: values(headers)?,
            enabled: true,
        })
    }

    pub(crate) fn switch(mut self, entry: &Value, field: &str, inverted: bool) -> Result<Self> {
        if let Some(value) = entry.get(field) {
            self.enabled = value.as_bool().ok_or(SHAPE)? != inverted;
        }
        Ok(self)
    }

    fn candidate(self, name: &str) -> Result<Candidate> {
        if validation::private(name)
            || (name.contains([' ', '.'])
                && super::super::credentials(&self.values).any(|value| super::super::exposes(name, value)))
            || name.len() > 64
            || name
                .chars()
                .any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '.' | ' ' | '-' | '_'))
        {
            return Err("Use a short public name without credentials. Set this server up manually.");
        }
        let name = name.trim().replace([' ', '.'], "-");
        let setup = McpSetup {
            name,
            target: self.target,
            variables: self.values.keys().cloned().collect(),
            enabled: self.enabled,
            start_with_session: false,
            excluded: Vec::new(),
        };
        validation::validate_setup(&setup)?;
        validation::validate_values(&setup, &self.values)?;
        Ok(Candidate {
            setup,
            values: self.values,
        })
    }
}
