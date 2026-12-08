use fulcrum_wire::protocol::wayland::wl_keyboard;

use super::{
    ALT, CTRL, ENTER, KEY_0, KEY_1, KEY_9, KEY_DOWN, KEY_ESC, KEY_F, KEY_L, KEY_LEFT, KEY_PRINT, KEY_RIGHT, KEY_S,
    KEY_SPACE, KEY_UP, KEY_W, MODIFIERS, SHIFT, SUPER, media_key_event,
};
use crate::{
    State,
    model::{agent_input::HumanInput, ids::SurfaceId, shares::InputSource},
};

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

    /// Every key from every backend enters here: the evdev code, whether it
    /// went down, and the time in milliseconds.
    ///
    /// Every chord with Super belongs to the compositor and is never sent to
    /// a client (ADR 0020): a key pressed while Super is held is taken here,
    /// with its release. Super is the physical key, whatever the keymap
    /// says.
    pub fn handle_key(&mut self, key: u32, pressed: bool, time: u32) {
        self.handle_key_from(InputSource::Human, key, pressed, time);
    }

    /// Like [`State::handle_key`], tagging whether the event came from a real
    /// human input device or synthetic Agent input (ADR 0044).
    pub fn handle_key_from(&mut self, source: InputSource, key: u32, pressed: bool, time: u32) {
        if source == InputSource::Human {
            self.input_seen();
            // Record human key release before any early return below can drop it.
            if !pressed {
                self.note_human_release(HumanInput::Key(key));
                self.note_person_key_up(key);
            }
        }
        // Track solitary Super press/release to trigger the shell launcher.
        if SUPER.contains(&key) {
            if pressed {
                self.seat.super_alone = self.seat.keys.is_empty() && self.seat.buttons.is_empty();
            } else if std::mem::take(&mut self.seat.super_alone) && !self.locked() && !self.ask_takes_keyboard() {
                self.control_event("launcher");
            }
        } else if pressed {
            self.seat.super_alone = false;
        }
        if !pressed && self.seat.withheld.contains(&key) {
            self.seat.withheld.retain(|held| *held != key);
            return;
        }
        // Trusted asks capture all real human keyboard input exclusively without leaking keys underneath (ADR 0054).
        let held = |keys: &[u32; 2]| self.seat.keys.iter().any(|held| keys.contains(held));
        // Let Super chords through over a thread ask so the human can dismiss or switch away from the Agent surface.
        let thread_ask_lets_super = self.ask_is_threads() && held(&SUPER) && !MODIFIERS.contains(&key);
        if self.ask_takes_keyboard() && !thread_ask_lets_super {
            if source != InputSource::Human {
                return;
            }
            if !pressed {
                // Process key releases during an ask in seat/keymap state so keys do not stick afterward.
                if self.seat.keys.contains(&key) {
                    self.seat.keys.retain(|held| *held != key);
                    if let Some(keyboard) = self.seat.keyboard.as_mut() {
                        keyboard.update(key + 8, false);
                    }
                }
                return;
            }
            if pressed && ENTER.contains(&key) && held(&CTRL) && held(&ALT) {
                if !self.seat.withheld.contains(&key) {
                    self.seat.withheld.push(key);
                }
                self.ask_try_confirm();
                return;
            }
            let super_held = held(&SUPER);
            if pressed && super_held && key == KEY_L {
                if !self.seat.withheld.contains(&key) {
                    self.seat.withheld.push(key);
                }
                self.lock("key");
                return;
            }
            if pressed && super_held && key == KEY_ESC {
                if !self.seat.withheld.contains(&key) {
                    self.seat.withheld.push(key);
                }
                self.trigger_global_stop_from_key();
                return;
            }
            if pressed && key == KEY_ESC && !super_held {
                if !self.seat.withheld.contains(&key) {
                    self.seat.withheld.push(key);
                }
                self.ask_refuse();
                return;
            }
            if pressed && !super_held && !held(&CTRL) && !held(&ALT) && self.ask_handle_scroll_key(key) {
                if !self.seat.withheld.contains(&key) {
                    self.seat.withheld.push(key);
                }
                return;
            }
            if MODIFIERS.contains(&key) {
                if !self.seat.keys.contains(&key) {
                    self.seat.keys.push(key);
                }
                if let Some(keyboard) = self.seat.keyboard.as_mut() {
                    keyboard.update(key + 8, true);
                }
                return;
            }
            if !self.seat.withheld.contains(&key) {
                self.seat.withheld.push(key);
            }
            return;
        }
        if pressed && (key == KEY_PRINT || (key == KEY_S && held(&SUPER) && held(&SHIFT))) {
            if !self.seat.withheld.contains(&key) {
                self.seat.withheld.push(key);
                if source == InputSource::Human && !self.locked() {
                    self.control_event("screenshot");
                }
            }
            return;
        }
        // Swallow Ctrl+Alt+Enter even without an ask so it never leaks to clients or prematurely confirms a thread ask.
        if pressed && ENTER.contains(&key) && held(&CTRL) && held(&ALT) {
            if !self.seat.withheld.contains(&key) {
                self.seat.withheld.push(key);
            }
            return;
        }
        // Intercept hardware media and brightness keys for the shell OSD without leaking to focused clients.
        if pressed && let Some(event) = media_key_event(key) {
            if !self.seat.withheld.contains(&key) {
                self.seat.withheld.push(key);
            }
            if !self.locked() {
                self.control_event(event);
            }
            return;
        }
        let super_held = self.seat.keys.iter().any(|held| SUPER.contains(held));
        if pressed && super_held && !MODIFIERS.contains(&key) {
            if !self.seat.withheld.contains(&key) {
                self.seat.withheld.push(key);
            }
            // While locked, the chord is taken and does nothing.
            if !self.locked() {
                let shift = self.seat.keys.iter().any(|held| SHIFT.contains(held));
                self.compositor_key(key, shift);
            }
            return;
        }
        if pressed {
            if !self.seat.keys.contains(&key) {
                self.seat.keys.push(key);
            }
        } else {
            self.seat.keys.retain(|held| *held != key);
        }
        let changed = self
            .seat
            .keyboard
            .as_mut()
            .is_some_and(|keyboard| keyboard.update(key + 8, pressed));
        let is_modifier = MODIFIERS.contains(&key);
        let Some(focus) = self.seat.keyboard_focus else {
            self.note_seat_input(source, None, pressed, is_modifier);
            return;
        };
        if source == InputSource::Human {
            if pressed && !SUPER.contains(&key) && !super_held {
                self.note_human_window_press(focus, Some(HumanInput::Key(key)));
                // Record keys delivered to a window or shell layer as typing (ADR 0057).
                self.note_person_typed(key);
            }
            self.ensure_human_keyboard_focus(focus);
        }
        self.note_seat_input(source, Some(focus), pressed, is_modifier);
        let Some(client_id) = self.surfaces.get(&focus).map(|surface| surface.client) else {
            return;
        };
        let serial = self.next_serial();
        if source == InputSource::Human {
            self.agent_input.record_human_serial(serial);
        }
        let modifiers = self.seat.modifiers();
        let state = if pressed {
            wl_keyboard::key_state::PRESSED
        } else {
            wl_keyboard::key_state::RELEASED
        };
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Key {
                        serial,
                        time,
                        key,
                        state,
                    },
                );
                if changed {
                    client.send(
                        keyboard,
                        wl_keyboard::Event::Modifiers {
                            serial,
                            mods_depressed: modifiers.depressed,
                            mods_latched: modifiers.latched,
                            mods_locked: modifiers.locked,
                            group: modifiers.group,
                        },
                    );
                }
            }
        }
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

    fn close_focused_window(&mut self) {
        if let Some(window) = self.focused_window() {
            self.close_toplevel(window);
        }
    }

    /// A chord with Super: one of the compositor's keys.
    ///
    /// | Chord | What it does |
    /// | --- | --- |
    /// | Super+1 to Super+9 | Shows that workspace |
    /// | Super+Shift+1 to Super+Shift+9 | Moves the window with the keyboard there |
    /// | Super+W, with or without another modifier | Asks the window with the keyboard to close |
    /// | Super+Up | Maximizes the window with the keyboard, or restores it |
    /// | Super+F | Makes it fullscreen, or restores it |
    /// | Super+Left, Super+Right | Snaps it to that half, or restores it |
    /// | Super+Down | Restores it |
    /// | Super+L | Locks the desktop |
    /// | Super+V | Toggles the shell clipboard history |
    /// | Super+. | Toggles the shell character picker |
    /// | Super+Space | The summon gesture: tells the shell (see `agent.rs`) |
    /// | Super+Escape | Stops all Agent input across every window and tells the shell (`stop_agent`) |
    ///
    /// Super tapped alone, pressed and let go with nothing else between,
    /// asks the shell for its launcher (see `handle_key`). Every other chord
    /// with Super is taken and does nothing yet.
    fn compositor_key(&mut self, key: u32, shift: bool) {
        use crate::model::modes::Mode;
        match key {
            KEY_ESC => return self.trigger_global_stop_from_key(),
            KEY_L => return self.lock("key"),
            KEY_SPACE => return self.summon(),
            KEY_W => return self.close_focused_window(),
            47 => return self.control_event("clipboard"),  // Super+V
            52 => return self.control_event("characters"), // Super+.
            KEY_UP => return self.toggle_mode(Mode::Maximized),
            KEY_F => return self.toggle_mode(Mode::Fullscreen),
            KEY_LEFT => return self.toggle_mode(Mode::Left),
            KEY_RIGHT => return self.toggle_mode(Mode::Right),
            KEY_DOWN => return self.toggle_mode(Mode::Floating),
            _ => {}
        }
        if key == KEY_0 {
            if shift && let Some(window) = self.focused_window() {
                let _ = self.return_window(window);
            }
            return;
        }
        if !(KEY_1..=KEY_9).contains(&key) {
            return;
        }
        let workspace = key - KEY_1 + 1;
        if !shift {
            self.show_workspace(workspace);
            return;
        }
        if let Some(window) = self.focused_window() {
            self.move_to_workspace(window, workspace);
        }
    }
}
