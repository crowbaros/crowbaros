//! The standard virtual keyboard and virtual pointer on a thread's Wayland
//! socket (#541, ADR 0046, ADR 0047, ADR 0059).
//!
//! `zwp_virtual_keyboard_manager_v1` and `zwlr_virtual_pointer_manager_v1`
//! are offered on a thread's socket alone (`policy.rs`). Their events drive
//! that thread's Agent's pointer through the same ops Lever's
//! `crowbar_agent_ops_v1` uses (`agent_input.rs`), so every rule that holds
//! an op holds them: the use share, one thread to a window, the Agent's own
//! clipboard, the pace, the hold when the person steps in, the lock, and the
//! stop. These protocols cannot refuse aloud, so a refused event is dropped
//! and touches no window.
//!
//! - **Where keys go.** A thread's virtual keyboards type into the window
//!   that has the thread's Agent's keyboard: the one `give_keyboard`, a wlr
//!   toplevel handle's `activate`, or a virtual pointer's press gave it.
//!   Each key is read in the keymap the virtual keyboard gave, which
//!   libxkbcommon compiles and writes again before the app is sent it. The
//!   person's keymap goes back to the app when the person's keyboard does.
//! - **Where the pointer goes.** A virtual pointer made with an output maps
//!   its absolute motion onto that output, and its events go to the window
//!   under it on the workspace showing there. One made with no output moves
//!   within the window that has the thread's Agent's keyboard, at that
//!   window's size, wherever the window is.
//! - **One queue for each thread.** A thread's events run in the order they
//!   came, one op at a time: a glide finishes before the click after it, and
//!   in a window on screen keys are spaced at the `text` op's rate.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Instant,
};

use fulcrum_sys::xkb::Modifiers;
use fulcrum_wire::protocol::{
    virtual_keyboard_unstable_v1::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1},
    wayland::{wl_display, wl_keyboard, wl_pointer},
    wlr_virtual_pointer_unstable_v1::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1},
};

use crate::{
    State,
    agent_input::{SealedKeymap, VIRTUAL_KEY_PACE, VirtualKey},
    agent_ops::AgentOpReplyTarget,
    client::{ClientId, ObjectKind, ProtocolError},
    control::window_id,
    event_loop::{TimerId, TimerKey},
    log,
    surface::SurfaceId,
};

pub(crate) const VIRTUAL_KEYBOARD_MANAGER_VERSION: u32 = 1;
pub(crate) const VIRTUAL_POINTER_MANAGER_VERSION: u32 = 2;

/// The most events one thread's queue holds. Past it, events are dropped.
pub const MAX_QUEUED_VIRTUAL_EVENTS: usize = 512;
/// The largest keymap a virtual keyboard may give.
const MAX_KEYMAP_BYTES: u64 = 1 << 20;
/// Wheel motion in one step of the scroll op, as `wl_pointer.axis` gives it.
const AXIS_STEP: f64 = 15.0;
/// `KEY_MAX` from `linux/input-event-codes.h`: no key has a code above it.
const KEY_MAX: u32 = 0x2ff;
/// The pointer buttons a virtual pointer may press: `BTN_LEFT` to `BTN_TASK`.
const BUTTONS: std::ops::RangeInclusive<u32> = 0x110..=0x117;

pub(crate) type VirtualDeviceId = u64;

/// Where a virtual pointer is, by how it maps its motion.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PointerAt {
    /// On the desktop, for a pointer made with an output.
    Desktop(f64, f64),
    /// Moved by this much within the window with the thread's Agent's
    /// keyboard, for a pointer made with none.
    WindowBy(f64, f64),
    /// At this fraction of that window's width and height.
    WindowAt(f64, f64),
}

impl PointerAt {
    /// The one motion that does what `self` and then `next` do, where there
    /// is one: a motion still waiting is passed by the next.
    fn then(self, next: PointerAt) -> Option<PointerAt> {
        match (self, next) {
            (PointerAt::Desktop(..), PointerAt::Desktop(..)) => Some(next),
            (PointerAt::WindowBy(..) | PointerAt::WindowAt(..), PointerAt::WindowAt(..)) => Some(next),
            (PointerAt::WindowBy(ax, ay), PointerAt::WindowBy(bx, by)) => Some(PointerAt::WindowBy(ax + bx, ay + by)),
            _ => None,
        }
    }
}

