use crate::{State, model::ids::SurfaceId};

impl State {
    /// The surface that has the keyboard.
    pub(crate) fn keyboard_focus_surface(&self) -> Option<SurfaceId> {
        self.seat.keyboard_focus
    }

    /// Changes the desktop's focus. While locked, only a lock screen may
    /// take focus, without changing the desktop's focus underneath it.
    pub(crate) fn set_keyboard_focus(&mut self, surface: Option<SurfaceId>) {
        let lock_screen = surface.is_some_and(|surface| self.is_lock_screen(surface));
        if self.locked() {
            if lock_screen {
                self.apply_keyboard_focus(surface);
            }
        } else if !lock_screen {
            self.note_focus_for_agent(surface);
            self.seat.desktop_keyboard_focus = surface;
            self.record_keyboard_history(surface);
            self.refresh_keyboard_focus();
        }
    }

    /// Remembers a regular window that took the desktop keyboard so closing a
    /// later window can return the keyboard to it. The Agent's surface is
    /// tracked separately in `agent.rs`.
    fn record_keyboard_history(&mut self, surface: Option<SurfaceId>) {
        let Some(surface) = surface else {
            return;
        };
        let Some(window) = self.toplevel_of(self.root_of(surface)) else {
            return;
        };
        if !self.windows.iter().any(|w| w.surface == window) || self.is_agent_window(window) {
            return;
        }
        self.seat.keyboard_history.retain(|id| *id != window);
        self.seat.keyboard_history.push(window);
    }

    /// The most recent window that held the desktop keyboard and is still
    /// shown on the workspace in view, belonging to a live client.
    fn previous_focused_window(&self) -> Option<SurfaceId> {
        self.seat.keyboard_history.iter().rev().copied().find(|surface| {
            self.window_is_shown(*surface)
                && self
                    .surfaces
                    .get(surface)
                    .is_some_and(|s| self.clients.contains_key(&s.client))
        })
    }

    /// A lock screen or exclusive layer takes the keyboard over the desktop.
    /// While an ask is open on the unlocked desktop no client has it: the
    /// client that had it hears `leave`, so no key it held repeats or sticks,
    /// and has it back, with the keys still held, when the ask ends.
    pub(crate) fn refresh_keyboard_focus(&mut self) {
        let focus = if self.locked() {
            self.lock_screen()
        } else if self.ask_takes_keyboard() {
            None
        } else {
            self.exclusive_layer_keyboard_focus()
                .or(self.seat.desktop_keyboard_focus)
        };
        self.apply_keyboard_focus(focus);
    }

    /// The client losing the keyboard hears `leave`. The one gaining it
    /// hears `enter` with the held keys. A toplevel's activated state follows.
    fn apply_keyboard_focus(&mut self, surface: Option<SurfaceId>) {
        let old = self.seat.keyboard_focus;
        if old == surface {
            return;
        }
        self.seat.keyboard_focus = surface;
        // A window with the keyboard wants no attention.
        if let Some(root) = surface.map(|focus| self.root_of(focus))
            && let Some(window) = self.windows.iter_mut().find(|window| window.surface == root)
        {
            window.attention = false;
        }
        if let Some(old) = old
            && let Some(client_id) = self.surfaces.get(&old).map(|s| s.client)
            && matches!(
                self.agent_input.client_keyboard_focus.get(&client_id),
                Some((entered, crate::model::agent_input::FocusHolder::Human)) if *entered == old
            )
        {
            self.leave_client_keyboard(client_id);
        }
        if let Some(new) = surface {
            self.ensure_human_keyboard_focus(new);
        }
        for changed in [old, surface].into_iter().flatten() {
            if self
                .xdg
                .get(&changed)
                .is_some_and(|xdg| xdg.mapped && matches!(xdg.role, crate::model::xdg::XdgRole::Toplevel { .. }))
            {
                self.configure(changed);
                self.queue_redraw_for(changed);
            }
        }
    }

    /// A surface that is going away gives up the keyboard and the pointer.
    pub(crate) fn drop_focus_from(&mut self, surface: SurfaceId) {
        self.drop_focus(surface, false);
    }

    /// A window that is going away gives up the keyboard and the pointer,
    /// returning the desktop keyboard to the window that had it before if it
    /// is still on the workspace in view.
    pub(crate) fn drop_window_focus_from(&mut self, surface: SurfaceId) {
        self.drop_focus(surface, true);
    }

    fn drop_focus(&mut self, surface: SurfaceId, restore_window: bool) {
        self.seat.keyboard_history.retain(|id| *id != surface);
        if self.seat.desktop_keyboard_focus == Some(surface) {
            self.seat.desktop_keyboard_focus = if restore_window {
                self.previous_focused_window()
            } else {
                None
            };
        }
        if self.seat.keyboard_focus == Some(surface) {
            self.refresh_keyboard_focus();
        }
        if self.seat.pointer_focus.is_some_and(|(focus, _)| focus == surface) {
            self.seat.pointer_focus = None;
        }
        self.agent_input_surface_removed(surface);
    }

    /// The keys and buttons the seat holds as down, for tests.
    #[doc(hidden)]
    pub fn held_keys_and_buttons(&self) -> (Vec<u32>, Vec<u32>) {
        (self.seat.keys.clone(), self.seat.buttons.clone())
    }

    /// The window that has the keyboard, directly or through a subsurface
    /// or popup.
    pub(crate) fn focused_window(&self) -> Option<SurfaceId> {
        let focus = self.seat.keyboard_focus?;
        self.toplevel_of(self.root_of(focus))
            .filter(|toplevel| self.windows.iter().any(|window| window.surface == *toplevel))
    }
}
