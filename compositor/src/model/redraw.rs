use std::collections::{HashMap, HashSet};

use crate::{event_loop::TimerId, model::ids::SurfaceId};

/// Where an output is in drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Redraw {
    /// Nothing changed since the last frame. Nothing is scheduled.
    #[default]
    Idle,
    /// Something changed, and a draw runs at the end of this turn of the
    /// loop.
    Queued,
    /// A draw ran less than one frame time ago. `again` says something has
    /// changed since.
    Waiting { again: bool },
}

/// Off-screen frame-progression state for one hidden workspace.
#[derive(Clone, Copy, Debug, Default)]
struct OffscreenRedraw {
    redraw: Redraw,
    /// Monotonic draw sequence from `State::offscreen_draws` matching the
    /// active `OffscreenFrameWait` timer, if any.
    draw_seq: u64,
    /// Active `OffscreenFrameWait` timer handle, cancelled whenever this
    /// workspace entry is cleared or replaced.
    timer: Option<TimerId>,
}

/// The draws that are due, on each output and off screen for each hidden
/// workspace, and how many have run.
#[derive(Default)]
pub(crate) struct Redraws {
    /// Outputs whose draw is queued for the end of this turn.
    due: Vec<u64>,
    frames_drawn: u64,
    draw_passes: u64,
    /// Per-output `FrameWait` timer holding callbacks after a `Drawn::Nothing`
    /// draw, at most one live timer per output.
    nothing_timers: HashMap<u64, TimerId>,
    /// Outputs whose `Drawn::Nothing` `FrameWait` expired in this turn while
    /// another draw was already queued for the same turn.
    nothing_due: HashSet<u64>,
    /// Per-workspace off-screen redraw pacing state (independent of physical
    /// displays so hidden workspaces progress without tying to one output).
    offscreen: HashMap<u32, OffscreenRedraw>,
    /// Hidden workspaces whose off-screen draw is queued for this turn.
    offscreen_due: Vec<u32>,
    /// Hidden-workspace windows nudged for one off-screen frame pass after a
    /// read-only capture, cleared as soon as that pass runs so they never spin.
    one_shot: HashSet<SurfaceId>,
    /// How many off-screen workspace frame passes have run.
    offscreen_draws: u64,
}

impl Redraws {
    /// Queues an output's draw for the end of this turn.
    pub(crate) fn queue(&mut self, output: u64) {
        self.due.push(output);
    }

