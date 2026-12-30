use fulcrum_sys::xkb::{KeyStroke, Keyboard};
use fulcrum_wire::{
    Fixed,
    protocol::wayland::{wl_keyboard, wl_pointer},
};

use super::*;
use crate::{
    State,
    model::{
        agent_input::FocusHolder,
        ids::{ClientId, SurfaceId},
        shares::UseAuthorization,
        trees::Receiver,
    },
};

impl State {
    /// Validates that window-local point `(x, y)` lies within `rect`, stays on
    /// the shared display (for `use_display`), never hits a protected shell
    /// surface (bar, Agent's surface, ask, lock screen), and (for `use_display`)
    /// is not covered by another app's window.
    pub(crate) fn validate_authorized_point(
        &self,
        surface: SurfaceId,
        rect: Rect,
        auth: &UseAuthorization,
        (x, y): (i32, i32),
    ) -> Result<(), (&'static str, String)> {
        if x < 0 || y < 0 || x >= rect.width || y >= rect.height {
            return Err((
                "invalid_request",
                format!(
                    "coordinates ({x}, {y}) are outside window bounds {}x{}",
                    rect.width, rect.height
                ),
            ));
        }
        let (dx, dy) = (rect.x + x, rect.y + y);
        if let UseAuthorization::Display(disp_name) = auth {
            let on_disp = self
                .outputs()
                .iter()
                .find(|o| o.name == *disp_name)
                .is_some_and(|o| o.rect().contains(dx, dy));
            if !on_disp {
                return Err((
                    "not_shared",
                    format!("target point is outside shared display {disp_name}"),
                ));
            }
        }
        // Protected surfaces are unreachable; skip visible-scene hit-testing when hidden or locked (only thread-owned windows reach here while locked).
        if self.window_is_shown(surface) && !self.locked() {
            if let Some((hit_surface, _)) = self.surface_under(f64::from(dx), f64::from(dy)) {
                let hit_root = self.root_of(hit_surface);
                let is_shell_layer = self.layers.iter().any(|l| l.surface == hit_root);
                if is_shell_layer || self.is_agent_surface_root(hit_surface) || self.is_lock_screen(hit_root) {
                    return Err((
                        "not_shared",
                        "protected shell surfaces cannot be reached by the Agent's pointer".into(),
                    ));
                }
                if matches!(auth, UseAuthorization::Display(_)) {
                    let hit_toplevel = self.toplevel_of(hit_root).unwrap_or(hit_root);
                    if hit_toplevel != surface {
                        return Err((
                            "not_shared",
                            "another window covers that point on the shared display".into(),
                        ));
                    }
                }
            }
        } else if matches!(auth, UseAuthorization::Display(_))
            && let Some(workspace) = self.workspace_of(surface)
            && let Some(hit_toplevel) = self.topmost_window_on_workspace_at(workspace, (dx, dy))
            && hit_toplevel != surface
        {
            if self.is_agent_window(hit_toplevel) {
                return Err((
                    "not_shared",
                    "protected shell surfaces cannot be reached by the Agent's pointer".into(),
                ));
            }
            return Err((
                "not_shared",
                "another window covers that point on the shared display".into(),
            ));
        }
        Ok(())
    }

    /// Moves thread's Agent pointer to `(x, y)` in window-local coordinates,
    /// sending `wl_pointer.enter` / `motion` + `frame` without touching the
    /// person's pointer. Returns `(hit_surface, hit_origin)` so drags can keep
    /// Wayland's implicit grab on the pressed surface.
    pub(super) fn send_agent_pointer_move(
        &mut self,
        thread: &str,
        target: &AuthorizedWindow,
        local: (i32, i32),
    ) -> (SurfaceId, (i32, i32)) {
        let (hit_surface, hit_origin, (sx, sy)) = self.hit_window_local(target.surface, target.rect, local);
        let Some((client_id, object)) = self.surface(hit_surface).map(|s| (s.client, s.object)) else {
            return (hit_surface, hit_origin);
        };
        let time = self.start_time.elapsed().as_millis() as u32;
        let fx = Fixed::from_f64(sx);
        let fy = Fixed::from_f64(sy);
        let already_entered = self
            .agent_input
            .client_has_agent_pointer_focus(client_id, hit_surface, thread);
        if !already_entered {
            self.leave_client_pointer(client_id);
            let serial = self.next_serial();
            self.agent_input.record_pointer_enter(client_id, serial, thread);
            for pointer in self.objects_an_agent_reaches(client_id, false) {
                if let Some(client) = self.client_mut(client_id) {
                    let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                    client.send(
                        pointer,
                        wl_pointer::Event::Enter {
                            serial,
                            surface: ObjectId(object),
                            surface_x: fx,
                            surface_y: fy,
                        },
                    );
                    if version >= 5 {
                        client.send(pointer, wl_pointer::Event::Frame);
                    }
                }
            }
            self.agent_input
                .set_pointer_focus(client_id, hit_surface, FocusHolder::Agent(thread.to_string()));
        } else {
            for pointer in self.objects_an_agent_reaches(client_id, false) {
                if let Some(client) = self.client_mut(client_id) {
                    let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                    client.send(
                        pointer,
                        wl_pointer::Event::Motion {
                            time,
                            surface_x: fx,
                            surface_y: fy,
                        },
                    );
                    if version >= 5 {
                        client.send(pointer, wl_pointer::Event::Frame);
                    }
                }
            }
        }
        let moved = self.agent_input.set_thread_pointer(thread, target.surface, local);
        if moved && self.window_is_shown(target.surface) {
            self.queue_redraw_all();
        }
        (hit_surface, hit_origin)
    }

