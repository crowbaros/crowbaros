use std::{
    collections::{HashMap, VecDeque},
    os::fd::OwnedFd,
    sync::Arc,
    time::{Duration, Instant},
};

use fulcrum_sys::xkb::{KeyStroke, Keyboard, Modifiers};

use crate::{
    event_loop::TimerId,
    model::{
        agent_ops::AgentOpReplyTarget,
        drag::AgentDrag,
        ids::{ClientId, PrimarySourceId, SourceId, SurfaceId},
    },
};

/// How long Agent input stays held in a window (and its app process) after the
/// person's last key or pointer button there (ADR 0046).
pub const HUMAN_HOLD_DURATION: Duration = Duration::from_secs(2);

/// Identifies an app process for the "person wins" human-input hold (ADR 0046).
/// External processes group by kernel PID so multiple Wayland connections from
/// one process share a hold; in-process test clients group by `ClientId`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ProcessKey {
    Pid(u32),
    Client(ClientId),
}

/// A key or pointer button the person pressed, by its evdev code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HumanInput {
    Key(u32),
    Button(u32),
}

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

/// An Agent input op waiting for the target window to commit a new frame (or
/// time out) before returning done.
pub(crate) struct PendingInputWait {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: String,
    pub(crate) surface: SurfaceId,
    pub(crate) abort_on_step_in: bool,
    pub(crate) timer: TimerId,
}

pub(crate) struct AgentInput {
    pub(crate) threads: HashMap<String, AgentThread>,
    /// Which thread currently has its hands in a given window toplevel.
    pub(crate) window_owner: HashMap<SurfaceId, String>,
    /// Actual wire `wl_keyboard` focus currently entered on each client.
    pub(crate) client_keyboard_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Actual wire `wl_pointer` focus currently entered on each client.
    pub(crate) client_pointer_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Which side's clipboard/primary selection was last offered to each client.
    pub(crate) client_selection_holder: HashMap<ClientId, FocusHolder>,
    /// Per-process quiet deadlines while the person stepped in with a key or click.
    pub(crate) human_holds: HashMap<ProcessKey, Instant>,
    /// The app process each key or button the person holds down went to, so
    /// its release starts the quiet period there however long it was held.
    pub(crate) human_presses: HashMap<HumanInput, ProcessKey>,
    /// Quiet period duration for human-input holds (defaults to [`HUMAN_HOLD_DURATION`]).
    pub(crate) human_hold_duration: Duration,
    /// Global stop latch set by `Super+Escape` or the shell mark's stop control.
    /// Refuses Agent input across every thread and window while keeping shares intact.
    pub(crate) global_stop: bool,
    /// Recent Wayland serials issued for Agent input events -> thread ID.
    pub(crate) agent_serials: VecDeque<(u32, String)>,
    /// Recent Wayland serials issued for real human input events.
    pub(crate) human_serials: VecDeque<u32>,
    pub(crate) next_wait: u64,
    pub(crate) pending_waits: HashMap<u64, PendingInputWait>,
    pub(crate) next_pace: u64,
    pub(crate) pending_paced: HashMap<u64, PendingPacedOp>,
    /// The virtual keyboard keymap each client's `wl_keyboard`s were last
    /// sent. A client with no entry has the person's keymap.
    pub(crate) client_keymap: HashMap<ClientId, Arc<SealedKeymap>>,
}

impl Default for AgentInput {
    fn default() -> Self {
        Self {
            threads: HashMap::new(),
            window_owner: HashMap::new(),
            client_keyboard_focus: HashMap::new(),
            client_pointer_focus: HashMap::new(),
            client_selection_holder: HashMap::new(),
            human_holds: HashMap::new(),
            human_presses: HashMap::new(),
            human_hold_duration: HUMAN_HOLD_DURATION,
            global_stop: false,
            agent_serials: VecDeque::new(),
            human_serials: VecDeque::new(),
            next_wait: 0,
            pending_waits: HashMap::new(),
            next_pace: 0,
            pending_paced: HashMap::new(),
            client_keymap: HashMap::new(),
        }
    }
}
