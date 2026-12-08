//! Drawing only when something changed.
//!
//! A still desktop draws no frames and wakes on no timer (ADR 0020). Whatever
//! changes what an output shows calls [`State::queue_redraw`]. Nothing else
//! starts a draw.
//!
//! The draws that are queued run in `draws.rs`.

use crate::{
    State,
    model::{ids::SurfaceId, redraw::Redraw},
    state::Backend,
};

/// Frame-callback pacing rate for active off-screen workspaces, in millihertz.
/// Independent of any physical display so hidden workspaces (and monitorless
/// Agent workspaces, ADR 0053) progress without spinning.
pub(crate) const OFFSCREEN_REFRESH_MHZ: i32 = 60_000;

impl State {
    /// A surface changed: queues the outputs that showed its window or layer
    /// before, and the ones that show it now. Hidden workspaces never wake
    /// physical displays; if the Agent is actively using or waiting on the
    /// window, its hidden workspace queues an off-screen frame pass instead.
    pub(crate) fn queue_redraw_for(&mut self, surface: SurfaceId) {
        let root = self.root_of(surface);
        if self.cursor_surface() == Some(root) || self.drag_icon() == Some(root) {
            self.queue_redraw_all();
            return;
        }
        if let Some(drag_window) = self.agent_drag_window_for_icon(root) {
            if let Some(workspace) = self.workspace_of(drag_window) {
                if self.workspace_is_showing(workspace) {
                    self.queue_redraw_all();
                } else if self.is_window_offscreen_active(drag_window) {
                    self.queue_offscreen_redraw(workspace);
                }
            }
            return;
        }
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        if let Some(workspace) = self.workspace_of(toplevel)
            && (!self.workspace_is_showing(workspace) || self.is_window_offscreen_active(toplevel))
        {
            if self.xdg_surface(root).is_some_and(|xdg| xdg.mapped) {
                self.update_outputs_of(root);
            }
            if self.is_window_offscreen_active(toplevel) {
                self.queue_offscreen_redraw(workspace);
            }
            return;
        }
        let before = self
            .surface(root)
            .map(|surface| surface.entered.clone())
            .unwrap_or_default();
        if self.xdg_surface(root).is_some_and(|xdg| xdg.mapped) || self.layer_rect(root).is_some() {
            self.update_outputs_of(root);
        }
        let now = self
            .surface(root)
            .map(|surface| surface.entered.clone())
            .unwrap_or_default();
        for output in before.into_iter().chain(now) {
            self.queue_redraw(output);
        }
    }

    /// Cancels any pending off-screen frame-wait timer and removes off-screen
    /// redraw state for `workspace`.
    pub(crate) fn clear_offscreen_workspace(&mut self, workspace: u32) {
        if let Some(entry) = self.offscreen_redraw.remove(&workspace)
            && let Some(timer) = entry.timer
        {
            self.cancel_timer(timer);
        }
        self.offscreen_draws_due.retain(|&ws| ws != workspace);
    }

    /// Cancels all pending off-screen frame-wait timers and clears all
    /// off-screen redraw state.
    pub(crate) fn clear_all_offscreen_redraws(&mut self) {
        let entries = std::mem::take(&mut self.offscreen_redraw);
        for (_, entry) in entries {
            if let Some(timer) = entry.timer {
                self.cancel_timer(timer);
            }
        }
        self.offscreen_draws_due.clear();
        self.offscreen_one_shot.clear();
    }

    /// Whether a workspace's windows may progress off screen: a hidden one
    /// while the desktop is unlocked, and while it is locked, any that holds
    /// a thread's own window, whose work goes on (ADR 0046).
    pub(crate) fn offscreen_allowed(&self, workspace: u32) -> bool {
        if self.locked() {
            return self
                .window_stack()
                .iter()
                .any(|window| window.workspace == workspace && window.thread.is_some());
        }
        !self.workspace_is_showing(workspace)
            || self.window_stack().iter().any(|window| {
                window.workspace == workspace
                    && (self.is_window_offscreen_active(window.surface)
                        || (self.offscreen_one_shot.contains(&window.surface) && !self.window_is_shown(window.surface)))
            })
    }

    /// Queues an off-screen frame pass for a hidden workspace that has active
    /// Agent capture or input. Never wakes a physical display.
    pub(crate) fn queue_offscreen_redraw(&mut self, workspace: u32) {
        if !self.offscreen_allowed(workspace) {
            return;
        }
        let entry = self.offscreen_redraw.entry(workspace).or_default();
        match entry.redraw {
            Redraw::Idle => {
                entry.redraw = Redraw::Queued;
                self.offscreen_draws_due.push(workspace);
            }
            Redraw::Queued => {}
            Redraw::Waiting { .. } => entry.redraw = Redraw::Waiting { again: true },
        }
    }

    /// Frames that reached a display, and times the compositor looked for
    /// something to draw. On a still desktop neither moves.
    pub fn drawing(&self) -> (u64, u64) {
        (self.frames_drawn, self.draw_passes)
    }

    /// Off-screen workspace frame passes that have run (for tests).
    #[doc(hidden)]
    pub fn offscreen_draws(&self) -> u64 {
        self.offscreen_draws
    }

    /// Sets where frames go. Without a backend nothing is drawn.
    pub fn set_backend(&mut self, backend: impl Backend + 'static) {
        self.backend = Some(Box::new(backend));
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
}
