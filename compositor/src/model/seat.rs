use fulcrum_sys::xkb::{Keyboard, KeymapNames, Modifiers};

use crate::{
    log,
    model::{cursor::Cursor, ids::SurfaceId},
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
    pub(crate) keys: Vec<u32>,
    /// Buttons held. While any is, the pointer stays with its surface.
    pub(crate) buttons: Vec<u32>,
    /// The first press of the current implicit grab, as sent to the client.
    pub(crate) drag_press: Option<(SurfaceId, u32)>,
    /// Keys the compositor took: pressed with Super held. Their releases are
    /// taken too, and no client ever hears of them.
    pub(crate) withheld: Vec<u32>,
    /// Buttons that went down while an ask had the pointer. Their releases
    /// are taken too, and no client ever hears of them.
    pub(crate) withheld_buttons: Vec<u32>,
    /// Super is held, and nothing else was pressed since it went down.
    pub(crate) super_alone: bool,
    /// The image a client set, if it has the pointer and set one.
    pub(crate) cursor: Option<Cursor>,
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

    pub(crate) fn keys_array(&self) -> Vec<u8> {
        self.keys.iter().flat_map(|key| key.to_ne_bytes()).collect()
    }
}