    /// Restores Agent wire `wl_pointer` focus onto `grabbed_surface` if the
    /// person moved their pointer onto another surface of the same client
    /// during a non-DnD paced drag.
    pub(super) fn ensure_agent_grabbed_pointer_focus(
        &mut self,
        thread: &str,
        client_id: ClientId,
        grabbed_surface: SurfaceId,
        fx: Fixed,
        fy: Fixed,
    ) -> bool {
        let Some(object) = self
            .surface(grabbed_surface)
            .filter(|s| s.client == client_id)
            .map(|s| s.object)
        else {
            return false;
        };
        if !self
            .agent_input
            .client_has_agent_pointer_focus(client_id, grabbed_surface, thread)
        {
            self.leave_client_pointer(client_id);
            let serial = self.next_serial();
            self.agent_input.record_pointer_enter(client_id, serial, thread);
            for pointer in self.objects_an_agent_reaches(client_id, false) {
                if let Some(client) = self.client_mut(client_id) {
                    let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                    client.send(
                        pointer,
                        wl_pointer::Event::Enter {
                            serial,
                            surface: ObjectId(object),
                            surface_x: fx,
                            surface_y: fy,
                        },
                    );
                    if version >= 5 {
                        client.send(pointer, wl_pointer::Event::Frame);
                    }
                }
            }
            self.agent_input
                .set_pointer_focus(client_id, grabbed_surface, FocusHolder::Agent(thread.to_string()));
        }
        true
    }

    /// Sends pointer motion during an active Agent drag without leaving the
    /// implicitly grabbed surface (Wayland implicit pointer grab), or drives
    /// `wl_data_device` motion if the app started a DnD drag on this thread.
    pub(super) fn send_agent_drag_motion(
        &mut self,
        thread: &str,
        target: &AuthorizedWindow,
        grabbed_surface: SurfaceId,
        grabbed_origin: (i32, i32),
        local: (i32, i32),
    ) {
        let time = self.start_time.elapsed().as_millis() as u32;
        let has_dnd = self
            .agent_input
            .thread(thread)
            .is_some_and(|st| st.active_drag.is_some());
        if has_dnd {
            self.agent_drag_motion(thread, time, local);
        } else {
            let desktop = (target.rect.x + local.0, target.rect.y + local.1);
            let fx = Fixed::from_f64(f64::from(desktop.0 - grabbed_origin.0));
            let fy = Fixed::from_f64(f64::from(desktop.1 - grabbed_origin.1));
            if self.ensure_agent_grabbed_pointer_focus(thread, target.client_id, grabbed_surface, fx, fy) {
                for pointer in self.objects_an_agent_reaches(target.client_id, false) {
                    if let Some(client) = self.client_mut(target.client_id) {
                        let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                        client.send(
                            pointer,
                            wl_pointer::Event::Motion {
                                time,
                                surface_x: fx,
                                surface_y: fy,
                            },
                        );
                        if version >= 5 {
                            client.send(pointer, wl_pointer::Event::Frame);
                        }
                    }
                }
            }
        }
        let moved = self.agent_input.set_thread_pointer(thread, target.surface, local);
        if moved && self.window_is_shown(target.surface) {
            self.queue_redraw_all();
        }
    }

    pub(crate) fn note_agent_tree_delivery(
        &mut self,
        thread: &str,
        window: &AuthorizedWindow,
        serial: u32,
        receiver: Receiver,
    ) -> Option<Box<crate::model::agent_input::BridgeSelections>> {
        self.ensure_agent_selection_offer(thread, window.client_id);
        self.note_agent_press(window.client_id);
        self.agent_input
            .note_tree_selection(window.client_id, thread, serial, receiver)
    }

