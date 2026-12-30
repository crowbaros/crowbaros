mod project;
mod roles;
mod teams;

pub use teams::*;

pub use roles::*;

pub use project::ProjectPreferences;

use super::harness::is_valid_instance_id;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, btree_map::Entry};
use std::fmt;

pub const MAX_DEFINITION_BYTES: usize = 64 * 1024;

pub fn is_definition_revision(id: &str) -> bool {
    id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// In increasing order of priority when resolving one kind and name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DefinitionScope {
    Global,
    Machine(String),
    Harness(String),
    Project(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DefinitionKind {
    Instruction,
    Skill,
    Role,
    Team,
    Project,
}

/// A portable path. No part of it identifies a local folder.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DefinitionPath {
    kind: DefinitionKind,
    name: String,
    scope: DefinitionScope,
}

impl DefinitionPath {
    pub fn project(id: &str) -> Result<Self, &'static str> {
        Self::try_from(format!("project/{id}/project.json"))
    }

    pub fn in_project(&self, id: &str) -> Result<Self, &'static str> {
        if !matches!(self.scope(), DefinitionScope::Project(_)) || !is_valid_instance_id(id) {
            return Err("Choose a project definition and an existing project ID.");
        }
        Ok(Self {
            scope: DefinitionScope::Project(id.to_owned()),
            ..self.clone()
        })
    }

    pub fn kind(&self) -> DefinitionKind {
        self.kind
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn scope(&self) -> &DefinitionScope {
        &self.scope
    }
}

impl TryFrom<String> for DefinitionPath {
    type Error = &'static str;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        let invalid = "Use a scoped instruction, skill, role or team, or project/ID/project.json.";
        if path.len() > 160 {
            return Err(invalid);
        }
        let parts: Vec<_> = path.split('/').collect();
        let (scope, rest) = match parts.as_slice() {
            ["global", rest @ ..] => (DefinitionScope::Global, rest),
            ["machine", id, rest @ ..] if is_valid_instance_id(id) => (DefinitionScope::Machine((*id).into()), rest),
            ["harness", id, rest @ ..] if is_valid_instance_id(id) => (DefinitionScope::Harness((*id).into()), rest),
            ["project", id, rest @ ..] if is_valid_instance_id(id) => (DefinitionScope::Project((*id).into()), rest),
            _ => return Err("Use global, machine/ID, harness/ID or project/ID as the scope."),
        };
        let (kind, name) = match rest {
            ["project.json"] if matches!(scope, DefinitionScope::Project(_)) => (DefinitionKind::Project, "project"),
            ["instructions", file] => (DefinitionKind::Instruction, file.strip_suffix(".md").ok_or(invalid)?),
            ["roles", file] => (DefinitionKind::Role, file.strip_suffix(".md").ok_or(invalid)?),
            ["teams", file] => (DefinitionKind::Team, file.strip_suffix(".json").ok_or(invalid)?),
            ["skills", name, "SKILL.md"] => (DefinitionKind::Skill, *name),
            _ => return Err(invalid),
        };
        if name.len() > 64
            || name.split('-').any(|word| {
                word.is_empty()
                    || !word
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            })
        {
            return Err("Use up to 64 lowercase letters and digits, with single hyphens between words.");
        }
        Ok(Self {
            kind,
            name: name.to_owned(),
            scope,
        })
    }
}

impl fmt::Display for DefinitionPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.scope {
            DefinitionScope::Global => f.write_str("global")?,
            DefinitionScope::Machine(id) => write!(f, "machine/{id}")?,
            DefinitionScope::Harness(id) => write!(f, "harness/{id}")?,
            DefinitionScope::Project(id) => write!(f, "project/{id}")?,
        }
        match self.kind {
            DefinitionKind::Project => f.write_str("/project.json"),
            DefinitionKind::Instruction => write!(f, "/instructions/{}.md", self.name),
            DefinitionKind::Role => write!(f, "/roles/{}.md", self.name),
            DefinitionKind::Team => write!(f, "/teams/{}.json", self.name),
            DefinitionKind::Skill => write!(f, "/skills/{}/SKILL.md", self.name),
        }
    }
}

