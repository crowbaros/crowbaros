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
    KeyboardLost,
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

    pub(crate) fn moves_the_keyboard(&self) -> bool {
        matches!(
            self,
            VirtualEvent::KeyboardLost | VirtualEvent::GiveKeyboard { .. } | VirtualEvent::Button { pressed: true, .. }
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

impl Queue {
    pub(crate) fn lose_keyboard(&mut self) {
        if !matches!(self.events.back(), Some(VirtualEvent::KeyboardLost)) {
            self.events.push_back(VirtualEvent::KeyboardLost);
        }
    }
}

#[derive(Default)]
pub(crate) struct VirtualInput {
    keyboards: HashMap<VirtualDeviceId, VirtualKeyboard>,
    pointers: HashMap<VirtualDeviceId, VirtualPointer>,
    queues: HashMap<u64, Queue>,
    next_id: u64,
    /// Events dropped, refused or past the queue's bound, for the tests.
    dropped: u64,
}

impl VirtualInput {
    pub(crate) fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// How many events were dropped.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped
    }

    /// `count` more events were dropped.
    pub(crate) fn note_dropped(&mut self, count: u64) {
        self.dropped += count;
    }

    pub(crate) fn add_keyboard(&mut self, device: VirtualDeviceId, keyboard: VirtualKeyboard) {
        self.keyboards.insert(device, keyboard);
    }

    pub(crate) fn keyboard_mut(&mut self, device: VirtualDeviceId) -> Option<&mut VirtualKeyboard> {
        self.keyboards.get_mut(&device)
    }

    /// A virtual keyboard that is gone.
    pub(crate) fn take_keyboard(&mut self, device: VirtualDeviceId) -> Option<VirtualKeyboard> {
        self.keyboards.remove(&device)
    }

    pub(crate) fn add_pointer(&mut self, device: VirtualDeviceId, pointer: VirtualPointer) {
        self.pointers.insert(device, pointer);
    }

    pub(crate) fn pointer(&self, device: VirtualDeviceId) -> Option<&VirtualPointer> {
        self.pointers.get(&device)
    }

    pub(crate) fn pointer_mut(&mut self, device: VirtualDeviceId) -> Option<&mut VirtualPointer> {
        self.pointers.get_mut(&device)
    }

    /// A virtual pointer that is gone.
    pub(crate) fn take_pointer(&mut self, device: VirtualDeviceId) -> Option<VirtualPointer> {
        self.pointers.remove(&device)
    }

    /// The number of the queue a thread's events wait in, if it has one.
    pub(crate) fn queue_of(&self, thread: &str) -> Option<u64> {
        self.queues.iter().find(|(_, q)| q.thread == thread).map(|(id, _)| *id)
    }

    pub(crate) fn add_queue(&mut self, id: u64, queue: Queue) {
        self.queues.insert(id, queue);
    }

    /// The queue numbered `id`, made by `new` if there is none.
    pub(crate) fn queue_or_insert_with(&mut self, id: u64, new: impl FnOnce() -> Queue) -> &mut Queue {
        self.queues.entry(id).or_insert_with(new)
    }

    pub(crate) fn queue_mut(&mut self, id: u64) -> Option<&mut Queue> {
        self.queues.get_mut(&id)
    }

    /// A queue that is gone.
    pub(crate) fn take_queue(&mut self, id: u64) -> Option<Queue> {
        self.queues.remove(&id)
    }

    pub(crate) fn queues_mut(&mut self) -> impl Iterator<Item = &mut Queue> {
        self.queues.values_mut()
    }

    /// The virtual keyboards made on one thread socket.
    pub(crate) fn keyboards_of_socket(&self, thread_socket: u64) -> Vec<VirtualDeviceId> {
        self.keyboards
            .iter()
            .filter(|(_, k)| k.thread_socket == thread_socket)
            .map(|(id, _)| *id)
            .collect()
    }

    /// The virtual pointers made on one thread socket.
    pub(crate) fn pointers_of_socket(&self, thread_socket: u64) -> Vec<VirtualDeviceId> {
        self.pointers
            .iter()
            .filter(|(_, p)| p.thread_socket == thread_socket)
            .map(|(id, _)| *id)
            .collect()
    }

    /// Lets go of every device made on one thread socket.
    pub(crate) fn forget_devices_of_socket(&mut self, thread_socket: u64) {
        self.keyboards.retain(|_, k| k.thread_socket != thread_socket);
        self.pointers.retain(|_, p| p.thread_socket != thread_socket);
    }

    /// Every queue a thread's events wait in.
    pub(crate) fn queues_of(&self, thread: &str) -> Vec<u64> {
        self.queues
            .iter()
            .filter(|(_, q)| q.thread == thread)
            .map(|(id, _)| *id)
            .collect()
    }

    /// The keymap of each virtual keyboard, and of each key that waits in a
    /// queue, by the keymap's number.
    pub(crate) fn keymap_ids(&self) -> Vec<u64> {
        self.keyboards
            .values()
            .filter_map(|k| k.keymap.as_ref().map(|keymap| keymap.id))
            .chain(self.queues.values().flat_map(|q| {
                q.events.iter().filter_map(|event| match event {
                    VirtualEvent::Key(key) => Some(key.keymap.id),
                    _ => None,
                })
            }))
            .collect()
    }

    /// How many events wait in every queue.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn queued_events(&self) -> usize {
        self.queues.values().map(|q| q.events.len()).sum()
    }
}
