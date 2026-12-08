//! The Agent's workspaces: where the windows a thread opens live (ADR 0046,
//! ADR 0053).
//!
//! A window that a client of a thread's Wayland socket maps is that thread's.
//! It opens in the thread's Agent's workspace, not on the person's, and never
//! takes the person's keyboard. The thread sees and uses it with no share,
//! wherever it sits, and goes on doing so while the desktop is locked.
//!
//! An Agent's workspace is not one of the nine. It has a size of its own,
//! [`AGENT_WORKSPACE_SIZE`], and needs no display: while nobody looks at it,
//! Fulcrum progresses its windows off screen. The person can go there: it
//! then shows on the display the pointer is on, in place of the person's
//! workspace there, at its own size, centred in the room the shell's layers
//! leave. Any display it does not show on keeps the person's workspace.
//! Showing one of the nine ends the visit.
//!
//! The person can move a thread's window to one of their own workspaces, and
//! send it back. It stays the thread's. An Agent's workspace lasts while its
//! thread has a window anywhere, or while the person is there.
//!
//! Inside Fulcrum, an Agent's workspace is a workspace number above
//! [`WORKSPACES`], so the machinery of hidden workspaces serves it too.
//! Outside, a window in one is on workspace 0, with its thread named.

pub(crate) use crate::model::agent_workspaces::{AGENT_WORKSPACE_SIZE, is_agent_workspace};
use crate::{
    State,
    geometry::Rect,
    log,
    model::{agent_workspaces::AgentWorkspace, ids::SurfaceId},
};

/// The number a window in an Agent's workspace is said to be on, outside
/// Fulcrum.
pub(crate) const AGENT_WORKSPACE_WIRE: u32 = 0;

/// The workspace number a window is said to be on outside Fulcrum.
pub(crate) fn wire_workspace(workspace: u32) -> u32 {
    if is_agent_workspace(workspace) {
        AGENT_WORKSPACE_WIRE
    } else {
        workspace
    }
}

impl State {
    /// The thread whose Agent's workspace the person is looking at.
    pub(crate) fn visiting_thread(&self) -> Option<&str> {
        let visit = self.agent_workspaces.visit?;
        self.agent_workspace(visit.workspace)
            .map(|workspace| workspace.thread.as_str())
    }

    /// The Agent's workspace of `thread`, made if it has none.
    pub(crate) fn ensure_agent_workspace(&mut self, thread: &str) -> u32 {
        if let Some(id) = self.agent_workspace_of(thread) {
            return id;
        }
        let id = self.agent_workspaces.next;
        self.agent_workspaces.next = self.agent_workspaces.next.saturating_add(1);
        let size = AGENT_WORKSPACE_SIZE;
        let origin = self.agent_workspace_anchor(None, size);
        self.agent_workspaces.list.push(AgentWorkspace {
            id,
            thread: thread.to_string(),
            size,
            origin,
        });
        log::debug!("agent workspace made thread={thread} workspace={id}");
        id
    }

    /// Moves an Agent's workspace, and its windows with it, to where it
    /// belongs now.
    pub(crate) fn reanchor_agent_workspace(&mut self, id: u32) {
        let Some(workspace) = self.agent_workspace(id) else {
            return;
        };
        let output = self
            .agent_workspaces
            .visit
            .filter(|visit| visit.workspace == id)
            .map(|visit| visit.output);
        let to = self.agent_workspace_anchor(output, workspace.size);
        let from = workspace.origin;
        if to == from {
            return;
        }
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        if let Some(workspace) = self.agent_workspaces.list.iter_mut().find(|w| w.id == id) {
            workspace.origin = to;
        }
        let shift = |rect: Rect| Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
        for window in self.windows.iter_mut().filter(|window| window.workspace == id) {
            window.location = (window.location.0 + dx, window.location.1 + dy);
            window.floating = window.floating.map(shift);
            window.fitted = window.fitted.map(shift);
        }
    }

    /// Lets an Agent's workspace go once its thread has no window anywhere
    /// and the person is not there.
    pub(crate) fn forget_agent_workspace_if_empty(&mut self, id: u32) {
        let Some(thread) = self.agent_workspace(id).map(|workspace| workspace.thread.clone()) else {
            return;
        };
        let visited = self.agent_workspaces.visit.is_some_and(|visit| visit.workspace == id);
        let threads_windows = self
            .window_stack()
            .iter()
            .any(|window| window.thread.as_deref() == Some(thread.as_str()));
        if visited || threads_windows {
            return;
        }
        // Move non-thread leftovers (e.g. a dialog over a closed thread window) to the person's workspace so they stay reachable.
        let leftovers: Vec<SurfaceId> = self
            .window_stack()
            .iter()
            .filter(|window| window.workspace == id)
            .map(|window| window.surface)
            .collect();
        let to = self.workspace();
        for surface in leftovers {
            if let Some(window) = self.window_mut(surface) {
                window.workspace = to;
            }
            self.fit_moved_window(surface);
            self.update_outputs_of_window_tree(surface);
            self.queue_redraw_for(surface);
        }
        self.agent_workspaces.list.retain(|workspace| workspace.id != id);
        self.clear_offscreen_workspace(id);
        log::debug!("agent workspace gone thread={thread} workspace={id}");
    }

    /// After a window closed: its thread's Agent's workspace, and the one it
    /// was in, go if that was the thread's last window.
    pub(crate) fn agent_window_closed(&mut self, thread: Option<&str>, workspace: Option<u32>) {
        if let Some(id) = thread.and_then(|thread| self.agent_workspace_of(thread)) {
            self.forget_agent_workspace_if_empty(id);
        }
        if let Some(id) = workspace.filter(|workspace| is_agent_workspace(*workspace)) {
            self.forget_agent_workspace_if_empty(id);
        }
    }

    /// The thread whose Agent's workspace this is.
    pub(crate) fn agent_workspace_thread(&self, id: u32) -> Option<&str> {
        self.agent_workspace(id).map(|workspace| workspace.thread.as_str())
    }
}