impl From<DefinitionPath> for String {
    fn from(path: DefinitionPath) -> Self {
        path.to_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefinitionContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedDefinition {
    pub selected: DefinitionPath,
    pub shadowed: Vec<ShadowedDefinition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowedDefinition {
    pub path: DefinitionPath,
    pub conflict: bool,
}

impl DefinitionContext {
    fn matches(&self, scope: &DefinitionScope) -> bool {
        match scope {
            DefinitionScope::Global => true,
            DefinitionScope::Machine(id) => self.machine.as_ref() == Some(id),
            DefinitionScope::Harness(id) => self.harness.as_ref() == Some(id),
            DefinitionScope::Project(id) => self.project.as_ref() == Some(id),
        }
    }

    /// For each kind and name, prefer project, harness, machine, then global.
    /// Equal contents are duplicates. A different lower-priority source is a conflict.
    pub fn resolve<T: Eq>(
        &self,
        sources: &BTreeMap<DefinitionPath, T>,
    ) -> Result<Vec<ResolvedDefinition>, &'static str> {
        if [&self.machine, &self.harness, &self.project]
            .into_iter()
            .flatten()
            .any(|id| !is_valid_instance_id(id))
        {
            return Err("Use a machine, harness or project ID of up to 64 letters, digits, hyphens or underscores.");
        }
        let mut groups = BTreeMap::<_, (ResolvedDefinition, &T)>::new();
        for (path, text) in sources.iter().rev().filter(|(path, _)| self.matches(path.scope())) {
            match groups.entry((path.kind, &path.name)) {
                Entry::Vacant(entry) => {
                    entry.insert((
                        ResolvedDefinition {
                            selected: path.clone(),
                            shadowed: Vec::new(),
                        },
                        text,
                    ));
                }
                Entry::Occupied(mut entry) => {
                    let (winner, first) = entry.get_mut();
                    winner.shadowed.push(ShadowedDefinition {
                        path: path.clone(),
                        conflict: *first != text,
                    });
                }
            }
        }
        Ok(groups.into_values().map(|(definition, _)| definition).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AgentHomeRequest {
    List {},
    Resolve {
        context: DefinitionContext,
    },
    Read {
        path: DefinitionPath,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<String>,
    },
    Edit {
        path: DefinitionPath,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<String>,
        text: String,
    },
    Remove {
        path: DefinitionPath,
        expected: String,
    },
    History {
        path: DefinitionPath,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
    Recover {
        path: DefinitionPath,
        revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DefinitionChange {
    Created,
    Edited,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefinitionVersion {
    pub revision: String,
    pub time: i64,
    pub change: DefinitionChange,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "kebab-case")]
pub enum AgentHomeReply {
    List {
        revision: Option<String>,
        paths: Vec<DefinitionPath>,
    },
    Resolved {
        revision: Option<String>,
        definitions: Vec<ResolvedDefinition>,
    },
    Read {
        path: DefinitionPath,
        revision: String,
        text: String,
    },
    Saved {
        path: DefinitionPath,
        revision: String,
    },
    History {
        versions: Vec<DefinitionVersion>,
        before: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lever::ClientRequest;
    use proptest::prelude::*;
    use serde_json::json;

    fn path(value: &str) -> DefinitionPath {
        DefinitionPath::try_from(value.to_owned()).unwrap()
    }

    #[test]
    fn every_subset_selects_the_most_specific_source_and_reports_the_others_in_order() {
        let context = DefinitionContext {
            machine: Some("desk".into()),
            harness: Some("one".into()),
            project: Some("p-a".into()),
        };
        let order = ["project/p-a", "harness/one", "machine/desk", "global"];
        for present in 0_u8..16 {
            for different in 0_u8..16 {
                let mut sources = BTreeMap::new();
                let mut expected = Vec::new();
                for (n, scope) in order.iter().enumerate() {
                    if present & (1 << n) != 0 {
                        let source = path(&format!("{scope}/instructions/style.md"));
                        let value = different & (1 << n) != 0;
                        sources.insert(source.clone(), value);
                        expected.push((source, value));
                    }
                }
                for other in ["project/p-b", "machine/other", "harness/two"] {
                    sources.insert(path(&format!("{other}/instructions/style.md")), true);
                }
                let resolved = context.resolve(&sources).unwrap();
                if let Some(((winner, value), rest)) = expected.split_first() {
                    assert_eq!(resolved.len(), 1);
                    assert_eq!(resolved[0].selected, *winner);
                    assert_eq!(
                        resolved[0].shadowed,
                        rest.iter()
                            .map(|(path, text)| ShadowedDefinition {
                                path: path.clone(),
                                conflict: value != text,
                            })
                            .collect::<Vec<_>>()
                    );
                } else {
                    assert!(resolved.is_empty());
                }
            }
        }
    }

    proptest! {
        #[test]
        fn every_accepted_component_round_trips_without_path_aliases(
            id in "[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}",
            name in "[a-z0-9]{1,64}",
            scope in prop::sample::select(vec!["machine", "harness", "project"]),
            kind in prop::sample::select(vec!["skills", "instructions", "roles", "teams"]),
        ) {
            let suffix = match kind {
                "skills" => format!("skills/{name}/SKILL.md"),
                "teams" => format!("teams/{name}.json"),
                _ => format!("{kind}/{name}.md"),
            };
            let raw = format!("{scope}/{id}/{suffix}");
            let parsed = path(&raw);
            prop_assert_eq!(parsed.to_string(), raw.clone());
            prop_assert_eq!(serde_json::to_value(parsed.clone()).unwrap(), json!(raw));
            prop_assert_eq!(parsed.name(), name);
            for bad in [".", "..", "/path", "a/b", "", "a\\b", "\0", ".git", "other:ID"] {
                let bad_scope = format!("{scope}/{bad}/{suffix}");
                let bad_name = format!("global/instructions/{bad}.md");
                prop_assert!(DefinitionPath::try_from(bad_scope).is_err());
                prop_assert!(DefinitionPath::try_from(bad_name).is_err());
            }
        }
    }

    #[test]
    fn a_request_accepts_only_definition_fields_and_portable_paths() {
        let edit = json!({"op":"agent-home","action":"edit","path":"global/skills/check/SKILL.md","text":"body"});
        let request: ClientRequest = serde_json::from_value(edit.clone()).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), edit);
        for original in [
            edit,
            json!({"op":"agent-home","action":"list"}),
            json!({"op":"agent-home","action":"resolve","context":{}}),
        ] {
            for field in ["token", "folder", "permissions", "trust", "thread", "unknown"] {
                let mut invalid = original.clone();
                invalid[field] = json!("private");
                assert!(serde_json::from_value::<ClientRequest>(invalid).is_err(), "{original}");
            }
        }
        let local = json!({"op":"agent-home","action":"resolve","context":{"folder":"/work"}});
        assert!(serde_json::from_value::<ClientRequest>(local).is_err());
        let invalid_context = DefinitionContext {
            project: Some("/work".into()),
            ..Default::default()
        };
        assert!(invalid_context.resolve::<()>(&BTreeMap::new()).is_err());
        for invalid in [
            "global/instructions/../file.md",
            "machine//instructions/style.md",
            "global/skills/test/notes.md",
            "global/instructions/A.md",
            "global/.env",
            "/global/instructions/style.md",
            "global/instructions/test--name.md",
            "global/instructions/.git.md",
            "harness/a/../../file",
            "project/p-a/AGENTS.md",
        ] {
            assert!(DefinitionPath::try_from(invalid.to_owned()).is_err());
        }
    }
}
