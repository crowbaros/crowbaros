use std::time::Instant;

use super::*;
use crate::{
    State,
    model::{
        agent_input::{FocusHolder, ProcessKey},
        ids::{ClientId, SurfaceId, parse_window_id},
        shares::UseAuthorization,
    },
};

impl State {
    pub(crate) fn process_key_for_client(&self, client_id: ClientId) -> ProcessKey {
        match self.client(client_id).and_then(|c| c.pid) {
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
        let client_id = self.surface(toplevel).map(|s| s.client)?;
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

    /// Validates authorization, lock state, visibility, display-use rules,
    /// protected surfaces, and single-thread exclusivity for one Agent input op.
    /// Does not claim `window_owner` until `claim_window_owner` is called so a
    /// later validation failure (such as a bad drag endpoint or unknown key)
    /// never leaks window ownership.
    pub(super) fn validate_authorized_window(
        &mut self,
        thread: &str,
        id_str: &str,
        points: &[(i32, i32)],
        check_human_hold: bool,
    ) -> Result<AuthorizedWindow, (&'static str, String)> {
        if id_str.is_empty() {
            return Err(("invalid_request", "id must be a non-empty window ID string".into()));
        }
        let Some(surface) = parse_window_id(id_str) else {
            return Err(("invalid_request", "invalid window ID".into()));
        };
        if self.locked_for(thread, surface) {
            return Err(("locked", "the desktop is locked".into()));
        }
        if self.agent_input.global_stop {
            return Err(("stopped", "the person stopped the Agent's hands".into()));
        }
        let Some(window_idx) = self
            .windows
            .iter()
            .position(|w| w.surface == surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "no such window".into()));
        };
        let rect = self.window_rect(&self.windows[window_idx]);
        if rect.width <= 0 || rect.height <= 0 {
            return Err(("not_visible", "window has no visible area".into()));
        }
        let auth = self.authorize_window_use(thread, surface);
        if auth == UseAuthorization::Denied {
            return Err(("not_shared", "window is not shared for use with this thread".into()));
        }
        let Some(client_id) = self.surface(surface).map(|s| s.client) else {
            return Err(("not_found", "window client is gone".into()));
        };
        let pkey = self.process_key_for_client(client_id);
        if check_human_hold && self.is_process_held_by_human(pkey) {
            return Err(("stepped_in", "the person stepped in to this window".into()));
        }
        if let Some(owner) = self.agent_input.window_owner.get(&surface).cloned()
            && owner != thread
        {
            let owner_still_authorized = !self.locked_for(&owner, surface)
                && !matches!(self.authorize_window_use(&owner, surface), UseAuthorization::Denied);
            if owner_still_authorized {
                return Err(("in_use", "another thread is currently using this window".into()));
            }
            self.release_window_ownership(surface);
        }
        for &pt in points {
            self.validate_authorized_point(surface, rect, &auth, pt)?;
        }
        Ok(AuthorizedWindow {
            surface,
            client_id,
            rect,
        })
    }

    /// Releases any pointer buttons currently held down by `thread` (from
    /// `pointer_button(pressed)`), optionally filtered to a single window, so
    /// cancellation paths never leave a target app with a stuck button.
    pub(super) fn release_held_agent_buttons(&mut self, thread: &str, window_filter: Option<SurfaceId>) {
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
            if let Some(client_id) = self.surface(win).map(|s| s.client) {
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
            let Some(client_id) = self.surface(win).map(|s| s.client) else {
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
        if let Some(client_id) = self.surface(surface).map(|s| s.client) {
            if matches!(
                self.agent_input.client_keyboard_focus.get(&client_id),
                Some((s, FocusHolder::Agent(t))) if *s == surface && t == &thread
            ) {
                self.leave_client_keyboard(client_id);
                // Reset any virtual keymap back to the person's.
                self.ensure_client_keymap(client_id, None);
                if let Some(human_focus) = self.keyboard_focus_surface()
                    && self.surface(human_focus).is_some_and(|s| s.client == client_id)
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

    pub(super) fn claim_window_owner(&mut self, surface: SurfaceId, thread: &str) {
        let prev = self.agent_input.window_owner.insert(surface, thread.to_string());
        if self.window_is_shown(surface) {
            if prev.as_deref() != Some(thread) {
                self.queue_redraw_all();
            }
        } else {
            self.activate_offscreen_window(surface);
        }
    }

    /// Whether the lock holds `thread`'s input in `surface`: in every window
    /// but the ones the thread opened, whose work goes on while the desktop
    /// is locked (ADR 0046).
    pub(crate) fn locked_for(&self, thread: &str, surface: SurfaceId) -> bool {
        self.locked() && !self.thread_owns_window(thread, surface)
    }

    /// Overrides the human-input hold quiet period (for tests).
    pub fn set_human_hold_duration(&mut self, duration: Duration) {
        self.agent_input.human_hold_duration = duration;
    }

    /// Gives every client with a window titled `title` the peer process ID
    /// `pid` (for tests: in-process test clients all share the test's own
    /// PID, which Fulcrum groups by connection instead).
    pub fn set_peer_pid_of_window(&mut self, title: &str, pid: u32) {
        let clients: Vec<ClientId> = self
            .windows
            .iter()
            .filter(|w| {
                self.xdg_surface(w.surface)
                    .is_some_and(|xdg| xdg.toplevel.title == title)
            })
            .filter_map(|w| self.surface(w.surface).map(|s| s.client))
            .collect();
        for id in clients {
            if let Some(client) = self.client_mut(id) {
                client.pid = Some(pid);
            }
        }
    }
}
