use std::os::fd::OwnedFd;

use fulcrum_sys::xkb::{Composer, Keyboard, KeymapNames, Modifiers, TYPED_ROOM};

use crate::{
    log,
    model::{
        cursor::Cursor,
        ids::{ClientId, SurfaceId},
    },
};

/// Key repeat: keys a second, and the wait before the first repeat in
/// milliseconds.
pub(crate) const REPEAT: (i32, i32) = (25, 200);

/// Runtime-configurable input preferences applied without restarting Fulcrum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InputConfig {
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

pub(crate) struct ActiveGesture {
    pub(crate) client: ClientId,
    pub(crate) surface: SurfaceId,
    pub(crate) kind: fulcrum_sys::libinput::GestureKind,
    pub(crate) objects: Vec<u32>,
    pub(crate) time: u32,
}

pub(crate) struct Seat {
    gesture: Option<ActiveGesture>,
    keyboard: Option<Keyboard>,
    input: InputConfig,
    keyboard_focus: Option<SurfaceId>,
    /// The desktop's focus underneath a lock screen or an exclusive layer.
    desktop_keyboard_focus: Option<SurfaceId>,
    /// Windows that have held the desktop keyboard, oldest to most recent.
    keyboard_history: Vec<SurfaceId>,
    /// The surface under the pointer, and where its corner is on the
    /// desktop.
    pointer_focus: Option<(SurfaceId, (f64, f64))>,
    pointer_local: (f64, f64),
    /// Keys held, as evdev codes.
    keys: Vec<u32>,
    physical_modifiers: Vec<u32>,
    /// Buttons held. While any is, the pointer stays with its surface.
    buttons: Vec<u32>,
    /// The first press of the current implicit grab, as sent to the client.
    drag_press: Option<(SurfaceId, u32)>,
    /// Keys the compositor took: pressed with Super held. Their releases are
    /// taken too, and no client ever hears of them.
    withheld: Vec<u32>,
    typed_over_card: Vec<u32>,
    /// Buttons that went down while an ask had the pointer. Their releases
    /// are taken too, and no client ever hears of them.
    withheld_buttons: Vec<u32>,
    /// Super is held, and nothing else was pressed since it went down.
    super_alone: bool,
    /// Accumulated vertical scroll delta for bare-desktop `Super` + scroll on one output.
    scale_scroll: Option<(u64, f64)>,
    /// The image a client set, if it has the pointer and set one.
    cursor: Option<Cursor>,
    bar_click: Option<(SurfaceId, u32, (f64, f64))>,
}

impl Seat {
    pub(crate) fn new() -> Self {
        let keyboard = match Keyboard::new(&KeymapNames::default()) {
            Ok(keyboard) => Some(keyboard),
            Err(error) => {
                log::error!("no keymap: {error}; no client will get a keyboard");
                None
            }
        };
        Seat {
            gesture: None,
            keyboard,
            input: InputConfig::default(),
            keyboard_focus: None,
            desktop_keyboard_focus: None,
            keyboard_history: Vec::new(),
            pointer_focus: None,
            pointer_local: (0.0, 0.0),
            keys: Vec::new(),
            physical_modifiers: Vec::new(),
            withheld: Vec::new(),
            typed_over_card: Vec::new(),
            withheld_buttons: Vec::new(),
            super_alone: false,
            scale_scroll: None,
            cursor: None,
            bar_click: None,
            buttons: Vec::new(),
            drag_press: None,
        }
    }

    pub(crate) fn gesture(&self) -> Option<&ActiveGesture> {
        self.gesture.as_ref()
    }

    pub(crate) fn take_gesture(&mut self) -> Option<ActiveGesture> {
        self.gesture.take()
    }

    pub(crate) fn begin_gesture(&mut self, gesture: ActiveGesture) {
        self.gesture = Some(gesture);
    }

    pub(crate) fn remove_gesture_object(&mut self, client: ClientId, object: u32) {
        if let Some(active) = &mut self.gesture
            && active.client == client
        {
            active.objects.retain(|id| *id != object);
            if active.objects.is_empty() {
                self.gesture = None;
            }
        }
    }

    pub(crate) fn has_keyboard(&self) -> bool {
        self.keyboard.is_some()
    }

    pub(crate) fn keymap(&self) -> Option<(OwnedFd, u32)> {
        self.keyboard.as_ref().and_then(|keyboard| keyboard.keymap().ok())
    }

    pub(crate) fn set_keyboard(&mut self, keyboard: Keyboard) {
        self.keyboard = Some(keyboard);
    }

    pub(crate) fn input_config(&self) -> &InputConfig {
        &self.input
    }

    pub(crate) fn set_input_config(&mut self, config: InputConfig) {
        self.input = config;
    }

