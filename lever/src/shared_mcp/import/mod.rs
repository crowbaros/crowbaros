// SPDX-License-Identifier: MIT

mod source;
#[cfg(test)]
mod tests;

pub(crate) use source::{Definition, Source};

use super::{Change, Result, Values, secrets, validation};
use crate::keyring::Keyring;
use crate::sys::random_hex;
use crowbar_protocol::lever::{
    MAX_MCP_SERVERS, McpChange, McpPreview, McpPreviewEntry, McpSelection, McpSetup, McpTarget, SharedMcpServer,
    check_base_url, is_valid_instance_id,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) const EXPIRED: &str = "This preview changed or expired. Cancel and choose Import again.";
const MAX_ENTRIES: usize = 256;
const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Serialize)]
struct Candidate {
    setup: McpSetup,
    values: Values,
}

fn package(program: &str, args: &[String]) -> Option<String> {
    if program != "npx" {
        return None;
    }
    let argument = args.iter().find(|word| !matches!(word.as_str(), "-y" | "--yes"))?;
    let scoped = argument.strip_prefix('@').unwrap_or(argument);
    let (name, version) = scoped.split_once('@').unwrap_or((scoped, ""));
    if argument.len() > 96
        || argument.starts_with('-')
        || validation::private(argument)
        || !name.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'))
        })
        || name.matches('/').count() != usize::from(argument.starts_with('@'))
        || !(version == "latest" || version.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
    {
        return None;
    }
    Some(argument.clone())
}

