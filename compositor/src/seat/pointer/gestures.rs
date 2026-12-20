use fulcrum_sys::libinput::{Gesture, GestureKind};
use fulcrum_wire::{
    Fixed, ObjectId,
    protocol::{
        pointer_gestures_unstable_v1::{
            zwp_pointer_gesture_pinch_v1 as pinch, zwp_pointer_gesture_swipe_v1 as swipe,
            zwp_pointer_gestures_v1::Request,
        },
        wayland::wl_display,
    },
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::{ids::ClientId, seat::ActiveGesture},
};

impl State {
    pub(crate) fn pointer_gestures_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: Request,
    ) -> Result<(), ProtocolError> {
        let (id, pointer, kind, info) = match request {
            Request::GetPinchGesture { id, pointer } => (id, pointer.0, GestureKind::Pinch, &pinch::INFO),
            Request::GetSwipeGesture { id, pointer } => (id, pointer.0, GestureKind::Swipe, &swipe::INFO),
            Request::Release => return Ok(()),
            Request::GetHoldGesture { .. } => {
                return Err(ProtocolError {
                    object,
                    code: wl_display::error::INVALID_METHOD,
                    message: "hold gestures require version 3".into(),
                });
            }
        };
        let client = self.dispatching_client(client_id);
        if !client
            .objects
            .get(&pointer)
            .is_some_and(|o| matches!(o.kind, ObjectKind::Pointer))
        {
            return Err(ProtocolError {
                object,
                code: wl_display::error::INVALID_OBJECT,
                message: format!("object {pointer} is not a wl_pointer"),
            });
        }
        client.create(
            id,
            info.name.into(),
            Some(info),
            version,
            ObjectKind::PointerGesture {
                kind,
                pointer: Some(pointer),
            },
        )
    }

    pub(crate) fn forget_gesture_object(&mut self, client: ClientId, object: u32) {
        self.seat.remove_gesture_object(client, object);
    }

    pub(in crate::seat) fn release_gesture_pointer(&mut self, client_id: ClientId, pointer: u32) {
        let Some(client) = self.client_mut(client_id) else {
            return;
        };
        let mut removed = std::collections::HashSet::new();
        for (&id, object) in &mut client.objects {
            if let ObjectKind::PointerGesture { pointer: source, .. } = &mut object.kind
                && *source == Some(pointer)
            {
                *source = None;
                removed.insert(id);
            }
        }
        if let Some(mut active) = self.seat.take_gesture() {
            if active.client == client_id {
                let dismissed = active
                    .objects
                    .extract_if(.., |id| removed.contains(id))
                    .collect::<Vec<_>>();
                if !dismissed.is_empty() {
                    self.send_gesture_end(client_id, active.kind, dismissed, active.time, true);
                }
            }
            if !active.objects.is_empty() {
                self.seat.begin_gesture(active);
            }
        }
    }

    pub(crate) fn begin_pointer_gesture(&mut self, time: u32, kind: GestureKind, fingers: u32) {
        self.cancel_pointer_gesture();
        let Some((surface, origin)) = self.seat.pointer_focus() else {
            return;
        };
        let Some((client_id, surface_object)) = self.surface(surface).map(|s| (s.client, ObjectId(s.object))) else {
            return;
        };
        let Some(client) = self.client(client_id) else { return };
        let objects: Vec<_> = client
            .objects
            .iter()
            .filter_map(|(&id, object)| match object.kind {
                ObjectKind::PointerGesture {
                    kind: subscribed,
                    pointer: Some(_),
                } if subscribed == kind => Some(id),
                _ => None,
            })
            .collect();
        if objects.is_empty() {
            return;
        }
        self.ensure_human_pointer_wire_focus(
            surface,
            (self.pointer_at().0 - origin.0, self.pointer_at().1 - origin.1),
        );
        if !self.agent_input.client_has_human_pointer_focus(client_id, surface) {
            return;
        }
        let serial = self.next_serial();
        self.record_human_serial(serial);
        let Some(client) = self.client_mut(client_id) else {
            return;
        };
        for &id in &objects {
            match kind {
                GestureKind::Pinch => client.send(
                    id,
                    pinch::Event::Begin {
                        serial,
                        time,
                        surface: surface_object,
                        fingers,
                    },
                ),
                GestureKind::Swipe => client.send(
                    id,
                    swipe::Event::Begin {
                        serial,
                        time,
                        surface: surface_object,
                        fingers,
                    },
                ),
            }
        }
        self.seat.begin_gesture(ActiveGesture {
            client: client_id,
            surface,
            kind,
            objects,
            time,
        });
    }

    pub(crate) fn continue_pointer_gesture(&mut self, time: u32, event: Gesture) {
        let Some(mut active) = self.seat.take_gesture() else {
            return;
        };
        let focused = self
            .seat
            .pointer_focus()
            .is_some_and(|(surface, _)| surface == active.surface)
            && self
                .agent_input
                .client_has_human_pointer_focus(active.client, active.surface);
        if !focused {
            self.send_gesture_end(active.client, active.kind, active.objects, time, true);
            return;
        }
        if let Gesture::End { kind, cancelled } = event
            && kind == active.kind
        {
            self.send_gesture_end(active.client, active.kind, active.objects, time, cancelled);
            return;
        }
        let Some(client) = self.client_mut(active.client) else {
            return;
        };
        for &id in &active.objects {
            match (active.kind, event) {
                (
                    GestureKind::Pinch,
                    Gesture::Pinch {
                        dx,
                        dy,
                        scale,
                        rotation,
                    },
                ) => {
                    client.send(
                        id,
                        pinch::Event::Update {
                            time,
                            dx: Fixed::from_f64(dx),
                            dy: Fixed::from_f64(dy),
                            scale: Fixed::from_f64(scale),
                            rotation: Fixed::from_f64(rotation),
                        },
                    );
                }
                (GestureKind::Swipe, Gesture::Swipe { dx, dy }) => {
                    client.send(
                        id,
                        swipe::Event::Update {
                            time,
                            dx: Fixed::from_f64(dx),
                            dy: Fixed::from_f64(dy),
                        },
                    );
                }
                _ => {
                    self.seat.begin_gesture(active);
                    return;
                }
            }
        }
        active.time = time;
        self.seat.begin_gesture(active);
    }
}
