use std::time::Instant;

use super::CAPTURE_OUTLINE_DURATION;
use crate::{
    State,
    event_loop::TimerKey,
    model::{
        ids::SurfaceId,
        shares::{CaptureOutline, CaptureOutlineTarget, InputSource, ShareTarget, UseAuthorization},
    },
};

impl State {
    /// Sets machine-wide YOLO mode in Fulcrum's memory (for Ask/YOLO wiring and tests).
    /// Even when enabled, reads are always refused while the desktop is locked.
    pub fn set_yolo_mode(&mut self, enabled: bool) {
        let was_enabled = self.shares.yolo_mode;
        self.shares.yolo_mode = enabled;
        if was_enabled && !enabled {
            self.agent_input_yolo_disabled();
        }
    }

    /// Whether the Agent's surface is mapped and visible on the current workspace.
    pub(crate) fn is_agent_surface_visible(&self) -> bool {
        let Some(agent) = self.agent_surface() else {
            return false;
        };
        if self.windows.iter().any(|w| w.surface == agent) {
            return self.window_is_shown(agent);
        }
        true
    }

    /// Whether a surface (or its root) is currently the Agent's surface.
    pub(crate) fn is_agent_surface_root(&self, surface: SurfaceId) -> bool {
        let Some(agent) = self.agent_surface() else {
            return false;
        };
        let root = self.root_of(surface);
        root == agent || self.toplevel_of(root) == Some(agent)
    }

    /// Records or clears real human input on the Agent's surface.
    ///
    /// Only real physical presses (`pressed == true`) on a visible Agent's
    /// surface — excluding bare modifier keys — authorize a single upcoming
    /// `grant_share`. Synthetic Agent input targeting the Agent's surface
    /// invalidates any pending human-input verification, and releases never
    /// create one (so releasing `Super` after `Super+Space` or releasing a drag
    /// from another window cannot open a grant window).
    pub(crate) fn note_seat_input(
        &mut self,
        source: InputSource,
        target: Option<SurfaceId>,
        pressed: bool,
        is_modifier: bool,
    ) {
        if self.locked() {
            return;
        }
        if source != InputSource::Human {
            if target.is_some_and(|surface| self.is_agent_surface_root(surface)) {
                self.shares.clear_human_input();
            }
            return;
        }
        if !pressed {
            return;
        }
        if let Some(surface) = target
            && self.is_agent_surface_root(surface)
            && self.is_agent_surface_visible()
        {
            if !is_modifier {
                self.shares.note_human_input_on_agent();
            }
        } else {
            self.shares.clear_human_input();
        }
    }

    /// Clears human-input verification when no visible Agent's surface remains.
    pub(crate) fn shares_agent_surface_check(&mut self) {
        if !self.is_agent_surface_visible() {
            self.shares.clear_human_input();
        }
        self.ask_track_agent_surface();
    }

    /// The display name and workspace of `surface` for `use_display` checks.
    /// Unlike `output_of_window`, this never falls back to the first output when
    /// a window sits completely off every display.
    pub(crate) fn window_display_and_workspace_for_use(&self, surface: SurfaceId) -> Option<(String, u32)> {
        let window = self.windows.iter().find(|w| w.surface == surface)?;
        // Agent-workspace windows count as on a display only while shown there.
        if crate::agent_workspaces::is_agent_workspace(window.workspace) {
            let number = self.display_of_window(surface)?;
            let output = self.outputs.iter().find(|o| o.number == number)?;
            return Some((output.name.clone(), window.workspace));
        }
        let rect = self.window_rect(window);
        let output = self
            .outputs
            .iter()
            .find(|o| o.rect().contains(window.location.0, window.location.1))
            .or_else(|| {
                self.outputs
                    .iter()
                    .find(|o| crate::windows::intersects(&o.rect(), &rect))
            })?;
        Some((output.name.clone(), window.workspace))
    }

