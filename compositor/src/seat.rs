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

use fulcrum_sys::xkb::{Keyboard, KeymapNames, Modifiers};
use fulcrum_wire::{
    Fixed, ObjectId,
    protocol::wayland::{wl_display, wl_keyboard, wl_pointer, wl_seat},
};

use crate::{
    State,
    agent_input::HumanInput,
    client::{ClientId, ObjectKind, ProtocolError},
    log,
    shares::InputSource,
    surface::{Role, SurfaceId},
};

/// The `wl_seat` version Fulcrum offers.
pub const SEAT_VERSION: u32 = 7;
/// Key repeat: keys a second, and the wait before the first repeat in
/// milliseconds.
pub const REPEAT: (i32, i32) = (25, 200);

/// The keyboard and pointer, and who has them.
/// The Super keys, as evdev codes: left and right.
const SUPER: [u32; 2] = [125, 126];
const SHIFT: [u32; 2] = [42, 54];
const CTRL: [u32; 2] = [29, 97];
const ALT: [u32; 2] = [56, 100];
/// Enter, and the keypad's Enter.
const ENTER: [u32; 2] = [28, 96];
/// Super, Shift, Ctrl, and Alt, each side: held as part of a chord, never
/// its key.
const MODIFIERS: [u32; 8] = [125, 126, 42, 54, 29, 97, 56, 100];
/// The keys 1 and 9 of the top row, and Escape.
const KEY_ESC: u32 = 1;
const KEY_1: u32 = 2;
const KEY_9: u32 = 10;
const KEY_0: u32 = 11;
const KEY_S: u32 = 31;
const KEY_PRINT: u32 = 99;
const KEY_W: u32 = 17;
const KEY_F: u32 = 33;
const KEY_L: u32 = 38;
const KEY_SPACE: u32 = 57;
const KEY_UP: u32 = 103;
const KEY_LEFT: u32 = 105;
const KEY_RIGHT: u32 = 106;
const KEY_DOWN: u32 = 108;
const KEY_MUTE: u32 = 113;
const KEY_VOLUMEDOWN: u32 = 114;
const KEY_VOLUMEUP: u32 = 115;
const KEY_BRIGHTNESSDOWN: u32 = 224;
const KEY_BRIGHTNESSUP: u32 = 225;
const KEY_MICMUTE: u32 = 248;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

/// Runtime-configurable input preferences applied without restarting Fulcrum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputConfig {
    pub layout: String,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
    pub pointer_speed: i32,
    pub natural_scroll: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            layout: "us".into(),
            repeat_rate: REPEAT.0,
            repeat_delay: REPEAT.1,
            pointer_speed: 0,
            natural_scroll: false,
        }
    }
}

pub(crate) fn pointer_speed_multiplier(speed: i32) -> f64 {
    let clamped = speed.clamp(-10, 10) as f64;
    if clamped >= 0.0 {
        1.0 + clamped * 0.1
    } else {
        1.0 + clamped * 0.06
    }
}

pub(crate) struct Seat {
    pub(crate) keyboard: Option<Keyboard>,
    pub input: InputConfig,
    pub keyboard_focus: Option<SurfaceId>,
    /// The desktop's focus underneath a lock screen or an exclusive layer.
    pub desktop_keyboard_focus: Option<SurfaceId>,
    /// Windows that have held the desktop keyboard, oldest to most recent.
    pub(crate) keyboard_history: Vec<SurfaceId>,
    /// The surface under the pointer, and where its corner is on the
    /// desktop.
    pub pointer_focus: Option<(SurfaceId, (f64, f64))>,
    /// Keys held, as evdev codes.
    keys: Vec<u32>,
    /// Buttons held. While any is, the pointer stays with its surface.
    pub(crate) buttons: Vec<u32>,
    /// The first press of the current implicit grab, as sent to the client.
    pub(crate) drag_press: Option<(SurfaceId, u32)>,
    /// Keys the compositor took: pressed with Super held. Their releases are
    /// taken too, and no client ever hears of them.
    withheld: Vec<u32>,
    /// Buttons that went down while an ask had the pointer. Their releases
    /// are taken too, and no client ever hears of them.
    withheld_buttons: Vec<u32>,
    /// Super is held, and nothing else was pressed since it went down.
    super_alone: bool,
    /// The image a client set, if it has the pointer and set one.
    pub(crate) cursor: Option<crate::cursor::Cursor>,
}

