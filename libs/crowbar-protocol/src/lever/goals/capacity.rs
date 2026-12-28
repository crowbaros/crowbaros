use super::super::words::ProjectLimitSource;
use serde::{Deserialize, Serialize};

/// Running and waiting assignments across all parents in a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectQueue {
    pub running: usize,
    pub waiting: usize,
    /// Waiting assignments that still occupy project places.
    #[serde(default)]
    pub waiting_with_place: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u8>,
    pub source: ProjectLimitSource,
    /// A bounded list in group and member order. Counts cover the whole project.
    pub tasks: Vec<ProjectAssignment>,
}

/// A task that still uses or awaits a project place. Never includes its brief.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectAssignment {
    pub task: String,
    pub parent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    /// One-based order among ready starts, excluding held work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
}

impl ProjectQueue {
    pub fn summary(&self) -> String {
        let limit = match (self.limit, &self.source) {
            (Some(n), ProjectLimitSource::Project) => format!("Limit {n} · Project setting"),
            (Some(n), ProjectLimitSource::Default) => format!("Limit {n} · Default in Lever Settings"),
            _ => "Limit unavailable · Check Lever Settings".into(),
        };
        let held = match self.waiting_with_place {
            0 => String::new(),
            1 => "\n1 waiting task holds a place.".into(),
            n => format!("\n{n} waiting tasks hold places."),
        };
        format!(
            "Project delegates · {} running · {} waiting{held}\n{limit} · Estimated cost unknown",
            self.running, self.waiting
        )
    }

    pub fn omitted(&self) -> usize {
        self.running
            .saturating_add(self.waiting)
            .saturating_sub(self.tasks.len())
    }

    pub fn for_goal<'a>(&'a self, goal: Option<&'a str>) -> impl Iterator<Item = &'a ProjectAssignment> {
        self.tasks.iter().filter(move |task| task.goal.as_deref() == goal)
    }
}

impl ProjectAssignment {
    pub fn label(&self) -> String {
        let name = self.purpose.as_ref().unwrap_or(&self.task);
        format!("{name} · {}", self.detail())
    }

    pub fn detail(&self) -> String {
        let owner = self.revision.map_or_else(
            || format!("Parent {}", self.parent),
            |revision| format!("Revision {revision}"),
        );
        let status = self.waiting_for.as_deref().unwrap_or("Running");
        let order = self
            .position
            .map_or_default(|position| format!(" · Queue position {position}"));
        format!("{owner} · {status}{order}")
    }
}