    /// Authorizes Agent use of `surface` for `thread`.
    pub(crate) fn authorize_window_use(&self, thread: &str, surface: SurfaceId) -> UseAuthorization {
        if self.thread_owns_window(thread, surface) {
            return UseAuthorization::Owned;
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        self.shares
            .authorize_use(thread, surface, disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)))
    }

    /// Returns the active Agent session ID when Lever is connected over
    /// `--agent-wayland-socket`.
    pub(crate) fn active_agent_session_id(&self) -> Option<u64> {
        self.has_lever_wayland_client().then_some(self.shares.agent_session)
    }

    /// Ends any window-pinned shares/allowances when that window unmaps or closes.
    pub(crate) fn shares_window_closed(&mut self, surface: SurfaceId, was_shown: bool) {
        let target = ShareTarget::Window(surface);
        let use_target = ShareTarget::UseWindow(surface);
        self.shares.once.retain(|(_, t, _), _| *t != target && *t != use_target);
        self.shares
            .allowances
            .retain(|(_, t), _| *t != target && *t != use_target);
        self.clear_capture_outlines_with_redraw(
            |o| matches!(o.target, CaptureOutlineTarget::Window(s) if s == surface),
            was_shown,
        );
        self.agent_input_window_closed(surface, was_shown);
        self.shares_agent_surface_check();
    }

    /// Ends any display-pinned shares/allowances when that output is removed.
    pub(crate) fn shares_display_removed(&mut self, name: &str) {
        let target = ShareTarget::Display(name.to_string());
        let use_target = ShareTarget::UseDisplay(name.to_string());
        self.shares.once.retain(|(_, t, _), _| *t != target && *t != use_target);
        self.shares
            .allowances
            .retain(|(_, t), _| *t != target && *t != use_target);
        self.clear_capture_outlines(|o| matches!(&o.target, CaptureOutlineTarget::Display(n) if n == name));
        self.agent_input_display_removed();
    }

    /// Clears human-input verification and cancels Agent input waits on lock.
    pub(crate) fn shares_on_lock(&mut self) {
        self.shares.clear_human_input();
        self.clear_capture_outlines(|_| true);
        self.agent_input_on_lock();
    }

    fn outline_target_is_visible(&self, target: &CaptureOutlineTarget) -> bool {
        match target {
            CaptureOutlineTarget::Display(_) => true,
            CaptureOutlineTarget::Window(surface) => self.window_is_shown(*surface),
        }
    }

    pub(crate) fn show_capture_outline(&mut self, target: CaptureOutlineTarget) {
        self.clear_capture_outlines(|o| o.target == target);
        self.shares.next_outline += 1;
        let id = self.shares.next_outline;
        let visible = self.outline_target_is_visible(&target);
        let timer = self
            .event_loop
            .set_timer(Instant::now() + CAPTURE_OUTLINE_DURATION, TimerKey::CaptureOutline(id));
        self.shares.capture_outlines.push(CaptureOutline { id, target, timer });
        if visible {
            self.queue_redraw_all();
        }
    }

    /// Event loop callback when a transient capture outline's ~1.5s timer expires.
    pub(crate) fn capture_outline_expired(&mut self, id: u64) {
        self.clear_capture_outlines(|o| o.id == id);
    }

    /// Clears any transient single-capture outline on `target` when a standing
    /// stream outline takes over, so ending the stream removes the outline at once.
    pub(crate) fn clear_transient_capture_outline(&mut self, target: &CaptureOutlineTarget) {
        self.clear_capture_outlines(|o| o.target == *target);
    }

    fn clear_capture_outlines(&mut self, predicate: impl Fn(&CaptureOutline) -> bool) {
        self.clear_capture_outlines_with_redraw(predicate, false);
    }

    fn clear_capture_outlines_with_redraw(&mut self, predicate: impl Fn(&CaptureOutline) -> bool, force_redraw: bool) {
        let mut removed = Vec::new();
        let mut idx = 0;
        while idx < self.shares.capture_outlines.len() {
            if predicate(&self.shares.capture_outlines[idx]) {
                removed.push(self.shares.capture_outlines.swap_remove(idx));
            } else {
                idx += 1;
            }
        }
        if !removed.is_empty() {
            let mut redraw = force_redraw;
            for outline in removed {
                if self.outline_target_is_visible(&outline.target) {
                    redraw = true;
                }
                self.event_loop.cancel_timer(outline.timer);
            }
            if redraw {
                self.queue_redraw_all();
            }
        }
    }

    /// Returns whether a capture outline is currently active (for tests),
    /// either from a recent single capture or from a live capture stream.
    #[doc(hidden)]
    pub fn has_active_capture_outline(&self) -> bool {
        !self.shares.capture_outlines.is_empty() || self.has_open_capture_stream()
    }

    /// Clears shares and allowances when Lever's Wayland manager connection
    /// ends or is replaced.
    pub(crate) fn shares_lever_wayland_disconnected(&mut self) {
        if self.has_lever_wayland_client() {
            return;
        }
        self.shares.once.clear();
        self.shares.allowances.clear();
        self.shares.agent_session = self.shares.agent_session.wrapping_add(1);
        // A root allowance ends when Lever restarts (ADR 0054).
        self.root_allowances_lever_gone();
        self.agent_input_all_disconnected();
        self.reconcile_capture_state();
    }
}
