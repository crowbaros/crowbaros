use super::*;
use crate::{
    State,
    model::{
        agent_input::{PacedAction, WaitKind},
        human_holds::HumanInput,
        ids::{ClientId, SurfaceId},
        shares::{UseAuthorization, recordings::RecordingEnd},
    },
};

impl State {
    /// Records the person pressing a key or pointer button in an app window:
    /// stops any in-flight Agent paced input or wait on that app process
    /// immediately, releases Agent ownership there while keeping shares intact,
    /// and holds further Agent input until the quiet period elapses.
    /// `input` is `None` for a drop at the end of the person's drag, which
    /// holds as a press does.
    pub(crate) fn note_human_window_press(&mut self, surface: SurfaceId, input: Option<HumanInput>) {
        let Some(pkey) = self.hold_for_human_press(surface, input) else {
            return;
        };

        let paced_ids = self
            .agent_input
            .paced_ids_where(|p| self.app_surface_process_key(p.target.surface) == Some(pkey));
        for id in paced_ids {
            if let Some(pending) = self.agent_input.take_paced(id) {
                self.abort_paced_op(pending, Some(("stepped_in", "the person stepped in to this window")));
            }
        }
        let wait_ids = self
            .agent_input
            .wait_ids_where(|p| p.kind.is_input() && self.app_surface_process_key(p.surface) == Some(pkey));
        for id in wait_ids {
            if let Some(pending) = self.agent_input.take_wait(id) {
                self.cancel_timer(pending.timer);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(
                    pending.reply,
                    Err(("stepped_in", "the person stepped in to this window")),
                );
            }
        }
        let owned = self
            .agent_input
            .owned_windows_where(|s, _| self.app_surface_process_key(s) == Some(pkey));
        for win in owned {
            self.release_window_ownership(win);
        }
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Holds all Agent input across every thread and window immediately while
    /// preserving active shares and allowances.
    pub(crate) fn stop_all_agent_input(&mut self) {
        let was_stopped = self.agent_input.set_stopped(true);
        self.end_workspace_previews_where(|_| true);
        self.refuse_thread_asks("stopped");
        self.shares.recordings_mut().end_where(RecordingEnd::Stopped, |_| true);
        self.cancel_pending_paced_ops(|_| true, "stopped", "the person stopped the Agent's hands");
        let drag_threads = self.agent_input.threads_where(|_, st| st.active_drag.is_some());
        for thread in drag_threads {
            self.cancel_agent_drag(&thread);
        }
        let button_threads = self.agent_input.threads_where(|_, st| !st.held_buttons.is_empty());
        for thread in button_threads {
            self.release_held_agent_buttons(&thread, None);
        }
        let key_threads = self.agent_input.threads_where(|_, st| !st.held_keys.is_empty());
        for thread in key_threads {
            self.release_held_agent_keys(&thread, None);
        }
        self.agent_input.clear_all_drag_presses();
        for surface in self.agent_input.owned_windows() {
            self.release_window_ownership(surface);
        }
        self.cancel_pending_input_waits(|_| true, "stopped", "the person stopped the Agent's hands");
        self.clear_all_offscreen_redraws();
        self.queue_redraw_all();
        if !was_stopped {
            self.notify_agent_stop(true);
        }
    }

    /// Triggered by the `Super+Escape` compositor key binding: stops all Agent
    /// input in Fulcrum immediately and notifies the shell to interrupt active
    /// turns in Lever.
    pub(crate) fn trigger_global_stop_from_key(&mut self) {
        self.stop_all_agent_input();
        self.control_event("stop_agent");
    }

    pub(crate) fn agent_input_client_is_the_persons(&mut self, client: ClientId) {
        let windows: Vec<SurfaceId> = self
            .windows
            .iter()
            .map(|window| window.surface)
            .filter(|&window| self.surface(window).is_some_and(|surface| surface.client == client))
            .collect();
        for window in windows {
            self.shares.end_use_of(window);
            self.check_workspace_preview_window(window);
        }
        self.withdraw_agent_selection(client);
        self.agent_input_reconcile_owners();
    }

    /// Clears the global stop latch on a shell-trusted request (e.g. when the
    /// person sends their next message from the Agent's surface).
    pub(crate) fn resume_agent_input(&mut self) -> Result<(), String> {
        if self.locked() {
            return Err("cannot resume Agent input while locked".into());
        }
        if self.agent_input.set_stopped(false) {
            self.notify_agent_stop(false);
        }
        Ok(())
    }

    /// Cleans up Agent focus tracking when a client disconnects.
    pub(crate) fn agent_input_client_disconnected(&mut self, client_id: ClientId) {
        self.agent_input.forget_client(client_id);
        self.forget_human_holds_without(client_id);
    }

    /// Releases window ownership and cancels waits when a window closes.
    pub(crate) fn agent_input_window_closed(&mut self, surface: SurfaceId, was_shown: bool) {
        self.redraws.take_nudge(surface);
        self.agent_input.note_tree_close(surface);
        let acknowledged = self
            .agent_input
            .wait_ids_where(|p| p.surface == surface && p.kind == WaitKind::TreeAct);
        for id in acknowledged {
            if let Some(wait) = self.agent_input.take_wait(id) {
                self.cancel_timer(wait.timer);
                self.finish_agent_op(wait.reply, Ok(false));
            }
        }
        self.cancel_pending_paced_ops(
            |p| p.target.surface == surface && !matches!(p.action, PacedAction::TreeReply { closed: true, .. }),
            "not_found",
            "window closed",
        );
        let owner = self.agent_input.release_window(surface);
        let mut changed = owner.is_some();
        self.agent_input_surface_removed(surface);
        if let Some(thread) = owner
            && let Some(client) = self.surface(surface).map(|window| window.client)
            && self.agent_input.agent_selection_holder(client).as_deref() == Some(&thread)
            && !self
                .agent_input
                .windows_owned_by(&thread)
                .iter()
                .any(|&id| self.surface(id).is_some_and(|window| window.client == client))
        {
            self.withdraw_agent_selection(client);
        }
        let cancel_drag_threads = self
            .agent_input
            .threads_where(|_, st| st.active_drag.as_ref().is_some_and(|d| d.window == surface));
        for thread in cancel_drag_threads {
            self.cancel_agent_drag(&thread);
        }
        if self.agent_input.forget_window_in_threads(surface) {
            changed = true;
        }
        if changed && was_shown {
            self.queue_redraw_all();
        }
        self.cancel_pending_input_waits(|p| p.surface == surface, "not_found", "window closed");
    }

    fn cancel_unauthorized_paced(&mut self, thread_filter: Option<&str>, message: &str) {
        let unauthorized_paced = self.agent_input.paced_ids_where(|p| {
            if matches!(p.action, PacedAction::TreeReply { closed: true, .. }) {
                return false;
            }
            if let Some(tid) = thread_filter
                && p.target.thread != tid
            {
                return false;
            }
            matches!(
                self.authorize_window_use(&p.target.thread, p.target.surface),
                UseAuthorization::Denied
            )
        });
        for id in unauthorized_paced {
            if let Some(pending) = self.agent_input.take_paced(id) {
                let why = self.why_denied(pending.target.surface, message);
                self.abort_paced_op(pending, Some(why));
            }
        }
    }

    fn cancel_unauthorized_waits(&mut self, thread_filter: Option<&str>, message: &str) {
        let unauthorized_waits = self.agent_input.wait_ids_where(|p| {
            if let Some(tid) = thread_filter
                && p.thread != tid
            {
                return false;
            }
            self.authorize_op(&p.thread, p.surface, p.kind.is_input()) == UseAuthorization::Denied
        });
        for id in unauthorized_waits {
            if let Some(pending) = self.agent_input.take_wait(id) {
                self.cancel_timer(pending.timer);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                let why = self.why_denied(pending.surface, message);
                self.finish_agent_op(pending.reply, Err(why));
            }
        }
    }

    /// Reconciles active window owners and pending ops/waits at the end of an
    /// event-loop turn (and on workspace changes): if a window used or waited
    /// on under a `use_display` share moved onto an unshared output or another
    /// workspace, cancels any unauthorized paced ops/waits and clears its
    /// standing outline, drawn pointer, and `Using` mark immediately.
    pub(crate) fn agent_input_reconcile_owners(&mut self) {
        if self.agent_input.yolo_went_off(self.shares.yolo_mode()) {
            self.agent_input_yolo_disabled();
        }
        self.reconcile_agent_keyboard_windows();
        if !self.agent_input.has_active_work() {
            return;
        }
        if self.agent_input.has_pending_paced() {
            self.cancel_unauthorized_paced(None, "window left the shared display or workspace");
        }
        if self.agent_input.has_window_owners() {
            let has_session = self.active_agent_session_id().is_some();
            let to_release = self.agent_input.owned_windows_where(|surface, thread| {
                !(has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied))
            });
            for surface in to_release {
                self.release_window_ownership(surface);
            }
        }
        if self.agent_input.has_pending_waits() {
            self.cancel_unauthorized_waits(None, "window left the shared display or workspace");
        }
    }

