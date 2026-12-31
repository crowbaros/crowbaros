// SPDX-License-Identifier: MIT
//! The action catalog `crowbar describe` prints.
//!
//! `crowbar-actions` builds a [`CatalogDescription`] and the `crowbar` command
//! prints it as JSON. Lever runs `crowbar describe` and reads the same types
//! back to make the Agent's tools, so the two ends share this one definition
//! and [`DESCRIPTION_SCHEMA_VERSION`].

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

/// How long Lever waits for an action that needs no root before it ends the
/// `crowbar` command.
pub const ACTION_WAIT: Duration = Duration::from_secs(170);

pub const SYSTEM_COPY_FULL: &str =
    "There are already 16 system copies. The person can list and discard them with crowbar system-copy.";
pub const SYSTEM_COPY_THREAD_FULL: &str = "This thread already has 2 system copies. Discard one first.";
pub const SYSTEM_COPY_BUSY: &str = "Another system copy is being made. Try again once it is ready.";
pub const SYSTEM_COPY_NO_SHARING: &str =
    "This disk cannot share a file's blocks between two copies, so a system copy would fill it. None was made.";

/// Where Base installs the `crowbar` command, whose `describe` prints this
/// catalog and whose actions the catalog names.
pub const CROWBAR_PROGRAM: &str = "/usr/local/bin/crowbar";

/// Version of the `crowbar describe` JSON document schema.
pub const DESCRIPTION_SCHEMA_VERSION: u32 = 1;

/// Description of one OS action, with its two-word name, mutation/privilege
/// metadata, and JSON Schemas for its typed arguments and typed answer.
///
/// A reader takes a document whose actions leave out `summary`,
/// `description`, or `output_schema`: each then holds its empty value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionDescriptor {
    /// First word of the action's name: what it acts on.
    pub thing: String,
    /// Second word of the action's name: what it does.
    pub act: String,
    /// One line that says what the action does.
    #[serde(default)]
    pub summary: String,
    /// What the action does, in full, as a Model reads it.
    #[serde(default)]
    pub description: String,
    /// Whether the action changes anything.
    pub mutates: bool,
    /// Whether the action acts as root, behind an ask.
    pub needs_root: bool,
    /// JSON Schema of the action's arguments object.
    pub input_schema: Value,
    /// JSON Schema of the action's answer.
    #[serde(default)]
    pub output_schema: Value,
}

impl ActionDescriptor {
    /// The short description Lever gives a harness, including the action's root requirement.
    pub fn tool_description(&self) -> String {
        let mut text = [self.summary.trim(), self.description.trim()]
            .into_iter()
            .find(|s| !s.is_empty())
            .map_or_else(|| format!("{} {}", self.thing, self.act), str::to_owned);
        if self.needs_root {
            text.push_str(if self.mutates {
                " Runs as root and may require the person's yes."
            } else {
                " Reads as root."
            });
        }
        text
    }

    /// The input fields that may hold a secret, such as a passphrase: those
    /// whose schema says `"writeOnly": true`. The person's interface never
    /// draws them back.
    pub fn secret_inputs(&self) -> Vec<&str> {
        self.input_schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(_, schema)| schema.get("writeOnly").and_then(Value::as_bool) == Some(true))
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

/// Top-level document printed by `crowbar describe`, of every action or of
/// only those it was asked for by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CatalogDescription {
    /// The document's schema version, [`DESCRIPTION_SCHEMA_VERSION`] when
    /// this crate wrote it.
    pub schema_version: u32,
    /// The actions the document describes, in display order: every action the
    /// `crowbar` command offers when none was named.
    pub actions: Vec<ActionDescriptor>,
    /// Those of `actions` a thread is always refused, each by its two words.
    /// Lever makes no tool of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub person_only: Vec<String>,
    /// Those of `actions` whose act as root is not their arguments, each by
    /// its two words. `crowbar <thing> <act> --prepare` prints that act and
    /// asks for nothing, and Lever sends it to the root helper.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prepared: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_action_may_leave_out_its_summary_description_and_output_schema() {
        let catalog: CatalogDescription = serde_json::from_value(json!({
            "schema_version": 1,
            "actions": [{
                "thing": "appearance",
                "act": "get",
                "mutates": false,
                "needs_root": false,
                "input_schema": { "type": "object" }
            }]
        }))
        .unwrap();
        assert_eq!(
            catalog,
            CatalogDescription {
                schema_version: DESCRIPTION_SCHEMA_VERSION,
                actions: vec![ActionDescriptor {
                    thing: "appearance".to_string(),
                    act: "get".to_string(),
                    summary: String::new(),
                    description: String::new(),
                    mutates: false,
                    needs_root: false,
                    input_schema: json!({ "type": "object" }),
                    output_schema: Value::Null,
                }],
                person_only: Vec::new(),
                prepared: Vec::new(),
            }
        );
    }

    #[test]
    fn an_action_must_give_its_name_its_flags_and_its_input_schema() {
        let whole = json!({
            "thing": "appearance",
            "act": "get",
            "mutates": false,
            "needs_root": false,
            "input_schema": { "type": "object" }
        });
        assert!(serde_json::from_value::<ActionDescriptor>(whole.clone()).is_ok());
        for field in ["thing", "act", "mutates", "needs_root", "input_schema"] {
            let mut without = whole.clone();
            without.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<ActionDescriptor>(without).is_err(), "{field}");
        }
        assert!(serde_json::from_value::<CatalogDescription>(json!({ "actions": [] })).is_err());
        assert!(serde_json::from_value::<CatalogDescription>(json!({ "schema_version": 1 })).is_err());
    }

    #[test]
    fn a_field_marked_write_only_is_secret_and_no_other_is() {
        let mut action: ActionDescriptor = serde_json::from_value(json!({
            "thing": "apps",
            "act": "start",
            "mutates": true,
            "needs_root": false,
            "input_schema": { "type": "object", "properties": { "name": { "type": "string" } } }
        }))
        .unwrap();
        assert!(action.secret_inputs().is_empty());
        action.input_schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string" },
                "passphrase": { "type": "string", "writeOnly": true },
                "hidden": { "type": "boolean", "writeOnly": false }
            }
        });
        assert_eq!(action.secret_inputs(), vec!["passphrase"]);
    }
}
