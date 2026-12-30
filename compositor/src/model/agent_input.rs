use std::{
    collections::{HashMap, VecDeque},
    os::fd::OwnedFd,
    sync::Arc,
    time::{Duration, Instant},
};

use fulcrum_sys::xkb::{KeyStroke, Keyboard, KeymapNames, Modifiers};

use crate::{
    event_loop::TimerId,
    model::{
        agent_ops::AgentOpReplyTarget,
        drag::{AgentDrag, Target},
        ids::{ClientId, PrimarySourceId, SourceId, SurfaceId},
        trees::{Receiver, TreeAct, TreeTarget},
    },
};

/// Maximum number of recent Agent input serials kept for selection isolation.
/// Large enough to cover an entire 2048-char `input_text` burst with Shift.
const MAX_AGENT_SERIALS: usize = 16384;
/// Maximum number of recent human input serials kept so human copies are never
/// misattributed to an Agent thread.
const MAX_HUMAN_SERIALS: usize = 2048;

/// A keymap a thread's virtual keyboard gave, as libxkbcommon wrote it again
/// into a sealed memfd (`fulcrum_sys::xkb::recompile_keymap`).
pub(crate) struct SealedKeymap {
    pub(crate) id: u64,
    pub(crate) file: OwnedFd,
    pub(crate) size: u32,
}

/// What one virtual key event carries to the core: the device's keymap, its
/// modifiers, and the key, or `None` for a change of modifiers alone.
pub(crate) struct VirtualKey {
    pub(crate) keymap: Arc<SealedKeymap>,
    pub(crate) modifiers: Modifiers,
    pub(crate) key: Option<(u32, bool)>,
}

/// Who currently owns a client's wire `wl_keyboard` or `wl_pointer` focus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FocusHolder {
    Human,
    Agent(String),
}

/// Per-thread Agent pointer, keyboard, drag, and clipboard state.
#[derive(Default)]
pub(crate) struct AgentThread {
    pub(crate) pointer_window: Option<SurfaceId>,
    pub(crate) pointer_pos: Option<(i32, i32)>,
    pub(crate) pointer_aim: Option<SurfaceId>,
    pub(crate) drag_press: Option<(SurfaceId, u32)>,
    /// Pointer buttons currently pressed by `pointer_button(pressed)` on a
    /// window (`(toplevel_window, evdev_button)`), so cancellation paths
    /// (`stop_all_agent_input`, `end_turn`, revocation, lock, step-in) always
    /// synthesize the matching `wl_pointer.button(RELEASED)`.
    pub(crate) held_buttons: Vec<(SurfaceId, u32)>,
    /// Keys a thread's virtual keyboard holds down in a window
    /// (`(toplevel_window, evdev_key)`), so the same cancellation paths
    /// release them and no app is left repeating a key.
    pub(crate) held_keys: Vec<(SurfaceId, u32)>,
    /// The window that has this thread's Agent's keyboard, given by
    /// `give_keyboard`, a wlr toplevel handle's `activate`, or a virtual
    /// pointer's press. The thread's virtual keyboards type there.
    pub(crate) keyboard_window: Option<SurfaceId>,
    pub(crate) active_drag: Option<AgentDrag>,
    pub(crate) keyboard: Option<Keyboard>,
    pub(crate) clipboard: Option<SourceId>,
    pub(crate) primary: Option<PrimarySourceId>,
}

/// What a paced pointer glide performs once it reaches its destination.
pub(crate) enum GlideFinish {
    MoveOnly,
    Tree(TreeAct, TreeTarget),
    Click {
        button: u32,
        count: u32,
    },
    Scroll {
        dx: i32,
        dy: i32,
    },
    StartDrag {
        button: u32,
        from: (i32, i32),
        to: (i32, i32),
    },
}

/// In-flight paced step sequence for one visible Agent input op.
pub(crate) enum PacedAction {
    TreeArrived(TreeAct, TreeTarget, Option<u32>),
    TreeReply {
        serial: u32,
        receiver: Receiver,
        preparing: Option<(TreeAct, TreeTarget)>,
        bridge: Option<Box<BridgeSelections>>,
        drawn: bool,
        closed: bool,
    },
    PointerGlide {
        points: Vec<(i32, i32)>,
        index: usize,
        finish: GlideFinish,
    },
    MultiClick {
        dest: (i32, i32),
        button: u32,
        remaining: u32,
    },
    Drag {
        button: u32,
        /// Implicitly grabbed surface at press time, so mid-drag human hover
        /// on another window of the same client never diverts motion or release.
        grabbed_surface: SurfaceId,
        /// Offset of the grabbed surface's origin relative to `window_rect` at
        /// press time, so mid-drag window movement never drifts drag coordinates.
        grabbed_offset: (i32, i32),
        points: Vec<(i32, i32)>,
        index: usize,
    },
    TypeText {
        strokes: Vec<KeyStroke>,
        index: usize,
        chunk_size: usize,
        interval: Duration,
    },
}

/// Shared routing and completion metadata for an in-flight paced input op.
#[derive(Clone)]
pub(crate) struct PacedTarget {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: String,
    pub(crate) surface: SurfaceId,
    pub(crate) wait_ms: u64,
}

/// An in-flight paced Agent input op running on a visible workspace.
pub(crate) struct PendingPacedOp {
    pub(crate) target: PacedTarget,
    pub(crate) timer: TimerId,
    pub(crate) action: PacedAction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitKind {
    Draw,
    Input,
    TreeAct,
}

impl WaitKind {
    pub(crate) fn is_input(self) -> bool {
        self != Self::Draw
    }
}

/// An Agent input op waiting for the target window to commit a new frame (or
/// time out) before returning done.
pub(crate) struct PendingInputWait {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: String,
    pub(crate) surface: SurfaceId,
    pub(crate) kind: WaitKind,
    pub(crate) timer: TimerId,
}

struct AgentSerial {
    value: u32,
    client: ClientId,
    thread: String,
    origin: SerialOrigin,
    writable: [bool; 2],
}

#[derive(Clone, Copy)]
pub(crate) enum Selection {
    Clipboard,
    Primary,
}

enum SerialOrigin {
    Input,
    Enter,
    Press,
    Release,
    AppAct,
}

pub(crate) struct BridgeSelections {
    pub(crate) client: ClientId,
    events: [Option<u32>; 3],
    receiver: Receiver,
    serial: u32,
    pub(crate) clipboard: Option<(u32, Option<SourceId>)>,
    pub(crate) primary: Option<(u32, Option<PrimarySourceId>)>,
}

struct BridgeDelivery {
    receiver: Receiver,
    serial: u32,
    until: Instant,
    pending: bool,
    accepted: bool,
}

const BRIDGE_CLICK_DELAY: Duration = Duration::from_millis(400);

#[derive(Default)]
struct SelectionBoundary {
    last_human: Option<u32>,
}

#[derive(Default)]
pub(crate) struct AgentInput {
    threads: HashMap<String, AgentThread>,
    /// Which thread currently has its hands in a given window toplevel.
    window_owner: HashMap<SurfaceId, String>,
    /// Actual wire `wl_keyboard` focus currently entered on each client.
    client_keyboard_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Actual wire `wl_pointer` focus currently entered on each client.
    client_pointer_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Which side's clipboard/primary selection was last offered to each client.
    client_selection_holder: HashMap<ClientId, FocusHolder>,
    selection_boundaries: HashMap<ClientId, SelectionBoundary>,
    bridge_deliveries: HashMap<ClientId, BridgeDelivery>,
    /// Global stop latch set by `Super+Escape` or the shell mark's stop control.
    /// Refuses Agent input across every thread and window while keeping shares intact.
    global_stop: bool,
    /// Recent Wayland serials issued for Agent input events -> thread ID.
    agent_serials: VecDeque<AgentSerial>,
    /// Recent Wayland serials issued for real human input events.
    human_serials: VecDeque<u32>,
    next_wait: u64,
    pending_waits: HashMap<u64, PendingInputWait>,
    next_pace: u64,
    pending_paced: HashMap<u64, PendingPacedOp>,
    /// The virtual keyboard keymap each client's `wl_keyboard`s were last
    /// sent. A client with no entry has the person's keymap.
    client_keymap: HashMap<ClientId, Arc<SealedKeymap>>,
    /// Whether YOLO mode was on when the Agent's input last looked.
    yolo_seen: bool,
    /// The paced steps that came due while a test holds the pace.
    #[cfg(any(test, feature = "test-support"))]
    held_ticks_for_tests: Option<Vec<u64>>,
    #[cfg(any(test, feature = "test-support"))]
    delivery_time_for_tests: Option<Instant>,
}

impl AgentInput {
    /// Notes whether YOLO mode is `on`, and says whether it went off since
    /// the last look.
    pub(crate) fn yolo_went_off(&mut self, on: bool) -> bool {
        let went_off = self.yolo_seen && !on;
        self.yolo_seen = on;
        went_off
    }

