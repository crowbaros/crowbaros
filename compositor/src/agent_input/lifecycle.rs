use std::time::Instant;

use super::*;
use crate::{
    State,
    model::{
        agent_input::{FocusHolder, HumanInput, ProcessKey},
        ids::{ClientId, SurfaceId},
        shares::UseAuthorization,
    },
};

impl State {
    pub(crate) fn process_key_for_client(&self, client_id: ClientId) -> ProcessKey {
        match self.clients.get(&client_id).and_then(|c| c.pid) {
            Some(pid) if pid > 0 && pid != std::process::id() => ProcessKey::Pid(pid),
            _ => ProcessKey::Client(client_id),
        }
    }

    /// Returns the process key for `surface` if it belongs to a non-Agent app window.
    pub(crate) fn app_surface_process_key(&self, surface: SurfaceId) -> Option<ProcessKey> {
        let root = self.root_of(surface);
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        if !self
            .windows
            .iter()
            .any(|w| w.surface == toplevel && !self.is_agent_window(w.surface))
        {
            return None;
        }
        let client_id = self.surfaces.get(&toplevel).map(|s| s.client)?;
        Some(self.process_key_for_client(client_id))
    }

    /// Returns whether the person currently holds `pkey` via an active key/button
    /// or an unexpired quiet period.
    pub(crate) fn is_process_held_by_human(&mut self, pkey: ProcessKey) -> bool {
        let now = Instant::now();
        if self.agent_input.human_presses.values().any(|held| *held == pkey) {
            let deadline = now + self.agent_input.human_hold_duration;
            self.agent_input.human_holds.insert(pkey, deadline);
            return true;
        }
        if let Some(&until) = self.agent_input.human_holds.get(&pkey) {
            if until > now {
                return true;
            }
            self.agent_input.human_holds.remove(&pkey);
        }
        false
    }

