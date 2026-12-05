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

use crate::{State, geometry::Rect, identity::Identity, log, surface::SurfaceId, workspaces::WORKSPACES};

/// The size of an Agent's workspace, in logical units. It is its own and not
/// a display's (ADR 0053).
pub const AGENT_WORKSPACE_SIZE: (i32, i32) = (1280, 800);

/// The number a window in an Agent's workspace is said to be on, outside
/// Fulcrum.
pub const AGENT_WORKSPACE_WIRE: u32 = 0;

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

/// Whether a workspace number inside Fulcrum is an Agent's workspace.
pub(crate) fn is_agent_workspace(workspace: u32) -> bool {
    workspace > WORKSPACES
}

/// The workspace number a window is said to be on outside Fulcrum.
pub(crate) fn wire_workspace(workspace: u32) -> u32 {
    if is_agent_workspace(workspace) {
        AGENT_WORKSPACE_WIRE
    } else {
        workspace
    }
}

impl State {
    /// The thread whose program opened a window, if a thread's did.
    pub(crate) fn window_thread(&self, surface: SurfaceId) -> Option<&str> {
        self.windows
            .iter()
            .find(|window| window.surface == surface)
            .and_then(|window| window.thread.as_deref())
    }

    /// Whether `thread` opened the window `surface`, which it then sees and
    /// uses with no share.
    pub(crate) fn thread_owns_window(&self, thread: &str, surface: SurfaceId) -> bool {
        self.window_thread(surface) == Some(thread)
    }

    /// The thread a surface's client belongs to, if it connected on a
    /// thread's Wayland socket.
    pub(crate) fn thread_of_surface_client(&self, surface: SurfaceId) -> Option<String> {
        let client = self.surfaces.get(&surface)?.client;
        let Identity::Thread(socket) = self.clients.get(&client)?.identity else {
            return None;
        };
        self.thread_id_for_socket(socket).map(str::to_string)
    }

    /// The display a window is said to be on: its output, or for a window
    /// in an Agent's workspace, the display the person looks at it on, and
    /// none while nobody does.
    pub(crate) fn display_of_window(&self, surface: SurfaceId) -> Option<u64> {
        let workspace = self.workspace_of(surface)?;
        if is_agent_workspace(workspace) {
            return self
                .agent_workspaces
                .visit
                .filter(|visit| visit.workspace == workspace)
                .map(|visit| visit.output);
        }
        self.output_of_window(surface)
    }

    /// The Agent's workspace of a thread, if it has one.
    pub(crate) fn agent_workspace_of(&self, thread: &str) -> Option<u32> {
        self.agent_workspaces
            .list
            .iter()
            .find(|workspace| workspace.thread == thread)
            .map(|workspace| workspace.id)
    }

    fn agent_workspace(&self, id: u32) -> Option<&AgentWorkspace> {
        self.agent_workspaces.list.iter().find(|workspace| workspace.id == id)
    }

    /// The thread whose Agent's workspace the person is looking at.
    pub(crate) fn visiting_thread(&self) -> Option<&str> {
        let visit = self.agent_workspaces.visit?;
        self.agent_workspace(visit.workspace)
            .map(|workspace| workspace.thread.as_str())
    }

    /// The rectangle an Agent's workspace covers on the desktop.
    pub(crate) fn agent_workspace_rect(&self, id: u32) -> Option<Rect> {
        self.agent_workspace(id).map(|workspace| {
            Rect::new(
                workspace.origin.0,
                workspace.origin.1,
                workspace.size.0,
                workspace.size.1,
            )
        })
    }

    /// The workspace an output shows: the Agent's workspace the person is
    /// looking at there, or else the person's.
    pub(crate) fn workspace_on_output(&self, output: u64) -> u32 {
        match self.agent_workspaces.visit {
            Some(visit) if visit.output == output => visit.workspace,
            _ => self.workspace,
        }
    }

