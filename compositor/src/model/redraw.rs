use crate::event_loop::TimerId;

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
pub(crate) struct OffscreenRedraw {
    pub(crate) redraw: Redraw,
    /// Monotonic draw sequence from `State::offscreen_draws` matching the
    /// active `OffscreenFrameWait` timer, if any.
    pub(crate) draw_seq: u64,
    /// Active `OffscreenFrameWait` timer handle, cancelled whenever this
    /// workspace entry is cleared or replaced.
    pub(crate) timer: Option<TimerId>,
}
