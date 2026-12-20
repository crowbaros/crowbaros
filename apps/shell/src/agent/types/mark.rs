// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::{ThreadState, ThreadSummary};
use serde::Serialize;

use crate::compositor;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mark {
    #[default]
    Idle,
    Working,
    /// One or more threads have the Agent's pointer at work in a window.
    Using,
    /// One or more threads hold a live Share Allowance in Fulcrum.
    Looking,
    /// A request of some thread waits for the person.
    Waiting,
    Done,
}

/// What the mark shows of root beside its state, for as long as it holds: YOLO mode, which one
/// click on it turns off, or that a thread
/// holds a root allowance, which its thread's header turns off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RootSign {
    Yolo,
    Allowance,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FinishedTurn {
    pub(crate) turn: u64,
    pub(crate) state: ThreadState,
}

impl FinishedTurn {
    pub(crate) fn of(thread: &ThreadSummary) -> Option<Self> {
        if thread.archived || thread.working || thread.waiting || thread.queued {
            return None;
        }
        matches!(
            thread.state,
            ThreadState::Done | ThreadState::Failed | ThreadState::Stopped | ThreadState::Interrupted
        )
        .then(|| Self {
            turn: thread.turns,
            state: thread.state.clone(),
        })
    }
}

impl Mark {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Mark::Idle => "idle",
            Mark::Working => "working",
            Mark::Using => "using",
            Mark::Looking => "looking",
            Mark::Waiting => "waiting",
            Mark::Done => "done",
        }
    }
}

/// The stop control sits beside the Agent mark whenever the Agent is actively
/// using a window, working on a turn, or waiting on a request.
pub(crate) fn mark_shows_stop(mark: Mark) -> bool {
    matches!(mark, Mark::Using | Mark::Working | Mark::Waiting)
}

/// Returns the display name where the floating fullscreen mark overlay should
/// appear, or `None` when it should be hidden.
/// While YOLO mode or a root allowance is on, the overlay shows whatever the
/// mark's state, so its sign is always in view.
pub(crate) fn fullscreen_mark_overlay_output(
    mark: Mark,
    root_sign: Option<RootSign>,
    snapshot: &compositor::Snapshot,
    drawer_up: bool,
) -> Option<String> {
    if (mark == Mark::Idle && root_sign.is_none()) || drawer_up || snapshot.locked || !snapshot.connected {
        return None;
    }
    if snapshot.active.fullscreen && !snapshot.active.minimized && snapshot.active.workspace.id == snapshot.workspace {
        return Some(snapshot.active.output.clone());
    }
    snapshot
        .clients
        .iter()
        .find(|c| c.fullscreen && !c.minimized && c.workspace.id == snapshot.workspace)
        .map(|c| c.output.clone())
}