    /// Whether a workspace shows on some display: the Agent's workspace the
    /// person is looking at, or the person's where a display still shows it.
    /// With no display, the person's workspace counts as showing, as before
    /// there were Agent's workspaces.
    pub(crate) fn workspace_is_showing(&self, workspace: u32) -> bool {
        match self.agent_workspaces.visit {
            Some(visit) if visit.workspace == workspace => true,
            Some(visit) if workspace == self.workspace => {
                self.outputs.is_empty() || self.outputs.iter().any(|output| output.number != visit.output)
            }
            _ => workspace == self.workspace,
        }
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

    /// Where an Agent's workspace's corner goes: centred in the usable area
    /// of the display it shows on, or, unseen, where it would show on the
    /// first display, or the origin with none. One larger than the room keeps
    /// its top-left corner in view.
    fn agent_workspace_anchor(&self, output: Option<u64>, size: (i32, i32)) -> (i32, i32) {
        let Some(output) = output.or_else(|| self.outputs.first().map(|output| output.number)) else {
            return (0, 0);
        };
        let area = self.usable_area(output);
        (
            area.x + ((area.width - size.0) / 2).max(0),
            area.y + ((area.height - size.1) / 2).max(0),
        )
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

    /// After displays or the room they leave changed: every Agent's
    /// workspace goes where it belongs, and a visit to a display that went
    /// ends.
    pub(crate) fn agent_workspaces_outputs_changed(&mut self) {
        if let Some(visit) = self.agent_workspaces.visit
            && !self.outputs.iter().any(|output| output.number == visit.output)
        {
            self.end_agent_workspace_visit();
        }
        let ids: Vec<u32> = self
            .agent_workspaces
            .list
            .iter()
            .map(|workspace| workspace.id)
            .collect();
        for id in ids {
            self.reanchor_agent_workspace(id);
        }
    }

    /// The person goes to `thread`'s Agent's workspace, on the display the
    /// pointer is on. Refused while the desktop is locked, with no display,
    /// or for a thread with no Agent's workspace.
    pub(crate) fn show_agent_workspace(&mut self, thread: &str) -> Result<(), &'static str> {
        if self.locked() {
            return Err("the desktop is locked");
        }
        let Some(id) = self.agent_workspace_of(thread) else {
            return Err("that thread has no Agent's workspace");
        };
        let Some(output) = self.output_for_new_window() else {
            return Err("no display to show it on");
        };
        let visit = Visit { workspace: id, output };
        if self.agent_workspaces.visit == Some(visit) {
            return Ok(());
        }
        let left = self.agent_workspaces.visit.take();
        if let Some(left) = left {
            self.reanchor_agent_workspace(left.workspace);
        }
        self.agent_workspaces.visit = Some(visit);
        self.reanchor_agent_workspace(id);
        if let Some(left) = left {
            self.forget_agent_workspace_if_empty(left.workspace);
        }
        log::debug!("agent workspace shown thread={thread} workspace={id} output={output}");
        self.workspace_changed();
        self.shares_agent_surface_check();
        Ok(())
    }

    /// The person leaves the Agent's workspace they were looking at, if any.
    /// Returns whether they were looking at one.
    pub(crate) fn end_agent_workspace_visit(&mut self) -> bool {
        let Some(visit) = self.agent_workspaces.visit.take() else {
            return false;
        };
        self.reanchor_agent_workspace(visit.workspace);
        self.forget_agent_workspace_if_empty(visit.workspace);
        log::debug!("agent workspace left workspace={}", visit.workspace);
        self.workspace_changed();
        self.shares_agent_surface_check();
        true
    }

    /// Lets an Agent's workspace go once its thread has no window anywhere
    /// and the person is not there.
    pub(crate) fn forget_agent_workspace_if_empty(&mut self, id: u32) {
        let Some(thread) = self.agent_workspace(id).map(|workspace| workspace.thread.clone()) else {
            return;
        };
        let visited = self.agent_workspaces.visit.is_some_and(|visit| visit.workspace == id);
        let threads_windows = self
            .windows
            .iter()
            .any(|window| window.thread.as_deref() == Some(thread.as_str()));
        if visited || threads_windows {
            return;
        }
        // Another client's window left there, as a dialog over one of the
        // thread's that has closed, goes to the person's workspace rather
        // than stay where nobody can reach it.
        let leftovers: Vec<SurfaceId> = self
            .windows
            .iter()
            .filter(|window| window.workspace == id)
            .map(|window| window.surface)
            .collect();
        let to = self.workspace;
        for surface in leftovers {
            if let Some(window) = self.windows.iter_mut().find(|window| window.surface == surface) {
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

    /// Sends a thread's window back to its thread's Agent's workspace, kept
    /// inside it. Refused for a window no thread opened.
    pub(crate) fn return_window(&mut self, surface: SurfaceId) -> Result<(), &'static str> {
        let Some(thread) = self.window_thread(surface).map(str::to_string) else {
            return Err("no thread opened that window");
        };
        let id = self.ensure_agent_workspace(&thread);
        self.move_to_workspace(surface, id);
        Ok(())
    }

    /// The Agent's workspace a toplevel is in, or will open in: a thread's
    /// window with no parent opens in its thread's.
    pub(crate) fn agent_workspace_of_toplevel(&self, surface: SurfaceId) -> Option<u32> {
        if let Some(window) = self.windows.iter().find(|window| window.surface == surface) {
            return is_agent_workspace(window.workspace).then_some(window.workspace);
        }
        if self.xdg.get(&surface)?.toplevel.parent.is_some() {
            return None;
        }
        let thread = self.thread_of_surface_client(surface)?;
        self.agent_workspace_of(&thread)
    }

    /// The rectangle a toplevel's Agent's workspace covers, for a thread's
    /// window that is there or will open there.
    pub(crate) fn agent_area_of_toplevel(&self, surface: SurfaceId) -> Option<Rect> {
        if let Some(id) = self.agent_workspace_of_toplevel(surface) {
            return self.agent_workspace_rect(id);
        }
        let unplaced = !self.windows.iter().any(|window| window.surface == surface)
            && self.xdg.get(&surface)?.toplevel.parent.is_none()
            && self.thread_of_surface_client(surface).is_some();
        unplaced.then(|| {
            let size = AGENT_WORKSPACE_SIZE;
            let origin = self.agent_workspace_anchor(None, size);
            Rect::new(origin.0, origin.1, size.0, size.1)
        })
    }

    /// The room an Agent's workspace leaves a floating window's frame.
    pub(crate) fn agent_placement_bounds(&self, id: u32) -> Option<Rect> {
        let area = self.agent_workspace_rect(id)?;
        let frame = crate::scene::FRAME_WIDTH;
        Some(Rect::new(
            area.x + frame,
            area.y + frame,
            (area.width - 2 * frame).max(1),
            (area.height - 2 * frame).max(1),
        ))
    }
}
