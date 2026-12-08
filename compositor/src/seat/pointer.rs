use fulcrum_sys::xkb::{Keyboard, KeymapNames};
use fulcrum_wire::{
    Fixed, ObjectId,
    protocol::wayland::{wl_keyboard, wl_pointer},
};

use super::{BTN_LEFT, BTN_RIGHT, SUPER, pointer_speed_multiplier};
use crate::{
    State,
    model::{
        agent_input::HumanInput,
        ids::{ClientId, SurfaceId},
        layer::LayerSurface,
        output::Output,
        seat::InputConfig,
        shares::InputSource,
    },
};

impl State {
    /// The button held while the pointer is on a window's tree, as when its
    /// client asks to move or resize it.
    pub(crate) fn button_held_on(&self, window: SurfaceId) -> Option<u32> {
        let button = *self.seat.buttons.first()?;
        let (focus, _) = self.seat.pointer_focus?;
        let root = self.root_of(focus);
        (root == window || self.toplevel_of(root) == Some(window)).then_some(button)
    }

    /// The pointer leaves the surface it is on, as a grab starts.
    pub(crate) fn end_pointer_focus(&mut self) {
        self.leave_pointer_focus();
        self.seat.buttons.clear();
        // Clear held human window-press gates on grab start since moving/resizing is not working inside the window.
        self.forget_human_button_presses();
    }

    /// An ask took the desktop's input: a move, resize or drag in progress
    /// ends, as when the desktop locks, and no client keeps the keyboard or
    /// the pointer until the ask ends.
    pub(crate) fn input_taken_by_ask(&mut self) {
        self.grab = None;
        self.cancel_drag();
        self.seat.drag_press = None;
        self.seat.super_alone = false;
        self.refresh_keyboard_focus();
        self.leave_pointer_focus();
        self.reset_cursor();
        // Mark buttons still held when an ask starts as withheld so pointer focus resumes cleanly afterward.
        for button in std::mem::take(&mut self.seat.buttons) {
            if !self.seat.withheld_buttons.contains(&button) {
                self.seat.withheld_buttons.push(button);
            }
        }
    }

    pub(crate) fn has_drag_press(&self, origin: SurfaceId, serial: u32) -> bool {
        self.seat.drag_press == Some((origin, serial))
            && self.seat.pointer_focus.is_some_and(|(surface, _)| surface == origin)
            && !self.seat.buttons.is_empty()
    }

