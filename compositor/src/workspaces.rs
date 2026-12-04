//! Workspaces: nine of them, each spanning every output, one showing at a
//! time (ADR 0020).
//!
//! A window belongs to one workspace. A window on a workspace that is not
//! showing stays quiet while idle: it is not drawn on any display, takes no
//! input from the person, and its client is told it left every output so it
//! gets no frame callbacks and stops drawing. When the Agent captures or uses
//! a shared window on a hidden workspace (ADR 0046), Fulcrum progresses that
//! workspace off screen, keeping output membership while actively driven and
//! answering frame callbacks without touching physical displays, while leaving
//! idle hidden workspaces quiet. A window that held the person's keyboard lets
//! go of it when its workspace is hidden.

use crate::{State, log, surface::SurfaceId, xdg::XdgRole};

/// How many workspaces there are.
pub const WORKSPACES: u32 = 9;

impl State {
    /// The workspace showing, from 1 to [`WORKSPACES`].
    pub fn workspace(&self) -> u32 {
        self.workspace
    }

    /// Shows a workspace. Its windows come back where they were.
    pub fn show_workspace(&mut self, workspace: u32) {
        if !(1..=WORKSPACES).contains(&workspace) || workspace == self.workspace {
            return;
        }
        self.workspace = workspace;
        log::debug!("workspace shown workspace={workspace}");
        self.workspace_changed();
        self.shares_agent_surface_check();
    }

    /// Moves a window to another workspace. The workspace showing stays.
    pub(crate) fn move_to_workspace(&mut self, surface: SurfaceId, workspace: u32) {
        if !(1..=WORKSPACES).contains(&workspace) {
            return;
        }
        let Some(window) = self.windows.iter_mut().find(|window| window.surface == surface) else {
            return;
        };
        if window.workspace == workspace {
            return;
        }
        window.workspace = workspace;
        self.workspace_changed();
    }

    /// After what shows changed: the person's keyboard leaves a hidden window,
    /// every window's client is told its outputs, the person's pointer looks
    /// again at what is under it, and every output is drawn again.
    fn workspace_changed(&mut self) {
        self.note_workspaces_changed();
        self.agent_input_workspace_changed();
        if let Some(focus) = self.seat.desktop_keyboard_focus {
            let root = self.root_of(focus);
            let hidden = self
                .windows
                .iter()
                .any(|window| window.surface == root && window.workspace != self.workspace);
            let popup_of_hidden = self.toplevel_of(root).is_some_and(|toplevel| {
                self.windows
                    .iter()
                    .any(|window| window.surface == toplevel && window.workspace != self.workspace)
            });
            if hidden || popup_of_hidden {
                self.seat.desktop_keyboard_focus = None;
                self.refresh_keyboard_focus();
            }
        }
        let windows: Vec<SurfaceId> = self.windows.iter().map(|window| window.surface).collect();
        for surface in windows {
            self.update_outputs_of_window_tree(surface);
        }
        self.refresh_pointer_focus();
        self.queue_redraw_all();
    }

    /// Whether a surface is a window on the workspace showing.
    pub(crate) fn window_is_shown(&self, surface: SurfaceId) -> bool {
        self.workspace_of(surface) == Some(self.workspace)
    }

    /// The workspace each window is on, as the shell is told it.
    pub(crate) fn workspace_of(&self, surface: SurfaceId) -> Option<u32> {
        self.windows
            .iter()
            .find(|window| window.surface == surface)
            .map(|window| window.workspace)
    }

    /// Where a mapped xdg surface draws its window geometry's corner in
    /// workspace coordinates, regardless of whether its workspace is currently
    /// showing on a display.
    pub(crate) fn xdg_location_any_workspace(&self, surface: SurfaceId, depth: usize) -> Option<(i32, i32)> {
        if depth > crate::surface::MAX_SUBSURFACE_DEPTH {
            return None;
        }
        match self.xdg.get(&surface)?.role {
            XdgRole::Toplevel { .. } => self
                .windows
                .iter()
                .find(|window| window.surface == surface)
                .map(|window| window.location),
            XdgRole::Popup { parent, at, .. } => {
                let parent = parent?;
                let corner = match self.layer_of(parent) {
                    Some(layer) => (layer.rect.x, layer.rect.y),
                    None => self.xdg_location_any_workspace(parent, depth + 1)?,
                };
                Some((corner.0 + at.x, corner.1 + at.y))
            }
            XdgRole::None => None,
        }
    }

    /// Whether a window on a hidden workspace is currently being driven or
    /// waited on by the Agent, so Fulcrum keeps its output membership and
    /// progresses its frames off screen.
    pub(crate) fn is_window_offscreen_active(&self, surface: SurfaceId) -> bool {
        if self.locked() || self.agent_input.global_stop {
            return false;
        }
        if self.window_is_shown(surface) {
            return false;
        }
        self.agent_input.window_owner.contains_key(&surface)
            || self.agent_input.pending_waits.values().any(|p| p.surface == surface)
            || self
                .agent_input
                .pending_paced
                .values()
                .any(|p| p.target.surface == surface)
    }

