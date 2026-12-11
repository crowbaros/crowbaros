use std::collections::{HashMap, HashSet, VecDeque};

use crate::{event_loop::TimerId, model::ids::SurfaceId};

const DRAW_SAMPLE_WINDOW: usize = 32;
const MIN_MARGIN_NS: u64 = 1_000_000;
const INITIAL_MARGIN_NS: u64 = 2_000_000;
const SAFETY_ALLOWANCE_NS: u64 = 1_000_000;
const MISS_STEP_NS: u64 = 1_000_000;
const DECAY_STEP_NS: u64 = 250_000;
const DECAY_EVERY_GOOD_FLIPS: u32 = 30;
const MAX_PHASE_AGE_NS: u64 = 2_000_000_000;

/// Where an output is in drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Redraw {
    /// Nothing changed since the last frame. Nothing is scheduled.
    #[default]
    Idle,
    /// Something changed, and a draw waits for the render-late deadline before
    /// the next vertical blank.
    Scheduled,
    /// Something changed, and a draw runs at the end of this turn of the
    /// loop.
    Queued,
    /// A draw ran less than one frame time ago. `again` says something has
    /// changed since.
    Waiting { again: bool },
}

#[derive(Clone, Copy, Debug)]
struct InFlightFlip {
    target_blank_ns: u64,
    draw_ns: u64,
}

#[derive(Default)]
struct OutputPacing {
    last_flip_ns: Option<u64>,
    draw_samples: VecDeque<u64>,
    margin_floor_ns: u64,
    good_flips: u32,
    immediate_next: bool,
    in_flight: Option<InFlightFlip>,
    scheduled_target_blank_ns: Option<u64>,
    queued_target_blank_ns: Option<u64>,
    deadline_timer: Option<(u64, TimerId)>,
    deadline_generation: u64,
}

impl OutputPacing {
    fn margin_ns(&self, period_ns: u64) -> u64 {
        let max_margin = (period_ns / 2).max(MIN_MARGIN_NS);
        let base = if self.draw_samples.is_empty() {
            INITIAL_MARGIN_NS
        } else {
            let mut sorted: Vec<u64> = self.draw_samples.iter().copied().collect();
            sorted.sort_unstable();
            let idx = (sorted.len() - 1) * 95 / 100;
            sorted[idx].saturating_add(SAFETY_ALLOWANCE_NS)
        };
        base.max(self.margin_floor_ns).clamp(MIN_MARGIN_NS, max_margin)
    }

    fn plan_deadline(&mut self, period_ns: u64, now_ns: u64) -> Option<(u64, u64)> {
        let last_flip_ns = self.last_flip_ns?;
        if self.immediate_next {
            self.immediate_next = false;
            return None;
        }
        if now_ns.saturating_sub(last_flip_ns) > MAX_PHASE_AGE_NS || last_flip_ns > now_ns.saturating_add(period_ns) {
            return None;
        }
        let target_blank = next_blank_ns(last_flip_ns, period_ns, now_ns);
        let deadline = target_blank.saturating_sub(self.margin_ns(period_ns));
        (deadline > now_ns && deadline.saturating_sub(now_ns) < period_ns).then_some((deadline, target_blank))
    }

    fn record_flip_submitted(&mut self, draw_ns: u64, deferred_target_blank_ns: Option<u64>) {
        if self.draw_samples.len() >= DRAW_SAMPLE_WINDOW {
            self.draw_samples.pop_front();
        }
        self.draw_samples.push_back(draw_ns);
        self.in_flight = deferred_target_blank_ns.map(|target_blank_ns| InFlightFlip {
            target_blank_ns,
            draw_ns,
        });
    }

    fn record_flip_completed(&mut self, flip_ns: u64, period_ns: u64) {
        self.last_flip_ns = Some(flip_ns);
        let Some(in_flight) = self.in_flight.take() else {
            return;
        };
        if flip_ns > in_flight.target_blank_ns.saturating_add(period_ns / 2) {
            let max_margin = (period_ns / 2).max(MIN_MARGIN_NS);
            let current = self.margin_ns(period_ns);
            let needed = in_flight.draw_ns.saturating_add(SAFETY_ALLOWANCE_NS);
            self.margin_floor_ns = current.saturating_add(MISS_STEP_NS).max(needed).min(max_margin);
            self.good_flips = 0;
            self.immediate_next = true;
        } else {
            self.good_flips = self.good_flips.saturating_add(1);
            if self.good_flips >= DECAY_EVERY_GOOD_FLIPS {
                self.good_flips = 0;
                self.margin_floor_ns = self.margin_floor_ns.saturating_sub(DECAY_STEP_NS);
            }
        }
    }
}

fn next_blank_ns(last_flip_ns: u64, period_ns: u64, now_ns: u64) -> u64 {
    let period_ns = period_ns.max(1);
    if now_ns < last_flip_ns {
        return last_flip_ns.saturating_add(period_ns);
    }
    let elapsed = now_ns - last_flip_ns;
    let periods = elapsed / period_ns + 1;
    last_flip_ns.saturating_add(periods.saturating_mul(period_ns))
}

