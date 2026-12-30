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
    /// Whether the Agent's surface is mapped and visible on the current workspace.
    pub(crate) fn is_agent_surface_visible(&self) -> bool {
        self.visible_agent_surface().is_some()
    }

    pub(crate) fn visible_agent_surface(&self) -> Option<SurfaceId> {
        self.agent_surface().filter(|&agent| match self.layer_of(agent) {
            Some(layer) => self.layer_is_shown(layer),
            None => self.window_is_shown(agent),
        })
    }

    /// Whether a surface (or its root) is currently the Agent's surface.
    pub(crate) fn is_agent_surface_root(&self, surface: SurfaceId) -> bool {
        let Some(agent) = self.agent_surface() else {
            return false;
        };
        let root = self.root_of(surface);
        root == agent || self.toplevel_of(root) == Some(agent)
    }

    /// Whether a surface belongs to the shell's own client.
    fn is_shell_surface(&self, surface: SurfaceId) -> bool {
        self.surface(surface)
            .and_then(|surface| self.client(surface.client))
            .is_some_and(|client| client.identity.is_shell())
    }

    /// Records or clears real human input on the Agent's surface, and on
    /// any of the shell's surfaces.
    ///
    /// Only real physical presses (`pressed == true`), excluding bare
    /// modifier keys, are noted: one on a visible Agent's surface authorizes
    /// a single upcoming `grant_share` or `ask_root_allowance`, and one on
    /// any of the shell's surfaces a single `ask_yolo_mode`. Synthetic input
    /// targeting either invalidates its note, a real press elsewhere clears
    /// it, and releases never create one (so releasing `Super` after
    /// `Super+L` or releasing a drag from another window cannot open a
    /// grant window).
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
            if target.is_some_and(|surface| self.is_shell_surface(surface)) {
                self.shares.clear_human_input_on_shell();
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
        if target.is_some_and(|surface| self.is_shell_surface(surface)) {
            if !is_modifier {
                self.shares.note_human_input_on_shell();
            }
        } else {
            self.shares.clear_human_input_on_shell();
        }
    }

    /// Authorizes Agent use of `surface` for `thread`. Nothing authorizes it
    /// where only the person may use the window's app.
    pub(crate) fn authorize_window_use(&self, thread: &str, surface: SurfaceId) -> UseAuthorization {
        if self.only_the_person_uses(surface) {
            return UseAuthorization::Denied;
        }
        self.window_use_shared(thread, surface)
    }

    pub(crate) fn window_use_shared(&self, thread: &str, surface: SurfaceId) -> UseAuthorization {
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
        self.has_lever_wayland_client().then_some(self.shares.agent_session())
    }

    /// Ends any window-pinned shares/allowances when that window unmaps or closes.
    pub(crate) fn shares_window_closed(&mut self, surface: SurfaceId, was_shown: bool) {
        let target = ShareTarget::Window(surface);
        let use_target = ShareTarget::UseWindow(surface);
        self.shares.target_gone(&target, &use_target);
        self.end_workspace_previews_where(|preview| preview.window == surface || preview.drawer == surface);
        self.clear_capture_outlines_with_redraw(
            |o| matches!(o.target, CaptureOutlineTarget::Window(s) if s == surface),
            was_shown,
        );
    }

    /// Ends any display-pinned shares/allowances when that output is removed.
    pub(crate) fn shares_display_removed(&mut self, name: &str) {
        let target = ShareTarget::Display(name.to_string());
        let use_target = ShareTarget::UseDisplay(name.to_string());
        self.shares.target_gone(&target, &use_target);
        self.clear_capture_outlines(|o| matches!(&o.target, CaptureOutlineTarget::Display(n) if n == name));
    }

    /// Clears human-input verification and every capture outline on lock.
    pub(crate) fn shares_on_lock(&mut self) {
        self.shares.spend_human_input();
        self.clear_capture_outlines(|_| true);
    }

    fn outline_target_is_visible(&self, target: &CaptureOutlineTarget) -> bool {
        match target {
            CaptureOutlineTarget::Display(_) => true,
            CaptureOutlineTarget::Window(surface) => self.window_is_shown(*surface),
        }
    }

    pub(crate) fn show_capture_outline(&mut self, target: CaptureOutlineTarget) {
        self.clear_capture_outlines(|o| o.target == target);
        let id = self.shares.next_outline_id();
        let visible = self.outline_target_is_visible(&target);
        let timer = self.set_timer(Instant::now() + CAPTURE_OUTLINE_DURATION, TimerKey::CaptureOutline(id));
        self.shares.add_outline(CaptureOutline { id, target, timer });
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
        let removed = self.shares.take_outlines(predicate);
        if !removed.is_empty() {
            let mut redraw = force_redraw;
            for outline in removed {
                if self.outline_target_is_visible(&outline.target) {
                    redraw = true;
                }
                self.cancel_timer(outline.timer);
            }
            if redraw {
                self.queue_redraw_all();
            }
        }
    }

    /// Clears shares and allowances when Lever's Wayland manager connection
    /// ends or is replaced. Says whether Lever has no connection left.
    pub(crate) fn shares_lever_wayland_disconnected(&mut self) -> bool {
        if self.has_lever_wayland_client() {
            return false;
        }
        self.shares.agent_went();
        true
    }
}