    /// Replaces the implicit pointer grab while keeping its held buttons
    /// until they are physically released.
    pub(crate) fn leave_pointer_focus(&mut self) {
        if let Some((surface, _)) = self.seat.pointer_focus.take()
            && let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client)
            && matches!(
                self.agent_input.client_pointer_focus.get(&client_id),
                Some((entered, crate::model::agent_input::FocusHolder::Human)) if *entered == surface
            )
        {
            self.leave_client_pointer(client_id);
        }
        self.seat.drag_press = None;
    }

    /// Restores the person's wire `wl_pointer` focus on `surface` at `local`
    /// surface-local coordinates if an Agent's pointer last entered that client,
    /// so a human click or scroll without prior motion never lands at the
    /// Agent's pointer position.
    fn ensure_human_pointer_wire_focus(&mut self, surface: SurfaceId, local: (f64, f64)) {
        let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client) else {
            return;
        };
        if matches!(
            self.agent_input.client_pointer_focus.get(&client_id),
            Some((entered, crate::model::agent_input::FocusHolder::Human)) if *entered == surface
        ) {
            return;
        }
        self.leave_client_pointer(client_id);
        let sx = Fixed::from_f64(local.0);
        let sy = Fixed::from_f64(local.1);
        self.send_pointer(surface, |serial, surface| wl_pointer::Event::Enter {
            serial,
            surface,
            surface_x: sx,
            surface_y: sy,
        });
        self.agent_input
            .client_pointer_focus
            .insert(client_id, (surface, crate::model::agent_input::FocusHolder::Human));
    }

    /// Looks again at what is under the pointer, as after what is shown
    /// changed under it.
    pub(crate) fn refresh_pointer_focus(&mut self) {
        let time = self.start_time.elapsed().as_millis() as u32;
        self.update_pointer_focus(time);
    }

    /// The pointer is now at this place on the desktop: it is kept on the
    /// outputs, its focus follows what is under it, and every output is
    /// looked at again for a backend that draws the pointer.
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
        self.pointer_moved_at(self.pointer.0 + dx * scale, self.pointer.1 + dy * scale, time);
    }

    /// Applies updated keyboard/pointer input settings live to all clients.
    pub(crate) fn apply_input_config(&mut self, next: InputConfig) -> Result<(), String> {
        let layout_changed = next.layout != self.seat.input.layout;
        let repeat_changed =
            next.repeat_rate != self.seat.input.repeat_rate || next.repeat_delay != self.seat.input.repeat_delay;
        if layout_changed {
            let names = KeymapNames {
                layout: next.layout.clone(),
                ..Default::default()
            };
            let keyboard =
                Keyboard::new(&names).map_err(|e| format!("invalid keyboard layout {:?}: {e}", next.layout))?;
            self.seat.keyboard = Some(keyboard);
        }
        self.seat.input = next;
        if layout_changed {
            self.agent_input_layout_changed();
            // Every client is sent the person's new keymap below.
            self.agent_input.client_keymap.clear();
        }

        if layout_changed || repeat_changed {
            let client_ids: Vec<ClientId> = self.clients.keys().copied().collect();
            for client_id in client_ids {
                let keyboards = self.objects_of(client_id, true);
                for kbd in keyboards {
                    let version = self
                        .clients
                        .get(&client_id)
                        .and_then(|c| c.objects.get(&kbd))
                        .map_or(1, |o| o.version);
                    if layout_changed
                        && let Some((file, size)) = self.seat.keyboard.as_ref().and_then(|k| k.keymap().ok())
                        && let Some(client) = self.clients.get_mut(&client_id)
                    {
                        client.send(
                            kbd,
                            wl_keyboard::Event::Keymap {
                                format: wl_keyboard::keymap_format::XKB_V1,
                                fd: file,
                                size,
                            },
                        );
                    }
                    if repeat_changed
                        && version >= 4
                        && let Some(client) = self.clients.get_mut(&client_id)
                    {
                        client.send(
                            kbd,
                            wl_keyboard::Event::RepeatInfo {
                                rate: self.seat.input.repeat_rate,
                                delay: self.seat.input.repeat_delay,
                            },
                        );
                    }
                }
            }
        }
        Ok(())
    }

    fn clamp_to_outputs(&self, x: f64, y: f64) -> (f64, f64) {
        let Some(bounds) = self.outputs.iter().map(Output::rect).reduce(|a, b| a.union(&b)) else {
            return (x, y);
        };
        (
            x.clamp(f64::from(bounds.x), f64::from(bounds.x + bounds.width - 1)),
            y.clamp(f64::from(bounds.y), f64::from(bounds.y + bounds.height - 1)),
        )
    }

    fn update_pointer_focus(&mut self, time: u32) {
        // While an ask owns the pointer, keep focus cleared so underlying clients cannot steal cursor images.
        if self.ask_takes_pointer() {
            self.leave_pointer_focus();
            self.reset_cursor();
            return;
        }
        if self.data.drag.is_some() {
            self.drag_motion(time);
            return;
        }
        let (x, y) = self.pointer;
        let under = if self.seat.buttons.is_empty() {
            self.surface_under(x, y)
        } else {
            // A button is held: the pointer stays with its surface.
            self.seat.pointer_focus
        };
        let old = self.seat.pointer_focus;
        if old.map(|(surface, _)| surface) != under.map(|(surface, _)| surface) {
            // A client's image is its own: the next client sets its own.
            self.reset_cursor();
            if let Some((old_surface, _)) = old
                && let Some(client_id) = self.surfaces.get(&old_surface).map(|s| s.client)
                && matches!(
                    self.agent_input.client_pointer_focus.get(&client_id),
                    Some((entered, crate::model::agent_input::FocusHolder::Human)) if *entered == old_surface
                )
            {
                self.leave_client_pointer(client_id);
            }
            self.seat.pointer_focus = under;
            if let Some((surface, origin)) = under {
                if let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client) {
                    self.leave_client_pointer(client_id);
                    self.agent_input
                        .client_pointer_focus
                        .insert(client_id, (surface, crate::model::agent_input::FocusHolder::Human));
                }
                let (sx, sy) = (Fixed::from_f64(x - origin.0), Fixed::from_f64(y - origin.1));
                self.send_pointer(surface, |serial, surface| wl_pointer::Event::Enter {
                    serial,
                    surface,
                    surface_x: sx,
                    surface_y: sy,
                });
            }
        } else if let Some((surface, origin)) = under {
            self.seat.pointer_focus = under;
            let (sx, sy) = (Fixed::from_f64(x - origin.0), Fixed::from_f64(y - origin.1));
            if let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client)
                && self.agent_input.client_pointer_focus.get(&client_id)
                    != Some(&(surface, crate::model::agent_input::FocusHolder::Human))
            {
                self.leave_client_pointer(client_id);
                self.agent_input
                    .client_pointer_focus
                    .insert(client_id, (surface, crate::model::agent_input::FocusHolder::Human));
                self.send_pointer(surface, |serial, surface| wl_pointer::Event::Enter {
                    serial,
                    surface,
                    surface_x: sx,
                    surface_y: sy,
                });
            } else {
                self.send_pointer(surface, |_, _| wl_pointer::Event::Motion {
                    time,
                    surface_x: sx,
                    surface_y: sy,
                });
            }
        }
    }

    /// Sends one event, then a frame, to each pointer of a surface's client.
    fn send_pointer(&mut self, surface: SurfaceId, event: impl Fn(u32, ObjectId) -> wl_pointer::Event) -> Option<u32> {
        let (client_id, object) = self.surfaces.get(&surface).map(|s| (s.client, s.object))?;
        let pointers = self.objects_of(client_id, false);
        if pointers.is_empty() {
            return None;
        }
        let serial = self.next_serial();
        self.agent_input.record_human_serial(serial);
        for pointer in pointers {
            if let Some(client) = self.clients.get_mut(&client_id) {
                let version = client.objects.get(&pointer).map_or(1, |object| object.version);
                client.send(pointer, event(serial, ObjectId(object)));
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
        Some(serial)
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
        if self.data.drag.is_some() {
            // Look up the surface under the pointer during drags (focus is empty) and count drops as human window presses.
            if source == InputSource::Human
                && let Some((surface, _)) = self.surface_under(self.pointer.0, self.pointer.1)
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
                .surface_under(self.pointer.0, self.pointer.1)
                .map(|(surface, _)| self.root_of(surface))
                .and_then(|root| self.toplevel_of(root))
                .filter(|toplevel| self.windows.iter().any(|window| window.surface == *toplevel));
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
                self.surface_under(self.pointer.0, self.pointer.1).map(|(s, _)| s)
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
            let local = (self.pointer.0 - origin.0, self.pointer.1 - origin.1);
            self.ensure_human_pointer_wire_focus(surface, local);
            if source == InputSource::Human
                && pressed
                && let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client)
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
        let local = (self.pointer.0 - origin.0, self.pointer.1 - origin.1);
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
    fn focus_under_pointer(&mut self) {
        let (x, y) = self.pointer;
        let Some((surface, _)) = self.surface_under(x, y) else {
            return;
        };
        let root = self.root_of(surface);
        if self.windows.iter().any(|window| window.surface == root) {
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

    /// Puts a window on top of the others, and its dialogs above it.
    pub(crate) fn raise(&mut self, surface: SurfaceId) {
        let Some(index) = self.windows.iter().position(|window| window.surface == surface) else {
            return;
        };
        if index + 1 < self.windows.len() {
            let window = self.windows.remove(index);
            self.windows.push(window);
            for output in self.outputs_showing(surface) {
                self.queue_redraw(output);
            }
        }
        self.lift_children(surface);
    }
}
