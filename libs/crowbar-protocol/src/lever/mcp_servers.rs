// SPDX-License-Identifier: MIT

use super::SecretValue;
use super::serde_helpers::is_false;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_MCP_SERVERS: usize = 64;
pub const MAX_MCP_VARIABLES: usize = 32;
pub const MAX_MCP_ARGUMENTS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "transport",
    rename_all = "kebab-case",
    deny_unknown_fields,
    expecting = "an MCP target object with a transport field"
)]
pub enum McpTarget {
    Command {
        program: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
    },
    Http {
        address: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpSetup {
    pub name: String,
    pub target: McpTarget,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub start_with_session: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedMcpServer {
    pub id: String,
    pub revision: String,
    pub setup: McpSetup,
}

impl SharedMcpServer {
    /// The stable name to use in a harness's permission rules.
    pub fn registered_name(&self) -> String {
        let name: String = self.setup.name.chars().take(20).collect();
        format!("lever_{name}_{}", self.id)
    }

    pub fn offered_to(&self, instance: &str) -> bool {
        self.setup.enabled && !self.setup.excluded.iter().any(|id| id == instance)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpKeyStatus {
    NotNeeded,
    Set,
    Missing,
    Locked,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerStatus {
    pub server: SharedMcpServer,
    pub key: McpKeyStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSnapshot {
    pub servers: Vec<McpServerStatus>,
    pub harnesses: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPreview {
    pub id: String,
    pub entries: Vec<McpPreviewEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPreviewEntry {
    pub name: String,
    pub sources: Vec<String>,
    pub detail: String,
    pub selectable: bool,
    pub conflict: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpSelection {
    pub preview: String,
    pub selected: Vec<McpChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpChoice {
    pub index: usize,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum McpChange {
    Save {
        expected: Option<SharedMcpServer>,
        setup: McpSetup,
        #[serde(default)]
        values: BTreeMap<String, SecretValue>,
    },
    Remove {
        expected: SharedMcpServer,
    },
}
