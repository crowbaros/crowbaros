//! The seat: one keyboard and one pointer (ADR 0020).
//!
//! - **The keyboard goes where the person clicks.** A click on a window gives
//!   it the keyboard and raises it. A click on a layer surface that takes
//!   keys gives the keyboard to it. A click on anything else leaves the
//!   keyboard where it was. A new window takes the keyboard, and a dialog
//!   does when its parent has it (see `windows.rs`). A new window that does
//!   not get it wants attention, which the shell shows. When the window with
//!   the keyboard goes, the keyboard returns to the window that had it
//!   before, if it is still on the workspace showing.
//! - **The pointer goes to what is under it**, and stays with the surface a
//!   button was pressed on until every button is let go.
//! - **One keymap, compiled by libxkbcommon**, shared with every client
//!   through a sealed memfd. The compositor keeps the key and modifier state.

use std::borrow::Cow;

use fulcrum_wire::{
    ObjectId,
    protocol::wayland::{wl_display, wl_keyboard, wl_pointer, wl_seat},
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::{
        ids::{ClientId, SurfaceId},
        surface::Role,
    },
};

/// The `wl_seat` version Fulcrum offers.
pub(crate) const SEAT_VERSION: u32 = 7;

/// The keyboard and pointer, and who has them.
/// The Super keys, as evdev codes: left and right.
pub(crate) const SUPER: [u32; 2] = [125, 126];
pub(crate) const SHIFT: [u32; 2] = [42, 54];
pub(crate) const CTRL: [u32; 2] = [29, 97];
pub(crate) const ALT: [u32; 2] = [56, 100];
/// Enter, and the keypad's Enter.
pub(crate) const ENTER: [u32; 2] = [28, 96];
/// Super, Shift, Ctrl, and Alt, each side: held as part of a chord, never
/// its key.
pub(crate) const MODIFIERS: [u32; 8] = [125, 126, 42, 54, 29, 97, 56, 100];
/// The keys 1 and 9 of the top row, and Escape.
pub(crate) const KEY_ESC: u32 = 1;
pub(crate) const KEY_1: u32 = 2;
pub(crate) const KEY_9: u32 = 10;
pub(crate) const KEY_0: u32 = 11;
pub(crate) const KEY_S: u32 = 31;
pub(crate) const KEY_PRINT: u32 = 99;
pub(crate) const KEY_W: u32 = 17;
pub(crate) const KEY_F: u32 = 33;
pub(crate) const KEY_L: u32 = 38;
pub(crate) const KEY_SPACE: u32 = 57;
pub(crate) const KEY_UP: u32 = 103;
pub(crate) const KEY_LEFT: u32 = 105;
pub(crate) const KEY_RIGHT: u32 = 106;
pub(crate) const KEY_DOWN: u32 = 108;
pub(crate) const KEY_MUTE: u32 = 113;
pub(crate) const KEY_VOLUMEDOWN: u32 = 114;
pub(crate) const KEY_VOLUMEUP: u32 = 115;
pub(crate) const KEY_BRIGHTNESSDOWN: u32 = 224;
pub(crate) const KEY_BRIGHTNESSUP: u32 = 225;
pub(crate) const KEY_MICMUTE: u32 = 248;
pub(crate) const BTN_LEFT: u32 = 0x110;
pub(crate) const BTN_RIGHT: u32 = 0x111;

pub(crate) fn pointer_speed_multiplier(speed: i32) -> f64 {
    let clamped = speed.clamp(-10, 10) as f64;
    if clamped >= 0.0 {
        1.0 + clamped * 0.1
    } else {
        1.0 + clamped * 0.06
    }
}

impl State {
    /// A client bound `wl_seat`: tells it what the seat has.
    pub(crate) fn seat_bound(&mut self, client_id: ClientId, object: u32) {
        let has_keyboard = self.seat.keyboard.is_some();
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        let version = client.objects.get(&object).map_or(1, |object| object.version);
        let mut capabilities = wl_seat::capability::POINTER;
        if has_keyboard {
            capabilities |= wl_seat::capability::KEYBOARD;
        }
        client.send(object, wl_seat::Event::Capabilities { capabilities });
        if version >= 2 {
            client.send(object, wl_seat::Event::Name { name: "seat0".into() });
        }
    }