    /// Takes the Agent's keyboard from a window the thread may no longer use,
    /// as when its use share ends. A hold, a stop, or the lock leave it,
    /// since the Agent goes on there afterwards.
    fn reconcile_agent_keyboard_windows(&mut self) {
        let ended: Vec<String> = self
            .agent_input
            .keyboard_windows()
            .into_iter()
            .filter(|(thread, window)| matches!(self.authorize_window_use(thread, *window), UseAuthorization::Denied))
            .map(|(thread, _)| thread)
            .collect();
        for thread in ended {
            self.agent_keyboard_in_no_window(&thread);
        }
    }

    /// Releases windows on a removed display and cancels their paced ops/waits.
    pub(crate) fn agent_input_display_removed(&mut self) {
        if self.active_agent_session_id().is_none() {
            return;
        }
        self.cancel_unauthorized_paced(None, "shared display was removed");
        let to_release = self.agent_input.owned_windows_where(|surface, thread| {
            matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied)
        });
        for surface in to_release {
            self.release_window_ownership(surface);
        }
        self.cancel_unauthorized_waits(None, "shared display was removed");
    }

    /// Releases unauthorized windows and cancels unauthorized paced ops/waits when YOLO mode turns off.
    fn agent_input_yolo_disabled(&mut self) {
        self.cancel_unauthorized_paced(None, "YOLO mode was disabled");
        let has_session = self.active_agent_session_id().is_some();
        let to_release = self.agent_input.owned_windows_where(|surface, thread| {
            !(has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied))
        });
        for surface in to_release {
            self.release_window_ownership(surface);
        }
        self.cancel_unauthorized_waits(None, "YOLO mode was disabled");
    }

    /// Releases all non-authorized windows owned by `thread` and cancels any
    /// unauthorized pending paced ops/waits (including wait-only ops without
    /// ownership) after share revocation.
    pub(crate) fn agent_input_share_revoked(&mut self, thread: &str) {
        self.cancel_unauthorized_paced(Some(thread), "use share was revoked");
        let has_session = self.active_agent_session_id().is_some();
        for surface in self.agent_input.windows_owned_by(thread) {
            let still_ok =
                has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied);
            if !still_ok {
                self.release_window_ownership(surface);
            }
        }
        self.cancel_unauthorized_waits(Some(thread), "use share was revoked");
    }

    /// Tears down all Agent state for `thread` when the thread ends.
    pub(crate) fn agent_input_thread_ended(&mut self, thread: &str) {
        self.cancel_pending_paced_ops(|p| p.target.thread == thread, "not_shared", "thread ended");
        self.cancel_agent_drag(thread);
        for surface in self.agent_input.windows_owned_by(thread) {
            self.release_window_ownership(surface);
        }
        self.release_held_agent_buttons(thread, None);
        self.release_held_agent_keys(thread, None);
        for cid in self.agent_input.clients_with_agent_keyboard_focus(thread) {
            self.leave_client_keyboard(cid);
            // Reset any virtual keymap back to the person's.
            self.ensure_client_keymap(cid, None);
        }
        for cid in self.agent_input.clients_with_agent_pointer_focus(thread) {
            self.leave_client_pointer(cid);
        }
        if let Some(st) = self.agent_input.remove_thread(thread) {
            if let Some(src) = st.clipboard {
                self.cancel_source(src);
            }
            if let Some(src) = st.primary {
                self.cancel_primary_source(src);
            }
        }
        self.agent_input.forget_thread_serials(thread);
        for cid in self.agent_input.clients_with_agent_selection_holder(thread) {
            self.withdraw_agent_selection(cid);
        }
        self.cancel_pending_input_waits(|p| p.thread == thread, "not_shared", "thread ended");
    }

    /// Rebinds `from` (`pending:...`) to `thread` on `bind_share`.
    pub(crate) fn agent_input_rebind_thread(&mut self, from: &str, thread: &str) {
        if let Some(st) = self.agent_input.remove_thread(from) {
            if self.agent_input.has_thread(thread) {
                self.cancel_agent_drag(thread);
            }
            if let Some(prev) = self.agent_input.insert_thread(thread.to_string(), st) {
                if let Some(src) = prev.clipboard {
                    self.cancel_source(src);
                }
                if let Some(src) = prev.primary {
                    self.cancel_primary_source(src);
                }
            }
        }
        self.agent_input.rebind_thread_references(from, thread);
    }

    /// Cancels pending Agent waits and paced ops and pauses off-screen
    /// progression when the desktop locks.
    pub(crate) fn agent_input_on_lock(&mut self) {
        let mut affected_hidden: Vec<SurfaceId> = self
            .agent_input
            .active_surfaces()
            .into_iter()
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
        affected_hidden.sort_unstable();
        affected_hidden.dedup();
        // Threads keep working in their own windows while locked; all other windows are held.
        let owned: std::collections::HashSet<(String, SurfaceId)> = self
            .windows
            .iter()
            .filter_map(|window| window.thread.clone().map(|thread| (thread, window.surface)))
            .collect();
        let is_owned = |thread: &str, surface: SurfaceId| owned.contains(&(thread.to_string(), surface));
        self.clear_all_offscreen_redraws();
        self.cancel_pending_paced_ops(
            |p| !is_owned(&p.target.thread, p.target.surface),
            "locked",
            "the desktop is locked",
        );
        let drag_threads = self
            .agent_input
            .threads_where(|t, st| st.active_drag.as_ref().is_some_and(|drag| !is_owned(t, drag.window)));
        for thread in drag_threads {
            self.cancel_agent_drag(&thread);
        }
        let held = self.agent_input.held_buttons_where(|t, window| !is_owned(t, window));
        for (thread, window) in held {
            self.release_held_agent_buttons(&thread, Some(window));
        }
        let held_keys = self.agent_input.held_keys_where(|t, window| !is_owned(t, window));
        for (thread, window) in held_keys {
            self.release_held_agent_keys(&thread, Some(window));
        }
        self.agent_input
            .clear_drag_presses_where(|thread, window| !is_owned(thread, window));
        self.cancel_pending_input_waits(|p| !is_owned(&p.thread, p.surface), "locked", "the desktop is locked");
        for surface in affected_hidden {
            if self.is_minimized(surface) && !self.is_window_offscreen_active(surface) {
                self.configure(surface);
            }
            self.update_outputs_of_window_tree(surface);
        }
        let mut owned_windows: Vec<SurfaceId> = owned.into_iter().map(|(_, surface)| surface).collect();
        owned_windows.sort_unstable();
        for surface in owned_windows {
            self.update_outputs_of_window_tree(surface);
            self.queue_offscreen_redraw_if_pending(surface);
        }
    }

    /// Restores off-screen output membership and resumes any waiting frame
    /// callbacks for hidden-workspace windows still owned by an Agent thread
    /// when the desktop unlocks.
    pub(crate) fn agent_input_on_unlock(&mut self) {
        if self.agent_input.is_stopped() {
            return;
        }
        let owned_hidden = self
            .agent_input
            .owned_windows_where(|surface, _| !self.window_is_shown(surface));
        for surface in owned_hidden {
            self.activate_offscreen_window(surface);
        }
    }

    /// Reconciles off-screen frame progression after the person switches
    /// workspace or moves a window across workspaces (#532): active Agent
    /// ownership, paced ops, and waits stay alive across workspace switches,
    /// transitioning seamlessly between full speed off screen and visible
    /// pacing on screen.
    pub(crate) fn agent_input_workspace_changed(&mut self) {
        self.agent_input_reconcile_owners();
        let showing: Vec<u32> = std::iter::once(self.workspace())
            .chain(self.agent_workspaces.visited_workspace())
            .filter(|&workspace| self.workspace_is_showing(workspace))
            .collect();
        for &workspace in &showing {
            if !self.offscreen_allowed(workspace) {
                self.clear_offscreen_workspace(workspace);
            }
        }
        let shown_surfaces: Vec<SurfaceId> = self
            .windows
            .iter()
            .filter(|w| self.window_is_shown(w.surface))
            .map(|w| w.surface)
            .collect();
        self.redraws.retain_nudges(|s| !shown_surfaces.contains(&s));
        let active_hidden: Vec<SurfaceId> = self
            .agent_input
            .active_surfaces()
            .into_iter()
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
        for surface in active_hidden {
            self.queue_offscreen_redraw_if_pending(surface);
        }
    }

    /// Cancels one pending Wayland `crowbar_agent_op_v1` object when destroyed by its client.
    pub(crate) fn cancel_wayland_op(&mut self, client_id: ClientId, object_id: u32) {
        let wanted = AgentOpReplyTarget::Wayland { client_id, object_id };
        for id in self.agent_input.paced_ids_where(|p| p.target.reply == wanted) {
            if let Some(p) = self.agent_input.take_paced(id) {
                let surface = p.target.surface;
                self.abort_paced_op(p, None);
                self.deactivate_offscreen_window_if_inactive(surface);
            }
        }
        for id in self.agent_input.wait_ids_where(|p| p.reply == wanted) {
            if let Some(p) = self.agent_input.take_wait(id) {
                self.cancel_timer(p.timer);
                self.deactivate_offscreen_window_if_inactive(p.surface);
            }
        }
    }

    /// Cancels all pending Wayland ops owned by `client_id` on client disconnect.
    pub(crate) fn cancel_wayland_ops_for_client(&mut self, client_id: ClientId) {
        let paced_ids = self.agent_input.paced_ids_where(
            |p| matches!(p.target.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id),
        );
        for id in paced_ids {
            if let Some(p) = self.agent_input.take_paced(id) {
                let surface = p.target.surface;
                self.abort_paced_op(p, None);
                self.deactivate_offscreen_window_if_inactive(surface);
            }
        }
        let wait_ids = self.agent_input.wait_ids_where(
            |p| matches!(p.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id),
        );
        for id in wait_ids {
            if let Some(p) = self.agent_input.take_wait(id) {
                self.cancel_timer(p.timer);
                self.deactivate_offscreen_window_if_inactive(p.surface);
            }
        }
    }

    /// Tears down all Agent pointer/keyboard/clipboard state when Lever disconnects
    /// from its Wayland manager socket (and no legacy JSON agent socket remains).
    pub(crate) fn agent_input_all_disconnected(&mut self) {
        let mut hidden_surfaces = self.agent_input.owned_windows();
        for id in self.agent_input.paced_ids_where(|_| true) {
            if let Some(p) = self.agent_input.take_paced(id) {
                hidden_surfaces.push(p.target.surface);
                self.abort_paced_op(p, None);
            }
        }
        for id in self.agent_input.wait_ids_where(|_| true) {
            if let Some(p) = self.agent_input.take_wait(id) {
                self.cancel_timer(p.timer);
                hidden_surfaces.push(p.surface);
            }
        }
        for thread in self.agent_input.thread_names() {
            self.agent_input_thread_ended(&thread);
        }
        self.agent_input.clear_window_owners_and_serials();
        self.clear_all_offscreen_redraws();
        hidden_surfaces.sort_unstable();
        hidden_surfaces.dedup();
        for surface in hidden_surfaces {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
    }

    /// Ends turn-scoped (`once`) use shares for `thread` and releases window
    /// ownership held by `thread`.
    pub(crate) fn end_turn_for_thread(&mut self, thread: &str) {
        self.cancel_pending_paced_ops(|p| p.target.thread == thread, "not_shared", "turn ended");
        self.shares.end_turn_use_shares(thread);
        self.end_recordings_of(thread);
        for surface in self.agent_input.windows_owned_by(thread) {
            self.release_window_ownership(surface);
        }
        for client in self.agent_input.clients_with_agent_selection_holder(thread) {
            self.withdraw_agent_selection(client);
        }
        self.cancel_pending_input_waits(|p| p.thread == thread, "not_shared", "turn ended");
    }

    fn end_recordings_of(&mut self, thread: &str) {
        self.shares
            .recordings_mut()
            .end_where(RecordingEnd::Turn, |recording| recording.wanted.thread == thread);
    }

    pub(crate) fn revoke_thread_access(&mut self, thread: &str) {
        self.shares.revoke_thread(thread);
        self.end_workspace_previews_where(|preview| preview.thread == thread);
    }

    /// Revokes all shares, allowances, and Agent input state for `thread`.
    pub(crate) fn revoke_thread_shares_for_thread(&mut self, thread: &str) {
        self.revoke_thread_access(thread);
        self.end_recordings_of(thread);
        self.end_root_allowance(thread, true);
        self.agent_input_thread_ended(thread);
    }
}
