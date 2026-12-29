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

impl Candidate {
    fn matches(&self, setup: &McpSetup, values: &Values) -> bool {
        self.setup.target == setup.target && self.setup.enabled == setup.enabled && self.values == *values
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
                format!("{name} · {count} {noun}")
            }
            McpTarget::Http { address } => {
                let host = check_base_url(address).map_or("HTTP server", |url| url.host);
                format!("HTTP · {host}")
            }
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
        let public_name = if is_valid_instance_id(name) && !validation::private(name) {
            name.to_owned()
        } else {
            format!("Entry {}", self.inspected)
        };
        let (detail, candidate) = match result {
            Ok(candidate) => {
                if let Some(entry) = self.entries.iter_mut().find(|entry| {
                    entry
                        .candidate
                        .as_ref()
                        .is_some_and(|other| other.matches(&candidate.setup, &candidate.values))
                }) {
                    let source = if entry.public.name == name {
                        label.to_owned()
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
                sources: vec![label.to_owned()],
                detail,
                selectable: candidate.is_some(),
                conflict: false,
            },
            candidate,
        });
    }

    pub(crate) fn compare(&mut self, saved: &[SharedMcpServer], keys: &dyn Keyring) {
        let mut names = HashSet::new();
        let mut conflicts = HashSet::new();
        let mut saved_values = HashMap::new();
        for entry in &mut self.entries {
            let Some(candidate) = &entry.candidate else { continue };
            if saved.iter().any(|server| {
                server.setup.target == candidate.setup.target
                    && server.setup.variables == candidate.setup.variables
                    && server.setup.enabled == candidate.setup.enabled
                    && saved_values
                        .entry(&server.id)
                        .or_insert_with(|| secrets::read(server, keys))
                        .as_ref()
                        .is_ok_and(|values| candidate.matches(&server.setup, values))
            }) {
                entry.public.detail = "Already shared in Lever.".into();
                entry.public.selectable = false;
                continue;
            }
            let key = entry.public.name.to_ascii_lowercase();
            if !names.insert(key.clone()) || saved.iter().any(|server| server.setup.name.eq_ignore_ascii_case(&key)) {
                conflicts.insert(key);
            }
        }
        for entry in &mut self.entries {
            entry.public.conflict =
                entry.public.selectable && conflicts.contains(&entry.public.name.to_ascii_lowercase());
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
        };
        let preview = McpPreview {
            id: lease.id.clone(),
            entries: self.entries.into_iter().map(|entry| entry.public).collect(),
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
                .filter(|entry| entry.public.selectable)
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
