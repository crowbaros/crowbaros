use crate::model::workspaces::WORKSPACES;

pub(crate) struct AgentWorkspace {
    /// Its number inside Fulcrum, above [`WORKSPACES`].
    pub id: u32,
    /// The thread whose workspace it is.
    pub thread: String,
    /// Its size, in logical units.
    pub size: (i32, i32),
    /// Where its top-left corner is on the desktop. While the person is
    /// there, that is on the display it shows on. Otherwise it sits where it
    /// would show on the first display, so its windows keep that display's
    /// scale, or at the origin with no display.
    pub origin: (i32, i32),
}

/// The person is looking at an Agent's workspace, on one display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Visit {
    pub workspace: u32,
    pub output: u64,
}

pub(crate) struct AgentWorkspaces {
    pub list: Vec<AgentWorkspace>,
    pub visit: Option<Visit>,
    pub(crate) next: u32,
}

impl Default for AgentWorkspaces {
    fn default() -> Self {
        Self {
            list: Vec::new(),
            visit: None,
            next: WORKSPACES + 1,
        }
    }
}

/// The size of an Agent's workspace, in logical units. It is its own and not
/// a display's (ADR 0053).
pub(crate) const AGENT_WORKSPACE_SIZE: (i32, i32) = (1280, 800);

/// Whether a workspace number inside Fulcrum is an Agent's workspace.
pub(crate) fn is_agent_workspace(workspace: u32) -> bool {
    workspace > WORKSPACES
}