impl Seat {
    pub fn new() -> Self {
        let keyboard = match Keyboard::new(&KeymapNames::default()) {
            Ok(keyboard) => Some(keyboard),
            Err(error) => {
                log::error!("no keymap: {error}; no client will get a keyboard");
                None
            }
        };
        Seat {
            keyboard,
            input: InputConfig::default(),
            keyboard_focus: None,
            desktop_keyboard_focus: None,
            keyboard_history: Vec::new(),
            pointer_focus: None,
            keys: Vec::new(),
            withheld: Vec::new(),
            withheld_buttons: Vec::new(),
            super_alone: false,
            cursor: None,
            buttons: Vec::new(),
            drag_press: None,
        }
    }

    pub(crate) fn modifiers(&self) -> Modifiers {
        self.keyboard.as_ref().map(Keyboard::modifiers).unwrap_or_default()
    }

    fn keys_array(&self) -> Vec<u8> {
        self.keys.iter().flat_map(|key| key.to_ne_bytes()).collect()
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
                // The keymap goes to the client as a descriptor of its own,
                // which waits here until the client reads it.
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
                // One keymap: a thread's virtual keyboard's while that thread
                // has this client's keys, the person's otherwise.
                let agent_has_keys = matches!(
                    self.agent_input.client_keyboard_focus.get(&client_id),
                    Some((_, crate::agent_input::FocusHolder::Agent(_)))
                );
                let virtual_keymap = self
                    .agent_input
                    .client_keymap
                    .get(&client_id)
                    .filter(|_| agent_has_keys)
                    .and_then(|keymap| keymap.file.try_clone().ok().map(|file| (file, keymap.size)));
                // A thread's keymap left on this client's other keyboards gives
                // way to the person's first, so the new keyboard hears one.
                if !agent_has_keys && self.agent_input.client_keymap.contains_key(&client_id) {
                    self.ensure_client_keymap(client_id, None);
                }
                let (file, size) = virtual_keymap.unwrap_or((person_file, person_size));
                let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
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
                let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
                if version >= 4 {
                    client.send(
                        id.0,
                        wl_keyboard::Event::RepeatInfo {
                            rate: self.seat.input.repeat_rate,
                            delay: self.seat.input.repeat_delay,
                        },
                    );
                }
                // A keyboard made while its client has the keyboard hears so.
                // Do not clobber an active Agent wire keyboard focus on this client.
                if let Some((agent_surface, crate::agent_input::FocusHolder::Agent(thread))) =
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
                        .insert(client_id, (focus, crate::agent_input::FocusHolder::Human));
                }
                Ok(())
            }
            wl_seat::Request::GetPointer { id } => {
                let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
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
            None => crate::cursor::Cursor::Hidden,
            Some(surface) => {
                let id = self
                    .surface_of(client_id, surface)
                    .expect("the dispatch checked the argument's interface");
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
                crate::cursor::Cursor::Surface {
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
                Some((entered, crate::agent_input::FocusHolder::Human)) if *entered == old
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
                .is_some_and(|xdg| xdg.mapped && matches!(xdg.role, crate::xdg::XdgRole::Toplevel { .. }))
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
            // First, so no early return below can lose the person letting go.
            if !pressed {
                self.note_human_release(HumanInput::Key(key));
                self.note_person_key_up(key);
            }
        }
        // Super tapped alone, with no other key or button between its press
        // and its release, asks the shell for its launcher.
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
        // When a trusted ask is active and unlocked, it owns all keyboard
        // input: only real human input counts (ADR 0054). Nothing from the
        // Agent's pointer, virtual input, or any client may answer or scroll
        // an ask, and no key leaks to apps underneath.
        let held = |keys: &[u32; 2]| self.seat.keys.iter().any(|held| keys.contains(held));
        // A thread's ask has the keyboard only while the Agent's surface had
        // it, and the summon gesture and every other Super chord still work
        // over it: the person can put the surface away, and the ask waits.
        let thread_ask_lets_super = self.ask_is_threads() && held(&SUPER) && !MODIFIERS.contains(&key);
        if self.ask_takes_keyboard() && !thread_ask_lets_super {
            if source != InputSource::Human {
                return;
            }
            if !pressed {
                // A key that went down before the ask, or a modifier pressed
                // during it, is let go. No client has the keyboard, so only
                // the seat's own record changes and no key sticks after it.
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
        // Print and Super+Shift+S are the person's desktop capture shortcuts.
        if pressed && (key == KEY_PRINT || (key == KEY_S && held(&SUPER) && held(&SHIFT))) {
            if !self.seat.withheld.contains(&key) {
                self.seat.withheld.push(key);
                if source == InputSource::Human && !self.locked() {
                    self.control_event("screenshot");
                }
            }
            return;
        }
        // The confirm chord, Ctrl+Alt+Enter, is kept by the compositor and
        // never reaches any client. Here no ask has the keyboard: a thread's
        // ask answers it only from the Agent's surface, so a chord pressed in
        // another window, perhaps for the person's own ask to come, can never
        // say yes to a thread's act. With no ask showing, it does nothing.
        if pressed && ENTER.contains(&key) && held(&CTRL) && held(&ALT) {
            if !self.seat.withheld.contains(&key) {
                self.seat.withheld.push(key);
            }
            return;
        }
        // Hardware media and brightness keys belong to the shell for volume,
        // mute, and backlight OSD without leaking to focused clients.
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
                // A key that reaches a window or a shell layer is typing
                // (ADR 0057). Super, and every key Fulcrum kept above, is not.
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

    /// Asks the focused window, if any, to close via `xdg_toplevel.close`.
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
        use crate::modes::Mode;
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
        // Super+Shift+0 sends a thread's window back to its Agent's
        // workspace (`agent_workspaces.rs`).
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
        // The person now moves or resizes the window rather than working in
        // it, so the buttons held stop holding the Agent there.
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
        // The client under a button still held heard `leave` just now, so
        // the button is no longer held anywhere: its release reaches no one,
        // and the pointer finds a window again as soon as the ask ends.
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
                Some((entered, crate::agent_input::FocusHolder::Human)) if *entered == surface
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
            Some((entered, crate::agent_input::FocusHolder::Human)) if *entered == surface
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
            .insert(client_id, (surface, crate::agent_input::FocusHolder::Human));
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
            // Its buttons light up, or go dark, as the pointer comes and goes.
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
            // The pointer drives the window, and no client hears it.
            self.grab_motion();
        } else {
            self.update_pointer_focus(time);
        }
        self.queue_redraw_all();
    }

    /// Moves the pointer by a distance, as a mouse does.
    pub fn pointer_moved_by(&mut self, dx: f64, dy: f64, time: u32) {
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
        let Some(bounds) = self
            .outputs
            .iter()
            .map(|output| output.rect())
            .reduce(|a, b| a.union(&b))
        else {
            return (x, y);
        };
        (
            x.clamp(f64::from(bounds.x), f64::from(bounds.x + bounds.width - 1)),
            y.clamp(f64::from(bounds.y), f64::from(bounds.y + bounds.height - 1)),
        )
    }

    fn update_pointer_focus(&mut self, time: u32) {
        // An ask has the pointer: no client under it may take the pointer or
        // set the cursor's image over the card, whatever asked to look again.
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
                    Some((entered, crate::agent_input::FocusHolder::Human)) if *entered == old_surface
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
                        .insert(client_id, (surface, crate::agent_input::FocusHolder::Human));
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
                    != Some(&(surface, crate::agent_input::FocusHolder::Human))
            {
                self.leave_client_pointer(client_id);
                self.agent_input
                    .client_pointer_focus
                    .insert(client_id, (surface, crate::agent_input::FocusHolder::Human));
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
            // First, so neither a drag nor a move or resize can lose the
            // person letting go.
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
                // A button held from before the ask is let go: its client
                // heard `leave` when the ask took the pointer.
                self.seat.withheld_buttons.retain(|held| *held != button);
                self.seat.buttons.retain(|held| *held != button);
            }
            if pressed && self.ask_is_threads() {
                // A press on a thread's ask is a press on the Agent's surface
                // under it: the surface takes the keyboard, so the ask does.
                self.ask_give_agent_surface_the_keyboard();
            }
            self.ask_pointer_button(button, pressed);
            return;
        }
        // A button that went down on an ask is let go after it ended: no
        // client heard the press, so none hears the release.
        if !pressed && self.seat.withheld_buttons.contains(&button) {
            self.seat.withheld_buttons.retain(|held| *held != button);
            return;
        }
        if self.data.drag.is_some() {
            // A drag leaves pointer focus empty, so the window the person
            // presses or drops on is the one under the pointer. A drop is the
            // person's input there, so it holds as a press does.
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
        // Super with the left button moves the window under the pointer,
        // and with the right button resizes it. Neither press reaches it.
        if pressed && self.seat.buttons.is_empty() && self.seat.keys.iter().any(|held| SUPER.contains(held)) {
            let window = self
                .surface_under(self.pointer.0, self.pointer.1)
                .map(|(surface, _)| self.root_of(surface))
                .and_then(|root| self.toplevel_of(root))
                .filter(|toplevel| self.windows.iter().any(|window| window.surface == *toplevel));
            if let Some(window) = window {
                self.raise(window);
                // The press that begins the move holds the Agent there, as a
                // press that begins an app's own move does; the move after it
                // does not.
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
    pub fn pointer_axis(&mut self, horizontal: f64, vertical: f64, time: u32) {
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
        } else if !self.layer_of(root).is_some_and(|layer| layer.takes_keys()) {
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

    /// The surface under a point of the desktop, and where its corner is:
    /// the shell's overlay and top layers, then popups and windows from the
    /// top down, then its bottom and background layers. A surface's input
    /// region decides which of its points count.
    pub(crate) fn surface_under(&self, x: f64, y: f64) -> Option<(SurfaceId, (f64, f64))> {
        use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_shell_v1::layer;
        let point = (x.floor() as i32, y.floor() as i32);
        // While the session is locked, only the lock screen is under the
        // pointer.
        if self.locked() {
            let hit = self.layers.iter().rev().find_map(|surface| {
                (surface.mapped && self.is_lock_screen(surface.surface))
                    .then(|| self.tree_hit(surface.surface, (surface.rect.x, surface.rect.y), point, 0))
                    .flatten()
            })?;
            return Some((hit.0, (f64::from(hit.1.0), f64::from(hit.1.1))));
        }
        let layers = |kinds: [u32; 2]| {
            kinds.into_iter().find_map(|kind| {
                self.layers
                    .iter()
                    .rev()
                    .filter(|surface| surface.mapped && surface.layer() == kind)
                    .find_map(|surface| self.tree_hit(surface.surface, (surface.rect.x, surface.rect.y), point, 0))
            })
        };
        // As drawn: a fullscreen window, and every window above it, are
        // above the top layers, and each window's popups are with it.
        let on_point = self
            .outputs
            .iter()
            .find(|output| output.rect().contains(point.0, point.1))
            .map_or(self.workspace, |output| self.workspace_on_output(output.number));
        let showing: Vec<&crate::windows::Window> = self
            .windows
            .iter()
            .filter(|window| window.workspace == on_point)
            .collect();
        let split = showing
            .iter()
            .rposition(|window| window.mode == crate::modes::Mode::Fullscreen)
            .unwrap_or(showing.len());
        let (below, above) = showing.split_at(split);
        let popup_hit = |of: &dyn Fn(Option<SurfaceId>) -> bool| {
            self.popups.iter().rev().find_map(|popup| {
                if !self.xdg.get(popup).is_some_and(|xdg| xdg.mapped) || !of(self.toplevel_of(*popup)) {
                    return None;
                }
                let corner = self.xdg_location(*popup, 0)?;
                let geometry = self.window_geometry(*popup);
                self.tree_hit(*popup, (corner.0 - geometry.x, corner.1 - geometry.y), point, 0)
            })
        };
        let windows_hit = |windows: &[&crate::windows::Window]| {
            windows.iter().rev().find_map(|window| {
                let geometry = self.window_geometry(window.surface);
                let origin = (window.location.0 - geometry.x, window.location.1 - geometry.y);
                self.tree_hit(window.surface, origin, point, 0)
            })
        };
        let among = |windows: &[&crate::windows::Window], toplevel: Option<SurfaceId>| {
            windows.iter().any(|window| Some(window.surface) == toplevel)
        };
        let hit = popup_hit(&|toplevel| toplevel.is_none())
            .or_else(|| layers([layer::OVERLAY, layer::OVERLAY]))
            .or_else(|| popup_hit(&|toplevel| among(above, toplevel)))
            .or_else(|| windows_hit(above))
            .or_else(|| layers([layer::TOP, layer::TOP]))
            .or_else(|| popup_hit(&|toplevel| among(below, toplevel)))
            .or_else(|| windows_hit(below))
            .or_else(|| layers([layer::BOTTOM, layer::BACKGROUND]))?;
        Some((hit.0, (f64::from(hit.1.0), f64::from(hit.1.1))))
    }

    /// The surface of a tree at a point, topmost first, with its corner.
    pub(crate) fn tree_hit(
        &self,
        id: SurfaceId,
        origin: (i32, i32),
        point: (i32, i32),
        depth: usize,
    ) -> Option<(SurfaceId, (i32, i32))> {
        let surface = self.surfaces.get(&id)?;
        surface.current.content.as_ref()?;
        for member in surface.stack.iter().rev() {
            if *member == id {
                let (width, height) = surface.current.size();
                let local = (point.0 - origin.0, point.1 - origin.1);
                let inside = local.0 >= 0 && local.1 >= 0 && local.0 < width && local.1 < height;
                let accepts = surface
                    .current
                    .input
                    .as_ref()
                    .is_none_or(|region| region.contains(local.0, local.1));
                if inside && accepts {
                    return Some((id, origin));
                }
            } else if depth < crate::surface::MAX_SUBSURFACE_DEPTH
                && let Some(child) = self.surfaces.get(member)
            {
                let at = (origin.0 + child.position.0, origin.1 + child.position.1);
                if let Some(hit) = self.tree_hit(*member, at, point, depth + 1) {
                    return Some(hit);
                }
            }
        }
        None
    }
}

fn media_key_event(key: u32) -> Option<&'static str> {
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
