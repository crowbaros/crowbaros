// SPDX-License-Identifier: MIT

use super::{Result, Values, validate_servers, validation};
use crate::keyring::{Keyring, KeyringError, KeyringStatus, MCP_KEY_PREFIX};
use crate::sys::random_hex;
use crowbar_protocol::lever::{McpChange, McpKeyStatus, McpSetup, SecretValue, SharedMcpServer};
use sha2::{Digest, Sha256};

const ENTRY: &str = "variables";
pub(super) const LOCKED: &str = "Keyring locked or unavailable. Unlock the desktop and try again.";
const MISSING: &str = "The saved values are missing. Edit this server and enter its variables again.";
const CHANGED: &str = "This MCP server changed. Refresh the list before editing it again.";

pub(crate) fn keyring_entry(server: &SharedMcpServer) -> Option<String> {
    (!server.setup.variables.is_empty()).then(|| key(server))
}

fn key(server: &SharedMcpServer) -> String {
    let mut hash = Sha256::new();
    hash.update(server.id.as_bytes());
    hash.update(server.revision.as_bytes());
    let mut add = |value: &str| {
        hash.update(value.as_bytes());
        hash.update([0]);
    };
    match &server.setup.target {
        crowbar_protocol::lever::McpTarget::Command { program, args } => {
            add("command");
            add(program);
            for arg in args {
                add(arg);
            }
        }
        crowbar_protocol::lever::McpTarget::Http { address } => {
            add("http");
            add(address);
        }
    }
    add("");
    for name in &server.setup.variables {
        add(name);
    }
    format!("{MCP_KEY_PREFIX}{:x}", hash.finalize())
}

fn failed(error: KeyringError) -> &'static str {
    match error {
        KeyringError::Locked(_) => LOCKED,
        KeyringError::Failed(_) => "Could not access the keyring. Check it and try again.",
    }
}

pub(crate) fn key_status(server: &SharedMcpServer, keyring: &dyn Keyring) -> McpKeyStatus {
    if server.setup.variables.is_empty() {
        return McpKeyStatus::NotNeeded;
    }
    match keyring.status(&key(server), &[ENTRY.into()]) {
        KeyringStatus::Locked(_) => McpKeyStatus::Locked,
        KeyringStatus::Unlocked { set } if set.is_empty() => McpKeyStatus::Missing,
        KeyringStatus::Unlocked { .. } => McpKeyStatus::Set,
    }
}

pub(super) fn read(server: &SharedMcpServer, keyring: &dyn Keyring) -> Result<Values> {
    if server.setup.variables.is_empty() {
        return Ok(Values::new());
    }
    let entries = keyring.read_env(&key(server), &[ENTRY.into()]).map_err(failed)?;
    let (_, value) = entries.first().ok_or(MISSING)?;
    let values = serde_json::from_str(value.as_str()).map_err(|_| MISSING)?;
    validation::validate_values(&server.setup, &values)?;
    Ok(values)
}

pub(crate) struct Change {
    pub(crate) servers: Vec<SharedMcpServer>,
    stored: Vec<String>,
    retired: Vec<String>,
}

impl Change {
    pub(crate) fn prepare(current: Vec<SharedMcpServer>, edit: McpChange, keyring: &dyn Keyring) -> Result<Self> {
        Self::batch(current, [edit], keyring)
    }

    pub(super) fn batch(
        current: Vec<SharedMcpServer>,
        edits: impl IntoIterator<Item = McpChange>,
        keyring: &dyn Keyring,
    ) -> Result<Self> {
        let mut change = Self {
            servers: current,
            stored: Vec::new(),
            retired: Vec::new(),
        };
        for edit in edits {
            let result = match edit {
                McpChange::Save {
                    expected,
                    setup,
                    values,
                } => change.save(expected.as_ref(), setup, values, keyring),
                McpChange::Remove { expected } => change.remove(&expected, keyring),
            };
            if let Err(error) = result {
                change.cleanup(false, keyring)?;
                return Err(error);
            }
        }
        Ok(change)
    }

    fn remove(&mut self, expected: &SharedMcpServer, keyring: &dyn Keyring) -> Result<()> {
        let pos = self
            .servers
            .iter()
            .position(|server| server == expected)
            .ok_or(CHANGED)?;
        if !expected.setup.variables.is_empty() {
            if key_status(expected, keyring) == McpKeyStatus::Locked {
                return Err(LOCKED);
            }
            self.retired.push(key(expected));
        }
        self.servers.remove(pos);
        Ok(())
    }

    fn save(
        &mut self,
        expected: Option<&SharedMcpServer>,
        setup: McpSetup,
        mut values: Values,
        keyring: &dyn Keyring,
    ) -> Result<()> {
        validation::validate_setup(&setup)?;
        if let Some(old) = expected {
            let pos = self.servers.iter().position(|s| s == old).ok_or(CHANGED)?;
            if old.setup.target == setup.target && old.setup.variables == setup.variables && values.is_empty() {
                if old.setup.name != setup.name {
                    validation::validate_values(&setup, &read(old, keyring)?)?;
                }
                self.servers[pos].setup = setup;
                return validate_servers(&self.servers);
            }
            if setup.variables.iter().any(|name| !values.contains_key(name)) {
                if old.setup.target != setup.target {
                    return Err("The destination changed. Re-enter every variable or header for this server.");
                }
                for (name, value) in read(old, keyring)? {
                    if setup.variables.contains(&name) {
                        values.entry(name).or_insert(value);
                    }
                }
            }
            self.remove(old, keyring)?;
        }
        validation::validate_values(&setup, &values)?;
        let server = SharedMcpServer {
            id: expected.map_or_else(|| random_hex(6), |old| old.id.clone()),
            revision: random_hex(16),
            setup,
        };
        let id = key(&server);
        self.servers.push(server);
        validate_servers(&self.servers)?;
        if !values.is_empty() {
            let bundle = SecretValue::new(serde_json::to_string(&values).map_err(|_| MISSING)?);
            keyring.set(&id, ENTRY, &bundle).map_err(failed)?;
            self.stored.push(id);
        }
        Ok(())
    }

    fn unused(&self, committed: bool) -> &[String] {
        if committed { &self.retired } else { &self.stored }
    }

    pub(crate) fn needs_cleanup(&self, committed: bool) -> bool {
        !self.unused(committed).is_empty()
    }

    pub(crate) fn cleanup(&self, committed: bool, keyring: &dyn Keyring) -> Result<()> {
        let mut result = Ok(());
        for id in self.unused(committed) {
            if keyring.remove_instance(id).is_err() {
                result = Err("Check the keyring. An unused set of MCP server variables could not be removed.");
            }
        }
        result
    }
}