    pub(crate) fn seat_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: wl_seat::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            wl_seat::Request::GetKeyboard { id } => {
                // Reserve a descriptor for the keymap fd until the client reads it.
                self.may_hold_descriptor(client_id).map_err(|over| ProtocolError {
                    object,
                    code: wl_display::error::NO_MEMORY,
                    message: format!("no keyboard: {over}"),
                })?;
                let Some((person_file, person_size)) =
                    self.seat.keyboard.as_ref().and_then(|keyboard| keyboard.keymap().ok())
                else {
                    return Err(ProtocolError {
                        object,
                        code: wl_seat::error::MISSING_CAPABILITY,
                        message: "the seat has no keyboard".into(),
                    });
                };
                // Send the owning agent's virtual keymap while it holds client focus; otherwise send the human keymap.
                let agent_has_keys = matches!(
                    self.agent_input.client_keyboard_focus.get(&client_id),
                    Some((_, crate::model::agent_input::FocusHolder::Agent(_)))
                );
                let virtual_keymap = self
                    .agent_input
                    .client_keymap
                    .get(&client_id)
                    .filter(|_| agent_has_keys)
                    .and_then(|keymap| keymap.file.try_clone().ok().map(|file| (file, keymap.size)));
                // Clear any agent keymap on this client before sending the human keymap to the new keyboard.
                if !agent_has_keys && self.agent_input.client_keymap.contains_key(&client_id) {
                    self.ensure_client_keymap(client_id, None);
                }
                let (file, size) = virtual_keymap.unwrap_or((person_file, person_size));
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(wl_keyboard::NAME),
                    Some(&wl_keyboard::INFO),
                    version,
                    ObjectKind::Keyboard,
                )?;
                client.send(
                    id.0,
                    wl_keyboard::Event::Keymap {
                        format: wl_keyboard::keymap_format::XKB_V1,
                        fd: file,
                        size,
                    },
                );
                let (repeat_rate, repeat_delay) = (self.seat.input.repeat_rate, self.seat.input.repeat_delay);
                let client = self.dispatching_client(client_id);
                if version >= 4 {
                    client.send(
                        id.0,
                        wl_keyboard::Event::RepeatInfo {
                            rate: repeat_rate,
                            delay: repeat_delay,
                        },
                    );
                }
                // Skip sending human keyboard focus on creation if an agent already holds wire keyboard focus on this client.
                if let Some((agent_surface, crate::model::agent_input::FocusHolder::Agent(thread))) =
                    self.agent_input.client_keyboard_focus.get(&client_id).cloned()
                {
                    self.send_agent_keyboard_enter_on(&thread, client_id, id.0, agent_surface);
                } else if let Some(focus) = self.seat.keyboard_focus
                    && self
                        .surfaces
                        .get(&focus)
                        .is_some_and(|surface| surface.client == client_id)
                {
                    let serial = self.next_serial();
                    self.agent_input.record_human_serial(serial);
                    self.send_keyboard_enter(client_id, id.0, focus, serial);
                    self.agent_input
                        .client_keyboard_focus
                        .insert(client_id, (focus, crate::model::agent_input::FocusHolder::Human));
                }
                Ok(())
            }
            wl_seat::Request::GetPointer { id } => {
                let client = self.dispatching_client(client_id);
                client.create(
                    id,
                    Cow::Borrowed(wl_pointer::NAME),
                    Some(&wl_pointer::INFO),
                    version,
                    ObjectKind::Pointer,
                )
            }
            wl_seat::Request::GetTouch { .. } => Err(ProtocolError {
                object,
                code: wl_seat::error::MISSING_CAPABILITY,
                message: "the seat has no touch device".into(),
            }),
            wl_seat::Request::Release => Ok(()),
        }
    }

    pub(crate) fn pointer_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: wl_pointer::Request,
    ) -> Result<(), ProtocolError> {
        let wl_pointer::Request::SetCursor {
            serial,
            surface,
            hotspot_x,
            hotspot_y,
        } = request
        else {
            return Ok(());
        };
        if self.agent_input.thread_for_serial(serial).is_some() {
            return Ok(());
        }
        if self.cursor_client() != Some(client_id) {
            return Ok(());
        }
        let cursor = match surface {
            None => crate::model::cursor::Cursor::Hidden,
            Some(surface) => {
                let id = self.checked_surface(client_id, surface);
                let role = self.surfaces[&id].role;
                if role != Role::None && role != Role::Cursor {
                    return Err(ProtocolError {
                        object,
                        code: wl_pointer::error::ROLE,
                        message: format!("wl_surface#{} already has a role", surface.0),
                    });
                }
                if let Some(state) = self.surfaces.get_mut(&id) {
                    state.role = Role::Cursor;
                }
                crate::model::cursor::Cursor::Surface {
                    surface: id,
                    hotspot: (hotspot_x, hotspot_y),
                }
            }
        };
        self.seat.cursor = Some(cursor);
        self.queue_redraw_all();
        Ok(())
    }

    /// The source controls the cursor for the duration of its drag.
    pub(crate) fn cursor_client(&self) -> Option<ClientId> {
        self.drag_client().or_else(|| {
            let (focus, _) = self.seat.pointer_focus?;
            self.surfaces.get(&focus).map(|surface| surface.client)
        })
    }

    /// The objects of one kind a client holds.
    pub(crate) fn objects_of(&self, client_id: ClientId, keyboard: bool) -> Vec<u32> {
        self.clients.get(&client_id).map_or(Vec::new(), |client| {
            client
                .objects
                .iter()
                .filter(|(_, object)| {
                    if keyboard {
                        matches!(object.kind, ObjectKind::Keyboard)
                    } else {
                        matches!(object.kind, ObjectKind::Pointer)
                    }
                })
                .map(|(id, _)| *id)
                .collect()
        })
    }

    pub(crate) fn send_keyboard_enter(&mut self, client_id: ClientId, keyboard: u32, surface: SurfaceId, serial: u32) {
        let Some(object) = self.surfaces.get(&surface).map(|surface| surface.object) else {
            return;
        };
        let (keys, modifiers) = (self.seat.keys_array(), self.seat.modifiers());
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                keyboard,
                wl_keyboard::Event::Enter {
                    serial,
                    surface: ObjectId(object),
                    keys,
                },
            );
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

