use fulcrum_wire::{Fixed, protocol::wayland::wl_pointer};

use crate::{
    State,
    model::{human_holds::HumanInput, layer::LayerSurface, shares::InputSource},
    seat::{BTN_LEFT, BTN_RIGHT, SUPER, pointer_speed_multiplier},
};

impl State {
    /// The pointer is now at this place on the desktop: it is kept on the
    /// outputs, its focus follows what is under it, and every output is
    /// looked at again for a backend that draws the pointer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pointer_moved(&mut self, x: f64, y: f64) {
        self.pointer_moved_at(x, y, self.start_time.elapsed().as_millis() as u32);
    }

    pub fn pointer_moved_at(&mut self, x: f64, y: f64, time: u32) {
        self.input_seen();
        let (x, y) = self.clamp_to_outputs(x, y);
        self.pointer = (x, y);
        if self.ask_is_threads() {
            self.ask_pointer_motion();
        }
        if self.ask_takes_pointer() {
            self.leave_pointer_focus();
            self.reset_cursor();
            self.ask_pointer_motion();
            self.queue_redraw_all();
            return;
        }
        if self.grab.is_some() {
            self.grab_motion();
        } else {
            self.update_pointer_focus(time);
        }
        self.queue_redraw_all();
    }

    /// Moves the pointer by a distance, as a mouse does.
    pub(crate) fn pointer_moved_by(&mut self, dx: f64, dy: f64, time: u32) {
        let scale = pointer_speed_multiplier(self.seat.input.pointer_speed);
        self.pointer_moved_at(self.pointer_at().0 + dx * scale, self.pointer_at().1 + dy * scale, time);
    }

    /// A pointer button went down or up: `button` is the evdev code. A press
    /// with no other button held gives the keyboard to what is under the
    /// pointer.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        self.pointer_button_from(InputSource::Human, button, pressed, time);
    }

    /// Like [`State::pointer_button`], tagging whether the button came from a
    /// real human pointer or synthetic Agent input (ADR 0044).
    pub fn pointer_button_from(&mut self, source: InputSource, button: u32, pressed: bool, time: u32) {
        if source == InputSource::Human {
            self.input_seen();
            // Record human button release before drag or grab early returns can drop it.
            if !pressed {
                self.note_human_release(HumanInput::Button(button));
            }
        }
        if pressed {
            self.seat.super_alone = false;
        }
        if self.ask_takes_pointer() {
            if source != InputSource::Human {
                return;
            }
            if pressed {
                if !self.seat.withheld_buttons.contains(&button) {
                    self.seat.withheld_buttons.push(button);
                }
            } else {
                // Drop pre-ask button releases locally because the client already received `leave`.
                self.seat.withheld_buttons.retain(|held| *held != button);
                self.seat.buttons.retain(|held| *held != button);
            }
            if pressed && self.ask_is_threads() {
                // Clicking a thread ask focuses the underlying Agent surface so the ask receives keyboard focus.
                self.ask_give_agent_surface_the_keyboard();
            }
            self.ask_pointer_button(button, pressed);
            return;
        }
        // Swallow post-ask releases for buttons pressed on the ask since no client saw the press.
        if !pressed && self.seat.withheld_buttons.contains(&button) {
            self.seat.withheld_buttons.retain(|held| *held != button);
            return;
        }
        if self.dragging() {
            // Look up the surface under the pointer during drags (focus is empty) and count drops as human window presses.
            if source == InputSource::Human
                && let Some((surface, _)) = self.surface_under(self.pointer_at().0, self.pointer_at().1)
            {
                self.note_human_window_press(surface, None);
            }
            if pressed {
                if !self.seat.buttons.contains(&button) {
                    self.seat.buttons.push(button);
                }
            } else {
                self.seat.buttons.retain(|held| *held != button);
                if self.seat.buttons.is_empty() {
                    self.drag_motion(time);
                    self.drop_drag();
                    self.update_pointer_focus(time);
                }
            }
            return;
        }
        if self.grab.is_some() {
            self.seat.buttons.retain(|held| *held != button);
            if !pressed {
                self.grab_button_released(button);
            }
            return;
        }
        if pressed && self.seat.buttons.is_empty() && self.seat.keys.iter().any(|held| SUPER.contains(held)) {
            let window = self
                .surface_under(self.pointer_at().0, self.pointer_at().1)
                .map(|(surface, _)| self.root_of(surface))
                .and_then(|root| self.toplevel_of(root))
                .filter(|toplevel| self.window_stack().iter().any(|window| window.surface == *toplevel));
            if let Some(window) = window {
                self.raise(window);
                // Count the initial grab-start click as a human press on that window (unlike the subsequent drag).
                if source == InputSource::Human && matches!(button, BTN_LEFT | BTN_RIGHT) {
                    self.note_human_window_press(window, None);
                }
                match button {
                    BTN_LEFT => return self.start_move(window, button),
                    BTN_RIGHT => {
                        let edges = self.nearest_edges(window);
                        return self.start_resize(window, button, edges);
                    }
                    _ => {}
                }
            }
        }
        let first_press = pressed && self.seat.buttons.is_empty();
        if source == InputSource::Human && pressed {
            let target_surface = if first_press {
                self.surface_under(self.pointer_at().0, self.pointer_at().1)
                    .map(|(s, _)| s)
            } else {
                self.seat.pointer_focus.map(|(s, _)| s)
            };
            if let Some(surface) = target_surface {
                self.note_human_window_press(surface, Some(HumanInput::Button(button)));
            }
        }
        if pressed {
            if first_press {
                self.focus_under_pointer();
            }
            if !self.seat.buttons.contains(&button) {
                self.seat.buttons.push(button);
            }
        } else {
            self.seat.buttons.retain(|held| *held != button);
        }
        self.note_seat_input(source, self.seat.pointer_focus.map(|(s, _)| s), pressed, false);
        if let Some((surface, origin)) = self.seat.pointer_focus {
            let local = (self.pointer_at().0 - origin.0, self.pointer_at().1 - origin.1);
            self.ensure_human_pointer_wire_focus(surface, local);
            if source == InputSource::Human
                && pressed
                && let Some(client_id) = self.surface(surface).map(|s| s.client)
            {
                self.ensure_human_selection_offer(client_id);
            }
            let state = if pressed {
                wl_pointer::button_state::PRESSED
            } else {
                wl_pointer::button_state::RELEASED
            };
            let serial = self.send_pointer(surface, |serial, _| wl_pointer::Event::Button {
                serial,
                time,
                button,
                state,
            });
            if first_press {
                self.seat.drag_press = serial.map(|serial| (surface, serial));
            }
        }
        if !pressed && self.seat.buttons.is_empty() {
            self.seat.drag_press = None;
            self.update_pointer_focus(time);
        }
    }

    /// A scroll: distances along each axis, in the units of
    /// `wl_pointer.axis`.
    pub(crate) fn pointer_axis(&mut self, horizontal: f64, vertical: f64, time: u32) {
        self.pointer_axis_from(InputSource::Human, horizontal, vertical, time);
    }

    /// Like [`State::pointer_axis`], tagging whether the scroll came from a
    /// real human input device or synthetic/virtual input.
    pub fn pointer_axis_from(&mut self, source: InputSource, horizontal: f64, vertical: f64, time: u32) {
        if source == InputSource::Human {
            self.input_seen();
        }
        if self.ask_takes_pointer() {
            if source == InputSource::Human {
                self.ask_pointer_axis(vertical);
            }
            return;
        }
        let Some((surface, origin)) = self.seat.pointer_focus else {
            return;
        };
        let local = (self.pointer_at().0 - origin.0, self.pointer_at().1 - origin.1);
        self.ensure_human_pointer_wire_focus(surface, local);
        let sign = if self.seat.input.natural_scroll { -1.0 } else { 1.0 };
        for (axis, value) in [
            (wl_pointer::axis::HORIZONTAL_SCROLL, horizontal * sign),
            (wl_pointer::axis::VERTICAL_SCROLL, vertical * sign),
        ] {
            if value != 0.0 {
                self.send_pointer(surface, |_, _| wl_pointer::Event::Axis {
                    time,
                    axis,
                    value: Fixed::from_f64(value),
                });
            }
        }
    }

    /// A click gives the keyboard to what is under the pointer: a window,
    /// which is raised, or a layer surface that takes keys. A click on
    /// anything else or through an exclusive layer leaves focus where it is.
    pub(crate) fn focus_under_pointer(&mut self) {
        let (x, y) = self.pointer_at();
        let Some((surface, _)) = self.surface_under(x, y) else {
            return;
        };
        let root = self.root_of(surface);
        if self.window_stack().iter().any(|window| window.surface == root) {
            self.raise(root);
        } else if !self.layer_of(root).is_some_and(LayerSurface::takes_keys) {
            return;
        }
        if self.locked() || self.exclusive_layer_keyboard_focus().is_none() {
            self.set_keyboard_focus(Some(root));
            if self.seat.keyboard_focus == Some(root) {
                self.ensure_human_keyboard_focus(root);
            }
        }
    }

    /// The Agent's surface takes the keyboard, as a click on it would give
    /// it: a thread's ask over it then has the keyboard.
    fn ask_give_agent_surface_the_keyboard(&mut self) {
        let Some(agent) = self.agent_surface() else {
            return;
        };
        if self.desktop_keyboard_focus().map(|focus| self.root_of(focus)) == Some(agent) {
            return;
        }
        if self.is_agent_window(agent) {
            self.focus_window(agent);
        } else {
            self.set_keyboard_focus(Some(agent));
        }
    }
}
