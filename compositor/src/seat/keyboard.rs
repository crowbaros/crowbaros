use crate::{State, model::ids::SurfaceId};

impl State {
    /// Changes the desktop's focus. While locked, only a lock surface that
    /// asks for every key may take focus, without changing the desktop's focus
    /// underneath it.
    pub(crate) fn set_keyboard_focus(&mut self, surface: Option<SurfaceId>) {
        if self.locked() {
            if surface.is_some_and(|surface| self.lock_surfaces_that_ask().any(|asks| asks == surface)) {
                self.apply_keyboard_focus(surface);
            }
        } else if !surface.is_some_and(|surface| self.is_lock_screen(surface)) {
            let agent = self.agent_surface();
            self.agent
                .keyboard_goes_to(surface, agent, self.seat.desktop_keyboard_focus());
            self.seat.set_desktop_keyboard_focus(surface);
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
        if !self.window_stack().iter().any(|w| w.surface == window) || self.is_agent_window(window) {
            return;
        }
        self.seat.record_keyboard_history(window);
    }

    /// The most recent window that held the desktop keyboard and is still
    /// shown on the workspace in view, belonging to a live client.
    fn previous_focused_window(&self) -> Option<SurfaceId> {
        self.seat.keyboard_history_rev().find(|surface| {
            self.window_is_shown(*surface)
                && self
                    .surface(*surface)
                    .is_some_and(|s| self.clients.contains_key(&s.client))
        })
    }

    fn previous_focused_window_on(&self, workspace: u32) -> Option<SurfaceId> {
        self.seat.keyboard_history_rev().find(|surface| {
            self.workspace_of(*surface) == Some(workspace)
                && self.window_is_shown(*surface)
                && self
                    .surface(*surface)
                    .is_some_and(|s| self.clients.contains_key(&s.client))
        })
    }

    /// A lock screen or exclusive layer takes the keyboard over the desktop.
    /// While an ask is open on the unlocked desktop no client has it: the
    /// client that had it hears `leave`, so no key it held repeats or sticks,
    /// and has it back, with the keys still held, when the ask ends.
    pub(crate) fn refresh_keyboard_focus(&mut self) {
        let focus = if self.locked() {
            self.lock_screen_with_keys()
        } else if self.ask_takes_keyboard() {
            None
        } else {
            self.exclusive_layer_keyboard_focus()
                .or(self.seat.desktop_keyboard_focus())
        };
        self.apply_keyboard_focus(focus);
    }

    /// The client losing the keyboard hears `leave`. The one gaining it
    /// hears `enter` with the held keys. A toplevel's activated state follows.
    fn apply_keyboard_focus(&mut self, surface: Option<SurfaceId>) {
        let old = self.seat.keyboard_focus();
        if old == surface {
            return;
        }
        self.seat.set_keyboard_focus(surface);
        // A window with the keyboard wants no attention.
        if let Some(root) = surface.map(|focus| self.root_of(focus))
            && let Some(window) = self.window_mut(root)
        {
            window.attention = false;
        }
        if let Some(old) = old
            && let Some(client_id) = self.surface(old).map(|s| s.client)
            && self.agent_input.client_has_human_keyboard_focus(client_id, old)
        {
            self.leave_client_keyboard(client_id);
        }
        if let Some(new) = surface {
            self.ensure_human_keyboard_focus(new);
        }
        for changed in [old, surface].into_iter().flatten() {
            if let Some(window) = self.toplevel_of(self.root_of(changed)) {
                self.queue_redraw_for_frame(window);
            }
            if let Some(xdg) = self.xdg_surface(changed)
                && xdg.mapped
                && matches!(xdg.role, crate::model::xdg::XdgRole::Toplevel { .. })
            {
                let activated = self.seat.keyboard_focus() == Some(changed);
                if xdg.sent_activated != Some(activated) {
                    self.configure(changed);
                }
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

    pub(crate) fn focus_after_minimize(&mut self, hidden: &[SurfaceId]) -> Option<SurfaceId> {
        let target = self
            .seat
            .desktop_keyboard_focus()
            .and_then(|focus| self.window_of_focus(focus))
            .filter(|window| hidden.contains(window))?;
        let workspace = self.workspace_of(target);
        let old = self.seat.keyboard_focus();
        let next = workspace.and_then(|ws| self.previous_focused_window_on(ws));
        let agent = self.agent_surface();
        self.agent
            .keyboard_goes_to(next, agent, self.seat.desktop_keyboard_focus());
        self.seat.set_desktop_keyboard_focus(next);
        self.record_keyboard_history(next);
        self.refresh_keyboard_focus();
        old.filter(|surface| hidden.contains(surface) && self.seat.keyboard_focus() != Some(*surface))
    }

    fn drop_focus(&mut self, surface: SurfaceId, restore_window: bool) {
        self.seat.remove_from_keyboard_history(surface);
        if self.seat.desktop_keyboard_focus() == Some(surface) {
            let next = if restore_window {
                self.previous_focused_window()
            } else {
                None
            };
            self.seat.set_desktop_keyboard_focus(next);
        }
        if self.seat.keyboard_focus() == Some(surface) {
            self.refresh_keyboard_focus();
        }
        if self.seat.pointer_focus().is_some_and(|(focus, _)| focus == surface) {
            self.leave_pointer_focus();
            self.reset_cursor();
        }
        self.agent_input_surface_removed(surface);
    }

    /// The keys and buttons the seat holds as down, for tests.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn held_keys_and_buttons(&self) -> (Vec<u32>, Vec<u32>) {
        self.seat.held_keys_and_buttons()
    }

    /// The window that has the keyboard, directly or through a subsurface
    /// or popup.
    pub(crate) fn focused_window(&self) -> Option<SurfaceId> {
        let focus = self.seat.keyboard_focus()?;
        self.toplevel_of(self.root_of(focus))
            .filter(|toplevel| self.window_stack().iter().any(|window| window.surface == *toplevel))
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        State,
        model::{
            modes::Mode,
            surface::{Current, Pending, Role, Surface},
            windows::Window,
            xdg::{ProgramKnown, ToplevelRequests, XdgRole, XdgSurface},
        },
    };

    fn test_surface(id: u64, object: u32, role: Role, parent: Option<u64>) -> Surface {
        Surface {
            client: 1,
            object,
            pending: Pending::default(),
            cached: None,
            current: Current::default(),
            role,
            parent,
            stack: vec![id],
            pending_stack: None,
            position: (0, 0),
            pending_position: None,
            sync: true,
            commits: 0,
            entered: Vec::new(),
            viewport: None,
            fractional_scale: None,
            fractional_sent: 0,
            kde_client_frame: None,
            syncobj: None,
            shown: Default::default(),
            first_counted_commit: None,
        }
    }

    #[test]
    fn focus_after_minimize_returns_none_when_subsurface_held_keyboard_focus() {
        let mut state = State::new().unwrap();
        let toplevel = 10;
        let sub = 11;
        state
            .surfaces
            .insert(toplevel, test_surface(toplevel, 2, Role::Toplevel, None));
        state
            .surfaces
            .insert(sub, test_surface(sub, 3, Role::Subsurface, Some(toplevel)));
        state.xdg.insert(
            toplevel,
            XdgSurface {
                client: 1,
                object: 4,
                wm_base: 1,
                role: XdgRole::Toplevel { object: 5 },
                toplevel: ToplevelRequests::default(),
                decoration: None,
                client_frame: false,
                drop_frame: false,
                configure_decoration: false,
                pending_geometry: None,
                geometry: None,
                sent: Vec::new(),
                configured: true,
                initial_commit: true,
                sent_activated: None,
                sent_mode: None,
                sent_size: None,
                mapped: true,
                program: ProgramKnown::Told,
            },
        );
        state.windows.push(Window {
            surface: toplevel,
            location: (48, 48),
            workspace: 1,
            mode: Mode::Floating,
            minimized: true,
            floating: None,
            restore: None,
            icon: state.frame_icon(""),
            icon_serial: 0,
            split: None,
            resize_anchor: None,
            fitted: None,
            requested: None,
            attention: false,
            thread: None,
        });
        state.seat.set_desktop_keyboard_focus(Some(sub));
        state.seat.set_keyboard_focus(Some(sub));

        assert_eq!(state.focus_after_minimize(&[toplevel]), None);
        assert_eq!(state.seat.keyboard_focus(), None);
        assert_eq!(state.seat.desktop_keyboard_focus(), None);
    }
}