/// Duration of one refresh period in nanoseconds from millihertz.
pub(crate) fn output_period_ns(refresh_mhz: i32) -> u64 {
    let mhz = u64::from(refresh_mhz.max(1_000) as u32);
    (1_000_000_000_000u64 / mhz).max(1)
}

/// Current `CLOCK_MONOTONIC` timestamp in nanoseconds.
pub(crate) fn monotonic_ns() -> u64 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
    let nsec = u64::try_from(ts.tv_nsec).unwrap_or(0);
    secs.saturating_mul(1_000_000_000).saturating_add(nsec)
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
    /// another draw was already queued or scheduled.
    nothing_due: HashSet<u64>,
    /// Per-output render-late vertical-blank pacing state.
    pacing: HashMap<u64, OutputPacing>,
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
    pub(crate) fn forget_nothing(&mut self, output: u64) -> Option<TimerId> {
        self.nothing_due.remove(&output);
        self.nothing_timers.remove(&output)
    }

    /// Computes the render-late draw deadline `(deadline_ns, target_blank_ns)`
    /// for `output`, or `None` when `output` should draw immediately.
    pub(crate) fn plan_deadline(&mut self, output: u64, period_ns: u64, now_ns: u64) -> Option<(u64, u64)> {
        self.pacing.get_mut(&output)?.plan_deadline(period_ns, now_ns)
    }

    /// Allocates the next deadline-timer generation for `output`.
    pub(crate) fn next_deadline_generation(&mut self, output: u64) -> u64 {
        let entry = self.pacing.entry(output).or_default();
        entry.deadline_generation = entry.deadline_generation.wrapping_add(1);
        entry.deadline_generation
    }

    /// Records the active render-late deadline timer for `output`, returning
    /// any replaced timer handle for the caller to cancel.
    pub(crate) fn set_deadline_timer(
        &mut self,
        output: u64,
        generation: u64,
        timer: TimerId,
        target_blank_ns: u64,
    ) -> Option<TimerId> {
        let entry = self.pacing.entry(output).or_default();
        entry.scheduled_target_blank_ns = Some(target_blank_ns);
        entry.deadline_timer.replace((generation, timer)).map(|(_, old)| old)
    }

    /// Returns the active render-late deadline timer for `output` if its
    /// generation matches `generation`.
    pub(crate) fn deadline_timer(&self, output: u64, generation: u64) -> Option<TimerId> {
        let (active_gen, id) = self.pacing.get(&output)?.deadline_timer?;
        (active_gen == generation).then_some(id)
    }

    /// Consumes the active render-late deadline timer for `output`, moving its
    /// target blank to the queued draw.
    pub(crate) fn consume_deadline(&mut self, output: u64) {
        if let Some(entry) = self.pacing.get_mut(&output) {
            entry.deadline_timer = None;
            entry.queued_target_blank_ns = entry.scheduled_target_blank_ns.take();
        }
    }

    /// Takes the target blank timestamp if the currently running draw was
    /// deferred to a render-late deadline.
    pub(crate) fn take_queued_target_blank(&mut self, output: u64) -> Option<u64> {
        self.pacing
            .get_mut(&output)
            .and_then(|entry| entry.queued_target_blank_ns.take())
    }

    /// Records the draw duration and deferred target blank of a submitted page
    /// flip on `output`.
    pub(crate) fn record_flip_submitted(&mut self, output: u64, draw_ns: u64, deferred_target_blank_ns: Option<u64>) {
        self.pacing
            .entry(output)
            .or_default()
            .record_flip_submitted(draw_ns, deferred_target_blank_ns);
    }

    /// Records a paced page-flip completion on `output` and adapts its draw
    /// margin.
    pub(crate) fn record_flip_completed(&mut self, output: u64, flip_ns: u64, period_ns: u64) {
        self.pacing
            .entry(output)
            .or_default()
            .record_flip_completed(flip_ns, period_ns);
    }

    /// Clears render-late pacing state for `output`, returning any pending
    /// deadline timer handle for the caller to cancel.
    pub(crate) fn clear_pacing(&mut self, output: u64) -> Option<TimerId> {
        self.pacing
            .remove(&output)
            .and_then(|entry| entry.deadline_timer.map(|(_, id)| id))
    }

    /// Clears only the blank phase and pending deadline for `output` (for
    /// example after a cancelled flip), preserving measured draw samples.
    pub(crate) fn clear_pacing_phase(&mut self, output: u64) -> Option<TimerId> {
        let entry = self.pacing.get_mut(&output)?;
        entry.last_flip_ns = None;
        entry.in_flight = None;
        entry.scheduled_target_blank_ns = None;
        entry.queued_target_blank_ns = None;
        entry.immediate_next = false;
        entry.deadline_timer.take().map(|(_, id)| id)
    }

    /// Drops all `Drawn::Nothing` and render-late pacing state for `output`,
    /// returning any timer handles for the caller to cancel.
    pub(crate) fn forget_output(&mut self, output: u64) -> Vec<TimerId> {
        let mut timers = Vec::new();
        if let Some(timer) = self.forget_nothing(output) {
            timers.push(timer);
        }
        if let Some(timer) = self.clear_pacing(output) {
            timers.push(timer);
        }
        timers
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
            Redraw::Scheduled | Redraw::Queued => {}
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
            Redraw::Idle | Redraw::Scheduled | Redraw::Queued => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD_60HZ_NS: u64 = 16_666_666;
    const PERIOD_240HZ_NS: u64 = 4_166_666;

    #[test]
    fn next_blank_advances_past_now_across_single_and_multi_period_gaps() {
        let flip = 100_000_000u64;
        assert_eq!(
            next_blank_ns(flip, PERIOD_60HZ_NS, flip + 500_000),
            flip + PERIOD_60HZ_NS
        );
        assert_eq!(
            next_blank_ns(flip, PERIOD_60HZ_NS, flip - 10_000),
            flip + PERIOD_60HZ_NS
        );
        assert_eq!(
            next_blank_ns(flip, PERIOD_60HZ_NS, flip + PERIOD_60HZ_NS),
            flip + 2 * PERIOD_60HZ_NS
        );
        assert_eq!(
            next_blank_ns(flip, PERIOD_60HZ_NS, flip + 5 * PERIOD_60HZ_NS + 1_000_000),
            flip + 6 * PERIOD_60HZ_NS
        );
    }

    #[test]
    fn adaptive_margin_uses_p95_plus_safety_and_clamps_to_bounds() {
        let mut pacing = OutputPacing::default();
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), INITIAL_MARGIN_NS);

        for _ in 0..20 {
            pacing.record_flip_submitted(1_200_000, None);
        }
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), 1_200_000 + SAFETY_ALLOWANCE_NS);

        let mut fast = OutputPacing::default();
        fast.record_flip_submitted(50_000, None);
        assert_eq!(fast.margin_ns(PERIOD_60HZ_NS), 50_000 + SAFETY_ALLOWANCE_NS);

        let mut slow = OutputPacing::default();
        for _ in 0..10 {
            slow.record_flip_submitted(12_000_000, None);
        }
        assert_eq!(slow.margin_ns(PERIOD_60HZ_NS), PERIOD_60HZ_NS / 2);
        assert_eq!(slow.margin_ns(PERIOD_240HZ_NS), PERIOD_240HZ_NS / 2);
    }

    #[test]
    fn missed_deferred_blank_widens_margin_sets_immediate_next_and_decays_slowly() {
        let mut pacing = OutputPacing::default();
        let t0 = 1_000_000_000u64;
        pacing.record_flip_completed(t0, PERIOD_60HZ_NS);
        for _ in 0..10 {
            pacing.record_flip_submitted(1_000_000, Some(t0 + PERIOD_60HZ_NS));
            pacing.record_flip_completed(t0 + PERIOD_60HZ_NS, PERIOD_60HZ_NS);
        }
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), 2_000_000);

        let t1 = t0 + 10 * PERIOD_60HZ_NS;
        pacing.record_flip_submitted(5_000_000, Some(t1 + PERIOD_60HZ_NS));
        pacing.record_flip_completed(t1 + 2 * PERIOD_60HZ_NS, PERIOD_60HZ_NS);
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), 6_000_000);
        assert!(
            pacing
                .plan_deadline(PERIOD_60HZ_NS, t1 + 2 * PERIOD_60HZ_NS + 100_000)
                .is_none()
        );
        assert!(
            pacing
                .plan_deadline(PERIOD_60HZ_NS, t1 + 2 * PERIOD_60HZ_NS + 100_000)
                .is_some()
        );

        let floor_after_miss = pacing.margin_floor_ns;
        pacing.record_flip_submitted(1_000_000, None);
        pacing.record_flip_completed(t1 + 4 * PERIOD_60HZ_NS, PERIOD_60HZ_NS);
        assert_eq!(pacing.margin_floor_ns, floor_after_miss);

        let mut t = t1 + 4 * PERIOD_60HZ_NS;
        for _ in 0..DECAY_EVERY_GOOD_FLIPS {
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(1_000_000, Some(t));
            pacing.record_flip_completed(t, PERIOD_60HZ_NS);
        }
        assert_eq!(pacing.margin_floor_ns, floor_after_miss - DECAY_STEP_NS);
    }

    #[test]
    fn stale_or_future_phase_draws_immediately_instead_of_deferring() {
        let mut pacing = OutputPacing::default();
        let t0 = 10_000_000_000u64;
        pacing.record_flip_completed(t0, PERIOD_60HZ_NS);

        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t0 + 1_000_000).is_some());
        assert!(
            pacing
                .plan_deadline(PERIOD_60HZ_NS, t0 + MAX_PHASE_AGE_NS + 1)
                .is_none()
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t0 - 2 * PERIOD_60HZ_NS).is_none());
    }
}
