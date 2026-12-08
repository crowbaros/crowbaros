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

use crate::{
    State, log,
    model::{ids::SurfaceId, workspaces::WORKSPACES},
};

impl State {
    /// Shows a workspace. Its windows come back where they were. Showing
    /// one, even the one that shows, ends a visit to an Agent's workspace.
    pub fn show_workspace(&mut self, workspace: u32) {
        if !(1..=WORKSPACES).contains(&workspace) {
            return;
        }
        if workspace == self.workspace {
            self.end_agent_workspace_visit();
            return;
        }
        if let Some(visit) = self.agent_workspaces.visit.take() {
            self.reanchor_agent_workspace(visit.workspace);
            self.forget_agent_workspace_if_empty(visit.workspace);
        }
        self.workspace = workspace;
        log::debug!("workspace shown workspace={workspace}");
        self.workspace_changed();
        self.shares_agent_surface_check();
    }

    /// Moves a window to another workspace: one of the nine, or its
    /// thread's Agent's workspace. The workspace showing stays. A window
    /// that crosses between an Agent's workspace and the person's keeps its
    /// place and size, kept inside where it lands, and a window in a mode
    /// fills its mode there.
    pub(crate) fn move_to_workspace(&mut self, surface: SurfaceId, workspace: u32) {
        let agent = crate::agent_workspaces::is_agent_workspace(workspace);
        if agent {
            let Some(thread) = self.window_thread(surface) else {
                return;
            };
            if self.agent_workspace_of(thread) != Some(workspace) {
                return;
            }
        } else if !(1..=WORKSPACES).contains(&workspace) {
            return;
        }
        let Some(window) = self.window_mut(surface) else {
            return;
        };
        if window.workspace == workspace {
            return;
        }
        let left = window.workspace;
        window.workspace = workspace;
        let crossed = crate::agent_workspaces::is_agent_workspace(left) || agent;
        if crossed {
            self.fit_moved_window(surface);
        }
        if crate::agent_workspaces::is_agent_workspace(left) {
            self.forget_agent_workspace_if_empty(left);
        }
        self.workspace_changed();
    }

    /// After what shows changed: the person's keyboard leaves a hidden window,
    /// every window's client is told its outputs, the person's pointer looks
    /// again at what is under it, and every output is drawn again.
    pub(crate) fn workspace_changed(&mut self) {
        self.note_workspaces_changed();
        self.agent_input_workspace_changed();
        if let Some(focus) = self.desktop_keyboard_focus() {
            let root = self.root_of(focus);
            let hidden = self.window_stack().iter().any(|window| window.surface == root) && !self.window_is_shown(root);
            let popup_of_hidden = self.toplevel_of(root).is_some_and(|toplevel| {
                self.window_stack().iter().any(|window| window.surface == toplevel) && !self.window_is_shown(toplevel)
            });
            if hidden || popup_of_hidden {
                self.forget_desktop_keyboard_focus();
                self.refresh_keyboard_focus();
            }
        }
        let windows: Vec<SurfaceId> = self.window_stack().iter().map(|window| window.surface).collect();
        for surface in windows {
            self.update_outputs_of_window_tree(surface);
        }
        let unseen: Vec<SurfaceId> = self
            .window_stack()
            .iter()
            .map(|window| window.surface)
            .filter(|surface| self.is_window_offscreen_active(*surface))
            .collect();
        for surface in unseen {
            self.queue_offscreen_redraw_if_pending(surface);
        }
        self.refresh_pointer_focus();
        self.queue_redraw_all();
    }

    /// Returns whether `surface`, any of its subsurfaces/popups, or an active
    /// Agent drag icon over it currently has pending frame callbacks or
    /// presentation feedback waiting to be answered.
    pub(crate) fn has_pending_window_callbacks(&self, surface: SurfaceId) -> bool {
        let drag_icon = self
            .window_owner(surface)
            .and_then(|thread| self.agent_drag_icon(thread));
        self.surfaces_of_window(surface)
            .into_iter()
            .chain(drag_icon.into_iter().flat_map(|icon| self.surfaces_of_window(icon)))
            .any(|id| {
                self.surface(id)
                    .is_some_and(|s| !s.current.frames.is_empty() || !s.current.presentation.is_empty())
            })
    }

    /// Activates off-screen output/frame progression for a hidden-workspace
    /// window when the Agent begins using or waiting on it.
    pub(crate) fn activate_offscreen_window(&mut self, surface: SurfaceId) {
        if !self.is_window_offscreen_active(surface) {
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
        if !self.is_window_offscreen_active(surface) {
            return;
        }
        let Some(workspace) = self.workspace_of(surface) else {
            return;
        };
        if self.has_pending_window_callbacks(surface) {
            self.queue_offscreen_redraw(workspace);
        }
    }

    /// Nudges a hidden-workspace window for a single off-screen frame pass
    /// after a read-only `capture_window` if it has pending callbacks, without
    /// leaving the hidden workspace spinning continuously.
    pub(crate) fn nudge_offscreen_window_once(&mut self, surface: SurfaceId) {
        if self.window_is_shown(surface) || (self.locked() && self.window_thread(surface).is_none()) {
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

    /// Shows a window's workspace, raises the window, and gives it the
    /// keyboard.
    pub(crate) fn focus_window(&mut self, surface: SurfaceId) {
        // Leave an already-visible window on its current display rather than moving an agent visit.
        if let Some(workspace) = self.workspace_of(surface).filter(|_| !self.window_is_shown(surface)) {
            match self.agent_workspace_thread(workspace).map(str::to_string) {
                Some(thread) => {
                    // Ignore refusal while locked because focus changes are no-ops when locked anyway.
                    let _ = self.show_agent_workspace(&thread);
                }
                _ => self.show_workspace(workspace),
            }
        }
        self.raise(surface);
        self.set_keyboard_focus(Some(surface));
    }
}