    pub(super) fn send_agent_pointer_button(
        &mut self,
        thread: &str,
        client_id: ClientId,
        button: u32,
        pressed: bool,
    ) -> u32 {
        if pressed {
            // Offer only this thread's clipboard/selection before press so pointer-only paste never sees the person's.
            self.ensure_agent_selection_offer(thread, client_id);
        }
        self.note_agent_press(client_id);
        let time = self.start_time.elapsed().as_millis() as u32;
        let serial = self.next_serial();
        self.agent_input
            .record_button_or_key(client_id, serial, thread, pressed);
        let state = if pressed {
            wl_pointer::button_state::PRESSED
        } else {
            wl_pointer::button_state::RELEASED
        };
        for pointer in self.objects_an_agent_reaches(client_id, false) {
            if let Some(client) = self.client_mut(client_id) {
                let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                client.send(
                    pointer,
                    wl_pointer::Event::Button {
                        serial,
                        time,
                        button,
                        state,
                    },
                );
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
        serial
    }

    pub(super) fn send_agent_pointer_scroll(&mut self, client_id: ClientId, dx: i32, dy: i32) {
        let time = self.start_time.elapsed().as_millis() as u32;
        for pointer in self.objects_an_agent_reaches(client_id, false) {
            if let Some(client) = self.client_mut(client_id) {
                let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                if version >= 5 {
                    client.send(
                        pointer,
                        wl_pointer::Event::AxisSource {
                            axis_source: wl_pointer::axis_source::WHEEL,
                        },
                    );
                }
                if dy != 0 {
                    if version >= 5 {
                        client.send(
                            pointer,
                            wl_pointer::Event::AxisDiscrete {
                                axis: wl_pointer::axis::VERTICAL_SCROLL,
                                discrete: dy,
                            },
                        );
                    }
                    client.send(
                        pointer,
                        wl_pointer::Event::Axis {
                            time,
                            axis: wl_pointer::axis::VERTICAL_SCROLL,
                            value: Fixed::from_f64(f64::from(dy) * 15.0),
                        },
                    );
                }
                if dx != 0 {
                    if version >= 5 {
                        client.send(
                            pointer,
                            wl_pointer::Event::AxisDiscrete {
                                axis: wl_pointer::axis::HORIZONTAL_SCROLL,
                                discrete: dx,
                            },
                        );
                    }
                    client.send(
                        pointer,
                        wl_pointer::Event::Axis {
                            time,
                            axis: wl_pointer::axis::HORIZONTAL_SCROLL,
                            value: Fixed::from_f64(f64::from(dx) * 15.0),
                        },
                    );
                }
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
    }

    /// Sends one evdev key press or release directly to `client_id` using
    /// `thread`'s own xkb state. Never runs Fulcrum bindings.
    pub(super) fn send_agent_evdev_key(&mut self, thread: &str, client_id: ClientId, evdev: u32, pressed: bool) {
        self.note_agent_press(client_id);
        let layout = self.input_config().layout.clone();
        let (changed, modifiers) = self
            .agent_input
            .update_thread_keyboard(thread, layout, evdev + 8, pressed);
        let time = self.start_time.elapsed().as_millis() as u32;
        let serial = self.next_serial();
        self.agent_input
            .record_button_or_key(client_id, serial, thread, pressed);
        let state = if pressed {
            wl_keyboard::key_state::PRESSED
        } else {
            wl_keyboard::key_state::RELEASED
        };
        for keyboard in self.objects_an_agent_reaches(client_id, true) {
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Key {
                        serial,
                        time,
                        key: evdev,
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

    pub(super) fn send_agent_stroke(&mut self, thread: &str, client_id: ClientId, stroke: KeyStroke) {
        if stroke.level3 {
            self.send_agent_evdev_key(thread, client_id, KEY_RIGHTALT, true);
        }
        if stroke.shift {
            self.send_agent_evdev_key(thread, client_id, KEY_LEFTSHIFT, true);
        }
        self.send_agent_evdev_key(thread, client_id, stroke.evdev, true);
        self.send_agent_evdev_key(thread, client_id, stroke.evdev, false);
        if stroke.shift {
            self.send_agent_evdev_key(thread, client_id, KEY_LEFTSHIFT, false);
        }
        if stroke.level3 {
            self.send_agent_evdev_key(thread, client_id, KEY_RIGHTALT, false);
        }
    }

    /// Sends one key event as it came from a virtual keyboard, whose own
    /// keymap the client was sent, with no state of Fulcrum's in between.
    pub(super) fn send_raw_agent_key(&mut self, thread: &str, client_id: ClientId, evdev: u32, pressed: bool) {
        self.note_agent_press(client_id);
        let time = self.start_time.elapsed().as_millis() as u32;
        let serial = self.next_serial();
        self.agent_input
            .record_button_or_key(client_id, serial, thread, pressed);
        let state = if pressed {
            wl_keyboard::key_state::PRESSED
        } else {
            wl_keyboard::key_state::RELEASED
        };
        for keyboard in self.objects_an_agent_reaches(client_id, true) {
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Key {
                        serial,
                        time,
                        key: evdev,
                        state,
                    },
                );
            }
        }
    }

    /// Parses a key or chord specification like `"Return"`, `"Ctrl+c"`,
    /// `"Ctrl+Shift+V"`, or `"Super+Space"` into `(modifier_evdevs, main_evdev)`.
    pub(super) fn resolve_key_chord(&mut self, thread: &str, spec: &str) -> Result<(Vec<u32>, Option<u32>), String> {
        let parts = split_key_chord(spec);
        if parts.is_empty() {
            return Err("empty key specification".into());
        }
        let mut modifiers = Vec::new();
        let mut main_part: Option<&str> = None;
        for (idx, part) in parts.iter().enumerate() {
            let is_last = idx + 1 == parts.len();
            if let Some(mod_key) = parse_modifier_evdev(part) {
                if !modifiers.contains(&mod_key) {
                    modifiers.push(mod_key);
                }
            } else if is_last {
                main_part = Some(*part);
            } else {
                return Err(format!("unknown modifier {part:?} in key chord {spec:?}"));
            }
        }
        let Some(main_name) = main_part else {
            return Ok((modifiers, None));
        };
        let Some(kb) = self.ensure_agent_keyboard(thread) else {
            return Err("no keymap available".into());
        };
        // Lowercase single ASCII letters when modifiers are present so `Ctrl+A` doesn't imply `Shift`.
        let normalized_letter;
        let lookup_name =
            if !modifiers.is_empty() && main_name.len() == 1 && main_name.as_bytes()[0].is_ascii_uppercase() {
                normalized_letter = main_name.to_ascii_lowercase();
                normalized_letter.as_str()
            } else {
                main_name
            };
        let stroke =
            resolve_named_key(kb, lookup_name).ok_or_else(|| format!("unknown key {main_name:?} in {spec:?}"))?;
        if stroke.level3 && !modifiers.contains(&KEY_RIGHTALT) {
            modifiers.push(KEY_RIGHTALT);
        }
        if stroke.shift && !modifiers.contains(&KEY_LEFTSHIFT) {
            modifiers.push(KEY_LEFTSHIFT);
        }
        Ok((modifiers, Some(stroke.evdev)))
    }
}

fn split_key_chord(spec: &str) -> Vec<&str> {
    let trimmed = spec.trim();
    if trimmed == "+" {
        return vec!["+"];
    }
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = trimmed.as_bytes();
    while start < bytes.len() {
        if let Some(rel) = trimmed[start..].find('+') {
            let end = start + rel;
            if end == start {
                // Consecutive `+` means the literal `+` key itself (e.g. `Ctrl++`).
                parts.push("+");
                start = end + 1;
            } else {
                parts.push(trimmed[start..end].trim());
                start = end + 1;
                if start == bytes.len() {
                    parts.push("+");
                }
            }
        } else {
            parts.push(trimmed[start..].trim());
            break;
        }
    }
    parts.into_iter().filter(|p| !p.is_empty()).collect()
}

fn parse_modifier_evdev(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "control_l" | "lctrl" => Some(KEY_LEFTCTRL),
        "shift" | "shift_l" | "lshift" => Some(KEY_LEFTSHIFT),
        "alt" | "alt_l" | "lalt" | "mod1" => Some(KEY_LEFTALT),
        "super" | "meta" | "super_l" | "meta_l" | "mod4" | "win" | "cmd" => Some(KEY_LEFTMETA),
        _ => None,
    }
}

fn resolve_named_key(kb: &Keyboard, name: &str) -> Option<KeyStroke> {
    let mut chars = name.chars();
    if let (Some(ch), None) = (chars.next(), chars.next())
        && let Some(found) = kb.lookup_char(ch)
    {
        return Some(found);
    }
    let canonical = match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => "Return",
        "esc" | "escape" => "Escape",
        "backspace" | "bs" => "BackSpace",
        "tab" => "Tab",
        "space" => "space",
        "delete" | "del" => "Delete",
        "insert" | "ins" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" | "pgup" => "Page_Up",
        "pagedown" | "page_down" | "pgdn" => "Page_Down",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        "plus" => "plus",
        "minus" => "minus",
        _ => name,
    };
    kb.lookup_keysym_name(canonical)
}