    /// The outputs whose draw is queued, taken.
    pub(crate) fn take_due(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.due)
    }

    /// Whether a draw is queued, on an output or off screen.
    pub(crate) fn any_due(&self) -> bool {
        !self.due.is_empty() || !self.offscreen_due.is_empty()
    }

    /// The compositor looked for something to draw.
    pub(crate) fn pass_ran(&mut self) {
        self.draw_passes += 1;
    }

    /// A frame reached a display.
    pub(crate) fn frame_drawn(&mut self) {
        self.frames_drawn += 1;
    }

    /// Frames that reached a display.
    pub(crate) fn frames_drawn(&self) -> u64 {
        self.frames_drawn
    }

    /// Times the compositor looked for something to draw.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn draw_passes(&self) -> u64 {
        self.draw_passes
    }

    /// The `FrameWait` timer holding callbacks after a `Drawn::Nothing` draw
    /// on `output`, if any.
    pub(crate) fn nothing_timer(&self, output: u64) -> Option<TimerId> {
        self.nothing_timers.get(&output).copied()
    }

    /// Records the active `FrameWait` timer for a `Drawn::Nothing` draw on
    /// `output`.
    pub(crate) fn set_nothing_timer(&mut self, output: u64, timer: TimerId) {
        self.nothing_timers.insert(output, timer);
    }

    /// Removes and returns the `Drawn::Nothing` `FrameWait` timer for
    /// `output`, if any.
    pub(crate) fn take_nothing_timer(&mut self, output: u64) -> Option<TimerId> {
        self.nothing_timers.remove(&output)
    }

    /// Records that `output`'s `Drawn::Nothing` wait expired while a draw was
    /// already queued for this turn.
    pub(crate) fn mark_nothing_due(&mut self, output: u64) {
        self.nothing_due.insert(output);
    }

    /// Takes back whether `output`'s `Drawn::Nothing` wait expired earlier in
    /// this turn.
    pub(crate) fn take_nothing_due(&mut self, output: u64) -> bool {
        self.nothing_due.remove(&output)
    }

    /// Drops `Drawn::Nothing` timer state for `output` and returns any timer
    /// handle for the caller to cancel.
    pub(crate) fn forget_output(&mut self, output: u64) -> Option<TimerId> {
        self.nothing_due.remove(&output);
        self.nothing_timers.remove(&output)
    }

    /// Queues an off-screen frame pass for a workspace, or notes that
    /// something changed while it waits out the last one.
    pub(crate) fn queue_offscreen(&mut self, workspace: u32) {
        let entry = self.offscreen.entry(workspace).or_default();
        match entry.redraw {
            Redraw::Idle => {
                entry.redraw = Redraw::Queued;
                self.offscreen_due.push(workspace);
            }
            Redraw::Queued => {}
            Redraw::Waiting { .. } => entry.redraw = Redraw::Waiting { again: true },
        }
    }

    /// The workspaces whose off-screen frame pass is queued, taken.
    pub(crate) fn take_offscreen_due(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.offscreen_due)
    }

    /// Where a workspace is in drawing off screen, if it draws there.
    pub(crate) fn offscreen(&self, workspace: u32) -> Option<Redraw> {
        self.offscreen.get(&workspace).map(|entry| entry.redraw)
    }

    /// Counts an off-screen frame pass, and gives its place in their order.
    pub(crate) fn offscreen_pass_ran(&mut self) -> u64 {
        self.offscreen_draws += 1;
        self.offscreen_draws
    }

    /// Off-screen workspace frame passes that have run.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn offscreen_draws(&self) -> u64 {
        self.offscreen_draws
    }

    /// A workspace's frame-wait timer, taken for the caller to cancel.
    pub(crate) fn take_offscreen_timer(&mut self, workspace: u32) -> Option<TimerId> {
        self.offscreen.get_mut(&workspace).and_then(|entry| entry.timer.take())
    }

    /// A workspace's off-screen frame pass ran, and `timer` ends the wait
    /// after it.
    pub(crate) fn offscreen_waits(&mut self, workspace: u32, draw_seq: u64, timer: TimerId) {
        let entry = self.offscreen.entry(workspace).or_default();
        entry.redraw = Redraw::Waiting { again: false };
        entry.draw_seq = draw_seq;
        entry.timer = Some(timer);
    }

    /// The wait after a workspace's off-screen frame pass is over, if
    /// `timer_of_draw` is that pass. Queues another where something changed
    /// meanwhile and `has_active` holds, and forgets the workspace otherwise.
    pub(crate) fn offscreen_wait_over(&mut self, workspace: u32, timer_of_draw: u64, has_active: bool) {
        let Some(entry) = self.offscreen.get_mut(&workspace) else {
            return;
        };
        if entry.draw_seq != timer_of_draw {
            return;
        }
        entry.timer = None;
        match entry.redraw {
            Redraw::Waiting { again: true } if has_active => {
                entry.redraw = Redraw::Queued;
                self.offscreen_due.push(workspace);
            }
            Redraw::Waiting { .. } => {
                self.offscreen.remove(&workspace);
            }
            Redraw::Idle | Redraw::Queued => {}
        }
    }

    /// Forgets where a workspace is in drawing off screen, and hands back its
    /// frame-wait timer, if one is set, for the caller to cancel.
    pub(crate) fn forget_offscreen(&mut self, workspace: u32) -> Option<TimerId> {
        self.offscreen.remove(&workspace).and_then(|entry| entry.timer)
    }

    /// Takes a workspace off the off-screen frame passes queued.
    pub(crate) fn unqueue_offscreen(&mut self, workspace: u32) {
        self.offscreen_due.retain(|&ws| ws != workspace);
    }

    /// Forgets where every workspace is in drawing off screen, and hands back
    /// the frame-wait timers that were set for the caller to cancel.
    pub(crate) fn forget_all_offscreen(&mut self) -> Vec<TimerId> {
        std::mem::take(&mut self.offscreen)
            .into_values()
            .filter_map(|entry| entry.timer)
            .collect()
    }

    /// Empties the off-screen frame passes queued and the windows nudged.
    pub(crate) fn clear_offscreen_due(&mut self) {
        self.offscreen_due.clear();
        self.one_shot.clear();
    }

    /// Nudges a window for one off-screen frame pass.
    pub(crate) fn nudge_once(&mut self, surface: SurfaceId) {
        self.one_shot.insert(surface);
    }

    /// Whether a window is nudged for one off-screen frame pass.
    pub(crate) fn nudged_once(&self, surface: SurfaceId) -> bool {
        self.one_shot.contains(&surface)
    }

    /// Takes back a window's nudge, and says whether it had one.
    pub(crate) fn take_nudge(&mut self, surface: SurfaceId) -> bool {
        self.one_shot.remove(&surface)
    }

    /// Keeps the nudge of each window `keep` says yes to.
    pub(crate) fn retain_nudges(&mut self, mut keep: impl FnMut(SurfaceId) -> bool) {
        self.one_shot.retain(|&surface| keep(surface));
    }
}
