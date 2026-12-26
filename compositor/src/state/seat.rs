//! What the modules outside the seat ask of it and tell it: who has the
//! keyboard, what the pointer shows, and the few things they let go of.

use fulcrum_sys::xkb::{Composer, TYPED_ROOM};

use crate::{
    State,
    model::{
        cursor::Cursor,
        ids::{ClientId, SurfaceId},
        seat::InputConfig,
    },
};

impl State {
    pub(crate) fn reset_scale_scroll(&mut self) {
        self.seat.reset_scale_scroll();
    }

    /// The window or layer the keyboard goes back to when a lock screen or
    /// an exclusive layer lets go of it.
    pub(crate) fn desktop_keyboard_focus(&self) -> Option<SurfaceId> {
        self.seat.desktop_keyboard_focus()
    }

    /// Nothing has the keyboard underneath what holds it now.
    pub(crate) fn forget_desktop_keyboard_focus(&mut self) {
        self.seat.set_desktop_keyboard_focus(None);
    }

    /// The pointer is over nothing.
    pub(crate) fn forget_pointer_focus(&mut self) {
        self.cancel_pointer_gesture();
        self.seat.take_pointer_focus();
    }

    /// The first press of the pointer's implicit grab, as its client heard
    /// it.
    pub(crate) fn drag_press(&self) -> Option<(SurfaceId, u32)> {
        self.seat.drag_press()
    }

    /// No press can start a drag any longer.
    pub(crate) fn forget_drag_press(&mut self) {
        self.seat.set_drag_press(None);
    }

    /// The image the client under the pointer set, if it set one.
    pub(crate) fn client_cursor(&self) -> Option<Cursor> {
        self.seat.cursor()
    }

    pub(crate) fn set_client_cursor(&mut self, cursor: Option<Cursor>) {
        self.seat.set_cursor(cursor);
    }

    /// The image a client set, which is set no more.
    pub(crate) fn take_client_cursor(&mut self) -> Option<Cursor> {
        self.seat.take_cursor()
    }

    /// How the person set up their keyboard and pointer.
    pub(crate) fn input_config(&self) -> &InputConfig {
        self.seat.input_config()
    }

    pub(crate) fn key_types(&self, key: u32, composer: Option<&mut Composer>, text: &mut [u8; TYPED_ROOM]) -> usize {
        self.seat.typed(key, composer, text)
    }

    pub(crate) fn caps_lock(&self) -> bool {
        self.seat.caps_lock()
    }

    pub(crate) fn key_withheld(&self, key: u32) -> bool {
        self.seat.any_key_withheld(&[key])
    }

    /// Whether a button of the pointer is held.
    pub(crate) fn any_button_held(&self) -> bool {
        self.seat.has_buttons_held()
    }

    /// The surface that has the keyboard.
    pub(crate) fn keyboard_focus_surface(&self) -> Option<SurfaceId> {
        self.seat.keyboard_focus()
    }

    pub(crate) fn forget_client_gesture(&mut self, client: ClientId) {
        if self.seat.gesture().is_some_and(|active| active.client == client) {
            self.seat.take_gesture();
        }
    }

    pub(crate) fn cancel_client_gesture(&mut self, client: ClientId) {
        if self.seat.gesture().is_some_and(|active| active.client == client) {
            self.cancel_pointer_gesture();
        }
    }

    pub(crate) fn cancel_pointer_gesture(&mut self) {
        if let Some(active) = self.seat.take_gesture() {
            self.send_gesture_end(active.client, active.kind, active.objects, active.time, true);
        }
    }

    pub(crate) fn send_gesture_end(
        &mut self,
        client_id: ClientId,
        kind: fulcrum_sys::libinput::GestureKind,
        objects: Vec<u32>,
        time: u32,
        cancelled: bool,
    ) {
        use fulcrum_sys::libinput::GestureKind;
        use fulcrum_wire::protocol::pointer_gestures_unstable_v1::{
            zwp_pointer_gesture_pinch_v1 as pinch, zwp_pointer_gesture_swipe_v1 as swipe,
        };

        let serial = self.next_serial();
        self.record_human_serial(serial);
        let Some(client) = self.client_mut(client_id) else {
            return;
        };
        let cancelled = i32::from(cancelled);
        for id in objects {
            match kind {
                GestureKind::Pinch => client.send(
                    id,
                    pinch::Event::End {
                        serial,
                        time,
                        cancelled,
                    },
                ),
                GestureKind::Swipe => client.send(
                    id,
                    swipe::Event::End {
                        serial,
                        time,
                        cancelled,
                    },
                ),
            }
        }
    }
}