    pub(crate) fn modifiers(&self) -> Modifiers {
        self.keyboard.as_ref().map_or_default(Keyboard::modifiers)
    }

    pub(crate) fn keys_array(&self) -> Vec<u8> {
        self.keys.iter().flat_map(|key| key.to_ne_bytes()).collect()
    }

    pub(crate) fn keyboard_focus(&self) -> Option<SurfaceId> {
        self.keyboard_focus
    }

    pub(crate) fn set_keyboard_focus(&mut self, surface: Option<SurfaceId>) {
        self.keyboard_focus = surface;
    }

    pub(crate) fn desktop_keyboard_focus(&self) -> Option<SurfaceId> {
        self.desktop_keyboard_focus
    }

    pub(crate) fn set_desktop_keyboard_focus(&mut self, surface: Option<SurfaceId>) {
        self.desktop_keyboard_focus = surface;
    }

    pub(crate) fn record_keyboard_history(&mut self, window: SurfaceId) {
        self.keyboard_history.retain(|id| *id != window);
        self.keyboard_history.push(window);
    }

    pub(crate) fn remove_from_keyboard_history(&mut self, surface: SurfaceId) {
        self.keyboard_history.retain(|id| *id != surface);
    }

    pub(crate) fn keyboard_history_rev(&self) -> impl Iterator<Item = SurfaceId> + '_ {
        self.keyboard_history.iter().rev().copied()
    }

    pub(crate) fn pointer_focus(&self) -> Option<(SurfaceId, (f64, f64))> {
        self.pointer_focus
    }

    pub(crate) fn pointer_local(&self) -> (f64, f64) {
        self.pointer_local
    }

    pub(crate) fn set_pointer_focus(&mut self, surface: SurfaceId, origin: (f64, f64), local: (f64, f64)) {
        self.pointer_focus = Some((surface, origin));
        self.pointer_local = local;
    }

    pub(crate) fn take_pointer_focus(&mut self) -> Option<(SurfaceId, (f64, f64))> {
        self.pointer_focus.take()
    }

    pub(crate) fn clear_pointer_focus_if(&mut self, surface: SurfaceId) {
        if self.pointer_focus.is_some_and(|(focus, _)| focus == surface) {
            self.pointer_focus = None;
        }
    }

    pub(crate) fn cursor(&self) -> Option<Cursor> {
        self.cursor
    }

    pub(crate) fn set_cursor(&mut self, cursor: Option<Cursor>) {
        self.cursor = cursor;
    }

    pub(crate) fn take_cursor(&mut self) -> Option<Cursor> {
        self.cursor.take()
    }

    pub(crate) fn drag_press(&self) -> Option<(SurfaceId, u32)> {
        self.drag_press
    }

    pub(crate) fn set_drag_press(&mut self, press: Option<(SurfaceId, u32)>) {
        self.drag_press = press;
    }

    pub(crate) fn has_drag_press(&self, origin: SurfaceId, serial: u32) -> bool {
        self.drag_press == Some((origin, serial))
            && self.pointer_focus.is_some_and(|(surface, _)| surface == origin)
            && !self.buttons.is_empty()
    }

    pub(crate) fn physical_modifier(&mut self, key: u32, pressed: bool) {
        self.physical_modifiers.retain(|held| *held != key);
        if pressed {
            self.physical_modifiers.push(key);
        }
    }

    pub(crate) fn physical_modifier_held(&self, keys: &[u32]) -> bool {
        self.physical_modifiers.iter().any(|held| keys.contains(held))
    }

    pub(crate) fn any_key_held(&self, keys: &[u32]) -> bool {
        self.keys.iter().any(|held| keys.contains(held))
    }

    pub(crate) fn any_key_withheld(&self, keys: &[u32]) -> bool {
        self.withheld.iter().any(|held| keys.contains(held))
    }

    pub(crate) fn has_input_held(&self) -> bool {
        !self.keys.is_empty()
            || !self.buttons.is_empty()
            || !self.physical_modifiers.is_empty()
            || !self.withheld.is_empty()
            || !self.withheld_buttons.is_empty()
            || self.gesture.is_some()
    }

    pub(crate) fn has_buttons_held(&self) -> bool {
        !self.buttons.is_empty()
    }

    pub(crate) fn first_button_held(&self) -> Option<u32> {
        self.buttons.first().copied()
    }

    pub(crate) fn double_click_bar(&mut self, window: Option<SurfaceId>, time: u32, at: (f64, f64)) -> bool {
        let last = self.bar_click.take();
        if let Some(window) = window {
            if let Some((id, then, from)) = last
                && id == window
                && time.wrapping_sub(then) <= 400
                && (at.0 - from.0).hypot(at.1 - from.1) <= 4.0
            {
                return true;
            }
            self.bar_click = Some((window, time, at));
        }
        false
    }

    pub(crate) fn clear_buttons(&mut self) {
        self.buttons.clear();
    }

    pub(crate) fn press_button(&mut self, button: u32) {
        if !self.buttons.contains(&button) {
            self.buttons.push(button);
        }
    }

    pub(crate) fn release_button(&mut self, button: u32) {
        self.buttons.retain(|held| *held != button);
    }

    pub(crate) fn withhold_button(&mut self, button: u32) {
        if !self.withheld_buttons.contains(&button) {
            self.withheld_buttons.push(button);
        }
    }

    pub(crate) fn release_withheld_button(&mut self, button: u32) -> bool {
        if self.withheld_buttons.contains(&button) {
            self.withheld_buttons.retain(|held| *held != button);
            true
        } else {
            false
        }
    }

    pub(crate) fn release_button_during_ask(&mut self, button: u32) {
        self.withheld_buttons.retain(|held| *held != button);
        self.buttons.retain(|held| *held != button);
    }

    pub(crate) fn withhold_held_buttons(&mut self) {
        for button in std::mem::take(&mut self.buttons) {
            if !self.withheld_buttons.contains(&button) {
                self.withheld_buttons.push(button);
            }
        }
    }

    pub(crate) fn super_pressed(&mut self) {
        self.super_alone = self.keys.is_empty() && self.buttons.is_empty();
    }

    pub(crate) fn take_super_alone(&mut self) -> bool {
        std::mem::take(&mut self.super_alone)
    }

    pub(crate) fn clear_super_alone(&mut self) {
        self.super_alone = false;
    }

    pub(crate) fn accumulate_scale_scroll(&mut self, output: u64, delta: f64, threshold: f64) -> i32 {
        let mut acc = match self.scale_scroll {
            Some((current, acc)) if current == output => acc,
            _ => 0.0,
        };
        acc += delta;
        let steps = (acc / threshold).trunc() as i32;
        acc -= f64::from(steps) * threshold;
        self.scale_scroll = Some((output, acc));
        steps
    }

    pub(crate) fn reset_scale_scroll(&mut self) {
        self.scale_scroll = None;
    }

    pub(crate) fn withhold_key(&mut self, key: u32) -> bool {
        if !self.withheld.contains(&key) {
            self.withheld.push(key);
            true
        } else {
            false
        }
    }

    pub(crate) fn typed(&self, key: u32, composer: Option<&mut Composer>, text: &mut [u8; TYPED_ROOM]) -> usize {
        self.keyboard
            .as_ref()
            .map_or(0, |keyboard| keyboard.typed(key + 8, composer, text))
    }

    pub(crate) fn caps_lock(&self) -> bool {
        self.keyboard.as_ref().is_some_and(Keyboard::caps_lock)
    }

    pub(crate) fn press_key_over_card(&mut self, key: u32) {
        if !self.withhold_key(key) {
            return;
        }
        self.typed_over_card.push(key);
        if let Some(keyboard) = self.keyboard.as_mut() {
            keyboard.update(key + 8, true);
        }
    }

    pub(crate) fn release_withheld_key(&mut self, key: u32) -> bool {
        if self.withheld.contains(&key) {
            self.withheld.retain(|held| *held != key);
            if self.typed_over_card.contains(&key) {
                self.typed_over_card.retain(|held| *held != key);
                if let Some(keyboard) = self.keyboard.as_mut() {
                    keyboard.update(key + 8, false);
                }
            }
            true
        } else {
            false
        }
    }

    pub(crate) fn release_held_key_during_ask(&mut self, key: u32) {
        if self.keys.contains(&key) {
            self.keys.retain(|held| *held != key);
            if let Some(keyboard) = self.keyboard.as_mut() {
                keyboard.update(key + 8, false);
            }
        }
    }

    pub(crate) fn press_modifier_during_ask(&mut self, key: u32) {
        if !self.keys.contains(&key) {
            self.keys.push(key);
        }
        if let Some(keyboard) = self.keyboard.as_mut() {
            keyboard.update(key + 8, true);
        }
    }

    pub(crate) fn update_key(&mut self, key: u32, pressed: bool) -> bool {
        if pressed {
            if !self.keys.contains(&key) {
                self.keys.push(key);
            }
        } else {
            self.keys.retain(|held| *held != key);
        }
        self.keyboard
            .as_mut()
            .is_some_and(|keyboard| keyboard.update(key + 8, pressed))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn held_keys_and_buttons(&self) -> (Vec<u32>, Vec<u32>) {
        (self.keys.clone(), self.buttons.clone())
    }
}
