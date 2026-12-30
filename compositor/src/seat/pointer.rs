mod gestures;

use fulcrum_sys::xkb::{Keyboard, KeymapNames};
use fulcrum_wire::{
    Fixed, ObjectId,
    protocol::wayland::{wl_keyboard, wl_pointer},
};

use crate::{
    State,
    model::{
        ids::{ClientId, SurfaceId},
        output::Output,
        seat::InputConfig,
    },
};

impl State {
    /// The button held while the pointer is on a window's tree, as when its
    /// client asks to move or resize it.
    pub(crate) fn button_held_on(&self, window: SurfaceId) -> Option<u32> {
        let button = self.seat.first_button_held()?;
        let (focus, _) = self.seat.pointer_focus()?;
        let root = self.root_of(focus);
        (root == window || self.toplevel_of(root) == Some(window)).then_some(button)
    }

    /// The pointer leaves the surface it is on, as a grab starts.
    pub(crate) fn end_pointer_focus(&mut self) {
        self.leave_pointer_focus();
        self.seat.clear_buttons();
    }

    pub(crate) fn end_pointer_focus_if_in(&mut self, surfaces: &[SurfaceId]) {
        let focused = self
            .seat
            .pointer_focus()
            .and_then(|(surface, _)| self.window_of_focus(surface));
        if focused.is_some_and(|window| surfaces.contains(&window)) {
            self.leave_pointer_focus();
            self.seat.withhold_held_buttons();
        }
    }

    pub(crate) fn withhold_button(&mut self, button: u32) {
        self.seat.withhold_button(button);
        self.seat.withhold_held_buttons();
    }

    pub(crate) fn has_drag_press(&self, origin: SurfaceId, serial: u32) -> bool {
        self.seat.has_drag_press(origin, serial)
    }

    /// Replaces the implicit pointer grab while keeping its held buttons
    /// until they are physically released.
    pub(crate) fn leave_pointer_focus(&mut self) {
        self.cancel_pointer_gesture();
        if let Some((surface, _)) = self.seat.take_pointer_focus()
            && let Some(client_id) = self.surface(surface).map(|s| s.client)
            && self.agent_input.client_has_human_pointer_focus(client_id, surface)
        {
            self.leave_client_pointer(client_id);
        }
        self.seat.set_drag_press(None);
    }

    /// Restores the person's wire `wl_pointer` focus on `surface` at `local`
    /// surface-local coordinates if an Agent's pointer last entered that client,
    /// so a human click or scroll without prior motion never lands at the
    /// Agent's pointer position.
    pub(crate) fn ensure_human_pointer_wire_focus(&mut self, surface: SurfaceId, local: (f64, f64)) {
        let Some(client_id) = self.surface(surface).map(|s| s.client) else {
            return;
        };
        if self.agent_input.client_has_human_pointer_focus(client_id, surface) {
            return;
        }
        self.leave_client_pointer(client_id);
        let sx = Fixed::from_f64(local.0);
        let sy = Fixed::from_f64(local.1);
        let entered = self.send_pointer(surface, |serial, surface| wl_pointer::Event::Enter {
            serial,
            surface,
            surface_x: sx,
            surface_y: sy,
        });
        if entered.is_some() {
            self.agent_input
                .set_pointer_focus(client_id, surface, crate::model::agent_input::FocusHolder::Human);
        }
    }

    /// Looks again at what is under the pointer, as after what is shown
    /// changed under it.
    pub(crate) fn refresh_pointer_focus(&mut self) {
        let time = self.start_time.elapsed().as_millis() as u32;
        self.update_pointer_focus(time);
    }

    /// A surface that is being destroyed loses the pointer without being
    /// told, and the cursor it chose goes with it.
    pub(crate) fn forget_pointer_focus_on(&mut self, surface: SurfaceId) {
        if self.seat.pointer_focus().is_some_and(|(focus, _)| focus == surface) {
            self.cancel_pointer_gesture();
            self.seat.clear_pointer_focus_if(surface);
            self.reset_cursor();
        }
    }

    /// Gives the pointer to what is under it when that changed with no
    /// motion: a surface mapped, unmapped, moved or was restacked there.
    pub(crate) fn pointer_follows_scene(&mut self) {
        if self.ask_takes_pointer() {
            if self.seat.pointer_focus().is_some() {
                self.refresh_pointer_focus();
            }
            return;
        }
        if self.dragging() || self.grab.is_some() || self.seat.has_buttons_held() {
            return;
        }
        let (x, y) = self.pointer_at();
        let under = self.surface_under(x, y);
        let old = self.seat.pointer_focus();
        match (old, under) {
            (Some((was, from)), Some((surface, origin))) if was == surface => {
                let local = self.surface_local_at(surface, origin, (x, y));
                if from != origin || self.seat.pointer_local() != local {
                    self.pointer_surface_moved(surface, origin, local);
                }
            }
            _ if old != under && self.agent_holds_pointer_of(under) => self.pointer_focus_moves_quietly(old, under),
            _ if old != under => self.refresh_pointer_focus(),
            _ => {}
        }
    }

