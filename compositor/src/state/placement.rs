//! Where a window may go: the output it belongs on, the area a mode gives
//! it there, and the room an Agent's workspace has. Questions only, which
//! call nothing above this module.

use crate::{
    State,
    geometry::Rect,
    identity::Identity,
    model::{
        agent_workspaces::{AGENT_WORKSPACE_SIZE, AgentWorkspace, is_agent_workspace},
        ids::SurfaceId,
        modes::{Mode, mode_rect_in},
    },
};

impl State {
    /// Where a mode puts a window's geometry on an output, or `None` for
    /// floating.
    pub(crate) fn mode_rect(&self, output: u64, mode: Mode) -> Option<Rect> {
        let full = self.outputs.iter().find(|o| o.number == output)?.rect();
        mode_rect_in(self.usable_area(output), full, mode)
    }

    /// The room a toplevel's mode fills, and the rectangle fullscreen
    /// covers: its Agent's workspace for a thread's window there, or will
    /// be, and otherwise its output's.
    pub(crate) fn toplevel_area(&self, surface: SurfaceId) -> Option<(Rect, Rect)> {
        if let Some(rect) = self.agent_area_of_toplevel(surface) {
            return Some((rect, rect));
        }
        let output = self.output_for_toplevel(surface)?;
        let full = self.outputs.iter().find(|o| o.number == output)?.rect();
        Some((self.usable_area(output), full))
    }

    /// Where a mode puts a toplevel's geometry, or `None` for floating.
    pub(crate) fn toplevel_mode_rect(&self, surface: SurfaceId, mode: Mode) -> Option<Rect> {
        let (usable, full) = self.toplevel_area(surface)?;
        mode_rect_in(usable, full, mode)
    }

    /// The output a new window opens on: the one the pointer is on, or the
    /// first.
    pub(crate) fn output_for_new_window(&self) -> Option<u64> {
        let (x, y) = (self.pointer.0 as i32, self.pointer.1 as i32);
        self.outputs
            .iter()
            .find(|output| output.rect().contains(x, y))
            .or_else(|| self.outputs.first())
            .map(|output| output.number)
    }

    /// The output a toplevel is on, or will open on: its current output if
    /// mapped, else its mapped parent's output, else the output the pointer is
    /// on.
    pub(crate) fn output_for_toplevel(&self, surface: SurfaceId) -> Option<u64> {
        if self.windows.iter().any(|window| window.surface == surface) {
            return self.output_of_window(surface);
        }
        self.parent_output(surface).or_else(|| self.output_for_new_window())
    }

    /// The output a dialog's mapped parent is centred on, or `None` if it has
    /// no mapped parent.
    pub(crate) fn parent_output(&self, surface: SurfaceId) -> Option<u64> {
        let parent = self.xdg.get(&surface)?.toplevel.parent?;
        let parent = self.windows.iter().find(|window| window.surface == parent)?;
        let over = self.window_rect(parent);
        let (center_x, center_y) = (over.x + over.width / 2, over.y + over.height / 2);
        self.outputs
            .iter()
            .find(|output| output.rect().contains(center_x, center_y))
            .or_else(|| self.outputs.first())
            .map(|output| output.number)
    }

    pub(crate) fn agent_workspace(&self, id: u32) -> Option<&AgentWorkspace> {
        self.agent_workspaces.list.iter().find(|workspace| workspace.id == id)
    }

    /// The Agent's workspace of a thread, if it has one.
    pub(crate) fn agent_workspace_of(&self, thread: &str) -> Option<u32> {
        self.agent_workspaces
            .list
            .iter()
            .find(|workspace| workspace.thread == thread)
            .map(|workspace| workspace.id)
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

    /// Where an Agent's workspace's corner goes: centred in the usable area
    /// of the display it shows on, or, unseen, where it would show on the
    /// first display, or the origin with none. One larger than the room keeps
    /// its top-left corner in view.
    pub(crate) fn agent_workspace_anchor(&self, output: Option<u64>, size: (i32, i32)) -> (i32, i32) {
        let Some(output) = output.or_else(|| self.outputs.first().map(|output| output.number)) else {
            return (0, 0);
        };
        let area = self.usable_area(output);
        (
            area.x + ((area.width - size.0) / 2).max(0),
            area.y + ((area.height - size.1) / 2).max(0),
        )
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
}
