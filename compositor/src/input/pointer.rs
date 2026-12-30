use fulcrum_wire::{Fixed, protocol::wayland::wl_pointer};

use crate::{
    State,
    model::{
        frame::Part,
        human_holds::HumanInput,
        ids::SurfaceId,
        layer::LayerSurface,
        modes::Mode,
        output::{SCALE_MAX, SCALE_ONE, SCALE_STEP},
        shares::InputSource,
    },
    seat::{BTN_LEFT, BTN_RIGHT, MODIFIERS, SUPER, pointer_speed_multiplier},
};

/// Vertical scroll delta required to step display scale by one 5% increment.
pub(crate) const SCALE_SCROLL_DETENT: f64 = 15.0;

impl State {
    pub fn pointer_gesture(&mut self, time: u32, gesture: fulcrum_sys::libinput::Gesture) {
        crate::timing::note_input();
        if self.pointer_input_seen()
            || self.locked()
            || self.ask_takes_pointer()
            || self.dragging()
            || self.grab.is_some()
        {
            self.cancel_pointer_gesture();
            return;
        }
        if let fulcrum_sys::libinput::Gesture::Begin { kind, fingers } = gesture {
            if self.seat.any_key_withheld(&MODIFIERS) {
                self.cancel_pointer_gesture();
                return;
            }
            self.pointer_follows_scene();
            self.begin_pointer_gesture(time, kind, fingers);
        } else {
            self.continue_pointer_gesture(time, gesture);
        }
    }

    fn activate_control(&mut self, window: SurfaceId, part: Part) {
        match part {
            Part::Close => self.close_toplevel(window),
            Part::Minimize => self.minimize_window(window),
            Part::Restore => self.set_mode(window, Mode::Floating),
            Part::Maximize => self.set_mode(
                window,
                if self.mode_of(window) == Mode::Maximized {
                    Mode::Floating
                } else {
                    Mode::Maximized
                },
            ),
            Part::Tile => {
                let Some((area, _)) = self.toplevel_area(window) else {
                    return;
                };
                let Some(rect) = self
                    .window_stack()
                    .iter()
                    .find(|w| w.surface == window)
                    .map(|w| self.window_rect(w))
                else {
                    return;
                };
                let mode = if rect.x + rect.width / 2 <= area.x + area.width / 2 {
                    Mode::Left
                } else {
                    Mode::Right
                };
                self.set_mode(window, mode);
            }
            Part::Move | Part::Resize(_) => {}
        }
    }