    /// A client's new `wl_pointer` is entered on the client's surface the
    /// person's pointer is already on, unless an Agent's pointer holds the
    /// client.
    pub(crate) fn enter_new_pointer(&mut self, client_id: ClientId, pointer: u32, version: u32) {
        if self.ask_takes_pointer() {
            return;
        }
        let Some((surface, origin)) = self.seat.pointer_focus() else {
            return;
        };
        let Some(object) = self
            .surface(surface)
            .filter(|s| s.client == client_id)
            .map(|s| s.object)
        else {
            return;
        };
        if self.agent_holds_pointer_of(Some((surface, origin))) {
            return;
        }
        let (x, y) = self.pointer_at();
        let local = self.surface_local_at(surface, origin, (x, y));
        let serial = self.next_serial();
        self.agent_input.record_human_serial(serial);
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        client.send(
            pointer,
            wl_pointer::Event::Enter {
                serial,
                surface: ObjectId(object),
                surface_x: Fixed::from_f64(local.0),
                surface_y: Fixed::from_f64(local.1),
            },
        );
        if version >= 5 {
            client.send(pointer, wl_pointer::Event::Frame);
        }
        self.agent_input
            .set_pointer_focus(client_id, surface, crate::model::agent_input::FocusHolder::Human);
    }

    fn agent_holds_pointer_of(&self, under: Option<(SurfaceId, (f64, f64))>) -> bool {
        under
            .and_then(|(surface, _)| self.surface(surface))
            .and_then(|surface| self.agent_input.pointer_focus(surface.client))
            .is_some_and(|(_, holder)| matches!(holder, crate::model::agent_input::FocusHolder::Agent(_)))
    }

    fn pointer_focus_moves_quietly(
        &mut self,
        old: Option<(SurfaceId, (f64, f64))>,
        under: Option<(SurfaceId, (f64, f64))>,
    ) {
        if old.is_some() {
            self.cancel_pointer_gesture();
        }
        self.reset_cursor();
        if let Some((old_surface, _)) = old
            && let Some(client_id) = self.surface(old_surface).map(|s| s.client)
            && self.agent_input.client_has_human_pointer_focus(client_id, old_surface)
        {
            self.leave_client_pointer(client_id);
        }
        if let Some((surface, origin)) = under {
            let local = self.surface_local_at(surface, origin, self.pointer_at());
            self.seat.set_pointer_focus(surface, origin, local);
        } else {
            self.seat.take_pointer_focus();
        }
    }

    fn pointer_surface_moved(&mut self, surface: SurfaceId, origin: (f64, f64), local: (f64, f64)) {
        self.seat.set_pointer_focus(surface, origin, local);
        let Some(client_id) = self.surface(surface).map(|s| s.client) else {
            return;
        };
        if !self.agent_input.client_has_human_pointer_focus(client_id, surface) {
            return;
        }
        let time = self.start_time.elapsed().as_millis() as u32;
        let (sx, sy) = (Fixed::from_f64(local.0), Fixed::from_f64(local.1));
        self.send_pointer_update(surface, || wl_pointer::Event::Motion {
            time,
            surface_x: sx,
            surface_y: sy,
        });
    }

    /// Applies updated keyboard/pointer input settings live to all clients.
    pub(crate) fn apply_input_config(&mut self, next: InputConfig) -> Result<(), String> {
        let current = self.seat.input_config();
        let layout_changed = next.layout != current.layout;
        let repeat_changed = next.repeat_rate != current.repeat_rate || next.repeat_delay != current.repeat_delay;
        if layout_changed {
            let names = KeymapNames {
                layout: next.layout.clone(),
                ..Default::default()
            };
            let keyboard =
                Keyboard::new(&names).map_err(|e| format!("invalid keyboard layout {:?}: {e}", next.layout))?;
            self.seat.set_keyboard(keyboard);
        }
        self.seat.set_input_config(next);
        if layout_changed {
            self.agent_input_layout_changed();
            // Every client is sent the person's new keymap below.
            self.agent_input.clear_client_keymaps();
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
                        && let Some((file, size)) = self.seat.keymap()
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
                                rate: self.seat.input_config().repeat_rate,
                                delay: self.seat.input_config().repeat_delay,
                            },
                        );
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn clamp_to_outputs(&self, x: f64, y: f64) -> (f64, f64) {
        let Some(bounds) = self.outputs().iter().map(Output::rect).reduce(|a, b| a.union(&b)) else {
            return (x, y);
        };
        bounds.nearest_point(x, y)
    }