    /// Records the person pressing a key or pointer button in an app window:
    /// stops any in-flight Agent paced input or wait on that app process
    /// immediately, releases Agent ownership there while keeping shares intact,
    /// and holds further Agent input until the quiet period elapses (ADR 0046).
    /// `input` is `None` for a drop at the end of the person's drag, which
    /// holds as a press does.
    pub(crate) fn note_human_window_press(&mut self, surface: SurfaceId, input: Option<HumanInput>) {
        let deadline = Instant::now() + self.agent_input.human_hold_duration;
        let Some(pkey) = self.app_surface_process_key(surface) else {
            if let Some(input) = input {
                self.agent_input.human_presses.remove(&input);
            }
            return;
        };
        if let Some(input) = input {
            self.agent_input.human_presses.insert(input, pkey);
        }
        self.agent_input.human_holds.insert(pkey, deadline);

        let paced_ids: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter(|(_, p)| self.app_surface_process_key(p.target.surface) == Some(pkey))
            .map(|(&id, _)| id)
            .collect();
        for id in paced_ids {
            if let Some(pending) = self.agent_input.pending_paced.remove(&id) {
                self.abort_paced_op(pending, Some(("stepped_in", "the person stepped in to this window")));
            }
        }
        let wait_ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| p.abort_on_step_in && self.app_surface_process_key(p.surface) == Some(pkey))
            .map(|(&id, _)| id)
            .collect();
        for id in wait_ids {
            if let Some(pending) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(pending.timer);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(
                    pending.reply,
                    Err(("stepped_in", "the person stepped in to this window")),
                );
            }
        }
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .filter(|&s| self.app_surface_process_key(s) == Some(pkey))
            .collect();
        for win in owned {
            self.release_window_ownership(win);
        }
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Records the person letting go of a key or button: the quiet period
    /// starts again in the process the matching press went to, however long
    /// it was held, wherever focus is now. A release whose press went
    /// elsewhere (such as the Escape that put the Agent's drawer away) holds
    /// nothing.
    pub(crate) fn note_human_release(&mut self, input: HumanInput) {
        if let Some(pkey) = self.agent_input.human_presses.remove(&input) {
            let deadline = Instant::now() + self.agent_input.human_hold_duration;
            self.agent_input.human_holds.insert(pkey, deadline);
            self.schedule_human_hold_timer();
        }
    }

    /// Forgets which processes the person's held buttons went to, when a move
    /// or resize takes them over, and reschedules the hold expiry timer so
    /// `hold(window, 0)` still fires promptly on an idle desktop.
    pub(crate) fn forget_human_button_presses(&mut self) {
        let before = self.agent_input.human_presses.len();
        self.agent_input
            .human_presses
            .retain(|input, _| !matches!(input, HumanInput::Button(_)));
        if self.agent_input.human_presses.len() < before {
            self.schedule_human_hold_timer();
        }
    }

    /// Holds all Agent input across every thread and window immediately while
    /// preserving active shares and allowances (ADR 0046).
    pub(crate) fn stop_all_agent_input(&mut self) {
        let was_stopped = self.agent_input.global_stop;
        self.agent_input.global_stop = true;
        self.refuse_thread_asks("stopped");
        self.cancel_pending_paced_ops(|_| true, "stopped", "the person stopped the Agent's hands");
        let drag_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| st.active_drag.is_some())
            .map(|(t, _)| t.clone())
            .collect();
        for thread in drag_threads {
            self.cancel_agent_drag(&thread);
        }
        let button_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| !st.held_buttons.is_empty())
            .map(|(t, _)| t.clone())
            .collect();
        for thread in button_threads {
            self.release_held_agent_buttons(&thread, None);
        }
        let key_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| !st.held_keys.is_empty())
            .map(|(t, _)| t.clone())
            .collect();
        for thread in key_threads {
            self.release_held_agent_keys(&thread, None);
        }
        for st in self.agent_input.threads.values_mut() {
            st.drag_press = None;
        }
        let owned: Vec<SurfaceId> = self.agent_input.window_owner.keys().copied().collect();
        for surface in owned {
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

    /// Clears the global stop latch on a shell-trusted request (e.g. when the
    /// person sends their next message from the Agent's surface).
    pub(crate) fn resume_agent_input(&mut self) -> Result<(), String> {
        if self.locked() {
            return Err("cannot resume Agent input while locked".into());
        }
        let was_stopped = self.agent_input.global_stop;
        self.agent_input.global_stop = false;
        if was_stopped {
            self.notify_agent_stop(false);
        }
        Ok(())
    }

    /// Cleans up Agent focus tracking when a client disconnects.
    pub(crate) fn agent_input_client_disconnected(&mut self, client_id: ClientId) {
        self.agent_input.client_keyboard_focus.remove(&client_id);
        self.agent_input.client_pointer_focus.remove(&client_id);
        self.agent_input.client_selection_holder.remove(&client_id);
        self.agent_input.client_keymap.remove(&client_id);
        let live_pkeys: std::collections::HashSet<ProcessKey> = self
            .clients
            .keys()
            .copied()
            .filter(|&cid| cid != client_id)
            .map(|cid| self.process_key_for_client(cid))
            .collect();
        self.agent_input.human_holds.retain(|pk, _| live_pkeys.contains(pk));
        self.agent_input.human_presses.retain(|_, pk| live_pkeys.contains(pk));
    }

    /// Releases window ownership and cancels waits when a window closes.
    pub(crate) fn agent_input_window_closed(&mut self, surface: SurfaceId, was_shown: bool) {
        self.offscreen_one_shot.remove(&surface);
        self.cancel_pending_paced_ops(|p| p.target.surface == surface, "not_found", "window closed");
        let mut changed = self.agent_input.window_owner.remove(&surface).is_some();
        self.agent_input_surface_removed(surface);
        let cancel_drag_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| st.active_drag.as_ref().is_some_and(|d| d.window == surface))
            .map(|(t, _)| t.clone())
            .collect();
        for thread in cancel_drag_threads {
            self.cancel_agent_drag(&thread);
        }
        for st in self.agent_input.threads.values_mut() {
            if st.pointer_window == Some(surface) {
                st.pointer_window = None;
                st.pointer_pos = None;
                changed = true;
            }
            if st.drag_press.is_some_and(|(orig, _)| orig == surface) {
                st.drag_press = None;
            }
            st.held_buttons.retain(|(win, _)| *win != surface);
            st.held_keys.retain(|(win, _)| *win != surface);
            if st.keyboard_window == Some(surface) {
                st.keyboard_window = None;
            }
        }
        if changed && was_shown {
            self.queue_redraw_all();
        }
        self.cancel_pending_input_waits(|p| p.surface == surface, "not_found", "window closed");
    }

    fn cancel_unauthorized_paced(&mut self, thread_filter: Option<&str>, message: &str) {
        let unauthorized_paced: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter_map(|(&id, p)| {
                if let Some(tid) = thread_filter
                    && p.target.thread != tid
                {
                    return None;
                }
                matches!(
                    self.authorize_window_use(&p.target.thread, p.target.surface),
                    UseAuthorization::Denied
                )
                .then_some(id)
            })
            .collect();
        for id in unauthorized_paced {
            if let Some(pending) = self.agent_input.pending_paced.remove(&id) {
                self.abort_paced_op(pending, Some(("not_shared", message)));
            }
        }
    }

    fn cancel_unauthorized_waits(&mut self, thread_filter: Option<&str>, message: &str) {
        let unauthorized_waits: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter_map(|(&id, p)| {
                if let Some(tid) = thread_filter
                    && p.thread != tid
                {
                    return None;
                }
                matches!(
                    self.authorize_window_use(&p.thread, p.surface),
                    UseAuthorization::Denied
                )
                .then_some(id)
            })
            .collect();
        for id in unauthorized_waits {
            if let Some(pending) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(pending.timer);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(pending.reply, Err(("not_shared", message)));
            }
        }
    }

    /// Reconciles active window owners and pending ops/waits at the end of an
    /// event-loop turn (and on workspace changes): if a window used or waited
    /// on under a `use_display` share moved onto an unshared output or another
    /// workspace, cancels any unauthorized paced ops/waits and clears its
    /// standing outline, drawn pointer, and `Using` mark immediately.
    pub(crate) fn agent_input_reconcile_owners(&mut self) {
        self.reconcile_agent_keyboard_windows();
        if self.agent_input.window_owner.is_empty()
            && self.agent_input.pending_paced.is_empty()
            && self.agent_input.pending_waits.is_empty()
        {
            return;
        }
        if !self.agent_input.pending_paced.is_empty() {
            self.cancel_unauthorized_paced(None, "window left the shared display or workspace");
        }
        if !self.agent_input.window_owner.is_empty() {
            let has_session = self.active_agent_session_id().is_some();
            let to_release: Vec<SurfaceId> = self
                .agent_input
                .window_owner
                .iter()
                .filter_map(|(&surface, thread)| {
                    let still_ok =
                        has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied);
                    (!still_ok).then_some(surface)
                })
                .collect();
            for surface in to_release {
                self.release_window_ownership(surface);
            }
        }
        if !self.agent_input.pending_waits.is_empty() {
            self.cancel_unauthorized_waits(None, "window left the shared display or workspace");
        }
    }

    /// Takes the Agent's keyboard from a window the thread may no longer use,
    /// as when its use share ends. A hold, a stop, or the lock leave it,
    /// since the Agent goes on there afterwards.
    fn reconcile_agent_keyboard_windows(&mut self) {
        let ended: Vec<(String, SurfaceId)> = self
            .agent_input
            .threads
            .iter()
            .filter_map(|(thread, st)| st.keyboard_window.map(|window| (thread.clone(), window)))
            .filter(|(thread, window)| matches!(self.authorize_window_use(thread, *window), UseAuthorization::Denied))
            .collect();
        for (thread, window) in ended {
            self.release_held_agent_keys(&thread, Some(window));
            if let Some(st) = self.agent_input.threads.get_mut(&thread) {
                st.keyboard_window = None;
            }
            self.captures.force_reconcile = true;
        }
    }

    /// Releases windows on a removed display and cancels their paced ops/waits.
    pub(crate) fn agent_input_display_removed(&mut self) {
        if self.active_agent_session_id().is_none() {
            return;
        }
        self.cancel_unauthorized_paced(None, "shared display was removed");
        let to_release: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter_map(|(&surface, thread)| {
                matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied).then_some(surface)
            })
            .collect();
        for surface in to_release {
            self.release_window_ownership(surface);
        }
        self.cancel_unauthorized_waits(None, "shared display was removed");
    }

    /// Releases unauthorized windows and cancels unauthorized paced ops/waits when YOLO mode turns off.
    pub(crate) fn agent_input_yolo_disabled(&mut self) {
        self.cancel_unauthorized_paced(None, "YOLO mode was disabled");
        let has_session = self.active_agent_session_id().is_some();
        let to_release: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter_map(|(&surface, thread)| {
                let still_ok =
                    has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied);
                (!still_ok).then_some(surface)
            })
            .collect();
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
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect();
        for surface in owned {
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
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect();
        for surface in owned {
            self.release_window_ownership(surface);
        }
        self.release_held_agent_buttons(thread, None);
        self.release_held_agent_keys(thread, None);
        let kb_clients: Vec<ClientId> = self
            .agent_input
            .client_keyboard_focus
            .iter()
            .filter(|(_, (_, h))| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in kb_clients {
            self.leave_client_keyboard(cid);
            // Reset any virtual keymap back to the person's.
            self.ensure_client_keymap(cid, None);
        }
        let ptr_clients: Vec<ClientId> = self
            .agent_input
            .client_pointer_focus
            .iter()
            .filter(|(_, (_, h))| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in ptr_clients {
            self.leave_client_pointer(cid);
        }
        if let Some(st) = self.agent_input.threads.remove(thread) {
            if let Some(src) = st.clipboard {
                self.cancel_source(src);
            }
            if let Some(src) = st.primary {
                self.cancel_primary_source(src);
            }
        }
        self.agent_input.agent_serials.retain(|(_, t)| t != thread);
        let sel_clients: Vec<ClientId> = self
            .agent_input
            .client_selection_holder
            .iter()
            .filter(|(_, h)| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in sel_clients {
            if self.keyboard_client() == Some(cid) {
                self.ensure_human_selection_offer(cid);
            } else {
                self.agent_input.client_selection_holder.remove(&cid);
            }
        }
        self.cancel_pending_input_waits(|p| p.thread == thread, "not_shared", "thread ended");
    }

    /// Rebinds `from` (`pending:...`) to `thread` on `bind_share`.
    pub(crate) fn agent_input_rebind_thread(&mut self, from: &str, thread: &str) {
        if let Some(st) = self.agent_input.threads.remove(from) {
            if self.agent_input.threads.contains_key(thread) {
                self.cancel_agent_drag(thread);
            }
            if let Some(prev) = self.agent_input.threads.insert(thread.to_string(), st) {
                if let Some(src) = prev.clipboard {
                    self.cancel_source(src);
                }
                if let Some(src) = prev.primary {
                    self.cancel_primary_source(src);
                }
            }
        }
        for owner in self.agent_input.window_owner.values_mut() {
            if owner == from {
                *owner = thread.to_string();
            }
        }
        for (_, holder) in self.agent_input.client_keyboard_focus.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(thread.to_string());
            }
        }
        for (_, holder) in self.agent_input.client_pointer_focus.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(thread.to_string());
            }
        }
        for holder in self.agent_input.client_selection_holder.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(thread.to_string());
            }
        }
        for (_, t) in &mut self.agent_input.agent_serials {
            if t == from {
                *t = thread.to_string();
            }
        }
        for pending in self.agent_input.pending_waits.values_mut() {
            if pending.thread == from {
                pending.thread = thread.to_string();
            }
        }
        for pending in self.agent_input.pending_paced.values_mut() {
            if pending.target.thread == from {
                pending.target.thread = thread.to_string();
            }
        }
    }

    /// Cancels pending Agent waits and paced ops and pauses off-screen
    /// progression when the desktop locks.
    pub(crate) fn agent_input_on_lock(&mut self) {
        let mut affected_hidden: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .chain(self.agent_input.pending_waits.values().map(|p| p.surface))
            .chain(self.agent_input.pending_paced.values().map(|p| p.target.surface))
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
        affected_hidden.sort_unstable();
        affected_hidden.dedup();
        // Threads keep working in their own windows while locked (ADR 0046); all other windows are held.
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
        let drag_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(t, st)| st.active_drag.as_ref().is_some_and(|drag| !is_owned(t, drag.window)))
            .map(|(t, _)| t.clone())
            .collect();
        for thread in drag_threads {
            self.cancel_agent_drag(&thread);
        }
        let held: Vec<(String, SurfaceId)> = self
            .agent_input
            .threads
            .iter()
            .flat_map(|(t, st)| st.held_buttons.iter().map(move |&(window, _)| (t.clone(), window)))
            .filter(|(t, window)| !is_owned(t, *window))
            .collect();
        for (thread, window) in held {
            self.release_held_agent_buttons(&thread, Some(window));
        }
        let held_keys: Vec<(String, SurfaceId)> = self
            .agent_input
            .threads
            .iter()
            .flat_map(|(t, st)| st.held_keys.iter().map(move |&(window, _)| (t.clone(), window)))
            .filter(|(t, window)| !is_owned(t, *window))
            .collect();
        for (thread, window) in held_keys {
            self.release_held_agent_keys(&thread, Some(window));
        }
        for (thread, st) in &mut self.agent_input.threads {
            if st.drag_press.is_some_and(|(window, _)| !is_owned(thread, window)) {
                st.drag_press = None;
            }
        }
        self.cancel_pending_input_waits(|p| !is_owned(&p.thread, p.surface), "locked", "the desktop is locked");
        for surface in affected_hidden {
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
        if self.agent_input.global_stop {
            return;
        }
        let owned_hidden: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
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
        let showing: Vec<u32> = std::iter::once(self.workspace)
            .chain(self.agent_workspaces.visit.map(|visit| visit.workspace))
            .filter(|&workspace| self.workspace_is_showing(workspace))
            .collect();
        for &workspace in &showing {
            self.clear_offscreen_workspace(workspace);
        }
        self.offscreen_one_shot.retain(|&s| {
            !self
                .windows
                .iter()
                .any(|w| w.surface == s && showing.contains(&w.workspace))
        });
        let active_hidden: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .chain(self.agent_input.pending_waits.values().map(|p| p.surface))
            .chain(self.agent_input.pending_paced.values().map(|p| p.target.surface))
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
        for surface in active_hidden {
            self.queue_offscreen_redraw_if_pending(surface);
        }
    }

    /// Cancels one pending Wayland `crowbar_agent_op_v1` object when destroyed by its client.
    pub(crate) fn cancel_wayland_op(&mut self, client_id: ClientId, object_id: u32) {
        let wanted = AgentOpReplyTarget::Wayland { client_id, object_id };
        self.forget_queued_give_keyboard(|reply| *reply == wanted);
        let paced_ids: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter(|(_, p)| p.target.reply == wanted)
            .map(|(&id, _)| id)
            .collect();
        for id in paced_ids {
            if let Some(p) = self.agent_input.pending_paced.remove(&id) {
                let surface = p.target.surface;
                self.abort_paced_op(p, None);
                self.deactivate_offscreen_window_if_inactive(surface);
            }
        }
        let wait_ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| p.reply == wanted)
            .map(|(&id, _)| id)
            .collect();
        for id in wait_ids {
            if let Some(p) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(p.timer);
                self.deactivate_offscreen_window_if_inactive(p.surface);
            }
        }
    }

    /// Cancels all pending Wayland ops owned by `client_id` on client disconnect.
    pub(crate) fn cancel_wayland_ops_for_client(&mut self, client_id: ClientId) {
        self.forget_queued_give_keyboard(
            |reply| matches!(reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if *cid == client_id),
        );
        let paced_ids: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter(|(_, p)| matches!(p.target.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .map(|(&id, _)| id)
            .collect();
        for id in paced_ids {
            if let Some(p) = self.agent_input.pending_paced.remove(&id) {
                let surface = p.target.surface;
                self.abort_paced_op(p, None);
                self.deactivate_offscreen_window_if_inactive(surface);
            }
        }
        let wait_ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| matches!(p.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .map(|(&id, _)| id)
            .collect();
        for id in wait_ids {
            if let Some(p) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(p.timer);
                self.deactivate_offscreen_window_if_inactive(p.surface);
            }
        }
    }

    /// Tears down all Agent pointer/keyboard/clipboard state when Lever disconnects
    /// from its Wayland manager socket (and no legacy JSON agent socket remains).
    pub(crate) fn agent_input_all_disconnected(&mut self) {
        let mut hidden_surfaces: Vec<SurfaceId> = self.agent_input.window_owner.keys().copied().collect();
        let paced_ids: Vec<u64> = self.agent_input.pending_paced.keys().copied().collect();
        for id in paced_ids {
            if let Some(p) = self.agent_input.pending_paced.remove(&id) {
                hidden_surfaces.push(p.target.surface);
                self.abort_paced_op(p, None);
            }
        }
        let wait_ids: Vec<u64> = self.agent_input.pending_waits.keys().copied().collect();
        for id in wait_ids {
            if let Some(p) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(p.timer);
                hidden_surfaces.push(p.surface);
            }
        }
        let threads: Vec<String> = self.agent_input.threads.keys().cloned().collect();
        for thread in threads {
            self.agent_input_thread_ended(&thread);
        }
        self.agent_input.window_owner.clear();
        self.agent_input.agent_serials.clear();
        self.clear_all_offscreen_redraws();
        hidden_surfaces.sort_unstable();
        hidden_surfaces.dedup();
        for surface in hidden_surfaces {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
    }

    /// Releases any pointer buttons currently held down by `thread` (from
    /// `pointer_button(pressed)`), optionally filtered to a single window, so
    /// cancellation paths never leave a target app with a stuck button.
    fn release_held_agent_buttons(&mut self, thread: &str, window_filter: Option<SurfaceId>) {
        let buttons: Vec<(SurfaceId, u32)> = {
            let Some(st) = self.agent_input.threads.get_mut(thread) else {
                return;
            };
            let mut released = Vec::new();
            st.held_buttons.retain(|&(win, btn)| {
                if window_filter.is_none_or(|target| target == win) {
                    released.push((win, btn));
                    false
                } else {
                    true
                }
            });
            released
        };
        for (win, button) in buttons {
            if let Some(client_id) = self.surfaces.get(&win).map(|s| s.client) {
                self.send_agent_pointer_button(thread, client_id, button, false);
            }
        }
    }

    /// Releases the keys a thread's virtual keyboard holds down, optionally
    /// in one window, as [`Self::release_held_agent_buttons`] does buttons.
    pub(super) fn release_held_agent_keys(&mut self, thread: &str, window_filter: Option<SurfaceId>) {
        let keys: Vec<(SurfaceId, u32)> = {
            let Some(st) = self.agent_input.threads.get_mut(thread) else {
                return;
            };
            let mut released = Vec::new();
            st.held_keys.retain(|&(win, key)| {
                if window_filter.is_none_or(|target| target == win) {
                    released.push((win, key));
                    false
                } else {
                    true
                }
            });
            released
        };
        for (win, key) in keys {
            let Some(client_id) = self.surfaces.get(&win).map(|s| s.client) else {
                continue;
            };
            let entered = matches!(
                self.agent_input.client_keyboard_focus.get(&client_id),
                Some((s, FocusHolder::Agent(t))) if *s == win && t == thread
            );
            if entered {
                self.send_raw_agent_key(thread, client_id, key, false);
            }
        }
    }

    pub(super) fn release_window_ownership(&mut self, surface: SurfaceId) {
        let Some(thread) = self.agent_input.window_owner.remove(&surface) else {
            return;
        };
        if self
            .agent_input
            .threads
            .get(&thread)
            .is_some_and(|st| st.active_drag.as_ref().is_some_and(|d| d.window == surface))
        {
            self.cancel_agent_drag(&thread);
        }
        self.release_held_agent_buttons(&thread, Some(surface));
        self.release_held_agent_keys(&thread, Some(surface));
        let clear_press = self
            .agent_input
            .threads
            .get(&thread)
            .and_then(|st| st.drag_press)
            .is_some_and(|(orig, _)| {
                let root = self.root_of(orig);
                self.toplevel_of(root).unwrap_or(root) == surface
            });
        if let Some(st) = self.agent_input.threads.get_mut(&thread) {
            if st.pointer_window == Some(surface) {
                st.pointer_window = None;
                st.pointer_pos = None;
            }
            if clear_press {
                st.drag_press = None;
            }
        }
        if let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client) {
            if matches!(
                self.agent_input.client_keyboard_focus.get(&client_id),
                Some((s, FocusHolder::Agent(t))) if *s == surface && t == &thread
            ) {
                self.leave_client_keyboard(client_id);
                // Reset any virtual keymap back to the person's.
                self.ensure_client_keymap(client_id, None);
                if let Some(human_focus) = self.seat.keyboard_focus
                    && self.surfaces.get(&human_focus).is_some_and(|s| s.client == client_id)
                {
                    self.ensure_human_keyboard_focus(human_focus);
                }
            }
            if let Some((s, FocusHolder::Agent(t))) = self.agent_input.client_pointer_focus.get(&client_id).cloned() {
                let root = self.root_of(s);
                let top = self.toplevel_of(root).unwrap_or(root);
                if top == surface && t == thread {
                    self.leave_client_pointer(client_id);
                }
            }
            if matches!(
                self.agent_input.client_selection_holder.get(&client_id),
                Some(FocusHolder::Agent(t)) if t == &thread
            ) {
                if self.keyboard_client() == Some(client_id) {
                    self.ensure_human_selection_offer(client_id);
                } else {
                    self.agent_input.client_selection_holder.remove(&client_id);
                }
            }
        }
        if self.window_is_shown(surface) {
            self.queue_redraw_all();
        } else {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
    }

    /// Ends turn-scoped (`once`) use shares for `thread` and releases window
    /// ownership held by `thread`.
    pub(crate) fn end_turn_for_thread(&mut self, thread: &str) {
        self.cancel_pending_paced_ops(|p| p.target.thread == thread, "not_shared", "turn ended");
        self.shares.end_turn_use_shares(thread);
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect();
        for surface in owned {
            self.release_window_ownership(surface);
        }
        self.cancel_pending_input_waits(|p| p.thread == thread, "not_shared", "turn ended");
    }
}
