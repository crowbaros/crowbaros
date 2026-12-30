use super::{FleetDestination, FleetPair, MachineId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectPlace {
    pub owner: MachineId,
    pub project: String,
    pub folder: String,
    pub identity: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedProject {
    pub local: String,
    pub destination: FleetDestination,
    pub place: ProjectPlace,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetCopy {
    pub id: String,
    pub folder: String,
    pub identity: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkedTarget {
    pub id: String,
    pub place: ProjectPlace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<FleetCopy>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetGoal {
    pub project: String,
    pub goal: String,
    pub revision: u64,
    pub place: ProjectPlace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<FleetCopy>,
}

fn identifier(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn folder(path: &str, identity: &str) -> bool {
    path.starts_with('/')
        && !path.contains(char::is_control)
        && !identity.is_empty()
        && !identity.contains(char::is_control)
}

impl FleetCopy {
    pub(super) fn valid(&self) -> bool {
        identifier(&self.id) && folder(&self.folder, &self.identity)
    }
}

impl FleetGoal {
    pub fn matches(&self, pair: &FleetPair, link: &LinkedProject) -> bool {
        self.valid_for(pair) && self.project == link.local && pair == &link.destination.pair && self.place == link.place
    }

    pub(super) fn valid_for(&self, pair: &FleetPair) -> bool {
        self.place.owner == pair.peer.id
            && identifier(&self.project)
            && identifier(&self.goal)
            && (1..=i64::MAX as u64).contains(&self.revision)
            && identifier(&self.place.project)
            && folder(&self.place.folder, &self.place.identity)
            && self.copy.as_ref().is_none_or(FleetCopy::valid)
    }

    pub fn location(&self) -> String {
        self.place.location(self.copy.as_ref())
    }
}

impl ProjectPlace {
    pub fn location(&self, copy: Option<&FleetCopy>) -> String {
        match copy {
            Some(copy) => format!("Copy {} · {} · from {}", copy.id, copy.folder, self.folder),
            None => format!("Project folder · {} · No copy", self.folder),
        }
    }
}