mod hit;
mod keyboard;
mod pointer;

pub(crate) fn media_key_event(key: u32) -> Option<&'static str> {
    match key {
        KEY_VOLUMEUP => Some("volume_up"),
        KEY_VOLUMEDOWN => Some("volume_down"),
        KEY_MUTE => Some("volume_mute"),
        KEY_MICMUTE => Some("mic_mute"),
        KEY_BRIGHTNESSUP => Some("brightness_up"),
        KEY_BRIGHTNESSDOWN => Some("brightness_down"),
        _ => None,
    }
}

#[cfg(test)]
mod media_key_tests {
    use super::*;
    use crate::model::seat::InputConfig;

    #[test]
    fn maps_standard_evdev_media_and_brightness_keys() {
        assert_eq!(media_key_event(KEY_VOLUMEUP), Some("volume_up"));
        assert_eq!(media_key_event(KEY_VOLUMEDOWN), Some("volume_down"));
        assert_eq!(media_key_event(KEY_MUTE), Some("volume_mute"));
        assert_eq!(media_key_event(KEY_MICMUTE), Some("mic_mute"));
        assert_eq!(media_key_event(KEY_BRIGHTNESSUP), Some("brightness_up"));
        assert_eq!(media_key_event(KEY_BRIGHTNESSDOWN), Some("brightness_down"));
        assert_eq!(media_key_event(KEY_SPACE), None);
    }

    #[test]
    fn input_config_defaults_and_pointer_speed_multiplier_stay_bounded() {
        let cfg = InputConfig::default();
        assert_eq!(cfg.layout, "us");
        assert_eq!(cfg.repeat_rate, 25);
        assert_eq!(cfg.repeat_delay, 200);
        assert_eq!(cfg.pointer_speed, 0);
        assert!(!cfg.natural_scroll);
        assert!((pointer_speed_multiplier(0) - 1.0).abs() < f64::EPSILON);
        assert!(pointer_speed_multiplier(-10) >= 0.4);
        assert!(pointer_speed_multiplier(-100) >= 0.4);
        assert!(pointer_speed_multiplier(10) <= 2.2);
        assert!(pointer_speed_multiplier(100) <= 2.2);
        assert!(pointer_speed_multiplier(5) > pointer_speed_multiplier(-5));
    }
}
