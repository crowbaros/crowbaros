use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use fulcrum_sys::xkb::Modifiers;

use crate::{
    event_loop::TimerId,
    model::{
        agent_input::{SealedKeymap, VirtualKey},
        agent_ops::AgentOpReplyTarget,
        ids::VirtualDeviceId,
    },
};

/// Where a virtual pointer is, by how it maps its motion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PointerAt {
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
    pub(crate) fn then(self, next: PointerAt) -> Option<PointerAt> {
        match (self, next) {
            (PointerAt::Desktop(..), PointerAt::Desktop(..)) => Some(next),
            (PointerAt::WindowBy(..) | PointerAt::WindowAt(..), PointerAt::WindowAt(..)) => Some(next),
            (PointerAt::WindowBy(ax, ay), PointerAt::WindowBy(bx, by)) => Some(PointerAt::WindowBy(ax + bx, ay + by)),
            _ => None,
        }
    }
}

pub(crate) struct VirtualKeyboard {
    pub(crate) thread_socket: u64,
    pub(crate) keymap: Option<Arc<SealedKeymap>>,
    pub(crate) modifiers: Modifiers,
    /// Keys this device holds down, released if it goes.
    pub(crate) pressed: Vec<u32>,
}

pub(crate) struct VirtualPointer {
    pub(crate) thread_socket: u64,
    /// The output a pointer made with one maps onto.
    pub(crate) output: Option<u64>,
    pub(crate) at: Option<PointerAt>,
    /// Wheel motion since the last frame, vertical then horizontal.
    pub(crate) axis: [f64; 2],
    pub(crate) discrete: [i32; 2],
    pub(crate) has_discrete: [bool; 2],
    /// Buttons this device holds down, released if it goes.
    pub(crate) pressed: Vec<u32>,
}

pub(crate) enum VirtualEvent {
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
    pub(crate) fn is_release(&self) -> bool {
        matches!(
            self,
            VirtualEvent::Key(VirtualKey {
                key: Some((_, false)),
                ..
            }) | VirtualEvent::Button { pressed: false, .. }
        )
    }
}

pub(crate) struct Queue {
    pub(crate) thread: String,
    pub(crate) events: VecDeque<VirtualEvent>,
    /// An op is in flight, or the pace holds the next key.
    pub(crate) waiting: bool,
    /// The op in flight is a motion's glide.
    pub(crate) gliding: bool,
    /// A motion was dropped at the bound: where the pointer is is unknown
    /// until the next motion to a place is queued, so presses and scrolls
    /// are dropped till then.
    pub(crate) pointer_lost: bool,
    pub(crate) timer: Option<TimerId>,
}

#[derive(Default)]
pub(crate) struct VirtualInput {
    pub(crate) keyboards: HashMap<VirtualDeviceId, VirtualKeyboard>,
    pub(crate) pointers: HashMap<VirtualDeviceId, VirtualPointer>,
    pub(crate) queues: HashMap<u64, Queue>,
    next_id: u64,
    /// Events dropped, refused or past the queue's bound, for the tests.
    pub(crate) dropped: u64,
}

impl VirtualInput {
    pub(crate) fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}