    /// The pointer is now at this place on the desktop: it is kept on the
    /// outputs, its focus follows what is under it, and every output is
    /// looked at again for a backend that draws the pointer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn pointer_moved(&mut self, x: f64, y: f64) {
        self.pointer_moved_at(x, y, self.start_time.elapsed().as_millis() as u32);
    }

    pub fn pointer_moved_at(&mut self, x: f64, y: f64, time: u32) {
        crate::timing::note_input();
        if self.pointer_motion_seen() {
            return;
        }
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
        let scale = pointer_speed_multiplier(self.seat.input_config().pointer_speed);
        self.pointer_moved_at(self.pointer_at().0 + dx * scale, self.pointer_at().1 + dy * scale, time);
    }

    /// A pointer button went down or up: `button` is the evdev code. A press
    /// with no other button held gives the keyboard to what is under the
    /// pointer.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        self.pointer_button_from(InputSource::Human, button, pressed, time);
    }

    /// Like [`State::pointer_button`], tagging whether the button came from a
    /// real human pointer or synthetic Agent input.
    pub fn pointer_button_from(&mut self, source: InputSource, button: u32, pressed: bool, time: u32) {
        if source == InputSource::Human {
            crate::timing::note_input();
            if self.ignore_pointer_for_art() {
                if pressed {
                    self.seat.withhold_button(button);
                } else {
                    self.seat.release_withheld_button(button);
                }
                return;
            }
            if (self.key_or_button_seen(pressed) || self.seat.any_key_withheld(&MODIFIERS)) && pressed {
                self.seat.withhold_button(button);
                return;
            }
            // Record human button release before drag or grab early returns can drop it.
            if !pressed {
                self.note_human_release(HumanInput::Button(button));
            }
        }
        if pressed {
            self.seat.clear_super_alone();
        }
        if self.ask_takes_pointer() {
            if source != InputSource::Human {
                return;
            }
            if pressed {
                self.seat.withhold_button(button);
            } else {
                // Drop pre-ask button releases locally because the client already received `leave`.
                self.seat.release_button_during_ask(button);
            }
            if pressed && self.ask_is_threads() {
                // Clicking a thread ask focuses the underlying Agent surface so the ask receives keyboard focus.
                self.ask_give_agent_surface_the_keyboard();
            }
            self.ask_pointer_button(button, pressed);
            return;
        }
        // Swallow post-ask releases for buttons pressed on the ask since no client saw the press.
        if !pressed && self.seat.release_withheld_button(button) {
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
                self.seat.press_button(button);
            } else {
                self.seat.release_button(button);
                if !self.seat.has_buttons_held() {
                    self.drag_motion(time);
                    self.drop_drag();
                    self.update_pointer_focus(time);
                }
            }
            return;
        }
        if self.grab.is_some() {
            self.seat.release_button(button);
            if !pressed && let Some((window, part)) = self.grab_button_released(button) {
                self.activate_control(window, part);
                self.refresh_pointer_focus();
                self.queue_redraw_all();
            }
            return;
        }
        if pressed && !self.seat.has_buttons_held() {
            self.pointer_follows_scene();
            let hit = self
                .frame_under_pointer()
                .filter(|_| button == BTN_LEFT && source == InputSource::Human);
            let double = self.seat.double_click_bar(
                hit.filter(|(_, part)| *part == Part::Move).map(|(window, _)| window),
                time,
                self.pointer_at(),
            );
            if let Some((window, part)) = hit {
                self.note_human_window_press(window, None);
                self.raise(window);
                self.focus_from_click(window);
                if double {
                    self.withhold_button(button);
                    self.activate_control(window, Part::Maximize);
                    self.refresh_pointer_focus();
                    self.queue_redraw_all();
                } else {
                    self.start_frame_grab(window, button, part);
                }
                return;
            }
        }
        if pressed && !self.seat.has_buttons_held() && self.seat.any_key_held(&SUPER) {
            let window = self
                .surface_under(self.pointer_at().0, self.pointer_at().1)
                .map(|(surface, _)| self.root_of(surface))
                .and_then(|root| self.toplevel_of(root))
                .filter(|toplevel| self.window_stack().iter().any(|window| window.surface == *toplevel))
                .or_else(|| {
                    self.frame_under_pointer()
                        .filter(|_| source == InputSource::Human && button == BTN_RIGHT)
                        .map(|(window, _)| window)
                });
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
        let first_press = pressed && !self.seat.has_buttons_held();
        if source == InputSource::Human && pressed {
            let target_surface = if first_press {
                self.surface_under(self.pointer_at().0, self.pointer_at().1)
                    .map(|(s, _)| s)
            } else {
                self.seat.pointer_focus().map(|(s, _)| s)
            };
            if let Some(surface) = target_surface {
                self.note_human_window_press(surface, Some(HumanInput::Button(button)));
            }
        }
        if pressed {
            if first_press {
                self.focus_under_pointer();
            }
            self.seat.press_button(button);
        } else {
            self.seat.release_button(button);
        }
        self.note_seat_input(source, self.seat.pointer_focus().map(|(s, _)| s), pressed, false);
        if let Some((surface, origin)) = self.seat.pointer_focus() {
            let local = self.surface_local_at(surface, origin, self.pointer_at());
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
                self.seat.set_drag_press(serial.map(|serial| (surface, serial)));
            }
        }
        if !pressed && !self.seat.has_buttons_held() {
            self.seat.set_drag_press(None);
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
            crate::timing::note_input();
            if self.pointer_input_seen() || self.seat.any_key_withheld(&MODIFIERS) {
                return;
            }
        }
        if self.ask_takes_pointer() {
            if source == InputSource::Human {
                self.ask_pointer_axis(vertical);
            }
            return;
        }
        self.pointer_follows_scene();
        if source == InputSource::Human
            && vertical != 0.0
            && !self.locked()
            && !self.ask_live()
            && !self.dragging()
            && self.grab.is_none()
            && !self.seat.has_buttons_held()
            && self.seat.physical_modifier_held(&SUPER)
            && self.is_bare_desktop(self.pointer_at().0, self.pointer_at().1)
        {
            self.scale_output_by_scroll(vertical, time);
            return;
        }
        let Some((surface, origin)) = self.seat.pointer_focus() else {
            return;
        };
        let local = self.surface_local_at(surface, origin, self.pointer_at());
        self.ensure_human_pointer_wire_focus(surface, local);
        let sign = if self.seat.input_config().natural_scroll {
            -1.0
        } else {
            1.0
        };
        for (axis, value) in [
            (wl_pointer::axis::HORIZONTAL_SCROLL, horizontal * sign),
            (wl_pointer::axis::VERTICAL_SCROLL, vertical * sign),
        ] {
            if value != 0.0 {
                self.send_pointer_update(surface, || wl_pointer::Event::Axis {
                    time,
                    axis,
                    value: Fixed::from_f64(value),
                });
            }
        }
    }

    fn scale_output_by_scroll(&mut self, vertical: f64, time: u32) {
        self.seat.clear_super_alone();
        if self.output_trial_active() {
            return;
        }
        let (px, py) = self.pointer_at();
        let point = (px.floor() as i32, py.floor() as i32);
        let Some((number, name, old_pos, old_scale)) = self
            .outputs()
            .iter()
            .find(|output| output.rect().contains(point.0, point.1))
            .map(|output| (output.number, output.name.clone(), output.position, output.scale_120))
        else {
            return;
        };
        let sign = if self.seat.input_config().natural_scroll {
            -1.0
        } else {
            1.0
        };
        let delta = -(vertical * sign);
        let steps = self.seat.accumulate_scale_scroll(number, delta, SCALE_SCROLL_DETENT);
        if steps == 0 {
            return;
        }
        let target = (i64::from(old_scale) + i64::from(steps) * i64::from(SCALE_STEP))
            .clamp(i64::from(SCALE_ONE), i64::from(SCALE_MAX)) as u32;
        if target == old_scale {
            self.seat.reset_scale_scroll();
            self.emit_display_scale(&name, target);
            return;
        }
        if self.set_output_scale(number, target).is_err() {
            return;
        }
        if let Some(output) = self.outputs().iter().find(|output| output.number == number) {
            let rect = output.rect();
            let phys_x = ((px - f64::from(old_pos.0)) * f64::from(old_scale) / f64::from(SCALE_ONE))
                .clamp(0.0, f64::from((output.size.0 - 1).max(0)));
            let phys_y = ((py - f64::from(old_pos.1)) * f64::from(old_scale) / f64::from(SCALE_ONE))
                .clamp(0.0, f64::from((output.size.1 - 1).max(0)));
            let max_x = (f64::from(rect.x + rect.width) - 1e-6).max(f64::from(rect.x));
            let max_y = (f64::from(rect.y + rect.height) - 1e-6).max(f64::from(rect.y));
            let new_x = (f64::from(output.position.0) + phys_x * f64::from(SCALE_ONE) / f64::from(target))
                .clamp(f64::from(rect.x), max_x);
            let new_y = (f64::from(output.position.1) + phys_y * f64::from(SCALE_ONE) / f64::from(target))
                .clamp(f64::from(rect.y), max_y);
            self.pointer = (new_x, new_y);
            self.update_pointer_focus(time);
        }
        self.schedule_output_layout_persist(number);
        self.emit_display_scale(&name, target);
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
        self.focus_from_click(root);
    }

    fn focus_from_click(&mut self, root: SurfaceId) {
        if self.locked() || self.exclusive_layer_keyboard_focus().is_none() {
            self.set_keyboard_focus(Some(root));
            if self.seat.keyboard_focus() == Some(root) {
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