struct VirtualKeyboard {
    thread_socket: u64,
    keymap: Option<Arc<SealedKeymap>>,
    modifiers: Modifiers,
    /// Keys this device holds down, released if it goes.
    pressed: Vec<u32>,
}

struct VirtualPointer {
    thread_socket: u64,
    /// The output a pointer made with one maps onto.
    output: Option<u64>,
    at: Option<PointerAt>,
    /// Wheel motion since the last frame, vertical then horizontal.
    axis: [f64; 2],
    discrete: [i32; 2],
    has_discrete: [bool; 2],
    /// Buttons this device holds down, released if it goes.
    pressed: Vec<u32>,
}

enum VirtualEvent {
    /// `give_keyboard` or a wlr handle's `activate`, in order with the
    /// thread's keys, answered on `reply` where it can be.
    GiveKeyboard {
        window: String,
        reply: Option<AgentOpReplyTarget>,
    },
    Key(VirtualKey),
    Motion(PointerAt),
    Button {
        button: u32,
        pressed: bool,
    },
    Scroll {
        dx: i32,
        dy: i32,
    },
}

impl VirtualEvent {
    /// A key or button let go. It is never dropped for the queue's bound or a
    /// paced op in flight, so no app is left holding what it was given.
    fn is_release(&self) -> bool {
        matches!(
            self,
            VirtualEvent::Key(VirtualKey {
                key: Some((_, false)),
                ..
            }) | VirtualEvent::Button { pressed: false, .. }
        )
    }
}

struct Queue {
    thread: String,
    events: VecDeque<VirtualEvent>,
    /// An op is in flight, or the pace holds the next key.
    waiting: bool,
    /// The op in flight is a motion's glide.
    gliding: bool,
    /// A motion was dropped at the bound: where the pointer is is unknown
    /// until the next motion to a place is queued, so presses and scrolls
    /// are dropped till then.
    pointer_lost: bool,
    timer: Option<TimerId>,
}

#[derive(Default)]
pub(crate) struct VirtualInput {
    keyboards: HashMap<VirtualDeviceId, VirtualKeyboard>,
    pointers: HashMap<VirtualDeviceId, VirtualPointer>,
    queues: HashMap<u64, Queue>,
    next_id: u64,
    /// Events dropped, refused or past the queue's bound, for the tests.
    pub(crate) dropped: u64,
}