fn endpoint(address: &str) -> String {
    let Ok(url) = check_base_url(address) else {
        return "HTTP server".into();
    };
    let path = url
        .path
        .split('/')
        .map(|part| {
            if part.len() <= 20
                && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
                && !part.contains("private")
                && !validation::private(part)
            {
                part
            } else {
                "…"
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    let authority = address.strip_suffix(url.path).unwrap_or(address);
    format!("{authority}{path}")
}

impl Candidate {
    fn same_setup(&self, setup: &McpSetup) -> bool {
        self.setup.target == setup.target
            && self.setup.enabled == setup.enabled
            && match &setup.target {
                McpTarget::Command { .. } => self.setup.variables == setup.variables,
                McpTarget::Http { .. } => {
                    self.setup.variables.len() == setup.variables.len()
                        && setup
                            .variables
                            .iter()
                            .all(|name| self.values.keys().any(|key| key.eq_ignore_ascii_case(name)))
                }
            }
    }

    fn matches(&self, setup: &McpSetup, values: &Values) -> bool {
        self.same_setup(setup)
            && match &setup.target {
                McpTarget::Command { .. } => self.values == *values,
                McpTarget::Http { .. } => self.values.iter().all(|(key, value)| {
                    values
                        .iter()
                        .any(|(other, v)| other.eq_ignore_ascii_case(key) && value == v)
                }),
            }
    }

    fn detail(&self) -> String {
        let target = match &self.setup.target {
            McpTarget::Command { program, args } => {
                let name = Path::new(program)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Program");
                let count = args.len();
                let noun = if count == 1 { "argument" } else { "arguments" };
                let label = package(name, args).map_or_else(|| name.to_owned(), |package| format!("{name} {package}"));
                format!("{label} · {count} {noun}")
            }
            McpTarget::Http { address } => endpoint(address),
        };
        let status = if self.setup.enabled { "On" } else { "Off" };
        let count = self.values.len();
        let noun = if count == 1 { "private value" } else { "private values" };
        format!("{target} · {count} {noun} · {status}")
    }
}

#[derive(Serialize)]
struct Entry {
    public: McpPreviewEntry,
    candidate: Option<Candidate>,
    #[serde(skip)]
    unavailable: Option<&'static str>,
    #[serde(skip)]
    conflict: bool,
}

impl Entry {
    fn available(&self) -> bool {
        self.candidate.is_some() && self.unavailable.is_none()
    }

    fn render(mut self) -> McpPreviewEntry {
        if let Some(reason) = self.unavailable {
            self.public.detail = reason.into();
            self.public.selectable = false;
        }
        self.public.conflict = self.conflict;
        self.public
    }
}

#[derive(Default)]
pub(crate) struct Catalog {
    entries: Vec<Entry>,
    bytes: usize,
    inspected: usize,
}

#[derive(Clone)]
pub(crate) struct Lease {
    id: String,
    stamp: [u8; 32],
    expires: Instant,
    choices: Vec<Option<bool>>,
}

impl Lease {
    pub(crate) fn accepts(&self, selection: &McpSelection) -> bool {
        self.id == selection.preview && self.expires > Instant::now()
    }
}

impl Catalog {
    pub(crate) fn source(&mut self, label: String) -> Source<'_> {
        Source { catalog: self, label }
    }

    fn add(&mut self, label: &str, name: &str, result: Result<Candidate>) {
        if self.inspected > MAX_ENTRIES {
            return;
        }
        self.inspected += 1;
        let result = if self.inspected > MAX_ENTRIES {
            Err("The preview is limited to 256 entries. Add further servers manually.")
        } else {
            result
        };
        let public_name = match &result {
            Ok(candidate) => candidate.setup.name.clone(),
            Err(_) if is_valid_instance_id(name) && !validation::private(name) => name.to_owned(),
            Err(_) => format!("Entry {}", self.inspected),
        };
        let source = if result.is_ok() && public_name != name {
            format!("{label} ({name})")
        } else {
            label.to_owned()
        };
        let (detail, candidate) = match result {
            Ok(candidate) => {
                if let Some(entry) = self.entries.iter_mut().find(|entry| {
                    entry
                        .candidate
                        .as_ref()
                        .is_some_and(|other| other.matches(&candidate.setup, &candidate.values))
                }) {
                    let source = if entry.public.name == name || public_name != name {
                        source
                    } else {
                        format!("{label} ({public_name})")
                    };
                    if !entry.public.sources.contains(&source) {
                        entry.public.sources.push(source);
                    }
                    return;
                }
                (candidate.detail(), Some(candidate))
            }
            Err(reason) => (reason.to_owned(), None),
        };
        self.entries.push(Entry {
            public: McpPreviewEntry {
                name: public_name,
                sources: vec![source],
                detail,
                selectable: candidate.is_some(),
                conflict: false,
            },
            candidate,
            unavailable: None,
            conflict: false,
        });
    }

    pub(crate) fn compare(&mut self, saved: &[SharedMcpServer], keys: &dyn Keyring) {
        let mut names = HashSet::new();
        let mut conflicts = HashSet::new();
        let mut saved_values = HashMap::new();
        for entry in &mut self.entries {
            let Some(candidate) = &entry.candidate else { continue };
            for server in saved.iter().filter(|s| candidate.same_setup(&s.setup)) {
                match saved_values
                    .entry(&server.id)
                    .or_insert_with(|| secrets::read(server, keys))
                {
                    Ok(values) if candidate.matches(&server.setup, values) => {
                        entry.unavailable = Some("Already shared in Lever.");
                        break;
                    }
                    Err(reason) if *reason == secrets::LOCKED => {
                        entry.unavailable = Some("Unlock the keyring and open Import again to compare this server.");
                    }
                    Err(_) => {
                        entry.unavailable =
                            Some("Check the values for the saved server before comparing it. Open Import again.");
                    }
                    _ => {}
                }
            }
            if !entry.available() {
                continue;
            }
            let key = entry.public.name.to_ascii_lowercase();
            if !names.insert(key.clone()) || saved.iter().any(|server| server.setup.name.eq_ignore_ascii_case(&key)) {
                conflicts.insert(key);
            }
        }
        for entry in &mut self.entries {
            entry.conflict = entry.available() && conflicts.contains(&entry.public.name.to_ascii_lowercase());
        }
    }

    fn stamp(&self) -> Result<[u8; 32]> {
        let mut stamp = Sha256::new();
        serde_json::to_writer(&mut stamp, &self.entries).map_err(|_| EXPIRED)?;
        Ok(stamp.finalize().into())
    }

    pub(crate) fn preview(self) -> Result<(McpPreview, Lease)> {
        let lease = Lease {
            id: random_hex(16),
            stamp: self.stamp()?,
            expires: Instant::now() + Duration::from_secs(600),
            choices: self
                .entries
                .iter()
                .map(|row| row.available().then_some(row.conflict))
                .collect(),
        };
        let preview = McpPreview {
            id: lease.id.clone(),
            entries: self.entries.into_iter().map(Entry::render).collect(),
        };
        Ok((preview, lease))
    }

    pub(crate) fn apply(
        mut self,
        lease: &Lease,
        selection: McpSelection,
        saved: Vec<SharedMcpServer>,
        keys: &dyn Keyring,
    ) -> Result<Change> {
        if !lease.accepts(&selection) || self.stamp()? != lease.stamp {
            return Err(EXPIRED);
        }
        if selection.selected.is_empty() || selection.selected.len() > MAX_MCP_SERVERS.saturating_sub(saved.len()) {
            return Err("Choose at least one server. Lever holds up to 64 shared servers.");
        }
        let mut names: HashSet<_> = saved
            .iter()
            .map(|server| server.setup.name.to_ascii_lowercase())
            .collect();
        let mut edits = Vec::new();
        for choice in selection.selected {
            let mut candidate = self
                .entries
                .get_mut(choice.index)
                .filter(|entry| entry.available() && lease.choices.get(choice.index) == Some(&Some(entry.conflict)))
                .and_then(|entry| entry.candidate.take())
                .ok_or(EXPIRED)?;
            if !names.insert(choice.name.to_ascii_lowercase()) {
                return Err("Give each server a different name or choose only one copy.");
            }
            candidate.setup.name = choice.name;
            validation::validate_setup(&candidate.setup)?;
            validation::validate_values(&candidate.setup, &candidate.values)?;
            edits.push(McpChange::Save {
                expected: None,
                setup: candidate.setup,
                values: candidate.values,
            });
        }
        Change::batch(saved, edits, keys)
    }
}
