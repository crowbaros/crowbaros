use fulcrum_wire::protocol::wayland::wl_keyboard;

use crate::{
    State,
    model::{human_holds::HumanInput, identity_check::Chord, shares::InputSource},
    seat::{
        ALT, CTRL, ENTER, KEY_0, KEY_1, KEY_9, KEY_A, KEY_B, KEY_C, KEY_DOWN, KEY_E, KEY_ESC, KEY_F, KEY_L, KEY_LEFT,
        KEY_M, KEY_PRINT, KEY_Q, KEY_R, KEY_RIGHT, KEY_S, KEY_SPACE, KEY_T, KEY_UP, KEY_W, MODIFIERS, SHIFT, SUPER,
        media_key_event,
    },
};

fn appearance_shortcut(key: u32) -> Option<&'static str> {
    match key {
        KEY_T => Some("theme_switcher"),
        KEY_B => Some("background_switcher"),
        KEY_A => Some("appearance_settings"),
        _ => None,
    }
}

impl State {
    /// Every key from every backend enters here: the evdev code, whether it
    /// went down, and the time in milliseconds.
    ///
    /// Every chord with Super belongs to the compositor and is never sent to
    /// a client: a key pressed while Super is held is taken here,
    /// with its release. Super is the physical key, whatever the keymap
    /// says.
    pub fn handle_key(&mut self, key: u32, pressed: bool, time: u32) {
        self.handle_key_from(InputSource::Human, key, pressed, time);
    }