    pub(crate) fn record_serial(&mut self, client: ClientId, serial: u32, thread: &str) {
        self.record_agent_serial(client, serial, thread, SerialOrigin::Input);
    }

    pub(crate) fn record_pointer_enter(&mut self, client: ClientId, serial: u32, thread: &str) {
        self.record_agent_serial(client, serial, thread, SerialOrigin::Enter);
    }

    pub(crate) fn record_button_or_key(&mut self, client: ClientId, serial: u32, thread: &str, pressed: bool) {
        let origin = if pressed {
            SerialOrigin::Press
        } else {
            SerialOrigin::Release
        };
        self.record_agent_serial(client, serial, thread, origin);
    }

    fn record_agent_serial(&mut self, client: ClientId, serial: u32, thread: &str, origin: SerialOrigin) {
        if self.agent_serials.len() >= MAX_AGENT_SERIALS
            && let Some(previous) = self.agent_serials.pop_front()
        {
            self.selection_boundaries.entry(previous.client).or_default();
        }
        let writable = !self.bridge_in_use(client);
        self.agent_serials.push_back(AgentSerial {
            value: serial,
            client,
            thread: thread.to_string(),
            origin,
            writable: [writable; 2],
        });
    }

    pub(crate) fn record_human_serial(&mut self, serial: u32) {
        if self.human_serials.len() >= MAX_HUMAN_SERIALS {
            self.human_serials.pop_front();
        }
        self.human_serials.push_back(serial);
        let now = self.delivery_time();
        for (&client, delivery) in &self.bridge_deliveries {
            if delivery.until > now {
                self.selection_boundaries.entry(client).or_default().last_human = Some(serial);
            }
        }
    }

    pub(crate) fn thread_for_serial(&self, serial: u32) -> Option<&str> {
        self.agent_serial(serial).map(|event| event.thread.as_str())
    }

    fn agent_serial(&self, serial: u32) -> Option<&AgentSerial> {
        self.agent_serials.iter().rev().find(|event| event.value == serial)
    }

    pub(crate) fn forget_thread_serials(&mut self, thread: &str) {
        self.agent_serials.retain(|event| {
            if event.thread != thread {
                return true;
            }
            self.selection_boundaries.entry(event.client).or_default();
            false
        });
    }