    pub(crate) fn update_pointer_focus(&mut self, time: u32) {
        // While an ask owns the pointer, keep focus cleared so underlying clients cannot steal cursor images.
        if self.ask_takes_pointer() {
            self.leave_pointer_focus();
            self.reset_cursor();
            return;
        }
        if self.dragging() {
            self.drag_motion(time);
            return;
        }
        let (x, y) = self.pointer_at();
        let under = if !self.seat.has_buttons_held() {
            self.surface_under(x, y)
        } else {
            // A button is held: the pointer stays with its surface.
            self.seat.pointer_focus()
        };
        let old = self.seat.pointer_focus();
        if old.map(|(surface, _)| surface) != under.map(|(surface, _)| surface) {
            if old.is_some() {
                self.cancel_pointer_gesture();
            }
            // A client's image is its own: the next client sets its own.
            self.reset_cursor();
            if let Some((old_surface, _)) = old
                && let Some(client_id) = self.surface(old_surface).map(|s| s.client)
                && self.agent_input.client_has_human_pointer_focus(client_id, old_surface)
            {
                self.leave_client_pointer(client_id);
            }
            self.seat.take_pointer_focus();
            if let Some((surface, origin)) = under {
                let client_id = self.surface(surface).map(|s| s.client);
                if let Some(client_id) = client_id {
                    self.leave_client_pointer(client_id);
                }
                let local = self.surface_local_at(surface, origin, (x, y));
                self.seat.set_pointer_focus(surface, origin, local);
                let (sx, sy) = (Fixed::from_f64(local.0), Fixed::from_f64(local.1));
                let entered = self.send_pointer(surface, |serial, surface| wl_pointer::Event::Enter {
                    serial,
                    surface,
                    surface_x: sx,
                    surface_y: sy,
                });
                if entered.is_some()
                    && let Some(client_id) = client_id
                {
                    self.agent_input.set_pointer_focus(
                        client_id,
                        surface,
                        crate::model::agent_input::FocusHolder::Human,
                    );
                }
            }
        } else if let Some((surface, origin)) = under {
            let local = self.surface_local_at(surface, origin, (x, y));
            self.seat.set_pointer_focus(surface, origin, local);
            let (sx, sy) = (Fixed::from_f64(local.0), Fixed::from_f64(local.1));
            if let Some(client_id) = self.surface(surface).map(|s| s.client)
                && !self.agent_input.client_has_human_pointer_focus(client_id, surface)
            {
                self.leave_client_pointer(client_id);
                let entered = self.send_pointer(surface, |serial, surface| wl_pointer::Event::Enter {
                    serial,
                    surface,
                    surface_x: sx,
                    surface_y: sy,
                });
                if entered.is_some() {
                    self.agent_input.set_pointer_focus(
                        client_id,
                        surface,
                        crate::model::agent_input::FocusHolder::Human,
                    );
                }
            } else {
                self.send_pointer_update(surface, || wl_pointer::Event::Motion {
                    time,
                    surface_x: sx,
                    surface_y: sy,
                });
            }
        }
    }

    /// Sends one event, then a frame, to each pointer of a surface's client.
    pub(crate) fn send_pointer(
        &mut self,
        surface: SurfaceId,
        event: impl Fn(u32, ObjectId) -> wl_pointer::Event,
    ) -> Option<u32> {
        let object = ObjectId(self.surface(surface)?.object);
        let serial = self.next_serial();
        if !self.send_pointer_update(surface, || event(serial, object)) {
            return None;
        }
        self.agent_input.record_human_serial(serial);
        Some(serial)
    }

    pub(crate) fn send_pointer_update(&mut self, surface: SurfaceId, event: impl Fn() -> wl_pointer::Event) -> bool {
        let Some(client_id) = self.surface(surface).map(|s| s.client) else {
            return false;
        };
        let mut sent = false;
        for pointer in self.objects_of(client_id, false) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                let version = client.objects.get(&pointer).map_or(1, |object| object.version);
                client.send(pointer, event());
                sent = true;
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
        sent
    }
}

#[cfg(test)]
mod tests {
    use crate::State;

    #[test]
    fn the_pointer_is_kept_on_a_display_at_the_end_of_the_coordinate_range() {
        let mut state = State::new().unwrap();
        let output = state.add_output("TEST-1", (1920, 1080), 60_000);
        state.set_output_position(output, (i32::MAX, i32::MAX));
        let corner = f64::from(i32::MAX);
        assert_eq!(state.clamp_to_outputs(0.0, 0.0), (corner, corner));
        assert_eq!(
            state.clamp_to_outputs(f64::MAX, f64::MAX),
            (corner + 1919.0, corner + 1079.0)
        );
    }
}