impl VirtualInput {
    fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

/// What running one event did.
enum Ran {
    /// It finished, and the next may run after this long.
    Done(Option<std::time::Duration>),
    /// Its op is in flight, and answers through `finish_agent_op`.
    InFlight,
}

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
        let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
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
                    // Neither a press nor a release: nothing to do.
                    _ => {
                        self.virtual_input.dropped += 1;
                        return Ok(());
                    }
                };
                if key > KEY_MAX {
                    // No keyboard has it, so nothing is held for it.
                    self.virtual_input.dropped += 1;
                    return Ok(());
                }
                if !pressed {
                    if !keyboard.pressed.contains(&key) {
                        // A release with no press undoes nothing.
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
                // A press is held only once it is queued, so a press dropped
                // at the queue's bound brings no release past it.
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
        let client = self.clients.get_mut(&client_id).expect("the client is dispatching");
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
                        // A release with no press undoes nothing.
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
        Some(self.outputs.iter().find(|o| o.number == number).map(|o| o.rect()))
    }

    /// The window that has the thread's Agent's keyboard, with its size.
    fn virtual_keyboard_window(&self, thread: &str) -> Option<(SurfaceId, (i32, i32))> {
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
            // Within the window with the Agent's keyboard, found when the
            // event runs, so a `give_keyboard` queued before it counts.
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

    /// Puts an event in its thread's queue, and runs the queue. Returns
    /// whether it was queued.
    fn enqueue_virtual(&mut self, thread_socket: u64, event: VirtualEvent) -> bool {
        let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            self.virtual_input.dropped += 1;
            self.refuse_give_keyboard(&event, "unavailable", "thread socket is closed");
            return false;
        };
        self.enqueue_for_thread(thread, event)
    }

    /// `give_keyboard` and a wlr handle's `activate`: they go in the thread's
    /// queue, so keys sent before them still go where they were aimed.
    pub(crate) fn give_keyboard_in_order(&mut self, thread: &str, window: &str, reply: Option<AgentOpReplyTarget>) {
        let _ = self.enqueue_for_thread(
            thread.to_string(),
            VirtualEvent::GiveKeyboard {
                window: window.to_string(),
                reply,
            },
        );
    }

    fn refuse_give_keyboard(&mut self, event: &VirtualEvent, code: &str, message: &str) {
        if let VirtualEvent::GiveKeyboard { reply: Some(reply), .. } = event {
            self.finish_agent_op(*reply, Err((code, message)));
        }
    }

    fn enqueue_for_thread(&mut self, thread: String, event: VirtualEvent) -> bool {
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
        let queue = self.virtual_input.queues.get_mut(&id).expect("made above");
        // A motion that has not run yet is passed by the next.
        let event = match (queue.events.back(), event) {
            (Some(VirtualEvent::Motion(before)), VirtualEvent::Motion(next)) => match before.then(next) {
                Some(both) => {
                    queue.events.pop_back();
                    VirtualEvent::Motion(both)
                }
                None => VirtualEvent::Motion(next),
            },
            (_, event) => event,
        };
        if queue.pointer_lost
            && matches!(
                event,
                VirtualEvent::Button { pressed: true, .. } | VirtualEvent::Scroll { .. }
            )
        {
            self.virtual_input.dropped += 1;
            return false;
        }
        if queue.events.len() >= MAX_QUEUED_VIRTUAL_EVENTS && !event.is_release() {
            if matches!(event, VirtualEvent::Motion(_)) {
                queue.pointer_lost = true;
            }
            self.virtual_input.dropped += 1;
            self.refuse_give_keyboard(&event, "busy", "too many virtual events are waiting");
            return false;
        }
        // Only a motion to a place says where the pointer is: one by a
        // distance is off by the one that was dropped.
        if matches!(
            event,
            VirtualEvent::Motion(PointerAt::Desktop(..) | PointerAt::WindowAt(..))
        ) {
            queue.pointer_lost = false;
        }
        queue.events.push_back(event);
        self.run_virtual_queue(id);
        true
    }

    /// Runs a thread's queue until it is empty, an op is in flight, or the
    /// pace holds the next key.
    fn run_virtual_queue(&mut self, id: u64) {
        loop {
            let Some(queue) = self.virtual_input.queues.get_mut(&id) else {
                return;
            };
            if queue.waiting {
                return;
            }
            let Some(event) = queue.events.pop_front() else {
                // A queue whose pointer's place is unknown is kept, empty,
                // till the next motion to a place or the socket's close.
                if !queue.pointer_lost {
                    self.virtual_input.queues.remove(&id);
                }
                return;
            };
            let thread = queue.thread.clone();
            let motion = matches!(event, VirtualEvent::Motion(_));
            match self.run_virtual_event(id, &thread, event) {
                Ran::InFlight => {
                    if let Some(queue) = self.virtual_input.queues.get_mut(&id) {
                        queue.waiting = true;
                        queue.gliding = motion;
                    }
                    return;
                }
                Ran::Done(None) => {}
                Ran::Done(Some(delay)) => {
                    let timer = self
                        .event_loop
                        .set_timer(Instant::now() + delay, TimerKey::VirtualInput(id));
                    if let Some(queue) = self.virtual_input.queues.get_mut(&id) {
                        queue.waiting = true;
                        queue.timer = Some(timer);
                    }
                    return;
                }
            }
        }
    }

    /// A virtual event's op that was in flight has answered.
    pub(crate) fn virtual_op_finished(&mut self, id: u64, done: bool) {
        if !done {
            self.virtual_input.dropped += 1;
        }
        let Some(queue) = self.virtual_input.queues.get_mut(&id) else {
            return;
        };
        let refused_glide = queue.gliding && !done;
        queue.gliding = false;
        if refused_glide {
            // A glide refused partway leaves the pointer in no window, so the
            // click after it is not made where the glide stopped.
            let thread = queue.thread.clone();
            let from = self.agent_input.threads.get(&thread).and_then(|st| st.pointer_window);
            self.virtual_pointer_in_no_window(&thread, from);
        }
        let Some(queue) = self.virtual_input.queues.get_mut(&id) else {
            return;
        };
        queue.waiting = false;
        if queue.timer.is_none() && !queue.events.is_empty() {
            // Run the rest from the loop, not from inside the code that
            // ended this op.
            queue.waiting = true;
            queue.timer = Some(self.event_loop.set_timer(Instant::now(), TimerKey::VirtualInput(id)));
        }
    }

    pub(crate) fn virtual_input_timer(&mut self, id: u64) {
        if let Some(queue) = self.virtual_input.queues.get_mut(&id) {
            queue.timer = None;
            queue.waiting = false;
        }
        self.run_virtual_queue(id);
    }

    /// Runs one event through the Agent's pointer. A refusal drops it.
    fn run_virtual_event(&mut self, queue: u64, thread: &str, event: VirtualEvent) -> Ran {
        let reply = AgentOpReplyTarget::Virtual { queue };
        // One op at a time for a thread, as for Lever's ops. A release is
        // never held back: it only undoes what was already given.
        if !event.is_release()
            && self
                .agent_input
                .pending_paced
                .values()
                .any(|p| p.target.thread == thread)
        {
            if matches!(event, VirtualEvent::Motion(_))
                && let Some(queue) = self.virtual_input.queues.get_mut(&queue)
            {
                // The move did not happen: the pointer's place is lost, and
                // presses and scrolls wait for a motion to a place.
                queue.pointer_lost = true;
            }
            self.refuse_give_keyboard(
                &event,
                "busy",
                "another paced input op is already in flight for this thread",
            );
            return self.virtual_dropped("busy", "another paced op is in flight for this thread");
        }
        let st = self.agent_input.threads.get(thread);
        let pointer_window = st.and_then(|st| st.pointer_window);
        let pointer_pos = st.and_then(|st| st.pointer_pos);
        let keyboard_window = st.and_then(|st| st.keyboard_window);
        let grabbed = st.and_then(|st| st.held_buttons.first().map(|&(window, _)| window));
        let result = match event {
            VirtualEvent::GiveKeyboard { window, reply } => {
                let result = self.agent_input_give_keyboard_op(thread, &window);
                if let (Some(reply), Some(result)) = (reply, result.as_ref()) {
                    self.finish_agent_op(reply, result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
                result
            }
            VirtualEvent::Key(key) => {
                let Some(window) = keyboard_window else {
                    return self.virtual_dropped("not_found", "no window has the thread's Agent's keyboard");
                };
                let pressed = matches!(key.key, Some((_, true)));
                let result = self.agent_input_virtual_key_op(thread, &window_id(window), &key);
                // A release refused for any reason is let go all the same:
                // it only undoes what the window was given.
                if let (Some((evdev, false)), Some(Err(_))) = (key.key, result.as_ref()) {
                    self.force_release_agent_key(thread, window, evdev);
                }
                if pressed && matches!(result, Some(Ok(_))) && self.should_pace_window(window) {
                    return Ran::Done(Some(VIRTUAL_KEY_PACE));
                }
                result
            }
            VirtualEvent::Motion(at @ (PointerAt::WindowBy(..) | PointerAt::WindowAt(..))) => {
                // While a button is held, the drag stays in the window it
                // was pressed in.
                let in_window = match grabbed {
                    Some(window) => self
                        .windows
                        .iter()
                        .find(|w| w.surface == window)
                        .map(|w| self.window_rect(w))
                        .filter(|rect| rect.width > 0 && rect.height > 0)
                        .map(|rect| (window, (rect.width, rect.height))),
                    None => self.virtual_keyboard_window(thread),
                };
                let Some((window, (width, height))) = in_window else {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                    return self.virtual_dropped("not_found", "no window has the thread's Agent's keyboard");
                };
                let (x, y) = match at {
                    PointerAt::WindowAt(fx, fy) => (fx * f64::from(width), fy * f64::from(height)),
                    PointerAt::WindowBy(dx, dy) => {
                        let (x, y) = pointer_pos
                            .filter(|_| pointer_window == Some(window))
                            .map_or((f64::from(width) / 2.0, f64::from(height) / 2.0), |(x, y)| {
                                (f64::from(x), f64::from(y))
                            });
                        (x + dx, y + dy)
                    }
                    PointerAt::Desktop(..) => unreachable!("matched above"),
                };
                let (x, y) = (clamp_into(x, 0, width), clamp_into(y, 0, height));
                self.leave_virtual_pointer(thread, pointer_window, Some(window));
                let result = self.agent_input_pointer_move_op(reply, thread, &window_id(window), x as i32, y as i32, 0);
                if matches!(result, Some(Err(_))) {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                }
                result
            }
            VirtualEvent::Motion(PointerAt::Desktop(x, y)) => {
                let target = grabbed.or_else(|| self.virtual_window_at((x, y)));
                self.leave_virtual_pointer(thread, pointer_window, target);
                let Some(window) = target else {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                    return self.virtual_dropped("not_found", "no window of an app is there");
                };
                let Some(rect) = self
                    .windows
                    .iter()
                    .find(|w| w.surface == window)
                    .map(|w| self.window_rect(w))
                else {
                    return self.virtual_dropped("not_found", "window closed");
                };
                let mut local = ((x.floor() as i32) - rect.x, (y.floor() as i32) - rect.y);
                if grabbed.is_some() {
                    // A drag past the window's edge stays at its edge, as the
                    // window's grab of the pointer would keep it.
                    local = (
                        local.0.clamp(0, (rect.width - 1).max(0)),
                        local.1.clamp(0, (rect.height - 1).max(0)),
                    );
                }
                let result = self.agent_input_pointer_move_op(reply, thread, &window_id(window), local.0, local.1, 0);
                // A move that was refused leaves the pointer nowhere, so the
                // click after it lands in no window, not the one it left.
                if matches!(result, Some(Err(_))) {
                    self.virtual_pointer_in_no_window(thread, pointer_window);
                }
                result
            }
            VirtualEvent::Button { button, pressed } => {
                // A release goes to the window its press went to.
                let pressed_in = self
                    .agent_input
                    .threads
                    .get(thread)
                    .and_then(|st| st.held_buttons.iter().find(|&&(_, held)| held == button))
                    .map(|&(window, _)| window);
                let target = if pressed { pointer_window } else { pressed_in };
                let Some(window) = target else {
                    return self.virtual_dropped("not_found", "the Agent's pointer is in no window");
                };
                if !BUTTONS.contains(&button) {
                    return self.virtual_dropped("invalid_request", "not a pointer button");
                }
                let held = st_holds_button(self, thread, window, button);
                if !pressed && !held {
                    return self.virtual_dropped("invalid_request", "that button is not held");
                }
                let result = self.agent_input_pointer_button_op(reply, thread, &window_id(window), button, pressed, 0);
                if !pressed && matches!(result, Some(Err(_))) {
                    self.force_release_agent_button(thread, window, button);
                }
                if pressed && matches!(result, Some(Ok(_))) {
                    // A press gives the window the Agent's keyboard, as a
                    // click gives the person's.
                    self.set_agent_keyboard_window(thread, window);
                }
                result
            }
            VirtualEvent::Scroll { dx, dy } => {
                let (Some(window), Some(pos)) = (pointer_window, pointer_pos) else {
                    return self.virtual_dropped("not_found", "the Agent's pointer is in no window");
                };
                self.agent_input_scroll_op(reply, thread, &window_id(window), pos, dx, dy, 0)
            }
        };
        match result {
            None => Ran::InFlight,
            Some(Ok(_)) => Ran::Done(None),
            Some(Err((code, message))) => self.virtual_dropped(code, &message),
        }
    }

    /// The Agent's pointer is in no window, and its drawn pointer goes.
    fn virtual_pointer_in_no_window(&mut self, thread: &str, from: Option<SurfaceId>) {
        // The window it was in hears it go, unless a button pressed there is
        // still held: its release goes there yet.
        let held_there = from.is_some_and(|window| st_holds_any_button(self, thread, window));
        if !held_there {
            self.leave_virtual_pointer(thread, from, None);
        }
        if let Some(st) = self.agent_input.threads.get_mut(thread) {
            st.pointer_window = None;
            st.pointer_pos = None;
        }
        if from.is_some_and(|from| self.window_is_shown(from)) {
            self.queue_redraw_all();
        }
    }

    /// A thread's socket is closing: what waits in its queue is dropped, and
    /// every key and button it holds down is let go while the thread can
    /// still be named.
    pub(crate) fn virtual_input_socket_closing(&mut self, thread_socket: u64) {
        let Some(thread) = self.thread_id_for_socket(thread_socket).map(str::to_string) else {
            return;
        };
        let others_serve_thread = self
            .thread_sockets
            .sockets
            .values()
            .any(|sock| sock.id != thread_socket && sock.thread_id == thread);
        if others_serve_thread {
            // The thread goes on through its other socket: only this
            // socket's devices go, letting go of what each holds.
            let keyboards: Vec<VirtualDeviceId> = self
                .virtual_input
                .keyboards
                .iter()
                .filter(|(_, k)| k.thread_socket == thread_socket)
                .map(|(id, _)| *id)
                .collect();
            for device in keyboards {
                self.forget_virtual_keyboard(device);
            }
            let pointers: Vec<VirtualDeviceId> = self
                .virtual_input
                .pointers
                .iter()
                .filter(|(_, p)| p.thread_socket == thread_socket)
                .map(|(id, _)| *id)
                .collect();
            for device in pointers {
                self.forget_virtual_pointer(device);
            }
            return;
        }
        self.virtual_input
            .keyboards
            .retain(|_, k| k.thread_socket != thread_socket);
        self.virtual_input
            .pointers
            .retain(|_, p| p.thread_socket != thread_socket);
        let queues: Vec<u64> = self
            .virtual_input
            .queues
            .iter()
            .filter(|(_, q)| q.thread == thread)
            .map(|(id, _)| *id)
            .collect();
        for id in &queues {
            if let Some(queue) = self.virtual_input.queues.remove(id) {
                if let Some(timer) = queue.timer {
                    self.event_loop.cancel_timer(timer);
                }
                self.virtual_input.dropped += queue.events.len() as u64;
                // Every `give_keyboard` is answered once.
                for event in &queue.events {
                    self.refuse_give_keyboard(event, "unavailable", "thread socket is closed");
                }
            }
        }
        self.cancel_virtual_paced_ops(&queues);
        self.release_everything_agent_holds(&thread);
    }

    /// A `give_keyboard` whose answer is no longer wanted: its op was
    /// destroyed, or its client went. It is taken from the queue and does
    /// nothing.
    pub(crate) fn forget_queued_give_keyboard(&mut self, wanted: impl Fn(&AgentOpReplyTarget) -> bool) {
        for queue in self.virtual_input.queues.values_mut() {
            queue.events.retain(
                |event| !matches!(event, VirtualEvent::GiveKeyboard { reply: Some(reply), .. } if wanted(reply)),
            );
        }
    }

    /// The descriptors the virtual keyboards' keymaps hold, each counted once.
    pub(crate) fn virtual_keymap_descriptors(&self) -> usize {
        let mut ids: Vec<u64> = self
            .virtual_input
            .keyboards
            .values()
            .filter_map(|k| k.keymap.as_ref().map(|keymap| keymap.id))
            .chain(self.agent_input.client_keymap.values().map(|keymap| keymap.id))
            .chain(self.virtual_input.queues.values().flat_map(|q| {
                q.events.iter().filter_map(|event| match event {
                    VirtualEvent::Key(key) => Some(key.keymap.id),
                    _ => None,
                })
            }))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    }

    fn virtual_dropped(&mut self, code: &str, message: &str) -> Ran {
        self.virtual_input.dropped += 1;
        log::debug!("a virtual input event was dropped: {code}: {message}");
        Ran::Done(None)
    }

    /// The window of an app under a point on the desktop, on the workspace
    /// showing there. `None` over the bar, the Agent's surface, an ask, the
    /// lock screen, or nothing.
    fn virtual_window_at(&self, (x, y): (f64, f64)) -> Option<SurfaceId> {
        let (hit, _) = self.surface_under(x, y)?;
        let root = self.root_of(hit);
        if self.layers.iter().any(|l| l.surface == root) || self.is_agent_surface_root(hit) || self.is_lock_screen(root)
        {
            return None;
        }
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        self.windows
            .iter()
            .any(|w| w.surface == toplevel && !self.is_agent_window(toplevel))
            .then_some(toplevel)
    }

    /// The Agent's pointer leaves the window it was in when a virtual pointer
    /// takes it to another, or to none.
    fn leave_virtual_pointer(&mut self, thread: &str, from: Option<SurfaceId>, to: Option<SurfaceId>) {
        let Some(from) = from.filter(|from| Some(*from) != to) else {
            return;
        };
        let Some(client_id) = self.surfaces.get(&from).map(|s| s.client) else {
            return;
        };
        let held_by_thread = self
            .agent_input
            .client_pointer_focus
            .get(&client_id)
            .is_some_and(|(surface, holder)| {
                let root = self.root_of(*surface);
                self.toplevel_of(root).unwrap_or(root) == from
                    && matches!(holder, crate::agent_input::FocusHolder::Agent(t) if t == thread)
            });
        if held_by_thread {
            self.leave_client_pointer(client_id);
        }
    }
}

fn st_holds_any_button(state: &State, thread: &str, window: SurfaceId) -> bool {
    state
        .agent_input
        .threads
        .get(thread)
        .is_some_and(|st| st.held_buttons.iter().any(|&(held, _)| held == window))
}

fn st_holds_button(state: &State, thread: &str, window: SurfaceId, button: u32) -> bool {
    state
        .agent_input
        .threads
        .get(thread)
        .is_some_and(|st| st.held_buttons.contains(&(window, button)))
}

/// `value` held within `[start, start + length)`.
fn clamp_into(value: f64, start: i32, length: i32) -> f64 {
    let low = f64::from(start);
    let high = f64::from(start) + f64::from(length.max(1)) - 1.0;
    value.clamp(low, high)
}

/// `TMPFS_MAGIC` and `HUGETLBFS_MAGIC` from `linux/magic.h`: the file
/// systems of a memfd and of `XDG_RUNTIME_DIR`, which live in memory.
const MEMORY_FILE_SYSTEMS: [u64; 2] = [0x0102_1994, 0x9584_58f6];

/// Reads a keymap a virtual keyboard handed over. Only a regular file in
/// memory is read, a memfd or one in `XDG_RUNTIME_DIR`, so neither a pipe
/// nor a file on a slow or user-served file system can keep Fulcrum
/// waiting, and never more than [`MAX_KEYMAP_BYTES`].
fn read_keymap(fd: &std::os::fd::OwnedFd, size: u32) -> Result<Vec<u8>, String> {
    use rustix::fs::{FileType, fstat, fstatfs};
    let stat = fstat(fd).map_err(|e| format!("fstat: {e}"))?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Err("the keymap is not in a regular file".into());
    }
    let fs = fstatfs(fd).map_err(|e| format!("fstatfs: {e}"))?;
    if !MEMORY_FILE_SYSTEMS.contains(&(fs.f_type as u64)) {
        return Err("the keymap is not in a file in memory".into());
    }
    let size = u64::from(size);
    if size == 0 || size > MAX_KEYMAP_BYTES {
        return Err(format!("a keymap of {size} bytes"));
    }
    if (stat.st_size as u64) < size {
        return Err("the keymap's file is shorter than its size".into());
    }
    let mut text = vec![0u8; size as usize];
    let mut read = 0;
    while read < text.len() {
        match rustix::io::pread(fd, &mut text[read..], read as u64) {
            Ok(0) => return Err("the keymap's file ended early".into()),
            Ok(count) => read += count,
            Err(rustix::io::Errno::INTR) => continue,
            Err(error) => return Err(format!("read: {error}")),
        }
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_keeps_a_point_inside_its_rectangle() {
        assert_eq!(clamp_into(-5.0, 0, 100), 0.0);
        assert_eq!(clamp_into(150.0, 0, 100), 99.0);
        assert_eq!(clamp_into(1950.0, 1920, 1280), 1950.0);
        assert_eq!(clamp_into(5000.0, 1920, 1280), 3199.0);
    }

    #[test]
    fn a_keymap_is_read_only_from_a_regular_file_of_its_size() {
        use rustix::fs::{MemfdFlags, memfd_create};
        let file = memfd_create("keymap", MemfdFlags::CLOEXEC).unwrap();
        rustix::io::write(&file, b"xkb_keymap {};\0").unwrap();
        assert_eq!(read_keymap(&file, 15).unwrap(), b"xkb_keymap {};\0");
        assert!(read_keymap(&file, 4096).is_err(), "longer than the file");
        assert!(read_keymap(&file, 0).is_err());
        let (reader, _writer) = rustix::pipe::pipe().unwrap();
        assert!(read_keymap(&reader, 15).is_err(), "a pipe could keep Fulcrum waiting");
        // A file on disk, as the build's own directory is.
        let on_disk = std::fs::File::open(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
        let on_disk = std::os::fd::OwnedFd::from(on_disk);
        let fs = rustix::fs::fstatfs(&on_disk).unwrap();
        if !MEMORY_FILE_SYSTEMS.contains(&(fs.f_type as u64)) {
            assert!(
                read_keymap(&on_disk, 15).is_err(),
                "a file on disk could keep Fulcrum waiting"
            );
        }
    }
}
