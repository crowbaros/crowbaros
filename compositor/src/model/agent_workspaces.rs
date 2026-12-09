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
    list: Vec<AgentWorkspace>,
    visit: Option<Visit>,
    next: u32,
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

impl AgentWorkspaces {
    /// Looks up an Agent's workspace by its internal number.
    pub(crate) fn get(&self, id: u32) -> Option<&AgentWorkspace> {
        self.list.iter().find(|workspace| workspace.id == id)
    }

    /// The Agent's workspace number of `thread`, if it has one.
    pub(crate) fn id_of_thread(&self, thread: &str) -> Option<u32> {
        self.list
            .iter()
            .find(|workspace| workspace.thread == thread)
            .map(|workspace| workspace.id)
    }

    /// Every existing Agent's workspace number.
    pub(crate) fn ids(&self) -> Vec<u32> {
        self.list.iter().map(|workspace| workspace.id).collect()
    }

    /// Allocates and records a new Agent's workspace for `thread`.
    pub(crate) fn create(&mut self, thread: &str, size: (i32, i32), origin: (i32, i32)) -> u32 {
        let id = self.next;
        self.next = self.next.saturating_add(1);
        self.list.push(AgentWorkspace {
            id,
            thread: thread.to_string(),
            size,
            origin,
        });
        id
    }

    /// Moves an Agent's workspace's top-left corner to `origin`.
    pub(crate) fn set_origin(&mut self, id: u32, origin: (i32, i32)) {
        if let Some(workspace) = self.list.iter_mut().find(|workspace| workspace.id == id) {
            workspace.origin = origin;
        }
    }

    /// Removes the Agent's workspace numbered `id`.
    pub(crate) fn remove(&mut self, id: u32) {
        self.list.retain(|workspace| workspace.id != id);
    }

    /// The person's active visit to an Agent's workspace, if any.
    pub(crate) fn visit(&self) -> Option<Visit> {
        self.visit
    }

    /// The Agent's workspace the person is currently visiting, if any.
    pub(crate) fn visited_workspace(&self) -> Option<u32> {
        self.visit.map(|visit| visit.workspace)
    }

    /// The thread whose Agent's workspace the person is currently visiting.
    pub(crate) fn visiting_thread(&self) -> Option<&str> {
        let visit = self.visit?;
        self.get(visit.workspace).map(|workspace| workspace.thread.as_str())
    }

    /// The output `workspace` is being visited on, if the person is visiting it.
    pub(crate) fn visited_output_of(&self, workspace: u32) -> Option<u64> {
        self.visit
            .filter(|visit| visit.workspace == workspace)
            .map(|visit| visit.output)
    }

    /// The Agent's workspace showing on `output`, if the person is visiting one there.
    pub(crate) fn visited_on_output(&self, output: u64) -> Option<u32> {
        self.visit
            .filter(|visit| visit.output == output)
            .map(|visit| visit.workspace)
    }

    /// Whether the person is currently visiting Agent's workspace `id`.
    pub(crate) fn is_visited(&self, id: u32) -> bool {
        self.visit.is_some_and(|visit| visit.workspace == id)
    }

    /// Begins visiting an Agent's workspace on a display.
    pub(crate) fn start_visit(&mut self, visit: Visit) {
        self.visit = Some(visit);
    }

    /// Ends any active visit and returns what was being visited.
    pub(crate) fn end_visit(&mut self) -> Option<Visit> {
        self.visit.take()
    }
}

/// The size of an Agent's workspace, in logical units. It is its own and not
/// a display's (ADR 0053).
pub(crate) const AGENT_WORKSPACE_SIZE: (i32, i32) = (1280, 800);

/// Whether a workspace number inside Fulcrum is an Agent's workspace.
pub(crate) fn is_agent_workspace(workspace: u32) -> bool {
    workspace > WORKSPACES
}