    /// The outputs a surface should consider itself entered on: the visible
    /// outputs showing it, or for an actively Agent-driven hidden-workspace
    /// window (and its popups), the outputs its workspace-coordinate tree
    /// intersects so clients keep output membership and preferred scale
    /// without waking physical displays.
    pub(crate) fn outputs_for_surface(&self, surface: SurfaceId) -> Vec<u64> {
        let visible = self.outputs_showing(surface);
        if !visible.is_empty() {
            return visible;
        }
        if !self.xdg.get(&surface).is_some_and(|xdg| xdg.mapped) {
            return Vec::new();
        }
        let Some(toplevel) = self.toplevel_of(surface) else {
            return Vec::new();
        };
        if self.window_is_shown(toplevel) || !self.is_window_offscreen_active(toplevel) {
            return Vec::new();
        }
        let Some(corner) = self.xdg_location_any_workspace(surface, 0) else {
            return Vec::new();
        };
        let geometry = self.window_geometry(surface);
        let rect = crate::geometry::Rect::new(corner.0, corner.1, geometry.width.max(1), geometry.height.max(1));
        let bounds = self.tree_rect(surface, rect);
        self.outputs
            .iter()
            .filter(|output| crate::windows::intersects(&output.rect(), &bounds))
            .map(|output| output.number)
            .collect()
    }

    /// Updates `wl_surface.enter` / `leave` for a toplevel and all of its
    /// mapped popups.
    pub(crate) fn update_outputs_of_window_tree(&mut self, surface: SurfaceId) {
        self.update_outputs_of(surface);
        let popups: Vec<SurfaceId> = self
            .popups
            .iter()
            .copied()
            .filter(|popup| {
                self.xdg.get(popup).is_some_and(|xdg| xdg.mapped) && self.toplevel_of(*popup) == Some(surface)
            })
            .collect();
        for popup in popups {
            self.update_outputs_of(popup);
        }
    }

    /// Returns whether `surface`, any of its subsurfaces/popups, or an active
    /// Agent drag icon over it currently has pending frame callbacks or
    /// presentation feedback waiting to be answered.
    pub(crate) fn has_pending_window_callbacks(&self, surface: SurfaceId) -> bool {
        let drag_icon = self
            .agent_input
            .window_owner
            .get(&surface)
            .and_then(|thread| self.agent_drag_icon(thread));
        self.surfaces_of_window(surface)
            .into_iter()
            .chain(drag_icon.into_iter().flat_map(|icon| self.surfaces_of_window(icon)))
            .any(|id| {
                self.surfaces
                    .get(&id)
                    .is_some_and(|s| !s.current.frames.is_empty() || !s.current.presentation.is_empty())
            })
    }

    /// Activates off-screen output/frame progression for a hidden-workspace
    /// window when the Agent begins using or waiting on it.
    pub(crate) fn activate_offscreen_window(&mut self, surface: SurfaceId) {
        if self.locked() || self.agent_input.global_stop || self.window_is_shown(surface) {
            return;
        }
        self.update_outputs_of_window_tree(surface);
        self.queue_offscreen_redraw_if_pending(surface);
    }

    /// Sends `wl_surface.leave` and clears any one-shot off-screen nudge once a
    /// hidden-workspace window is no longer actively used or waited on by the
    /// Agent, so idle hidden workspaces stay quiet.
    pub(crate) fn deactivate_offscreen_window_if_inactive(&mut self, surface: SurfaceId) {
        if !self.window_is_shown(surface) && !self.is_window_offscreen_active(surface) {
            self.offscreen_one_shot.remove(&surface);
            self.update_outputs_of_window_tree(surface);
        }
    }

    /// Queues an off-screen frame pass for `surface`'s hidden workspace if
    /// `surface` already has unanswered frame callbacks or presentation
    /// feedback waiting.
    pub(crate) fn queue_offscreen_redraw_if_pending(&mut self, surface: SurfaceId) {
        if self.locked() || self.agent_input.global_stop {
            return;
        }
        let Some(workspace) = self.workspace_of(surface) else {
            return;
        };
        if workspace == self.workspace {
            return;
        }
        if self.has_pending_window_callbacks(surface) {
            self.queue_offscreen_redraw(workspace);
        }
    }

    /// Nudges a hidden-workspace window for a single off-screen frame pass
    /// after a read-only `capture_window` if it has pending callbacks, without
    /// leaving the hidden workspace spinning continuously.
    pub(crate) fn nudge_offscreen_window_once(&mut self, surface: SurfaceId) {
        if self.locked() || self.window_is_shown(surface) {
            return;
        }
        let Some(workspace) = self.workspace_of(surface) else {
            return;
        };
        if self.has_pending_window_callbacks(surface) {
            self.offscreen_one_shot.insert(surface);
            self.queue_offscreen_redraw(workspace);
        }
    }
}
