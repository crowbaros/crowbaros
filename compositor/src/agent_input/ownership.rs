use super::*;
use crate::{
    State,
    model::{
        agent_input::FocusHolder,
        ids::{SurfaceId, parse_window_id},
        shares::UseAuthorization,
    },
};

impl State {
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
        if self.agent_input.is_stopped() {
            return Err(("stopped", "the person stopped the Agent's hands".into()));
        }
        let Some(window_idx) = self
            .windows
            .iter()
            .position(|w| w.surface == surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "no such window".into()));
        };
        if self.only_the_person_uses(surface) {
            return Err((PERSON_ONLY.0, PERSON_ONLY.1.into()));
        }
        if self.must_ask_its_program(thread, surface) {
            if check_human_hold && self.person_stepped_in_to(thread, surface) {
                return Err((STEPPED_IN.0, STEPPED_IN.1.into()));
            }
            return Err((PROGRAM_NOT_TOLD.0, PROGRAM_NOT_TOLD.1.into()));
        }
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
            return Err((STEPPED_IN.0, STEPPED_IN.1.into()));
        }
        if let Some(owner) = self.agent_input.window_owner(surface).cloned()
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

    pub(crate) fn window_to_ask_about(&self, thread: &str, window: SurfaceId) -> Option<SurfaceId> {
        let ask = self.windows.iter().any(|known| known.surface == window)
            && !self.agent_input.is_stopped()
            && !self.locked_for(thread, window)
            && self.must_ask_its_program(thread, window);
        ask.then_some(window)
    }

    pub(crate) fn person_stepped_in_to(&mut self, thread: &str, window: SurfaceId) -> bool {
        self.authorize_window_use(thread, window) != UseAuthorization::Denied
            && self
                .app_surface_process_key(window)
                .is_some_and(|pkey| self.is_process_held_by_human(pkey))
    }

    pub(super) fn why_denied<'a>(&self, window: SurfaceId, otherwise: &'a str) -> (&'static str, &'a str) {
        if self.only_the_person_uses(window) {
            PERSON_ONLY
        } else {
            ("not_shared", otherwise)
        }
    }

    /// Releases any pointer buttons currently held down by `thread` (from
    /// `pointer_button(pressed)`), optionally filtered to a single window, so
    /// cancellation paths never leave a target app with a stuck button.
    pub(super) fn release_held_agent_buttons(&mut self, thread: &str, window_filter: Option<SurfaceId>) {
        let buttons = self.agent_input.take_thread_held_buttons(thread, window_filter);
        for (win, button) in buttons {
            if let Some(client_id) = self.surface(win).map(|s| s.client) {
                self.send_agent_pointer_button(thread, client_id, button, false);
            }
        }
    }

    /// Releases the keys a thread's virtual keyboard holds down, optionally
    /// in one window, as [`Self::release_held_agent_buttons`] does buttons.
    pub(super) fn release_held_agent_keys(&mut self, thread: &str, window_filter: Option<SurfaceId>) {
        let keys = self.agent_input.take_thread_held_keys(thread, window_filter);
        for (win, key) in keys {
            let Some(client_id) = self.surface(win).map(|s| s.client) else {
                continue;
            };
            if self.agent_input.client_has_agent_keyboard_focus(client_id, win, thread) {
                self.send_raw_agent_key(thread, client_id, key, false);
            }
        }
    }

    pub(super) fn release_window_ownership(&mut self, surface: SurfaceId) {
        let Some(thread) = self.agent_input.release_window(surface) else {
            return;
        };
        if self
            .agent_input
            .thread(&thread)
            .is_some_and(|st| st.active_drag.as_ref().is_some_and(|d| d.window == surface))
        {
            self.cancel_agent_drag(&thread);
        }
        self.release_held_agent_buttons(&thread, Some(surface));
        self.release_held_agent_keys(&thread, Some(surface));
        let clear_press = self
            .agent_input
            .thread(&thread)
            .and_then(|st| st.drag_press)
            .is_some_and(|(orig, _)| {
                let root = self.root_of(orig);
                self.toplevel_of(root).unwrap_or(root) == surface
            });
        self.agent_input
            .clear_thread_window_state(&thread, surface, clear_press);
        if let Some(client_id) = self.surface(surface).map(|s| s.client) {
            if self
                .agent_input
                .client_has_agent_keyboard_focus(client_id, surface, &thread)
            {
                self.leave_client_keyboard(client_id);
                // Reset any virtual keymap back to the person's.
                self.ensure_client_keymap(client_id, None);
                if let Some(human_focus) = self.keyboard_focus_surface()
                    && self.surface(human_focus).is_some_and(|s| s.client == client_id)
                {
                    self.ensure_human_keyboard_focus(human_focus);
                }
            }
            if let Some((s, FocusHolder::Agent(t))) = self.agent_input.pointer_focus(client_id).cloned() {
                let root = self.root_of(s);
                let top = self.toplevel_of(root).unwrap_or(root);
                if top == surface && t == thread {
                    self.leave_client_pointer(client_id);
                }
            }
            if matches!(
                self.agent_input.selection_holder(client_id),
                Some(FocusHolder::Agent(t)) if t == &thread
            ) {
                if self.keyboard_client() == Some(client_id) {
                    self.ensure_human_selection_offer(client_id);
                } else {
                    self.agent_input.remove_selection_holder(client_id);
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
        let prev = self.agent_input.claim_window(surface, thread);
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
    /// is locked.
    pub(crate) fn locked_for(&self, thread: &str, surface: SurfaceId) -> bool {
        self.locked() && !self.thread_owns_window(thread, surface)
    }

    /// Gives every client with a window titled `title` the peer process ID
    /// `pid` (for tests: in-process test clients all share the test's own
    /// PID, which Fulcrum groups by connection instead).
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_peer_pid_of_window(&mut self, title: &str, pid: u32) {
        let clients: Vec<crate::model::ids::ClientId> = self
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
