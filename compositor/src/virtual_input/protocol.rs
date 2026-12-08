use std::{collections::VecDeque, sync::Arc};

use fulcrum_sys::xkb::Modifiers;
use fulcrum_wire::protocol::{
    virtual_keyboard_unstable_v1::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1},
    wayland::{wl_display, wl_keyboard, wl_pointer},
    wlr_virtual_pointer_unstable_v1::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1},
};

use super::{AXIS_STEP, BUTTONS, KEY_MAX, VirtualDeviceId, queue::clamp_into, read_keymap};
use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::{
        agent_input::{SealedKeymap, VirtualKey},
        ids::{ClientId, SurfaceId},
        output::Output,
        virtual_input::{PointerAt, Queue, VirtualEvent, VirtualKeyboard, VirtualPointer},
    },
};

impl State {
    /// How many virtual events Fulcrum has dropped.
    #[doc(hidden)]
    pub fn virtual_events_dropped(&self) -> u64 {
        self.virtual_input.dropped
    }

    /// How many virtual events wait in every thread's queue.
    #[doc(hidden)]
    pub fn virtual_events_waiting(&self) -> usize {
        self.virtual_input.queues.values().map(|q| q.events.len()).sum()
    }

    fn thread_socket_of(&self, client_id: ClientId) -> Option<u64> {
        self.clients.get(&client_id)?.identity.thread_socket()
    }

