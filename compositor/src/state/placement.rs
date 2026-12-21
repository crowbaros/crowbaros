//! Where a window may go: the output it belongs on, the area a mode gives
//! it there, and the room an Agent's workspace has. Questions only, which
//! call nothing above this module.

use crate::{
    State,
    geometry::{Rect, intersects},
    identity::Identity,
    model::{
        agent_workspaces::{AGENT_WORKSPACE_SIZE, AgentWorkspace, is_agent_workspace},
        capture::WindowVisMeta,
        ids::SurfaceId,
        modes::{Mode, mode_rect_in},
    },
};

impl State {
    pub(crate) fn bar_height(&self, surface: SurfaceId) -> i32 {
        let xdg = self.xdg.get(&surface);
        if xdg.is_some_and(|x| x.client_frame)
            || (xdg.is_none_or(|x| x.decoration.is_none())
                && self.surface(surface).is_some_and(|s| s.kde_client_frame.is_some()))
        {
            0
        } else {
            crate::model::frame::HEIGHT
        }
    }

    pub(crate) fn content_bounds(&self, surface: SurfaceId, bounds: Rect) -> Rect {
        crate::model::frame::reserve(bounds, self.bar_height(surface))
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
        let split = self.windows.iter().find(|w| w.surface == surface).and_then(|w| w.split);
        let rect = mode_rect_in(usable, full, mode, split)?;
        Some(if mode == Mode::Fullscreen {
            rect
        } else {
            self.content_bounds(surface, rect)
        })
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
        if let Some(output) = self.xdg_surface(surface).and_then(|xdg| xdg.toplevel.idle_output) {
            return Some(output);
        }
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
        self.agent_workspaces.get(id)
    }

    /// The Agent's workspace of a thread, if it has one.
    pub(crate) fn agent_workspace_of(&self, thread: &str) -> Option<u32> {
        self.agent_workspaces.id_of_thread(thread)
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

    /// Whether the person opened a toplevel that is not mapped yet from a
    /// window of the same client's on their workspace, and that client still
    /// has their keyboard there. A dialog goes where its parent is instead.
    pub(crate) fn follows_the_person(&self, surface: SurfaceId) -> bool {
        self.is_marked_following(surface) && self.is_beside_the_persons_window(surface)
    }

    /// Whether a toplevel with no parent is of a client that has the person's
    /// keyboard in a window on their workspace.
    pub(crate) fn is_beside_the_persons_window(&self, surface: SurfaceId) -> bool {
        !self.locked()
            && self
                .xdg_surface(surface)
                .is_some_and(|xdg| xdg.toplevel.parent.is_none())
            && self
                .keyboard_focus_surface()
                .and_then(|focus| self.window_of_focus(focus))
                .is_some_and(|window| {
                    self.workspace_of(window) == Some(self.workspace())
                        && self.live_surface(window).client == self.live_surface(surface).client
                })
    }

    /// Whether a toplevel that is not mapped yet opens for the person rather
    /// than in its thread's Agent's workspace: it answers their launch or
    /// follows them from a window they are using, and there is a display to
    /// open it on.
    pub(crate) fn opens_for_the_person(&self, surface: SurfaceId) -> bool {
        (self.answers_a_launch(surface) || self.follows_the_person(surface)) && self.output_for_new_window().is_some()
    }

    /// The Agent's workspace a toplevel is in, or will open in: a thread's
    /// window with no parent opens in its thread's, unless it opens for the
    /// person.
    pub(crate) fn agent_workspace_of_toplevel(&self, surface: SurfaceId) -> Option<u32> {
        if let Some(window) = self.windows.iter().find(|window| window.surface == surface) {
            return is_agent_workspace(window.workspace).then_some(window.workspace);
        }
        if self.xdg.get(&surface)?.toplevel.parent.is_some() || self.opens_for_the_person(surface) {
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
            && !self.opens_for_the_person(surface)
            && self.thread_of_surface_client(surface).is_some();
        unplaced.then(|| {
            let size = AGENT_WORKSPACE_SIZE;
            let origin = self.agent_workspace_anchor(None, size);
            Rect::new(origin.0, origin.1, size.0, size.1)
        })
    }

    /// The display a window is said to be on: its output, or for a window
    /// in an Agent's workspace, the display the person looks at it on, and
    /// none while nobody does.
    pub(crate) fn display_of_window(&self, surface: SurfaceId) -> Option<u64> {
        let workspace = self.workspace_of(surface)?;
        if is_agent_workspace(workspace) {
            return self.agent_workspaces.visited_output_of(workspace);
        }
        self.output_of_window(surface)
    }

    /// Whether the person can see some of the window itself, and not its
    /// shadow alone, on the display it is said to be on.
    pub(crate) fn window_is_in_view(&self, surface: SurfaceId) -> bool {
        let Some(window) = self.windows.iter().find(|window| window.surface == surface) else {
            return false;
        };
        let display = self.display_of_window(surface);
        self.outputs
            .iter()
            .any(|output| Some(output.number) == display && intersects(&output.rect(), &self.window_rect(window)))
    }

    /// The display name and workspace of `surface` for `use_display` checks.
    /// Unlike `output_of_window`, this never falls back to the first output when
    /// a window sits completely off every display.
    pub(crate) fn window_display_and_workspace_for_use(&self, surface: SurfaceId) -> Option<(String, u32)> {
        let window = self.windows.iter().find(|w| w.surface == surface)?;
        if window.minimized {
            return None;
        }
        // Agent-workspace windows count as on a display only while shown there.
        if is_agent_workspace(window.workspace) {
            let number = self.display_of_window(surface)?;
            let output = self.outputs.iter().find(|o| o.number == number)?;
            return Some((output.name.clone(), window.workspace));
        }
        let rect = self.window_rect(window);
        let output = self
            .outputs
            .iter()
            .find(|o| o.rect().contains(window.location.0, window.location.1))
            .or_else(|| self.outputs.iter().find(|o| intersects(&o.rect(), &rect)))?;
        Some((output.name.clone(), window.workspace))
    }

    pub(crate) fn collect_visible_window_meta(&self) -> Vec<WindowVisMeta> {
        // While locked, threads still list their own windows but none of the person's.
        let locked = self.locked();
        self.windows
            .iter()
            .filter(|w| !self.is_agent_window(w.surface))
            .filter(|w| !locked || w.thread.is_some())
            .map(|w| {
                let disp_ws = self.window_display_and_workspace_for_use(w.surface);
                let (app_id, title) = self
                    .xdg
                    .get(&w.surface)
                    .map_or_default(|xdg| (xdg.toplevel.app_id.clone(), xdg.toplevel.title.clone()));
                WindowVisMeta {
                    surface: w.surface,
                    disp_ws,
                    app_id,
                    title,
                    minimized: w.minimized,
                }
            })
            .collect()
    }

    /// The room an Agent's workspace leaves a floating window's frame.
    pub(crate) fn agent_placement_bounds(&self, id: u32) -> Option<Rect> {
        let area = self.agent_workspace_rect(id)?;
        let frame = crate::model::scene::FRAME_WIDTH;
        Some(Rect::new(
            area.x + frame,
            area.y + frame,
            (area.width - 2 * frame).max(1),
            (area.height - 2 * frame).max(1),
        ))
    }
}
