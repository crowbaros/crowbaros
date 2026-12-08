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
