use fulcrum_wire::{
    Fixed, ObjectId,
    protocol::pointer_gestures_unstable_v1::{zwp_pointer_gesture_pinch_v1, zwp_pointer_gestures_v1},
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::ids::{ClientId, SurfaceId},
};

pub(crate) type ActivePinch = (SurfaceId, Vec<(ClientId, u32, u32)>);

impl State {
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pinch_begin_for_tests(&mut self, time: u32, fingers: u32) {
        self.pointer_gesture_pinch_begin(time, fingers);
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pinch_update_for_tests(&mut self, time: u32, dx: f64, dy: f64, scale: f64, rotation: f64) {
        self.pointer_gesture_pinch_update(time, dx, dy, scale, rotation);
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pinch_end_for_tests(&mut self, time: u32, cancelled: bool) {
        self.pointer_gesture_pinch_end(time, cancelled);
    }

    pub(crate) fn pointer_gestures_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: zwp_pointer_gestures_v1::Request,
    ) -> Result<(), ProtocolError> {
        let invalid_pointer = |pointer: u32| ProtocolError {
            object,
            code: fulcrum_wire::protocol::wayland::wl_display::error::INVALID_OBJECT,
            message: format!("object {pointer} is not a wl_pointer"),
        };
        match request {
            zwp_pointer_gestures_v1::Request::GetPinchGesture { id, pointer } => {
                if !self.client(client_id).is_some_and(|client| {
                    client
                        .objects
                        .get(&pointer.0)
                        .is_some_and(|object| matches!(object.kind, ObjectKind::Pointer))
                }) {
                    return Err(invalid_pointer(pointer.0));
                }
                self.dispatching_client(client_id).create(
                    id,
                    std::borrow::Cow::Borrowed(zwp_pointer_gesture_pinch_v1::NAME),
                    Some(&zwp_pointer_gesture_pinch_v1::INFO),
                    version,
                    ObjectKind::PointerGesturePinch { pointer: pointer.0 },
                )?;
            }
            zwp_pointer_gestures_v1::Request::Release => {}
            zwp_pointer_gestures_v1::Request::GetSwipeGesture { .. }
            | zwp_pointer_gestures_v1::Request::GetHoldGesture { .. } => {
                return Err(ProtocolError {
                    object,
                    code: fulcrum_wire::protocol::wayland::wl_display::error::INVALID_METHOD,
                    message: "Fulcrum supports pinch gestures only".into(),
                });
            }
        }
        Ok(())
    }

    pub(crate) fn pointer_gesture_pinch_begin(&mut self, time: u32, fingers: u32) {
        self.note_human_gesture();
        self.cancel_pointer_gesture();
        let Some((surface, _)) = self.seat.pointer_focus() else {
            return;
        };
        let Some(client_id) = self.surface(surface).map(|surface| surface.client) else {
            return;
        };
        if !self.agent_input.client_has_human_pointer_focus(client_id, surface) {
            return;
        }
        let objects = self.clients.get(&client_id).map_or_else(Vec::new, |client| {
            client
                .objects
                .iter()
                .filter_map(|(id, object)| match object.kind {
                    ObjectKind::PointerGesturePinch { pointer }
                        if client
                            .objects
                            .get(&pointer)
                            .is_some_and(|pointer| matches!(pointer.kind, ObjectKind::Pointer)) =>
                    {
                        Some((*id, pointer))
                    }
                    _ => None,
                })
                .map(|(id, pointer)| (client_id, id, pointer))
                .collect::<Vec<_>>()
        });
        if objects.is_empty() {
            return;
        }
        let serial = self.next_serial();
        let Some(surface_object) = self.surface(surface).map(|surface| surface.object) else {
            return;
        };
        for (_, object, _) in &objects {
            if let Some(client) = self.client_mut(client_id) {
                client.send(
                    *object,
                    zwp_pointer_gesture_pinch_v1::Event::Begin {
                        serial,
                        time,
                        surface: ObjectId(surface_object),
                        fingers,
                    },
                );
            }
        }
        self.active_pinch = Some((surface, objects));
    }

    pub(crate) fn pointer_gesture_pinch_update(&mut self, time: u32, dx: f64, dy: f64, scale: f64, rotation: f64) {
        self.note_human_gesture();
        if !self.pointer_gesture_focus_is_active() {
            self.cancel_pointer_gesture();
            return;
        }
        let Some((_, objects)) = &self.active_pinch else {
            return;
        };
        for (client_id, object, pointer) in objects.clone() {
            if let Some(client) = self.client_mut(client_id)
                && client.objects.get(&object).is_some_and(|gesture| {
                    matches!(
                        gesture.kind,
                        ObjectKind::PointerGesturePinch { pointer: current } if current == pointer
                    )
                })
                && client
                    .objects
                    .get(&pointer)
                    .is_some_and(|pointer| matches!(pointer.kind, ObjectKind::Pointer))
            {
                client.send(
                    object,
                    zwp_pointer_gesture_pinch_v1::Event::Update {
                        time,
                        dx: Fixed::from_f64(dx),
                        dy: Fixed::from_f64(dy),
                        scale: Fixed::from_f64(scale),
                        rotation: Fixed::from_f64(rotation),
                    },
                );
            }
        }
    }

    pub(crate) fn pointer_gesture_pinch_end(&mut self, time: u32, cancelled: bool) {
        self.note_human_gesture();
        if !cancelled && !self.pointer_gesture_focus_is_active() {
            self.cancel_pointer_gesture();
            return;
        }
        self.finish_pointer_gesture(time, cancelled);
    }

    pub(crate) fn cancel_pointer_gesture(&mut self) {
        if self.active_pinch.is_some() {
            let time = self.start_time.elapsed().as_millis() as u32;
            self.finish_pointer_gesture(time, true);
        }
    }

    fn pointer_gesture_focus_is_active(&self) -> bool {
        let Some((surface, _)) = self.seat.pointer_focus() else {
            return false;
        };
        self.active_pinch.as_ref().is_some_and(|(active, _)| *active == surface)
            && self.surface(surface).is_some_and(|surface_state| {
                self.agent_input
                    .client_has_human_pointer_focus(surface_state.client, surface)
            })
    }

    fn finish_pointer_gesture(&mut self, time: u32, cancelled: bool) {
        let Some((_, objects)) = self.active_pinch.take() else {
            return;
        };
        let serial = self.next_serial();
        for (client_id, object, pointer) in objects {
            if let Some(client) = self.client_mut(client_id)
                && client.objects.get(&object).is_some_and(|gesture| {
                    matches!(
                        gesture.kind,
                        ObjectKind::PointerGesturePinch { pointer: current } if current == pointer
                    )
                })
                && client
                    .objects
                    .get(&pointer)
                    .is_some_and(|pointer| matches!(pointer.kind, ObjectKind::Pointer))
            {
                client.send(
                    object,
                    zwp_pointer_gesture_pinch_v1::Event::End {
                        serial,
                        time,
                        cancelled: i32::from(cancelled),
                    },
                );
            }
        }
    }

    fn note_human_gesture(&mut self) {
        crate::timing::note_input();
        self.input_seen();
    }
}