    pub(crate) fn virtual_keyboard_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: zwp_virtual_keyboard_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        let zwp_virtual_keyboard_manager_v1::Request::CreateVirtualKeyboard { seat: _, id } = request;
        let Some(thread_socket) = self.thread_socket_of(client_id) else {
            return Err(ProtocolError {
                object,
                code: zwp_virtual_keyboard_manager_v1::error::UNAUTHORIZED,
                message: "a virtual keyboard is for a thread's socket alone".into(),
            });
        };
        let device = self.virtual_input.next();
        let client = self.dispatching_client(client_id);
        client.create(
            id,
            std::borrow::Cow::Borrowed(zwp_virtual_keyboard_v1::NAME),
            Some(&zwp_virtual_keyboard_v1::INFO),
            version,
            ObjectKind::VirtualKeyboard(device),
        )?;
        self.virtual_input.keyboards.insert(
            device,
            VirtualKeyboard {
                thread_socket,
                keymap: None,
                modifiers: Modifiers::default(),
                pressed: Vec::new(),
            },
        );
        Ok(())
    }

    pub(crate) fn virtual_keyboard_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        device: VirtualDeviceId,
        request: zwp_virtual_keyboard_v1::Request,
    ) -> Result<(), ProtocolError> {
        let no_keymap = || ProtocolError {
            object,
            code: zwp_virtual_keyboard_v1::error::NO_KEYMAP,
            message: "no keymap was set".into(),
        };
        match request {
            zwp_virtual_keyboard_v1::Request::Keymap { format, fd, size } => {
                if let Err(over) = self.may_hold_descriptor(client_id) {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::NO_MEMORY,
                        message: format!("no keymap: {over}"),
                    });
                }
                if format != wl_keyboard::keymap_format::XKB_V1 {
                    return Err(ProtocolError {
                        object,
                        code: wl_display::error::INVALID_METHOD,
                        message: format!("keymap format {format} is not xkb_v1"),
                    });
                }
                let keymap = read_keymap(&fd, size)
                    .and_then(|text| fulcrum_sys::xkb::recompile_keymap(&text).map_err(|error| error.to_string()));
                match keymap {
                    Ok((file, size)) => {
                        let id = self.virtual_input.next();
                        if let Some(keyboard) = self.virtual_input.keyboards.get_mut(&device) {
                            keyboard.keymap = Some(Arc::new(SealedKeymap { id, file, size }));
                            keyboard.modifiers = Modifiers::default();
                        }
                    }
                    Err(error) => {
                        return Err(ProtocolError {
                            object,
                            code: wl_display::error::INVALID_METHOD,
                            message: format!("the keymap was refused: {error}"),
                        });
                    }
                }
            }
            zwp_virtual_keyboard_v1::Request::Key { time: _, key, state } => {
                let Some(keyboard) = self.virtual_input.keyboards.get_mut(&device) else {
                    return Ok(());
                };
                let Some(keymap) = keyboard.keymap.clone() else {
                    return Err(no_keymap());
                };
                let pressed = match state {
                    wl_keyboard::key_state::PRESSED => true,
                    wl_keyboard::key_state::RELEASED => false,
                    _ => {
                        self.virtual_input.dropped += 1;
                        return Ok(());
                    }
                };
                if key > KEY_MAX {
                    self.virtual_input.dropped += 1;
                    return Ok(());
                }
                if !pressed {
                    if !keyboard.pressed.contains(&key) {
                        self.virtual_input.dropped += 1;
                        return Ok(());
                    }
                    keyboard.pressed.retain(|held| *held != key);
                }
                let (socket, modifiers) = (keyboard.thread_socket, keyboard.modifiers);
                let queued = self.enqueue_virtual(
                    socket,
                    VirtualEvent::Key(VirtualKey {
                        keymap,
                        modifiers,
                        key: Some((key, pressed)),
                    }),
                );
                // Record pressed keys only once queued so dropped presses do not permit later releases.
                if pressed
                    && queued
                    && let Some(keyboard) = self.virtual_input.keyboards.get_mut(&device)
                    && !keyboard.pressed.contains(&key)
                {
                    keyboard.pressed.push(key);
                }
            }
            zwp_virtual_keyboard_v1::Request::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
            } => {
                let Some(keyboard) = self.virtual_input.keyboards.get_mut(&device) else {
                    return Ok(());
                };
                let Some(keymap) = keyboard.keymap.clone() else {
                    return Err(no_keymap());
                };
                keyboard.modifiers = Modifiers {
                    depressed: mods_depressed,
                    latched: mods_latched,
                    locked: mods_locked,
                    group,
                };
                let (socket, modifiers) = (keyboard.thread_socket, keyboard.modifiers);
                self.enqueue_virtual(
                    socket,
                    VirtualEvent::Key(VirtualKey {
                        keymap,
                        modifiers,
                        key: None,
                    }),
                );
            }
            zwp_virtual_keyboard_v1::Request::Destroy => self.forget_virtual_keyboard(device),
        }
        Ok(())
    }

    pub(crate) fn virtual_pointer_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        version: u32,
        request: zwlr_virtual_pointer_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        let (id, output) = match request {
            zwlr_virtual_pointer_manager_v1::Request::Destroy => return Ok(()),
            zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointer { seat: _, id } => (id, None),
            zwlr_virtual_pointer_manager_v1::Request::CreateVirtualPointerWithOutput { seat: _, output, id } => {
                let output = match output {
                    None => None,
                    Some(output) => match self
                        .clients
                        .get(&client_id)
                        .and_then(|c| c.objects.get(&output.0))
                        .map(|o| &o.kind)
                    {
                        Some(ObjectKind::Output(number)) => Some(*number),
                        _ => {
                            return Err(ProtocolError {
                                object,
                                code: wl_display::error::INVALID_OBJECT,
                                message: format!("object {} is not a wl_output", output.0),
                            });
                        }
                    },
                };
                (id, output)
            }
        };
        let Some(thread_socket) = self.thread_socket_of(client_id) else {
            return Err(ProtocolError {
                object,
                code: wl_display::error::INVALID_OBJECT,
                message: "a virtual pointer is for a thread's socket alone".into(),
            });
        };
        let device = self.virtual_input.next();
        let client = self.dispatching_client(client_id);
        client.create(
            id,
            std::borrow::Cow::Borrowed(zwlr_virtual_pointer_v1::NAME),
            Some(&zwlr_virtual_pointer_v1::INFO),
            version,
            ObjectKind::VirtualPointer(device),
        )?;
        self.virtual_input.pointers.insert(
            device,
            VirtualPointer {
                thread_socket,
                output,
                at: None,
                axis: [0.0; 2],
                discrete: [0; 2],
                has_discrete: [false; 2],
                pressed: Vec::new(),
            },
        );
        Ok(())
    }

    pub(crate) fn virtual_pointer_request(
        &mut self,
        object: u32,
        device: VirtualDeviceId,
        request: zwlr_virtual_pointer_v1::Request,
    ) -> Result<(), ProtocolError> {
        let invalid_axis = |axis: u32| ProtocolError {
            object,
            code: zwlr_virtual_pointer_v1::error::INVALID_AXIS,
            message: format!("invalid axis {axis}"),
        };
        let valid_axis =
            |axis: u32| axis == wl_pointer::axis::VERTICAL_SCROLL || axis == wl_pointer::axis::HORIZONTAL_SCROLL;
        if !self.virtual_input.pointers.contains_key(&device) {
            return Ok(());
        }
        match request {
            zwlr_virtual_pointer_v1::Request::Motion { time: _, dx, dy } => {
                if let Some(at) = self.virtual_pointer_moved_by(device, dx.to_f64(), dy.to_f64()) {
                    self.virtual_pointer_moved_to(device, at);
                } else {
                    self.virtual_pointer_motion_lost(device);
                }
            }
            zwlr_virtual_pointer_v1::Request::MotionAbsolute {
                time: _,
                x,
                y,
                x_extent,
                y_extent,
            } => {
                if let Some(at) = self.virtual_pointer_absolute(device, (x, y), (x_extent, y_extent)) {
                    self.virtual_pointer_moved_to(device, at);
                } else {
                    self.virtual_pointer_motion_lost(device);
                }
            }
            zwlr_virtual_pointer_v1::Request::Button { time: _, button, state } => {
                let pressed = match state {
                    wl_pointer::button_state::PRESSED => true,
                    wl_pointer::button_state::RELEASED => false,
                    _ => {
                        self.virtual_input.dropped += 1;
                        return Ok(());
                    }
                };
                if !BUTTONS.contains(&button) {
                    self.virtual_input.dropped += 1;
                    return Ok(());
                }
                let Some(pointer) = self.virtual_input.pointers.get_mut(&device) else {
                    return Ok(());
                };
                if !pressed {
                    if !pointer.pressed.contains(&button) {
                        self.virtual_input.dropped += 1;
                        return Ok(());
                    }
                    pointer.pressed.retain(|held| *held != button);
                }
                let socket = pointer.thread_socket;
                let queued = self.enqueue_virtual(socket, VirtualEvent::Button { button, pressed });
                if pressed
                    && queued
                    && let Some(pointer) = self.virtual_input.pointers.get_mut(&device)
                    && !pointer.pressed.contains(&button)
                {
                    pointer.pressed.push(button);
                }
            }
            zwlr_virtual_pointer_v1::Request::Axis { time: _, axis, value } => {
                if !valid_axis(axis) {
                    return Err(invalid_axis(axis));
                }
                if let Some(pointer) = self.virtual_input.pointers.get_mut(&device) {
                    pointer.axis[axis as usize] += value.to_f64();
                }
            }
            zwlr_virtual_pointer_v1::Request::AxisDiscrete {
                time: _,
                axis,
                value: _,
                discrete,
            } => {
                if !valid_axis(axis) {
                    return Err(invalid_axis(axis));
                }
                if let Some(pointer) = self.virtual_input.pointers.get_mut(&device) {
                    pointer.discrete[axis as usize] = pointer.discrete[axis as usize].saturating_add(discrete);
                    pointer.has_discrete[axis as usize] = true;
                }
            }
            zwlr_virtual_pointer_v1::Request::AxisSource { axis_source } => {
                if axis_source > wl_pointer::axis_source::WHEEL_TILT {
                    return Err(ProtocolError {
                        object,
                        code: zwlr_virtual_pointer_v1::error::INVALID_AXIS_SOURCE,
                        message: format!("invalid axis source {axis_source}"),
                    });
                }
            }
            zwlr_virtual_pointer_v1::Request::AxisStop { time: _, axis } => {
                if !valid_axis(axis) {
                    return Err(invalid_axis(axis));
                }
                // A gesture's end: what is left of it is not carried into the next.
                if let Some(pointer) = self.virtual_input.pointers.get_mut(&device) {
                    pointer.axis[axis as usize] = 0.0;
                }
            }
            zwlr_virtual_pointer_v1::Request::Frame => self.virtual_pointer_frame(device),
            zwlr_virtual_pointer_v1::Request::Destroy => self.forget_virtual_pointer(device),
        }
        Ok(())
    }

    /// Ends one frame of a virtual pointer: what the wheel did since the last
    /// becomes one scroll op.
    fn virtual_pointer_frame(&mut self, device: VirtualDeviceId) {
        let Some(pointer) = self.virtual_input.pointers.get_mut(&device) else {
            return;
        };
        let mut steps = [0i32; 2];
        for (axis, step) in steps.iter_mut().enumerate() {
            if pointer.has_discrete[axis] {
                *step = pointer.discrete[axis];
                pointer.axis[axis] = 0.0;
            } else {
                let whole = (pointer.axis[axis] / AXIS_STEP).trunc();
                *step = whole as i32;
                pointer.axis[axis] -= whole * AXIS_STEP;
            }
            pointer.discrete[axis] = 0;
            pointer.has_discrete[axis] = false;
        }
        if steps == [0, 0] {
            return;
        }
        let socket = pointer.thread_socket;
        let (dy, dx) = (steps[0].clamp(-100, 100), steps[1].clamp(-100, 100));
        self.enqueue_virtual(socket, VirtualEvent::Scroll { dx, dy });
    }

    /// A motion that could not be mapped, as on an output that has gone:
    /// the pointer's place is lost, and presses and scrolls wait for a
    /// motion to a place.
    fn virtual_pointer_motion_lost(&mut self, device: VirtualDeviceId) {
        self.virtual_input.dropped += 1;
        let Some(socket) = self.virtual_input.pointers.get(&device).map(|p| p.thread_socket) else {
            return;
        };
        let Some(thread) = self.thread_id_for_socket(socket).map(str::to_string) else {
            return;
        };
        let id = match self.virtual_input.queues.iter().find(|(_, q)| q.thread == thread) {
            Some((id, _)) => *id,
            None => {
                let id = self.virtual_input.next();
                self.virtual_input.queues.insert(
                    id,
                    Queue {
                        thread,
                        events: VecDeque::new(),
                        waiting: false,
                        gliding: false,
                        pointer_lost: false,
                        timer: None,
                    },
                );
                id
            }
        };
        if let Some(queue) = self.virtual_input.queues.get_mut(&id) {
            queue.pointer_lost = true;
        }
    }

    fn virtual_pointer_moved_to(&mut self, device: VirtualDeviceId, at: PointerAt) {
        let Some(pointer) = self.virtual_input.pointers.get_mut(&device) else {
            return;
        };
        pointer.at = Some(at);
        let socket = pointer.thread_socket;
        self.enqueue_virtual(socket, VirtualEvent::Motion(at));
    }

    /// The logical rectangle of the output a pointer made with one maps onto,
    /// or `None` for a pointer made with none. `Some(None)` is an output
    /// that has gone.
    fn virtual_pointer_output(&self, device: VirtualDeviceId) -> Option<Option<crate::geometry::Rect>> {
        let number = self.virtual_input.pointers.get(&device)?.output?;
        Some(self.outputs.iter().find(|o| o.number == number).map(Output::rect))
    }

    /// The window that has the thread's Agent's keyboard, with its size.
    pub(super) fn virtual_keyboard_window(&self, thread: &str) -> Option<(SurfaceId, (i32, i32))> {
        let surface = self.agent_input.threads.get(thread)?.keyboard_window?;
        let window = self.windows.iter().find(|w| w.surface == surface)?;
        let rect = self.window_rect(window);
        (rect.width > 0 && rect.height > 0).then_some((surface, (rect.width, rect.height)))
    }

    fn virtual_pointer_moved_by(&self, device: VirtualDeviceId, dx: f64, dy: f64) -> Option<PointerAt> {
        let pointer = self.virtual_input.pointers.get(&device)?;
        match self.virtual_pointer_output(device) {
            Some(rect) => {
                let rect = rect?;
                let (x, y) = match pointer.at {
                    Some(PointerAt::Desktop(x, y)) => (x, y),
                    _ => (
                        f64::from(rect.x) + f64::from(rect.width) / 2.0,
                        f64::from(rect.y) + f64::from(rect.height) / 2.0,
                    ),
                };
                Some(PointerAt::Desktop(
                    clamp_into(x + dx, rect.x, rect.width),
                    clamp_into(y + dy, rect.y, rect.height),
                ))
            }
            // Resolve relative motion lazily against the keyboard window on dispatch so queued `give_keyboard` applies.
            None => Some(PointerAt::WindowBy(dx, dy)),
        }
    }

    fn virtual_pointer_absolute(
        &self,
        device: VirtualDeviceId,
        (x, y): (u32, u32),
        (x_extent, y_extent): (u32, u32),
    ) -> Option<PointerAt> {
        if x_extent == 0 || y_extent == 0 {
            return None;
        }
        let fx = (f64::from(x) / f64::from(x_extent)).clamp(0.0, 1.0);
        let fy = (f64::from(y) / f64::from(y_extent)).clamp(0.0, 1.0);
        match self.virtual_pointer_output(device) {
            Some(rect) => {
                let rect = rect?;
                Some(PointerAt::Desktop(
                    clamp_into(f64::from(rect.x) + fx * f64::from(rect.width), rect.x, rect.width),
                    clamp_into(f64::from(rect.y) + fy * f64::from(rect.height), rect.y, rect.height),
                ))
            }
            None => Some(PointerAt::WindowAt(fx, fy)),
        }
    }

    pub(crate) fn forget_virtual_keyboard(&mut self, device: VirtualDeviceId) {
        let Some(keyboard) = self.virtual_input.keyboards.remove(&device) else {
            return;
        };
        if let Some(keymap) = keyboard.keymap {
            for key in keyboard.pressed {
                self.enqueue_virtual(
                    keyboard.thread_socket,
                    VirtualEvent::Key(VirtualKey {
                        keymap: keymap.clone(),
                        modifiers: keyboard.modifiers,
                        key: Some((key, false)),
                    }),
                );
            }
        }
    }

    pub(crate) fn forget_virtual_pointer(&mut self, device: VirtualDeviceId) {
        let Some(pointer) = self.virtual_input.pointers.remove(&device) else {
            return;
        };
        for button in pointer.pressed {
            self.enqueue_virtual(pointer.thread_socket, VirtualEvent::Button { button, pressed: false });
        }
    }
}
