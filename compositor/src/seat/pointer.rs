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
    pub(crate) fn ensure_human_pointer_wire_focus(&mut self, surface: SurfaceId, local: (f64, f64)) {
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

    pub(crate) fn clamp_to_outputs(&self, x: f64, y: f64) -> (f64, f64) {
        let Some(bounds) = self.outputs.iter().map(Output::rect).reduce(|a, b| a.union(&b)) else {
            return (x, y);
        };
        (
            x.clamp(f64::from(bounds.x), f64::from(bounds.x + bounds.width - 1)),
            y.clamp(f64::from(bounds.y), f64::from(bounds.y + bounds.height - 1)),
        )
    }

    pub(crate) fn update_pointer_focus(&mut self, time: u32) {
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
    pub(crate) fn send_pointer(
        &mut self,
        surface: SurfaceId,
        event: impl Fn(u32, ObjectId) -> wl_pointer::Event,
    ) -> Option<u32> {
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
