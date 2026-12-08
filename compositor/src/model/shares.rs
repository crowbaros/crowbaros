use std::{collections::HashMap, time::Instant};

use crate::{
    event_loop::TimerId,
    json::quote,
    model::ids::{SurfaceId, window_id},
};

/// Origin of a pointer or keyboard event entering the seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    /// Physical human input device (libinput / nested host window).
    Human,
    /// Synthetic input injected by an Agent pointer or keyboard.
    Agent,
    /// Input from a source that is not a physical device. Nothing makes it
    /// yet: Fulcrum serves no virtual keyboard or pointer protocol. It is
    /// here so the seat already refuses such input wherever only the person's
    /// own hand may act, as on an ask.
    Virtual,
}

/// Target unlocked by a Share or Allowance.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ShareTarget {
    /// Unlocks both the clipboard and the primary selection.
    Clipboard,
    /// Pinned to one mapped window for read-only captures.
    Window(SurfaceId),
    /// Pinned to one connected display by name for read-only captures.
    Display(String),
    /// Pinned to one mapped window for Agent input (also satisfies captures).
    UseWindow(SurfaceId),
    /// Pinned to one connected display by name for Agent input on every app window there (also satisfies captures).
    UseDisplay(String),
}

impl ShareTarget {
    pub(crate) fn kind_str(&self) -> &'static str {
        match self {
            ShareTarget::Clipboard => "clipboard",
            ShareTarget::Window(_) => "window",
            ShareTarget::Display(_) => "display",
            ShareTarget::UseWindow(_) => "use_window",
            ShareTarget::UseDisplay(_) => "use_display",
        }
    }

    pub(crate) fn is_use(&self) -> bool {
        matches!(self, ShareTarget::UseWindow(_) | ShareTarget::UseDisplay(_))
    }

    pub(crate) fn target_json(&self) -> String {
        match self {
            ShareTarget::Clipboard => "null".to_string(),
            ShareTarget::Window(surface) | ShareTarget::UseWindow(surface) => quote(&window_id(*surface)),
            ShareTarget::Display(name) | ShareTarget::UseDisplay(name) => quote(name),
        }
    }
}

/// How an Agent input op on a window was authorized.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UseAuthorization {
    Denied,
    /// The thread opened the window, and uses it with no share.
    Owned,
    Yolo,
    Window,
    Display(String),
}

/// Duration of a Share grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareScope {
    Once,
    Allowance,
}

/// What a transient capture outline highlights on screen (ADR 0044).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CaptureOutlineTarget {
    Window(SurfaceId),
    Display(String),
}

/// One active ~1.5s capture outline drawn by Fulcrum after a take.
pub(crate) struct CaptureOutline {
    pub(crate) id: u64,
    pub(crate) target: CaptureOutlineTarget,
    pub(crate) timer: TimerId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShareGrant {
    pub(crate) session_id: u64,
    /// Workspace that was showing when this grant was made (pins `use_display`
    /// shares to the workspace the person was looking at).
    pub(crate) workspace: u32,
}

#[derive(Default)]
pub(crate) struct Shares {
    pub(crate) once: HashMap<(String, ShareTarget, Option<String>), ShareGrant>,
    pub(crate) allowances: HashMap<(String, ShareTarget), ShareGrant>,
    pub(crate) last_human_input: Option<Instant>,
    pub(crate) yolo_mode: bool,
    /// Monotonic generation identifying the currently connected Agent (Lever)
    /// over `--agent-wayland-socket`.
    pub(crate) agent_session: u64,
    pub(crate) next_outline: u64,
    pub(crate) capture_outlines: Vec<CaptureOutline>,
}