    /// Deterministic JSON array of windows currently owned by an Agent thread's
    /// pointer: `[{"thread":"t-1","window":"0x2"}]`.
    pub(crate) fn active_uses_json(&self) -> String {
        let mut entries: Vec<(&str, String)> = self
            .window_owner
            .iter()
            .map(|(surface, thread)| (thread.as_str(), crate::model::ids::window_id(*surface)))
            .collect();
        entries.sort();
        let items: Vec<String> = entries
            .into_iter()
            .map(|(thread, window)| {
                format!(
                    r#"{{"thread":{},"window":{}}}"#,
                    crate::json::quote(thread),
                    crate::json::quote(&window)
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    /// Whether the global stop latch is active.
    pub(crate) fn is_stopped(&self) -> bool {
        self.global_stop
    }

    /// Sets the global stop latch and returns its previous value.
    pub(crate) fn set_stopped(&mut self, stopped: bool) -> bool {
        std::mem::replace(&mut self.global_stop, stopped)
    }

    /// The thread whose Agent currently owns `surface`, if any.
    pub(crate) fn window_owner(&self, surface: SurfaceId) -> Option<&String> {
        self.window_owner.get(&surface)
    }

    /// Whether `surface` is currently owned by `thread`.
    pub(crate) fn is_window_owned_by(&self, surface: SurfaceId, thread: &str) -> bool {
        self.window_owner.get(&surface).map(String::as_str) == Some(thread)
    }

    /// Whether any window currently has an Agent owner.
    pub(crate) fn has_window_owners(&self) -> bool {
        !self.window_owner.is_empty()
    }

    /// Claims ownership of `surface` for `thread`, returning any previous owner.
    pub(crate) fn claim_window(&mut self, surface: SurfaceId, thread: &str) -> Option<String> {
        self.window_owner.insert(surface, thread.to_string())
    }

    /// Releases ownership of `surface`, returning the previous owner.
    pub(crate) fn release_window(&mut self, surface: SurfaceId) -> Option<String> {
        self.window_owner.remove(&surface)
    }

    /// Every window currently owned by an Agent thread.
    pub(crate) fn owned_windows(&self) -> Vec<SurfaceId> {
        self.window_owner.keys().copied().collect()
    }

    /// Windows owned by `thread`.
    pub(crate) fn windows_owned_by(&self, thread: &str) -> Vec<SurfaceId> {
        self.window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect()
    }

    /// Owned windows matching `pred`.
    pub(crate) fn owned_windows_where(&self, pred: impl Fn(SurfaceId, &str) -> bool) -> Vec<SurfaceId> {
        self.window_owner
            .iter()
            .filter(|&(&surface, thread)| pred(surface, thread))
            .map(|(&surface, _)| surface)
            .collect()
    }

    /// Clears all window owners and recorded Agent serials.
    pub(crate) fn clear_window_owners_and_serials(&mut self) {
        self.window_owner.clear();
        for event in self.agent_serials.drain(..) {
            self.selection_boundaries.entry(event.client).or_default();
        }
    }

    /// Current wire `wl_keyboard` focus on `client`.
    pub(crate) fn keyboard_focus(&self, client: ClientId) -> Option<&(SurfaceId, FocusHolder)> {
        self.client_keyboard_focus.get(&client)
    }

    /// Whether `client`'s wire keyboard focus is held by the person on `surface`.
    pub(crate) fn client_has_human_keyboard_focus(&self, client: ClientId, surface: SurfaceId) -> bool {
        self.client_keyboard_focus.get(&client) == Some(&(surface, FocusHolder::Human))
    }

    /// Whether `client`'s wire keyboard focus is held by Agent `thread` on `surface`.
    pub(crate) fn client_has_agent_keyboard_focus(&self, client: ClientId, surface: SurfaceId, thread: &str) -> bool {
        matches!(
            self.client_keyboard_focus.get(&client),
            Some((s, FocusHolder::Agent(t))) if *s == surface && t == thread
        )
    }

    /// Whether any Agent thread holds `client`'s wire keyboard focus.
    pub(crate) fn client_has_any_agent_keyboard_focus(&self, client: ClientId) -> bool {
        matches!(
            self.client_keyboard_focus.get(&client),
            Some((_, FocusHolder::Agent(_)))
        )
    }

    /// Records wire `wl_keyboard` focus on `client`.
    pub(crate) fn set_keyboard_focus(&mut self, client: ClientId, surface: SurfaceId, holder: FocusHolder) {
        self.client_keyboard_focus.insert(client, (surface, holder));
    }

    /// Removes and returns `client`'s wire `wl_keyboard` focus.
    pub(crate) fn take_keyboard_focus(&mut self, client: ClientId) -> Option<(SurfaceId, FocusHolder)> {
        self.client_keyboard_focus.remove(&client)
    }

    /// Clients whose wire keyboard focus is currently held by `thread`.
    pub(crate) fn clients_with_agent_keyboard_focus(&self, thread: &str) -> Vec<ClientId> {
        self.client_keyboard_focus
            .iter()
            .filter(|(_, (_, h))| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect()
    }

    /// Current wire `wl_pointer` focus on `client`.
    pub(crate) fn pointer_focus(&self, client: ClientId) -> Option<&(SurfaceId, FocusHolder)> {
        self.client_pointer_focus.get(&client)
    }

    /// Whether `client`'s wire pointer focus is held by the person on `surface`.
    pub(crate) fn client_has_human_pointer_focus(&self, client: ClientId, surface: SurfaceId) -> bool {
        self.client_pointer_focus.get(&client) == Some(&(surface, FocusHolder::Human))
    }

    /// Whether `client`'s wire pointer focus is held by Agent `thread` on `surface`.
    pub(crate) fn client_has_agent_pointer_focus(&self, client: ClientId, surface: SurfaceId, thread: &str) -> bool {
        matches!(
            self.client_pointer_focus.get(&client),
            Some((s, FocusHolder::Agent(t))) if *s == surface && t == thread
        )
    }

    /// Records wire `wl_pointer` focus on `client`.
    pub(crate) fn set_pointer_focus(&mut self, client: ClientId, surface: SurfaceId, holder: FocusHolder) {
        self.client_pointer_focus.insert(client, (surface, holder));
    }

    /// Removes and returns `client`'s wire `wl_pointer` focus.
    pub(crate) fn take_pointer_focus(&mut self, client: ClientId) -> Option<(SurfaceId, FocusHolder)> {
        self.client_pointer_focus.remove(&client)
    }

    /// Clients whose wire pointer focus is currently held by `thread`.
    pub(crate) fn clients_with_agent_pointer_focus(&self, thread: &str) -> Vec<ClientId> {
        self.client_pointer_focus
            .iter()
            .filter(|(_, (_, h))| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect()
    }

    /// Which side's selection was last offered to `client`.
    pub(crate) fn selection_holder(&self, client: ClientId) -> Option<&FocusHolder> {
        self.client_selection_holder.get(&client)
    }

    /// The Agent thread owning `client`'s offered selection, if any.
    pub(crate) fn agent_selection_holder(&self, client: ClientId) -> Option<String> {
        match self.client_selection_holder.get(&client) {
            Some(FocusHolder::Agent(thread)) => Some(thread.clone()),
            Some(FocusHolder::Human) => None,
            None if self.bridge_in_use(client) => None,
            None => match self.client_keyboard_focus.get(&client) {
                Some((_, FocusHolder::Agent(thread))) => Some(thread.clone()),
                _ => None,
            },
        }
    }

    /// Clients currently holding `thread`'s isolated selection (either explicitly
    /// or via Agent keyboard focus without an explicit human selection holder).
    pub(crate) fn clients_holding_agent_selection(&mut self, thread: &str) -> Vec<(ClientId, bool)> {
        let mut clients: Vec<_> = self
            .client_selection_holder
            .iter()
            .filter(|(_, holder)| matches!(holder, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| (*cid, false))
            .collect();
        for (cid, (_, holder)) in &self.client_keyboard_focus {
            if matches!(holder, FocusHolder::Agent(t) if t == thread)
                && !self.client_selection_holder.contains_key(cid)
                && !self.bridge_in_use(*cid)
            {
                self.client_selection_holder.insert(*cid, holder.clone());
                clients.push((*cid, true));
            }
        }
        clients
    }

    /// Clients whose explicit selection holder is Agent `thread`.
    pub(crate) fn clients_with_agent_selection_holder(&self, thread: &str) -> Vec<ClientId> {
        self.client_selection_holder
            .iter()
            .filter(|(_, h)| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect()
    }

    fn delivery_time(&self) -> Instant {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(now) = self.delivery_time_for_tests {
            return now;
        }
        Instant::now()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn hold_bridge_delivery_for_tests(&mut self, hold: bool) -> Vec<ClientId> {
        self.delivery_time_for_tests = hold.then(Instant::now);
        if hold {
            return Vec::new();
        }
        for delivery in self.bridge_deliveries.values_mut() {
            delivery.until = Instant::now();
        }
        self.bridge_deliveries.keys().copied().collect()
    }

    fn bridge_delivery(&self, client: ClientId) -> Option<&BridgeDelivery> {
        self.bridge_deliveries
            .get(&client)
            .filter(|delivery| self.delivery_time() < delivery.until)
    }

    pub(crate) fn input_held_on(&self, on_client: impl Fn(SurfaceId) -> bool) -> bool {
        self.threads.values().any(|thread| {
            thread
                .held_buttons
                .iter()
                .chain(&thread.held_keys)
                .any(|&(surface, _)| on_client(surface))
        })
    }

    pub(crate) fn bridge_in_use(&self, client: ClientId) -> bool {
        self.bridge_delivery(client).is_some() || self.pending_paced.values().any(
            |op| matches!(&op.action, PacedAction::TreeReply { bridge: Some(bridge), .. } if bridge.client == client),
        )
    }

    pub(crate) fn pending_bridge_write(&mut self, client: ClientId, serial: u32) -> Option<&mut BridgeSelections> {
        self.pending_paced.values_mut().find_map(|op| match &mut op.action {
            PacedAction::TreeReply {
                bridge: Some(bridge), ..
            } if bridge.client == client && (serial == 0 || bridge.events.contains(&Some(serial))) => {
                Some(bridge.as_mut())
            }
            _ => None,
        })
    }

    pub(crate) fn note_tree_selection(
        &mut self,
        client: ClientId,
        thread: &str,
        serial: u32,
        receiver: Receiver,
    ) -> Option<Box<BridgeSelections>> {
        let boundary = self.selection_boundaries.entry(client).or_default();
        boundary.last_human = self.human_serials.back().copied();
        if matches!(receiver, Receiver::App(..)) {
            self.record_agent_serial(client, serial, thread, SerialOrigin::AppAct);
            return None;
        }
        let mut events = [None; 3];
        let mut latest = true;
        for event in self
            .agent_serials
            .iter_mut()
            .rev()
            .filter(|event| event.client == client)
        {
            if matches!(event.origin, SerialOrigin::AppAct) {
                continue;
            }
            if event.thread != thread {
                event.writable = [false; 2];
            }
            if matches!(event.origin, SerialOrigin::Enter) {
                if latest && events[1].is_none() && events[2].is_none() && event.thread == thread {
                    events[2] = Some(event.value);
                } else {
                    event.origin = SerialOrigin::Input;
                }
                continue;
            }
            if !matches!(event.origin, SerialOrigin::Press | SerialOrigin::Release) {
                continue;
            }
            if !latest || event.thread != thread {
                event.origin = SerialOrigin::Input;
                latest = false;
            } else if matches!(event.origin, SerialOrigin::Press) {
                events[0] = Some(event.value);
                latest = false;
            } else if events[1].is_none() {
                events[1] = Some(event.value);
            } else {
                event.origin = SerialOrigin::Input;
            }
        }
        Some(Box::new(BridgeSelections {
            client,
            receiver,
            serial,
            events,
            clipboard: None,
            primary: None,
        }))
    }

    pub(crate) fn finish_bridge_delivery(
        &mut self,
        bridge: &BridgeSelections,
        thread: &str,
        accepted: Option<bool>,
    ) -> Instant {
        if accepted == Some(true) {
            self.record_agent_serial(bridge.client, bridge.serial, thread, SerialOrigin::AppAct);
        }
        let delay = if accepted.is_some() {
            BRIDGE_CLICK_DELAY
        } else {
            Duration::from_secs(3)
        };
        self.selection_boundaries.entry(bridge.client).or_default().last_human = self.human_serials.back().copied();
        let until = Instant::now() + delay;
        self.bridge_deliveries.insert(
            bridge.client,
            BridgeDelivery {
                receiver: bridge.receiver,
                serial: bridge.serial,
                until,
                pending: accepted.is_none(),
                accepted: accepted == Some(true),
            },
        );
        for serial in bridge.events.into_iter().flatten() {
            if let Some(index) = self
                .agent_serials
                .iter()
                .rposition(|event| event.client == bridge.client && event.thread == thread && event.value == serial)
                && let Some(mut event) = self.agent_serials.remove(index)
            {
                event.writable = [accepted == Some(true); 2];
                self.agent_serials.push_back(event);
            }
        }
        until
    }

    pub(crate) fn expire_bridge_delivery(&mut self, client: ClientId) -> bool {
        if self
            .bridge_deliveries
            .get(&client)
            .is_some_and(|delivery| delivery.until <= self.delivery_time())
        {
            self.bridge_deliveries.remove(&client);
            return true;
        }
        false
    }

    pub(crate) fn selection_writer(
        &mut self,
        client: ClientId,
        serial: u32,
        selection: Selection,
    ) -> Option<FocusHolder> {
        let serial = if let Some(delivery) = self.bridge_delivery(client) {
            if !delivery.accepted {
                return None;
            }
            let owner = self.agent_serial(delivery.serial)?;
            if serial == 0
                && !matches!(self.selection_holder(client), Some(FocusHolder::Agent(thread)) if thread == &owner.thread)
            {
                return None;
            }
            let serial = if serial == 0 { delivery.serial } else { serial };
            if self.agent_serial(serial)?.thread != owner.thread {
                return None;
            }
            serial
        } else {
            if self.bridge_in_use(client) {
                return None;
            }
            serial
        };
        if let Some(index) = self.agent_serials.iter().rposition(|event| event.value == serial) {
            let event = &self.agent_serials[index];
            if event.client != client || !event.writable[selection as usize] {
                return None;
            }
            let thread = event.thread.clone();
            for earlier in self
                .agent_serials
                .range_mut(..index)
                .filter(|event| event.thread == thread)
            {
                earlier.writable[selection as usize] = false;
            }
            return Some(FocusHolder::Agent(thread));
        }
        if let Some(boundary) = self.selection_boundaries.get(&client) {
            return self
                .human_serials
                .iter()
                .rev()
                .take_while(|&&value| Some(value) != boundary.last_human)
                .any(|&value| value == serial)
                .then_some(FocusHolder::Human);
        }
        if serial == 0
            && let Some(thread) = self.agent_selection_holder(client)
        {
            return Some(FocusHolder::Agent(thread));
        }
        Some(FocusHolder::Human)
    }

    /// Sets which side's selection was last offered to `client`.
    pub(crate) fn set_selection_holder(&mut self, client: ClientId, holder: FocusHolder) {
        self.client_selection_holder.insert(client, holder);
    }

    /// Removes and returns `client`'s selection holder.
    pub(crate) fn remove_selection_holder(&mut self, client: ClientId) -> Option<FocusHolder> {
        self.client_selection_holder.remove(&client)
    }

    /// The virtual keymap last sent to `client`, if any.
    pub(crate) fn client_keymap(&self, client: ClientId) -> Option<&Arc<SealedKeymap>> {
        self.client_keymap.get(&client)
    }

    /// The ID of the virtual keymap last sent to `client`, if any.
    pub(crate) fn client_keymap_id(&self, client: ClientId) -> Option<u64> {
        self.client_keymap.get(&client).map(|k| k.id)
    }

    /// Whether `client` currently has a virtual keymap active.
    pub(crate) fn has_client_keymap(&self, client: ClientId) -> bool {
        self.client_keymap.contains_key(&client)
    }

    /// All active virtual keymap IDs across clients.
    pub(crate) fn client_keymap_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.client_keymap.values().map(|keymap| keymap.id)
    }

    /// Sets or clears the virtual keymap recorded for `client`.
    pub(crate) fn set_client_keymap(&mut self, client: ClientId, keymap: Option<Arc<SealedKeymap>>) {
        match keymap {
            Some(keymap) => {
                self.client_keymap.insert(client, keymap);
            }
            None => {
                self.client_keymap.remove(&client);
            }
        }
    }

    /// Clears all recorded virtual keymaps after a person layout change.
    pub(crate) fn clear_client_keymaps(&mut self) {
        self.client_keymap.clear();
    }

    /// Drops all per-client focus, selection, and keymap tracking on disconnect.
    pub(crate) fn forget_client(&mut self, client: ClientId) {
        self.client_keyboard_focus.remove(&client);
        self.client_pointer_focus.remove(&client);
        self.remove_selection_holder(client);
        self.selection_boundaries.remove(&client);
        self.bridge_deliveries.remove(&client);
        self.agent_serials.retain(|event| event.client != client);
        self.client_keymap.remove(&client);
    }

    /// Drops wire focus entries targeting `surface` and returns clients that
    /// lost an Agent keyboard focus so their keymap can be restored.
    pub(crate) fn remove_surface_focus(&mut self, surface: SurfaceId) -> Vec<ClientId> {
        let left: Vec<ClientId> = self
            .client_keyboard_focus
            .iter()
            .filter(|(_, (s, holder))| *s == surface && matches!(holder, FocusHolder::Agent(_)))
            .map(|(cid, _)| *cid)
            .collect();
        self.client_keyboard_focus.retain(|_, (s, _)| *s != surface);
        self.client_pointer_focus.retain(|_, (s, _)| *s != surface);
        left
    }

    /// Whether any pending wait or paced op targets `surface`.
    pub(crate) fn has_pending_on(&self, surface: SurfaceId) -> bool {
        self.pending_waits.values().any(|p| p.surface == surface)
            || self.pending_paced.values().any(|p| p.target.surface == surface)
    }

    /// Whether any window is owned or any paced op or wait is pending.
    pub(crate) fn has_active_work(&self) -> bool {
        !self.window_owner.is_empty() || !self.pending_paced.is_empty() || !self.pending_waits.is_empty()
    }

    /// Whether any paced op is currently in flight.
    pub(crate) fn has_pending_paced(&self) -> bool {
        !self.pending_paced.is_empty()
    }

    /// Whether any wait-for-draw op is currently pending.
    pub(crate) fn has_pending_waits(&self) -> bool {
        !self.pending_waits.is_empty()
    }

    /// Whether `thread` currently has an in-flight paced input op.
    pub(crate) fn has_pending_paced_for_thread(&self, thread: &str) -> bool {
        self.pending_paced.values().any(|p| p.target.thread == thread)
    }

    /// Count of pending Wayland ops (paced + waits) belonging to `client_id`.
    pub(crate) fn pending_wayland_op_count(&self, client_id: ClientId) -> usize {
        let paced = self
            .pending_paced
            .values()
            .filter(
                |p| matches!(p.target.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id),
            )
            .count();
        let waits = self
            .pending_waits
            .values()
            .filter(|p| matches!(p.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .count();
        paced + waits
    }

    /// All surfaces currently owned, waited on, or targeted by a paced op.
    pub(crate) fn active_surfaces(&self) -> Vec<SurfaceId> {
        self.window_owner
            .keys()
            .copied()
            .chain(self.pending_waits.values().map(|p| p.surface))
            .chain(self.pending_paced.values().map(|p| p.target.surface))
            .collect()
    }

    /// Allocates the next wait-for-draw identifier.
    pub(crate) fn allocate_wait_id(&mut self) -> u64 {
        self.next_wait += 1;
        self.next_wait
    }

    /// Records a pending wait-for-draw op.
    pub(crate) fn insert_wait(&mut self, id: u64, wait: PendingInputWait) {
        self.pending_waits.insert(id, wait);
    }

    /// Pending wait IDs matching `pred`.
    pub(crate) fn wait_ids_where(&self, pred: impl Fn(&PendingInputWait) -> bool) -> Vec<u64> {
        self.pending_waits
            .iter()
            .filter(|(_, p)| pred(p))
            .map(|(&id, _)| id)
            .collect()
    }

    /// Removes and returns a pending wait-for-draw op.
    pub(crate) fn take_wait(&mut self, id: u64) -> Option<PendingInputWait> {
        self.pending_waits.remove(&id)
    }

    /// Allocates the next paced op identifier.
    pub(crate) fn allocate_pace_id(&mut self) -> u64 {
        self.next_pace += 1;
        self.next_pace
    }

    /// Holds the paced steps that come due from now on, or stops holding
    /// them, and returns those held until now.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn hold_ticks_for_tests(&mut self, hold: bool) -> Vec<u64> {
        let held = self.held_ticks_for_tests.take().unwrap_or_default();
        self.held_ticks_for_tests = hold.then(Vec::new);
        held
    }

    /// Keeps a paced step that came due, and says whether the pace is held.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn keep_tick_for_tests(&mut self, id: u64) -> bool {
        let Some(held) = self.held_ticks_for_tests.as_mut() else {
            return false;
        };
        held.push(id);
        true
    }

    /// Records a pending paced op.
    pub(crate) fn insert_paced(&mut self, id: u64, op: PendingPacedOp) {
        self.pending_paced.insert(id, op);
    }

    pub(crate) fn note_tree_draw(&mut self, surface: SurfaceId) {
        for op in self.pending_paced.values_mut() {
            if op.target.surface == surface
                && op.target.wait_ms != 0
                && let PacedAction::TreeReply {
                    preparing: None, drawn, ..
                } = &mut op.action
            {
                *drawn = true;
            }
        }
    }

    pub(crate) fn note_tree_close(&mut self, surface: SurfaceId) {
        for op in self.pending_paced.values_mut() {
            if op.target.surface == surface
                && let PacedAction::TreeReply {
                    preparing: None,
                    closed,
                    ..
                } = &mut op.action
            {
                *closed = true;
            }
        }
    }

    pub(crate) fn finish_cancelled_bridge(&mut self, receiver: Receiver, serial: u32) -> Option<(ClientId, Instant)> {
        let now = Instant::now();
        let (&client, delivery) = self
            .bridge_deliveries
            .iter_mut()
            .find(|(_, d)| d.pending && d.receiver == receiver && d.serial == serial && now < d.until)?;
        delivery.pending = false;
        delivery.until = now + BRIDGE_CLICK_DELAY;
        Some((client, delivery.until))
    }

    pub(crate) fn take_tree_reply(&mut self, receiver: Receiver, serial: u32, ready: bool) -> Option<PendingPacedOp> {
        let (&id, _) = self.pending_paced.iter().find(|(_, op)| {
            matches!(&op.action, PacedAction::TreeReply { receiver: to, serial: sent, preparing, .. }
                if *sent == serial && *to == receiver && (!ready || preparing.is_some()))
        })?;
        self.take_paced(id)
    }

    /// Pending paced op IDs matching `pred`.
    pub(crate) fn paced_ids_where(&self, pred: impl Fn(&PendingPacedOp) -> bool) -> Vec<u64> {
        self.pending_paced
            .iter()
            .filter(|(_, p)| pred(p))
            .map(|(&id, _)| id)
            .collect()
    }

    /// Removes and returns a pending paced op.
    pub(crate) fn take_paced(&mut self, id: u64) -> Option<PendingPacedOp> {
        self.pending_paced.remove(&id)
    }

    /// Looks up a thread's Agent input state.
    pub(crate) fn thread(&self, thread: &str) -> Option<&AgentThread> {
        self.threads.get(thread)
    }

    /// Whether a thread entry exists.
    pub(crate) fn has_thread(&self, thread: &str) -> bool {
        self.threads.contains_key(thread)
    }

    /// Names of all tracked threads.
    pub(crate) fn thread_names(&self) -> Vec<String> {
        self.threads.keys().cloned().collect()
    }

    /// Thread names matching `pred`.
    pub(crate) fn threads_where(&self, pred: impl Fn(&str, &AgentThread) -> bool) -> Vec<String> {
        self.threads
            .iter()
            .filter(|(t, st)| pred(t, st))
            .map(|(t, _)| t.clone())
            .collect()
    }

    /// The active Agent drag icon surface for `thread`, if any.
    pub(crate) fn active_drag_icon(&self, thread: &str) -> Option<SurfaceId> {
        self.threads
            .get(thread)
            .and_then(|st| st.active_drag.as_ref())
            .and_then(|drag| drag.icon)
    }

    /// The window an active Agent drag icon rides over, if `root` is one.
    pub(crate) fn drag_window_for_icon(&self, root: SurfaceId) -> Option<SurfaceId> {
        self.threads.values().find_map(|st| {
            let drag = st.active_drag.as_ref()?;
            (drag.icon == Some(root)).then_some(drag.window)
        })
    }

    /// Pairs of `(drag_window, icon_surface)` for every active Agent drag with an icon.
    pub(crate) fn active_drag_icons(&self) -> Vec<(SurfaceId, SurfaceId)> {
        self.threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                Some((drag.window, drag.icon?))
            })
            .collect()
    }

    /// Finds the thread eligible to start an Agent DnD drag from `(origin, serial)` on `toplevel`.
    pub(crate) fn find_drag_start_thread(&self, origin: SurfaceId, serial: u32, toplevel: SurfaceId) -> Option<String> {
        self.threads
            .iter()
            .find(|(thread, st)| {
                st.active_drag.is_none()
                    && st.drag_press == Some((origin, serial))
                    && self.window_owner.get(&toplevel) == Some(*thread)
            })
            .map(|(thread, _)| thread.clone())
    }

    /// Active `(thread, keyboard_window)` assignments.
    pub(crate) fn keyboard_windows(&self) -> Vec<(String, SurfaceId)> {
        self.threads
            .iter()
            .filter_map(|(thread, st)| st.keyboard_window.map(|window| (thread.clone(), window)))
            .collect()
    }

    /// `(thread, window)` entries for held buttons matching `pred`.
    pub(crate) fn held_buttons_where(&self, pred: impl Fn(&str, SurfaceId) -> bool) -> Vec<(String, SurfaceId)> {
        self.threads
            .iter()
            .flat_map(|(t, st)| st.held_buttons.iter().map(move |&(window, _)| (t.clone(), window)))
            .filter(|(t, window)| pred(t, *window))
            .collect()
    }

    /// `(thread, window)` entries for held keys matching `pred`.
    pub(crate) fn held_keys_where(&self, pred: impl Fn(&str, SurfaceId) -> bool) -> Vec<(String, SurfaceId)> {
        self.threads
            .iter()
            .flat_map(|(t, st)| st.held_keys.iter().map(move |&(window, _)| (t.clone(), window)))
            .filter(|(t, window)| pred(t, *window))
            .collect()
    }

    /// Active drag `(thread, target)` pairs whose target surface satisfies `pred`.
    pub(crate) fn active_drag_targets_where(&self, pred: impl Fn(SurfaceId) -> bool) -> Vec<(String, Target)> {
        self.threads
            .iter()
            .filter_map(|(t, st)| {
                let target = st.active_drag.as_ref()?.target?;
                pred(target.surface).then(|| (t.clone(), target))
            })
            .collect()
    }

    /// Replaces `thread`'s isolated clipboard source and returns the previous one.
    pub(crate) fn replace_thread_clipboard(&mut self, thread: &str, new: Option<SourceId>) -> Option<SourceId> {
        let entry = self.threads.entry(thread.to_string()).or_default();
        std::mem::replace(&mut entry.clipboard, new)
    }

    /// Replaces `thread`'s isolated primary selection source and returns the previous one.
    pub(crate) fn replace_thread_primary(
        &mut self,
        thread: &str,
        new: Option<PrimarySourceId>,
    ) -> Option<PrimarySourceId> {
        let entry = self.threads.entry(thread.to_string()).or_default();
        std::mem::replace(&mut entry.primary, new)
    }

    /// Clears `source` from every thread's clipboard and returns affected thread names.
    pub(crate) fn clear_clipboard_source(&mut self, source: SourceId) -> Vec<String> {
        self.threads
            .iter_mut()
            .filter_map(|(thread, st)| {
                if st.clipboard == Some(source) {
                    st.clipboard = None;
                    Some(thread.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    /// Clears `source` from every thread's primary selection and returns affected thread names.
    pub(crate) fn clear_primary_source(&mut self, source: PrimarySourceId) -> Vec<String> {
        self.threads
            .iter_mut()
            .filter_map(|(thread, st)| {
                if st.primary == Some(source) {
                    st.primary = None;
                    Some(thread.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    /// Clears `thread`'s Agent pointer window and position.
    pub(crate) fn clear_thread_pointer(&mut self, thread: &str) {
        if let Some(st) = self.threads.get_mut(thread) {
            st.pointer_window = None;
            st.pointer_pos = None;
        }
    }

    /// Updates `thread`'s Agent pointer window and position, returning whether either changed.
    pub(crate) fn set_thread_pointer(&mut self, thread: &str, surface: SurfaceId, pos: (i32, i32)) -> bool {
        let st = self.threads.entry(thread.to_string()).or_default();
        let moved = st.pointer_window != Some(surface) || st.pointer_pos != Some(pos);
        st.pointer_window = Some(surface);
        st.pointer_pos = Some(pos);
        st.pointer_aim = Some(surface);
        moved
    }

    pub(crate) fn aim_thread_pointer(&mut self, thread: &str, window: Option<SurfaceId>) {
        if window.is_some() {
            self.threads.entry(thread.to_string()).or_default().pointer_aim = window;
        } else if let Some(st) = self.threads.get_mut(thread) {
            st.pointer_aim = None;
        }
    }

    /// Sets or clears `thread`'s Agent keyboard window.
    pub(crate) fn set_thread_keyboard_window(&mut self, thread: &str, surface: Option<SurfaceId>) {
        match surface {
            Some(surface) => {
                self.threads.entry(thread.to_string()).or_default().keyboard_window = Some(surface);
            }
            None => {
                if let Some(st) = self.threads.get_mut(thread) {
                    st.keyboard_window = None;
                }
            }
        }
    }

    /// Ensures `thread` has an XKB keyboard state for `layout` and returns a reference to it.
    pub(crate) fn ensure_thread_keyboard(&mut self, thread: &str, layout: String) -> Option<&Keyboard> {
        let entry = self.threads.entry(thread.to_string()).or_default();
        if entry.keyboard.is_none() {
            let names = KeymapNames {
                layout,
                ..Default::default()
            };
            entry.keyboard = Keyboard::new(&names)
                .or_else(|_| Keyboard::new(&KeymapNames::default()))
                .ok();
        }
        entry.keyboard.as_ref()
    }

    /// Updates `thread`'s XKB keyboard state with `keycode` press/release and
    /// returns `(modifiers_changed, current_modifiers)`.
    pub(crate) fn update_thread_keyboard(
        &mut self,
        thread: &str,
        layout: String,
        keycode: u32,
        pressed: bool,
    ) -> (bool, Modifiers) {
        let entry = self.threads.entry(thread.to_string()).or_default();
        if entry.keyboard.is_none() {
            let names = KeymapNames {
                layout,
                ..Default::default()
            };
            entry.keyboard = Keyboard::new(&names)
                .or_else(|_| Keyboard::new(&KeymapNames::default()))
                .ok();
        }
        match entry.keyboard.as_mut() {
            Some(kb) => {
                let changed = kb.update(keycode, pressed);
                (changed, kb.modifiers())
            }
            None => (false, Modifiers::default()),
        }
    }

    /// Clears every thread's cached XKB keyboard state after a layout change.
    pub(crate) fn clear_thread_keyboards(&mut self) {
        for thread in self.threads.values_mut() {
            thread.keyboard = None;
        }
    }

    /// Starts an active Agent DnD drag on `thread` and clears its pending drag press.
    pub(crate) fn start_thread_drag(&mut self, thread: &str, drag: AgentDrag) {
        if let Some(st) = self.threads.get_mut(thread) {
            st.drag_press = None;
            st.active_drag = Some(drag);
        }
    }

    /// Updates the hover target of `thread`'s active Agent drag.
    pub(crate) fn set_thread_drag_target(&mut self, thread: &str, target: Option<Target>) {
        if let Some(drag) = self.threads.get_mut(thread).and_then(|st| st.active_drag.as_mut()) {
            drag.target = target;
        }
    }

    /// Takes and clears `thread`'s active Agent drag.
    pub(crate) fn take_thread_drag(&mut self, thread: &str) -> Option<AgentDrag> {
        self.threads.get_mut(thread).and_then(|st| st.active_drag.take())
    }

    /// Clears and returns active Agent drag targets bound to `(client, device)`.
    pub(crate) fn take_thread_drag_targets_for_device(&mut self, client: ClientId, device: u32) -> Vec<Target> {
        self.threads
            .values_mut()
            .filter_map(|st| {
                let drag = st.active_drag.as_mut()?;
                let target = drag
                    .target
                    .filter(|target| target.client == client && target.device == device)?;
                drag.target = None;
                Some(target)
            })
            .collect()
    }

    /// Clears any active Agent drag icon matching `surface` and returns the affected drag windows.
    pub(crate) fn clear_thread_drag_icons_if(&mut self, surface: SurfaceId) -> Vec<SurfaceId> {
        self.threads
            .values_mut()
            .filter_map(|st| {
                let drag = st.active_drag.as_mut()?;
                if drag.icon == Some(surface) {
                    drag.icon = None;
                    Some(drag.window)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Sets or clears `thread`'s pending drag press.
    pub(crate) fn set_thread_drag_press(&mut self, thread: &str, press: Option<(SurfaceId, u32)>) {
        if let Some(st) = self.threads.get_mut(thread) {
            st.drag_press = press;
        }
    }

    /// Clears pending drag presses on every thread.
    pub(crate) fn clear_all_drag_presses(&mut self) {
        for st in self.threads.values_mut() {
            st.drag_press = None;
        }
    }

    /// Clears pending drag presses on threads matching `pred`.
    pub(crate) fn clear_drag_presses_where(&mut self, pred: impl Fn(&str, SurfaceId) -> bool) {
        for (thread, st) in &mut self.threads {
            if st.drag_press.is_some_and(|(window, _)| pred(thread, window)) {
                st.drag_press = None;
            }
        }
    }

    /// Records a pointer button press by `thread` on `window`.
    pub(crate) fn record_thread_button_press(
        &mut self,
        thread: &str,
        window: SurfaceId,
        hit_surface: SurfaceId,
        button: u32,
        serial: u32,
    ) {
        if let Some(st) = self.threads.get_mut(thread) {
            st.drag_press = Some((hit_surface, serial));
            if !st.held_buttons.contains(&(window, button)) {
                st.held_buttons.push((window, button));
            }
        }
    }

    /// Records a pointer button release by `thread` on `window`.
    pub(crate) fn record_thread_button_release(&mut self, thread: &str, window: SurfaceId, button: u32) {
        if let Some(st) = self.threads.get_mut(thread) {
            st.drag_press = None;
            st.held_buttons.retain(|&(win, btn)| !(win == window && btn == button));
        }
    }

    /// Removes `(window, button)` from `thread`'s held buttons, clearing `drag_press`
    /// if no held buttons remain. Returns whether the button was held.
    pub(crate) fn force_release_thread_button(&mut self, thread: &str, window: SurfaceId, button: u32) -> bool {
        self.threads.get_mut(thread).is_some_and(|st| {
            let before = st.held_buttons.len();
            st.held_buttons.retain(|&held| held != (window, button));
            if st.drag_press.is_some() && st.held_buttons.is_empty() {
                st.drag_press = None;
            }
            st.held_buttons.len() < before
        })
    }

    /// Removes and returns buttons held by `thread` (optionally filtered to `window_filter`).
    pub(crate) fn take_thread_held_buttons(
        &mut self,
        thread: &str,
        window_filter: Option<SurfaceId>,
    ) -> Vec<(SurfaceId, u32)> {
        let Some(st) = self.threads.get_mut(thread) else {
            return Vec::new();
        };
        let mut released = Vec::new();
        st.held_buttons.retain(|&(win, btn)| {
            if window_filter.is_none_or(|target| target == win) {
                released.push((win, btn));
                false
            } else {
                true
            }
        });
        released
    }

    /// Updates whether `thread` holds `evdev` in `window`.
    pub(crate) fn record_thread_key_state(&mut self, thread: &str, window: SurfaceId, evdev: u32, pressed: bool) {
        if let Some(st) = self.threads.get_mut(thread) {
            if pressed {
                if !st.held_keys.contains(&(window, evdev)) {
                    st.held_keys.push((window, evdev));
                }
            } else {
                st.held_keys.retain(|&held| held != (window, evdev));
            }
        }
    }

    /// Removes `(window, key)` from `thread`'s held keys, returning whether it was held.
    pub(crate) fn force_release_thread_key(&mut self, thread: &str, window: SurfaceId, key: u32) -> bool {
        self.threads.get_mut(thread).is_some_and(|st| {
            let before = st.held_keys.len();
            st.held_keys.retain(|&held| held != (window, key));
            st.held_keys.len() < before
        })
    }

    /// Removes and returns keys held by `thread` (optionally filtered to `window_filter`).
    pub(crate) fn take_thread_held_keys(
        &mut self,
        thread: &str,
        window_filter: Option<SurfaceId>,
    ) -> Vec<(SurfaceId, u32)> {
        let Some(st) = self.threads.get_mut(thread) else {
            return Vec::new();
        };
        let mut released = Vec::new();
        st.held_keys.retain(|&(win, key)| {
            if window_filter.is_none_or(|target| target == win) {
                released.push((win, key));
                false
            } else {
                true
            }
        });
        released
    }

    /// Clears `thread`'s pointer and optional drag press when releasing ownership of `surface`.
    pub(crate) fn clear_thread_window_state(&mut self, thread: &str, surface: SurfaceId, clear_press: bool) {
        if let Some(st) = self.threads.get_mut(thread) {
            if st.pointer_window == Some(surface) {
                st.pointer_window = None;
                st.pointer_pos = None;
            }
            if clear_press {
                st.drag_press = None;
            }
        }
    }

    /// Clears references to a closed window across all threads, returning whether
    /// any thread's drawn pointer was on that window.
    pub(crate) fn forget_window_in_threads(&mut self, surface: SurfaceId) -> bool {
        let mut changed = false;
        for st in self.threads.values_mut() {
            if st.pointer_window == Some(surface) {
                st.pointer_window = None;
                st.pointer_pos = None;
                changed = true;
            }
            if st.drag_press.is_some_and(|(orig, _)| orig == surface) {
                st.drag_press = None;
            }
            st.held_buttons.retain(|(win, _)| *win != surface);
            st.held_keys.retain(|(win, _)| *win != surface);
            if st.keyboard_window == Some(surface) {
                st.keyboard_window = None;
            }
        }
        changed
    }

    /// Removes and returns a thread's state entry.
    pub(crate) fn remove_thread(&mut self, thread: &str) -> Option<AgentThread> {
        self.threads.remove(thread)
    }

    /// Inserts a thread's state entry, returning any previous entry for that name.
    pub(crate) fn insert_thread(&mut self, thread: String, st: AgentThread) -> Option<AgentThread> {
        self.threads.insert(thread, st)
    }

    /// Rewrites every reference to `from` across ownership, wire focus, selection
    /// holders, serials, waits, and paced ops to `to`.
    pub(crate) fn rebind_thread_references(&mut self, from: &str, to: &str) {
        for owner in self.window_owner.values_mut() {
            if owner == from {
                *owner = to.to_string();
            }
        }
        for (_, holder) in self.client_keyboard_focus.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(to.to_string());
            }
        }
        for (_, holder) in self.client_pointer_focus.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(to.to_string());
            }
        }
        for holder in self.client_selection_holder.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(to.to_string());
            }
        }
        for event in &mut self.agent_serials {
            if event.thread == from {
                event.thread = to.to_string();
            }
        }
        for pending in self.pending_waits.values_mut() {
            if pending.thread == from {
                pending.thread = to.to_string();
            }
        }
        for pending in self.pending_paced.values_mut() {
            if pending.target.thread == from {
                pending.target.thread = to.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivery_guards_the_app_after_the_manager_disconnects() {
        let mut input = AgentInput::default();
        input.set_selection_holder(1, FocusHolder::Agent("one".into()));
        let receiver = Receiver::Bridge(3, 7);
        let bridge = input.note_tree_selection(1, "one", 14, receiver).unwrap();
        input.finish_bridge_delivery(&bridge, "one", Some(true));
        input.forget_client(3);
        input.clear_window_owners_and_serials();
        input.record_human_serial(15);
        input.set_selection_holder(1, FocusHolder::Human);
        for selection in [Selection::Clipboard, Selection::Primary] {
            assert_eq!(input.selection_writer(1, 15, selection), None);
        }
        assert!(input.bridge_in_use(1));
        input.forget_client(1);
        assert!(!input.bridge_in_use(1));
    }

    #[test]
    fn a_delivery_covers_the_delayed_click_but_never_reopens_for_a_duplicate_reply() {
        for accepted in [None, Some(true), Some(false)] {
            let mut input = AgentInput::default();
            input.set_selection_holder(1, FocusHolder::Agent("one".into()));
            input.record_pointer_enter(1, 12, "one");
            input.record_serial(2, 13, "one");
            let receiver = Receiver::Bridge(3, 7);
            let bridge = input.note_tree_selection(1, "one", 14, receiver).unwrap();
            for selection in [Selection::Clipboard, Selection::Primary] {
                assert_eq!(
                    input.selection_writer(2, 13, selection),
                    Some(FocusHolder::Agent("one".into()))
                );
                assert_eq!(input.selection_writer(1, 12, selection), None);
            }
            input.finish_bridge_delivery(&bridge, "one", accepted);
            assert!(input.bridge_in_use(1));
            assert!(!input.bridge_in_use(2));
            let owner = (accepted == Some(true)).then(|| FocusHolder::Agent("one".into()));
            for selection in [Selection::Clipboard, Selection::Primary] {
                assert_eq!(input.selection_writer(1, 12, selection), owner);
            }
            input.record_human_serial(15);
            input.set_selection_holder(1, FocusHolder::Human);
            for selection in [Selection::Clipboard, Selection::Primary] {
                assert_eq!(input.selection_writer(1, 15, selection), None);
                assert_eq!(input.selection_writer(1, 0, selection), None);
            }
            if accepted.is_none() {
                input.finish_cancelled_bridge(Receiver::Bridge(3, 8), 14);
                input.finish_cancelled_bridge(receiver, 15);
                assert!(input.bridge_deliveries[&1].pending);
                input.finish_cancelled_bridge(receiver, 14);
                assert!(!input.bridge_deliveries[&1].pending);
            }
            input.bridge_deliveries.get_mut(&1).unwrap().until = Instant::now();
            input.finish_cancelled_bridge(receiver, 14);
            assert!(!input.bridge_in_use(1));
            input.record_human_serial(16);
            for selection in [Selection::Clipboard, Selection::Primary] {
                assert_eq!(input.selection_writer(1, 15, selection), None);
                assert_eq!(input.selection_writer(1, 16, selection), Some(FocusHolder::Human));
            }
        }
    }

    #[test]
    fn an_evicted_agent_serial_cannot_reach_the_persons_selections() {
        let mut input = AgentInput::default();
        input.record_button_or_key(1, 1, "first", true);
        for value in 2..=u32::try_from(MAX_AGENT_SERIALS).unwrap() + 1 {
            input.record_serial(2, value, "other");
        }
        input.forget_thread_serials("first");
        input.record_human_serial(42_000);
        for selection in [Selection::Clipboard, Selection::Primary] {
            assert_eq!(input.selection_writer(1, 1, selection), None);
            assert_eq!(input.selection_writer(1, 42_000, selection), Some(FocusHolder::Human));
        }
    }

    #[test]
    fn a_delayed_paste_cannot_fall_back_to_a_sibling_threads_keyboard() {
        let mut input = AgentInput::default();
        input.set_keyboard_focus(1, 2, FocusHolder::Agent("first".into()));
        input.set_selection_holder(1, FocusHolder::Agent("second".into()));
        let bridge = input
            .note_tree_selection(1, "second", 14, Receiver::Bridge(3, 7))
            .unwrap();
        input.finish_bridge_delivery(&bridge, "second", Some(true));
        input.remove_selection_holder(1);
        assert_eq!(input.agent_selection_holder(1), None);
        assert!(input.clients_holding_agent_selection("first").is_empty());
        assert!(!input.expire_bridge_delivery(1));
        input.bridge_deliveries.get_mut(&1).unwrap().until = Instant::now();
        assert!(input.expire_bridge_delivery(1));
        assert_eq!(input.agent_selection_holder(1).as_deref(), Some("first"));
        assert_eq!(input.clients_holding_agent_selection("first"), [(1, true)]);
    }

    #[test]
    fn a_broadcast_through_keyboard_focus_remains_withdrawable_after_window_closure() {
        let mut input = AgentInput::default();
        input.set_keyboard_focus(1, 2, FocusHolder::Agent("first".into()));
        input.set_selection_holder(1, FocusHolder::Agent("second".into()));
        input.remove_selection_holder(1);
        assert_eq!(input.clients_holding_agent_selection("first"), [(1, true)]);
        assert_eq!(input.clients_holding_agent_selection("first"), [(1, false)]);
        input.remove_surface_focus(2);
        assert_eq!(input.clients_with_agent_selection_holder("first"), [1]);
    }
}