    /// Like [`State::handle_key`], tagging whether the event came from a real
    /// human input device or synthetic Agent input.
    pub fn handle_key_from(&mut self, source: InputSource, key: u32, pressed: bool, time: u32) {
        if source == InputSource::Human {
            crate::timing::note_input();
            let waking = self.key_or_button_seen(pressed) || self.seat.any_key_withheld(&MODIFIERS);
            if MODIFIERS.contains(&key) {
                self.seat.physical_modifier(key, pressed);
            }
            if pressed && waking {
                self.seat.clear_super_alone();
                if self.seat.withhold_key(key)
                    && key == KEY_ESC
                    && self.seat.physical_modifier_held(&SUPER)
                    && !self.locked()
                {
                    self.trigger_global_stop_from_key();
                }
                return;
            }
            // Record human key release before any early return below can drop it.
            if !pressed {
                self.note_human_release(HumanInput::Key(key));
                self.note_person_key_up(key);
            }
        }
        // Track solitary Super press/release to trigger the shell launcher.
        if SUPER.contains(&key) {
            if pressed {
                self.seat.super_pressed();
            } else {
                self.seat.reset_scale_scroll();
                self.flush_pending_layout_persist();
                if self.seat.take_super_alone() && !self.locked() && !self.ask_takes_keyboard() {
                    self.control_event("launcher");
                }
            }
        } else if pressed {
            self.seat.clear_super_alone();
        }
        if !pressed && self.seat.release_withheld_key(key) {
            return;
        }
        // Trusted asks capture all real human keyboard input exclusively without leaking keys underneath.
        let held = |keys: &[u32; 2]| self.seat.any_key_held(keys);
        // Let Super chords through over a thread ask so the human can dismiss or switch away from the Agent surface.
        let thread_ask_lets_super = self.ask_is_threads() && held(&SUPER) && !MODIFIERS.contains(&key);
        if self.ask_takes_keyboard() && !thread_ask_lets_super {
            if source != InputSource::Human {
                return;
            }
            if !pressed {
                // Process key releases during an ask in seat/keymap state so keys do not stick afterward.
                self.seat.release_held_key_during_ask(key);
                return;
            }
            if self.identity_check_shows() {
                self.identity_check_takes_key(key);
                return;
            }
            if pressed && ENTER.contains(&key) && held(&CTRL) && held(&ALT) {
                self.seat.withhold_key(key);
                self.ask_try_confirm();
                return;
            }
            let super_held = held(&SUPER);
            if pressed && super_held && key == KEY_ESC {
                self.seat.withhold_key(key);
                self.trigger_global_stop_from_key();
                return;
            }
            if pressed && key == KEY_ESC && !super_held {
                self.seat.withhold_key(key);
                self.ask_refuse();
                return;
            }
            if pressed && !super_held && !held(&CTRL) && !held(&ALT) && self.ask_handle_scroll_key(key) {
                self.seat.withhold_key(key);
                return;
            }
            if MODIFIERS.contains(&key) {
                self.seat.press_modifier_during_ask(key);
                return;
            }
            self.seat.withhold_key(key);
            return;
        }
        if pressed
            && held(&SUPER)
            && held(&SHIFT)
            && !held(&CTRL)
            && !held(&ALT)
            && let Some(event) = appearance_shortcut(key)
        {
            if self.seat.withhold_key(key) && !self.locked() && !self.ask_live() {
                self.control_event(event);
            }
            return;
        }
        if pressed && key == KEY_R && held(&SUPER) && held(&CTRL) && held(&SHIFT) && !held(&ALT) {
            if self.seat.withhold_key(key)
                && source == InputSource::Human
                && !self.locked()
                && !self.ask_live()
                && [SUPER, CTRL, SHIFT]
                    .iter()
                    .all(|keys| self.seat.physical_modifier_held(keys))
                && !self.seat.physical_modifier_held(&ALT)
            {
                self.set_theme_colors(Self::DEFAULT_THEME_COLORS);
                self.control_event("reset_appearance");
            }
            return;
        }
        let edit_last = ((key == KEY_PRINT && !held(&SUPER)) || (key == KEY_E && held(&SUPER)))
            && held(&SHIFT)
            && !held(&CTRL)
            && !held(&ALT);
        let recording = key == KEY_PRINT && held(&SUPER) && !held(&CTRL) && !held(&ALT);
        let menu = recording && held(&SHIFT);
        if pressed
            && (edit_last
                || key == KEY_PRINT
                || (key == KEY_S && held(&SUPER) && held(&SHIFT))
                || (key == KEY_C && held(&SUPER) && held(&CTRL) && held(&ALT) && !held(&SHIFT)))
        {
            if self.seat.withhold_key(key) && source == InputSource::Human && !self.locked() {
                self.control_event(if edit_last {
                    "edit_last_screenshot"
                } else if menu {
                    "recording_menu"
                } else if recording {
                    "record_screen"
                } else {
                    "screenshot"
                });
            }
            return;
        }
        // Swallow Ctrl+Alt+Enter even without an ask so it never leaks to clients or prematurely confirms a thread ask.
        if pressed && ENTER.contains(&key) && held(&CTRL) && held(&ALT) {
            self.seat.withhold_key(key);
            return;
        }
        // Intercept hardware media and brightness keys for the shell OSD without leaking to focused clients.
        if pressed && let Some(event) = media_key_event(key) {
            self.seat.withhold_key(key);
            if !self.locked() {
                self.control_event(event);
            }
            return;
        }
        let super_held = self.seat.any_key_held(&SUPER);
        if pressed && super_held && !MODIFIERS.contains(&key) {
            self.seat.withhold_key(key);
            // While locked, the chord is taken and does nothing.
            if !self.locked() {
                let shift = self.seat.any_key_held(&SHIFT);
                self.compositor_key(key, shift);
            }
            return;
        }
        let changed = self.seat.update_key(key, pressed);
        let is_modifier = MODIFIERS.contains(&key);
        let Some(focus) = self.seat.keyboard_focus() else {
            self.note_seat_input(source, None, pressed, is_modifier);
            return;
        };
        if source == InputSource::Human {
            if pressed && !SUPER.contains(&key) && !super_held {
                self.note_human_window_press(focus, Some(HumanInput::Key(key)));
                // Record keys delivered to a window or shell layer as typing.
                self.note_person_typed(key);
            }
            self.ensure_human_keyboard_focus(focus);
        }
        self.note_seat_input(source, Some(focus), pressed, is_modifier);
        let Some(client_id) = self.surface(focus).map(|surface| surface.client) else {
            return;
        };
        let serial = self.next_serial();
        if source == InputSource::Human {
            self.record_human_serial(serial);
        }
        let modifiers = self.seat.modifiers();
        let state = if pressed {
            wl_keyboard::key_state::PRESSED
        } else {
            wl_keyboard::key_state::RELEASED
        };
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.client_mut(client_id) {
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

    fn identity_check_takes_key(&mut self, key: u32) {
        if MODIFIERS.contains(&key) {
            self.seat.press_modifier_during_ask(key);
            return;
        }
        let super_held = self.seat.any_key_held(&SUPER);
        let ctrl = self.seat.any_key_held(&CTRL);
        if super_held && key == KEY_ESC {
            self.seat.withhold_key(key);
            self.trigger_global_stop_from_key();
            return;
        }
        if !super_held {
            let chord = match (ctrl, self.seat.any_key_held(&[ALT[0]])) {
                (false, false) => Chord::Plain,
                (true, false) => Chord::Ctrl,
                _ => Chord::Other,
            };
            self.identity_check_key(key, chord);
        }
        self.seat.press_key_over_card(key);
    }

    pub(crate) fn close_focused_window(&mut self) {
        if let Some(window) = self.focused_window() {
            self.close_toplevel(window);
        }
    }

    pub(crate) fn minimize_focused_window(&mut self) {
        if let Some(window) = self.focused_window() {
            self.minimize_window(window);
        }
    }

    pub(crate) fn step_down_focused_window(&mut self) {
        let Some(window) = self.focused_window() else {
            return;
        };
        if self.mode_of(window) == crate::model::modes::Mode::Floating {
            self.minimize_window(window);
        } else {
            self.set_mode(window, crate::model::modes::Mode::Floating);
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
    /// | Super+Down | Restores a maximized, snapped, or fullscreen window to floating, or minimizes a floating window |
    /// | Super+M | Minimizes the window with the keyboard |
    /// | Super+L | The summon gesture: tells the shell (see `agent.rs`) |
    /// | Super+Print | Asks the shell to start or stop a screen recording (see `handle_key_from`) |
    /// | Super+Shift+Print | Asks the shell for the menu of the recording that runs |
    /// | Super+Enter | Asks the shell to open the person's default terminal |
    /// | Super+Shift+Enter | Asks the shell for a new window of the person's default browser |
    /// | Super+Q | Quotes the focused window's selection or clipboard into the Agent's surface |
    /// | Super+V | Toggles the shell clipboard history |
    /// | Super+. | Toggles the shell character picker |
    /// | Super+Space | Asks the shell for its launcher |
    /// | Super+Escape | Stops all Agent input across every window and tells the shell (`stop_agent`) |
    ///
    /// Super tapped alone, pressed and let go with nothing else between,
    /// asks the shell for its launcher (see `handle_key`). Every other chord
    /// with Super is taken and does nothing yet.
    pub(crate) fn compositor_key(&mut self, key: u32, shift: bool) {
        use crate::model::modes::Mode;
        if ENTER.contains(&key) {
            return self.control_event(if shift { "browser" } else { "terminal" });
        }
        match key {
            KEY_ESC => return self.trigger_global_stop_from_key(),
            KEY_L => return self.summon(),
            KEY_Q => return self.quote_selection(),
            KEY_SPACE => return self.control_event("launcher"),
            KEY_W => return self.close_focused_window(),
            47 => return self.control_event("clipboard"),  // Super+V
            52 => return self.control_event("characters"), // Super+.
            KEY_UP => return self.toggle_mode(Mode::Maximized),
            KEY_F => return self.toggle_mode(Mode::Fullscreen),
            KEY_LEFT => return self.toggle_mode(Mode::Left),
            KEY_RIGHT => return self.toggle_mode(Mode::Right),
            KEY_DOWN => return self.step_down_focused_window(),
            KEY_M => return self.minimize_focused_window(),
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
