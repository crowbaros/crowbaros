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
const ZERO_SEQ_CONFIRM_FLIPS: u32 = 3;
const MIN_PACED_TOLERANCE_NS: u64 = 500_000;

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
pub(crate) struct ScheduledDraw {
    target_blank_ns: u64,
    margin_ns: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FlipPacingOutcome {
    Kept,
    Disarmed(Option<TimerId>),
}

#[derive(Clone, Copy, Debug)]
struct InFlightFlip {
    target_blank_ns: u64,
    margin_ns: u64,
    draw_ns: u64,
    rendered_frame: bool,
}

#[derive(Default)]
struct OutputPacing {
    last_flip_ns: Option<u64>,
    prev_flip_ns: Option<u64>,
    pacing_confirmed: bool,
    zero_seq_paced_flips: u32,
    pending_flip_submitted_ns: Option<u64>,
    draw_samples: VecDeque<u64>,
    margin_floor_ns: u64,
    good_flips: u32,
    immediate_next: bool,
    in_flight: Option<InFlightFlip>,
    ignore_pacing_for_draw: Option<u64>,
    scheduled: Option<ScheduledDraw>,
    queued: Option<ScheduledDraw>,
    deadline_timer: Option<(u64, TimerId)>,
    deadline_generation: u64,
}

impl OutputPacing {
    fn required_margin_ns(&self) -> u64 {
        let base = if self.draw_samples.is_empty() {
            INITIAL_MARGIN_NS
        } else {
            let mut sorted: Vec<u64> = self.draw_samples.iter().copied().collect();
            sorted.sort_unstable();
            let idx = (sorted.len() * 95).div_ceil(100).saturating_sub(1);
            sorted[idx].saturating_add(SAFETY_ALLOWANCE_NS)
        };
        base.max(self.margin_floor_ns).max(MIN_MARGIN_NS)
    }

    fn margin_ns(&self, period_ns: u64) -> Option<u64> {
        let max_margin = period_ns / 2;
        if max_margin < MIN_MARGIN_NS {
            return None;
        }
        let required = self.required_margin_ns();
        (required <= max_margin).then_some(required)
    }

    fn plan_deadline(&mut self, period_ns: u64, now_ns: u64) -> Option<(u64, ScheduledDraw)> {
        if !self.pacing_confirmed {
            return None;
        }
        let last_flip_ns = self.last_flip_ns?;
        if self.immediate_next {
            self.immediate_next = false;
            if now_ns.saturating_sub(last_flip_ns) < period_ns {
                return None;
            }
        }
        if now_ns.saturating_sub(last_flip_ns) > MAX_PHASE_AGE_NS || last_flip_ns > now_ns.saturating_add(period_ns) {
            return None;
        }
        let margin_ns = self.margin_ns(period_ns)?;
        let target_blank_ns = next_blank_ns(last_flip_ns, period_ns, now_ns);
        let deadline = target_blank_ns.saturating_sub(margin_ns);
        (deadline > now_ns && deadline.saturating_sub(now_ns) < period_ns).then_some((
            deadline,
            ScheduledDraw {
                target_blank_ns,
                margin_ns,
            },
        ))
    }

    fn record_flip_submitted(
        &mut self,
        draw_ns: u64,
        submitted_ns: u64,
        deferred: Option<ScheduledDraw>,
        rendered_frame: bool,
    ) {
        if rendered_frame {
            if self.draw_samples.len() >= DRAW_SAMPLE_WINDOW {
                self.draw_samples.pop_front();
            }
            self.draw_samples.push_back(draw_ns);
        }
        self.pending_flip_submitted_ns = Some(submitted_ns);
        self.in_flight = deferred.map(|scheduled| InFlightFlip {
            target_blank_ns: scheduled.target_blank_ns,
            margin_ns: scheduled.margin_ns,
            draw_ns,
            rendered_frame,
        });
    }

    fn update_gpu_draw_duration(&mut self, draw_ns: u64) {
        if let Some(last) = self.draw_samples.back_mut() {
            *last = (*last).max(draw_ns);
        }
        if let Some(in_flight) = &mut self.in_flight
            && in_flight.rendered_frame
        {
            in_flight.draw_ns = in_flight.draw_ns.max(draw_ns);
        }
    }

    fn record_flip_completed(&mut self, flip_ns: u64, period_ns: u64, has_sequence: bool) -> FlipPacingOutcome {
        let submitted_ns = self.pending_flip_submitted_ns.take();
        let prev_flip_ns = self.prev_flip_ns.replace(flip_ns);
        if has_sequence {
            self.pacing_confirmed = true;
            self.zero_seq_paced_flips = 0;
            self.apply_confirmed_flip(flip_ns, period_ns);
            return FlipPacingOutcome::Kept;
        }
        let half_period = period_ns / 2;
        let Some(prev) = prev_flip_ns else {
            if self.pacing_confirmed {
                self.apply_confirmed_flip(flip_ns, period_ns);
            } else {
                self.zero_seq_paced_flips = 0;
            }
            return FlipPacingOutcome::Kept;
        };
        if flip_ns <= prev {
            self.prev_flip_ns = None;
            return self.disarm_pacing();
        }
        let dt = flip_ns - prev;
        if dt < half_period {
            return self.disarm_pacing();
        }
        if self.pacing_confirmed {
            self.apply_confirmed_flip(flip_ns, period_ns);
            return FlipPacingOutcome::Kept;
        }
        let tolerance = (period_ns / 16).max(MIN_PACED_TOLERANCE_NS).min(period_ns / 4);
        let min_paced_dt = period_ns.saturating_sub(tolerance);
        let max_paced_dt = period_ns.saturating_add(tolerance);
        if (min_paced_dt..=max_paced_dt).contains(&dt) {
            let min_wait = period_ns / 4;
            let waited_for_blank =
                submitted_ns.is_some_and(|submitted| flip_ns > submitted && flip_ns - submitted >= min_wait);
            if waited_for_blank {
                self.zero_seq_paced_flips = self.zero_seq_paced_flips.saturating_add(1);
                if self.zero_seq_paced_flips >= ZERO_SEQ_CONFIRM_FLIPS {
                    self.pacing_confirmed = true;
                    self.apply_confirmed_flip(flip_ns, period_ns);
                }
            }
        } else {
            self.zero_seq_paced_flips = 0;
        }
        FlipPacingOutcome::Kept
    }

    fn apply_confirmed_flip(&mut self, flip_ns: u64, period_ns: u64) {
        self.last_flip_ns = Some(flip_ns);
        let Some(in_flight) = self.in_flight.take() else {
            return;
        };
        if flip_ns > in_flight.target_blank_ns.saturating_add(period_ns / 2) {
            let max_margin = (period_ns / 2).max(MIN_MARGIN_NS);
            let needed = if in_flight.rendered_frame {
                in_flight.draw_ns.saturating_add(SAFETY_ALLOWANCE_NS)
            } else {
                0
            };
            let target_floor = in_flight.margin_ns.saturating_add(MISS_STEP_NS).max(needed);
            self.margin_floor_ns = self.margin_floor_ns.max(target_floor).min(max_margin);
            self.good_flips = 0;
            self.immediate_next = true;
        } else if in_flight.rendered_frame {
            self.good_flips = self.good_flips.saturating_add(1);
            if self.good_flips >= DECAY_EVERY_GOOD_FLIPS {
                self.good_flips = 0;
                self.margin_floor_ns = self.margin_floor_ns.saturating_sub(DECAY_STEP_NS);
            }
        }
    }

    fn disarm_pacing(&mut self) -> FlipPacingOutcome {
        self.pacing_confirmed = false;
        self.zero_seq_paced_flips = 0;
        self.last_flip_ns = None;
        self.in_flight = None;
        self.scheduled = None;
        self.queued = None;
        self.immediate_next = false;
        FlipPacingOutcome::Disarmed(self.deadline_timer.take().map(|(_, id)| id))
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

pub(crate) fn output_period_ns(refresh_mhz: i32) -> u64 {
    let mhz = u64::from(refresh_mhz.max(1_000) as u32);
    (1_000_000_000_000u64 / mhz).max(1)
}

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
    icon_serial: u64,
    draw_passes: u64,
    nothing_timers: HashMap<u64, TimerId>,
    nothing_due: HashSet<u64>,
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
    pub(crate) fn next_icon_serial(&mut self) -> u64 {
        self.icon_serial = self.icon_serial.wrapping_add(1);
        self.icon_serial
    }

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

    pub(crate) fn plan_deadline(&mut self, output: u64, period_ns: u64, now_ns: u64) -> Option<(u64, ScheduledDraw)> {
        self.pacing.get_mut(&output)?.plan_deadline(period_ns, now_ns)
    }

    pub(crate) fn next_deadline_generation(&mut self, output: u64) -> u64 {
        let entry = self.pacing.entry(output).or_default();
        entry.deadline_generation = entry.deadline_generation.wrapping_add(1);
        entry.deadline_generation
    }

    pub(crate) fn set_deadline_timer(
        &mut self,
        output: u64,
        generation: u64,
        timer: TimerId,
        scheduled: ScheduledDraw,
    ) -> Option<TimerId> {
        let entry = self.pacing.entry(output).or_default();
        entry.scheduled = Some(scheduled);
        entry.deadline_timer.replace((generation, timer)).map(|(_, old)| old)
    }

    pub(crate) fn deadline_timer(&self, output: u64, generation: u64) -> Option<TimerId> {
        let (active_gen, id) = self.pacing.get(&output)?.deadline_timer?;
        (active_gen == generation).then_some(id)
    }

    pub(crate) fn consume_deadline(&mut self, output: u64) {
        if let Some(entry) = self.pacing.get_mut(&output) {
            entry.deadline_timer = None;
            entry.queued = entry.scheduled.take();
        }
    }

    pub(crate) fn take_queued_target_blank(&mut self, output: u64) -> Option<ScheduledDraw> {
        self.pacing.get_mut(&output).and_then(|entry| entry.queued.take())
    }

    pub(crate) fn record_flip_submitted(
        &mut self,
        output: u64,
        draw_ns: u64,
        submitted_ns: u64,
        deferred: Option<ScheduledDraw>,
        rendered_frame: bool,
    ) {
        self.pacing
            .entry(output)
            .or_default()
            .record_flip_submitted(draw_ns, submitted_ns, deferred, rendered_frame);
    }

    #[cfg(test)]
    pub(crate) fn set_pending_flip_submitted_for_test(&mut self, output: u64, submitted_ns: u64) {
        self.pacing.entry(output).or_default().pending_flip_submitted_ns = Some(submitted_ns);
    }

    pub(crate) fn output_is_paced(&self, output: u64) -> bool {
        self.pacing
            .get(&output)
            .is_some_and(|entry| entry.pacing_confirmed || entry.last_flip_ns.is_some())
    }

    pub(crate) fn update_gpu_draw_duration(&mut self, output: u64, draw_ns: u64) {
        if let Some(entry) = self.pacing.get_mut(&output) {
            entry.update_gpu_draw_duration(draw_ns);
        }
    }

    pub(crate) fn record_flip_completed(
        &mut self,
        output: u64,
        flip_ns: u64,
        period_ns: u64,
        has_sequence: bool,
    ) -> FlipPacingOutcome {
        self.pacing
            .entry(output)
            .or_default()
            .record_flip_completed(flip_ns, period_ns, has_sequence)
    }

    pub(crate) fn clear_pacing(&mut self, output: u64, suppress_in_flight_draw: Option<u64>) -> Option<TimerId> {
        let old_timer = self
            .pacing
            .remove(&output)
            .and_then(|entry| entry.deadline_timer.map(|(_, id)| id));
        if let Some(draw) = suppress_in_flight_draw {
            self.pacing.entry(output).or_default().ignore_pacing_for_draw = Some(draw);
        }
        old_timer
    }

    pub(crate) fn take_suppressed_flip_pacing(&mut self, output: u64, draw: Option<u64>) -> bool {
        let Some(entry) = self.pacing.get_mut(&output) else {
            return false;
        };
        let Some(suppressed) = entry.ignore_pacing_for_draw else {
            return false;
        };
        if draw == Some(suppressed) {
            entry.ignore_pacing_for_draw = None;
            true
        } else {
            false
        }
    }

    pub(crate) fn clear_pacing_phase(&mut self, output: u64) -> Option<TimerId> {
        let entry = self.pacing.get_mut(&output)?;
        entry.last_flip_ns = None;
        entry.prev_flip_ns = None;
        entry.zero_seq_paced_flips = 0;
        entry.pending_flip_submitted_ns = None;
        entry.in_flight = None;
        entry.scheduled = None;
        entry.queued = None;
        entry.immediate_next = false;
        entry.deadline_timer.take().map(|(_, id)| id)
    }

    pub(crate) fn forget_output(&mut self, output: u64) -> Vec<TimerId> {
        let mut timers = Vec::new();
        if let Some(timer) = self.forget_nothing(output) {
            timers.push(timer);
        }
        if let Some(timer) = self.clear_pacing(output, None) {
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
    const PERIOD_120HZ_NS: u64 = 8_333_333;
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
    fn a_paced_draw_is_due_one_margin_before_the_next_blank_at_every_moment_of_a_refresh() {
        let flip = 10_000_000_000u64;
        for period in [PERIOD_60HZ_NS, PERIOD_120HZ_NS, PERIOD_240HZ_NS] {
            let mut pacing = OutputPacing::default();
            pacing.record_flip_completed(flip, period, true);
            let latest = period - INITIAL_MARGIN_NS;
            for refresh in 0..4u64 {
                let start = flip + refresh * period;
                let blank = start + period;
                for into in (0..latest).step_by(9_973).chain([latest - 1]) {
                    let (deadline, scheduled) = pacing.plan_deadline(period, start + into).unwrap();
                    assert_eq!(
                        deadline,
                        blank - INITIAL_MARGIN_NS,
                        "{into} ns into a refresh of {period} ns"
                    );
                    assert_eq!(scheduled.target_blank_ns, blank);
                    assert_eq!(scheduled.margin_ns, INITIAL_MARGIN_NS);
                }
                for into in (latest..period).step_by(9_973).chain([period - 1]) {
                    assert!(
                        pacing.plan_deadline(period, start + into).is_none(),
                        "{into} ns into a refresh of {period} ns is too late to wait"
                    );
                }
            }
        }
    }

    #[test]
    fn adaptive_margin_uses_p95_plus_safety_and_clamps_to_bounds() {
        let mut pacing = OutputPacing::default();
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(INITIAL_MARGIN_NS));

        for _ in 0..19 {
            pacing.record_flip_submitted(1_200_000, 0, None, true);
        }
        pacing.record_flip_submitted(4_000_000, 0, None, true);
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(1_200_000 + SAFETY_ALLOWANCE_NS));

        let mut mixed = OutputPacing::default();
        for _ in 0..18 {
            mixed.record_flip_submitted(1_200_000, 0, None, true);
        }
        mixed.record_flip_submitted(4_000_000, 0, None, true);
        mixed.record_flip_submitted(4_000_000, 0, None, true);
        assert_eq!(mixed.margin_ns(PERIOD_60HZ_NS), Some(4_000_000 + SAFETY_ALLOWANCE_NS));

        let mut fast = OutputPacing::default();
        fast.record_flip_submitted(50_000, 0, None, true);
        assert_eq!(fast.margin_ns(PERIOD_60HZ_NS), Some(50_000 + SAFETY_ALLOWANCE_NS));
    }

    #[test]
    fn sustained_draw_cost_above_half_period_draws_immediately() {
        let mut pacing = OutputPacing::default();
        let t0 = 1_000_000_000u64;
        pacing.record_flip_completed(t0, PERIOD_240HZ_NS, true);
        for _ in 0..10 {
            pacing.record_flip_submitted(2_500_000, t0, None, true);
        }
        assert_eq!(pacing.margin_ns(PERIOD_240HZ_NS), None);
        assert!(pacing.plan_deadline(PERIOD_240HZ_NS, t0 + 100_000).is_none());

        for _ in 0..DRAW_SAMPLE_WINDOW {
            pacing.record_flip_submitted(500_000, t0, None, true);
        }
        assert_eq!(pacing.margin_ns(PERIOD_240HZ_NS), Some(1_500_000));
        assert!(pacing.plan_deadline(PERIOD_240HZ_NS, t0 + 100_000).is_some());
    }

    #[test]
    fn cursor_only_flips_do_not_shrink_margin_or_decay_floor() {
        let mut pacing = OutputPacing::default();
        let mut t = 1_000_000_000u64;
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, true);
        for _ in 0..10 {
            let margin_ns = pacing.margin_ns(PERIOD_60HZ_NS).unwrap();
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(
                3_000_000,
                t - margin_ns,
                Some(ScheduledDraw {
                    target_blank_ns: t,
                    margin_ns,
                }),
                true,
            );
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, true);
        }
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(4_000_000));

        let margin_ns = pacing.margin_ns(PERIOD_60HZ_NS).unwrap();
        t += PERIOD_60HZ_NS;
        pacing.record_flip_submitted(
            5_000_000,
            t - margin_ns,
            Some(ScheduledDraw {
                target_blank_ns: t,
                margin_ns,
            }),
            true,
        );
        t += PERIOD_60HZ_NS;
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, true);
        let floor_after_miss = pacing.margin_floor_ns;
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(6_000_000));

        for _ in 0..(DRAW_SAMPLE_WINDOW * 2 + DECAY_EVERY_GOOD_FLIPS as usize * 2) {
            let margin_ns = pacing.margin_ns(PERIOD_60HZ_NS).unwrap();
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(
                50_000,
                t - margin_ns,
                Some(ScheduledDraw {
                    target_blank_ns: t,
                    margin_ns,
                }),
                false,
            );
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, true);
        }
        assert_eq!(pacing.margin_floor_ns, floor_after_miss);
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(6_000_000));
        assert_eq!(pacing.last_flip_ns, Some(t));
    }

    #[test]
    fn missed_deferred_blank_widens_margin_sets_immediate_next_and_decays_slowly() {
        let mut pacing = OutputPacing::default();
        let t0 = 1_000_000_000u64;
        pacing.record_flip_completed(t0, PERIOD_60HZ_NS, true);
        for _ in 0..10 {
            let margin_ns = pacing.margin_ns(PERIOD_60HZ_NS).unwrap();
            pacing.record_flip_submitted(
                1_000_000,
                t0 + PERIOD_60HZ_NS - margin_ns,
                Some(ScheduledDraw {
                    target_blank_ns: t0 + PERIOD_60HZ_NS,
                    margin_ns,
                }),
                true,
            );
            pacing.record_flip_completed(t0 + PERIOD_60HZ_NS, PERIOD_60HZ_NS, true);
        }
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(2_000_000));

        let t1 = t0 + 10 * PERIOD_60HZ_NS;
        let margin_ns = pacing.margin_ns(PERIOD_60HZ_NS).unwrap();
        pacing.record_flip_submitted(
            5_000_000,
            t1 + PERIOD_60HZ_NS - margin_ns,
            Some(ScheduledDraw {
                target_blank_ns: t1 + PERIOD_60HZ_NS,
                margin_ns,
            }),
            true,
        );
        pacing.record_flip_completed(t1 + 2 * PERIOD_60HZ_NS, PERIOD_60HZ_NS, true);
        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(6_000_000));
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
        pacing.record_flip_submitted(1_000_000, t1 + 3 * PERIOD_60HZ_NS, None, true);
        pacing.record_flip_completed(t1 + 4 * PERIOD_60HZ_NS, PERIOD_60HZ_NS, true);
        assert_eq!(pacing.margin_floor_ns, floor_after_miss);

        let mut t = t1 + 4 * PERIOD_60HZ_NS;
        for _ in 0..DECAY_EVERY_GOOD_FLIPS {
            let margin_ns = pacing.margin_ns(PERIOD_60HZ_NS).unwrap();
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(
                1_000_000,
                t - margin_ns,
                Some(ScheduledDraw {
                    target_blank_ns: t,
                    margin_ns,
                }),
                true,
            );
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, true);
        }
        assert_eq!(pacing.margin_floor_ns, floor_after_miss - DECAY_STEP_NS);
    }

    #[test]
    fn stale_or_future_phase_draws_immediately_instead_of_deferring() {
        let mut pacing = OutputPacing::default();
        let t0 = 10_000_000_000u64;
        pacing.record_flip_completed(t0, PERIOD_60HZ_NS, true);

        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t0 + 1_000_000).is_some());
        assert!(
            pacing
                .plan_deadline(PERIOD_60HZ_NS, t0 + MAX_PHASE_AGE_NS + 1)
                .is_none()
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t0 - 2 * PERIOD_60HZ_NS).is_none());
    }

    #[test]
    fn zero_sequence_confirms_pacing_after_consecutive_vblank_intervals() {
        let mut pacing = OutputPacing::default();
        let mut t = 1_000_000_000u64;

        pacing.record_flip_submitted(1_000_000, t - 15_000_000, None, true);
        assert_eq!(
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Kept
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());

        for step in 1..ZERO_SEQ_CONFIRM_FLIPS {
            let prev = t;
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(1_000_000, prev + 1_000_000, None, true);
            assert_eq!(
                pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
                FlipPacingOutcome::Kept
            );
            assert!(
                pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none(),
                "must not confirm on interval {step}"
            );
        }

        let prev = t;
        t += PERIOD_60HZ_NS;
        pacing.record_flip_submitted(1_000_000, prev + 1_000_000, None, true);
        assert_eq!(
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Kept
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_some());

        let scheduled = pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).unwrap().1;
        t += PERIOD_60HZ_NS;
        pacing.record_flip_submitted(1_000_000, t - scheduled.margin_ns, Some(scheduled), true);
        assert_eq!(
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Kept
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_some());

        t += 500_000_000;
        pacing.record_flip_submitted(1_000_000, t - 3_000_000, None, true);
        assert_eq!(
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Kept
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_some());
    }

    #[test]
    fn zero_sequence_unpaced_flips_and_idle_gaps_never_confirm_pacing() {
        let mut pacing = OutputPacing::default();
        let mut t = 1_000_000_000u64;

        pacing.record_flip_submitted(500_000, t - 2_400_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);

        for _ in 0..10 {
            let prev = t;
            t += 2_400_000;
            pacing.record_flip_submitted(500_000, prev + 200_000, None, true);
            assert_eq!(
                pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
                FlipPacingOutcome::Disarmed(None)
            );
            assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());
        }

        for _ in 0..5 {
            t += 500_000_000;
            pacing.record_flip_submitted(500_000, t - 2_400_000, None, true);
            assert_eq!(
                pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
                FlipPacingOutcome::Kept
            );
            assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());
        }

        for _ in 0..5 {
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(500_000, t - 2_400_000, None, true);
            assert_eq!(
                pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
                FlipPacingOutcome::Kept
            );
            assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());
        }

        for _ in 0..(ZERO_SEQ_CONFIRM_FLIPS - 1) {
            let prev = t;
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(1_000_000, prev + 1_000_000, None, true);
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        }
        t += 500_000_000;
        pacing.record_flip_submitted(1_000_000, t - 15_000_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        for _ in 0..(ZERO_SEQ_CONFIRM_FLIPS - 1) {
            let prev = t;
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(1_000_000, prev + 1_000_000, None, true);
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        }
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());
    }

    #[test]
    fn zero_sequence_fast_or_non_monotonic_flip_disarms_confirmed_pacing() {
        let mut pacing = OutputPacing::default();
        let mut t = 1_000_000_000u64;

        pacing.record_flip_submitted(1_000_000, t - 15_000_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        for _ in 0..ZERO_SEQ_CONFIRM_FLIPS {
            let prev = t;
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(1_000_000, prev + 1_000_000, None, true);
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        }
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_some());

        let prev = t;
        t += 2_400_000;
        pacing.record_flip_submitted(500_000, prev + 100_000, None, true);
        assert_eq!(
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Disarmed(None)
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());

        for _ in 0..ZERO_SEQ_CONFIRM_FLIPS {
            let prev = t;
            t += PERIOD_60HZ_NS;
            pacing.record_flip_submitted(1_000_000, prev + 1_000_000, None, true);
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        }
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_some());

        pacing.record_flip_submitted(500_000, t - 1_000_000, None, true);
        assert_eq!(
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Disarmed(None)
        );
        assert!(pacing.prev_flip_ns.is_none());
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());

        t += 1_000_000;
        pacing.record_flip_submitted(1_000_000, t - 15_000_000, None, true);
        assert_eq!(
            pacing.record_flip_completed(t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Kept
        );
        assert_eq!(pacing.prev_flip_ns, Some(t));
    }

    #[test]
    fn zero_sequence_confirms_realistic_submissions_and_rejects_jittery_unpaced_flips() {
        let mut pacing = OutputPacing::default();
        let mut t = 1_000_000_000u64;

        pacing.record_flip_submitted(1_000_000, t - 14_000_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);

        let prev = t;
        t += PERIOD_60HZ_NS;
        pacing.record_flip_submitted(1_000_000, prev + 2_500_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());

        t += PERIOD_60HZ_NS;
        pacing.record_flip_submitted(1_000_000, t - 5_500_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());

        t += PERIOD_60HZ_NS;
        pacing.record_flip_submitted(1_000_000, t - 2_000_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_none());

        t += PERIOD_60HZ_NS;
        pacing.record_flip_submitted(1_000_000, t - 5_000_000, None, true);
        pacing.record_flip_completed(t, PERIOD_60HZ_NS, false);
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t + 500_000).is_some());

        let mut pacing_120hz = OutputPacing::default();
        let mut t120 = 2_000_000_000u64;
        pacing_120hz.record_flip_submitted(500_000, t120 - 5_000_000, None, true);
        pacing_120hz.record_flip_completed(t120, PERIOD_120HZ_NS, false);
        for _ in 0..ZERO_SEQ_CONFIRM_FLIPS {
            let prev = t120;
            t120 += PERIOD_120HZ_NS;
            pacing_120hz.record_flip_submitted(500_000, prev + 2_500_000, None, true);
            pacing_120hz.record_flip_completed(t120, PERIOD_120HZ_NS, false);
        }
        assert!(pacing_120hz.plan_deadline(PERIOD_120HZ_NS, t120 + 200_000).is_some());

        let mut jittery = OutputPacing::default();
        let mut tj = 3_000_000_000u64;
        jittery.record_flip_submitted(1_000_000, tj - 12_000_000, None, true);
        jittery.record_flip_completed(tj, PERIOD_60HZ_NS, false);
        for interval in [13_000_000u64, 19_000_000, 14_000_000, 13_500_000, 18_500_000] {
            let prev = tj;
            tj += interval;
            jittery.record_flip_submitted(1_000_000, prev + 1_000_000, None, true);
            assert_eq!(
                jittery.record_flip_completed(tj, PERIOD_60HZ_NS, false),
                FlipPacingOutcome::Kept
            );
            assert!(jittery.plan_deadline(PERIOD_60HZ_NS, tj + 500_000).is_none());
        }
    }

    #[test]
    fn clear_pacing_phase_resets_unconfirmed_streak_and_relocks_confirmed_output() {
        let mut redraws = Redraws::default();
        let output = 1u64;
        let mut t = 1_000_000_000u64;

        redraws.record_flip_submitted(output, 1_000_000, t - 15_000_000, None, true);
        redraws.record_flip_completed(output, t, PERIOD_60HZ_NS, false);
        for _ in 0..(ZERO_SEQ_CONFIRM_FLIPS - 1) {
            let prev = t;
            t += PERIOD_60HZ_NS;
            redraws.record_flip_submitted(output, 1_000_000, prev + 1_000_000, None, true);
            redraws.record_flip_completed(output, t, PERIOD_60HZ_NS, false);
        }
        redraws.clear_pacing_phase(output);
        let prev = t;
        t += PERIOD_60HZ_NS;
        redraws.record_flip_submitted(output, 1_000_000, prev + 1_000_000, None, true);
        redraws.record_flip_completed(output, t, PERIOD_60HZ_NS, false);
        assert!(redraws.plan_deadline(output, PERIOD_60HZ_NS, t + 500_000).is_none());

        for _ in 0..ZERO_SEQ_CONFIRM_FLIPS {
            let prev = t;
            t += PERIOD_60HZ_NS;
            redraws.record_flip_submitted(output, 1_000_000, prev + 1_000_000, None, true);
            redraws.record_flip_completed(output, t, PERIOD_60HZ_NS, false);
        }
        assert!(redraws.plan_deadline(output, PERIOD_60HZ_NS, t + 500_000).is_some());

        redraws.clear_pacing_phase(output);
        assert!(redraws.plan_deadline(output, PERIOD_60HZ_NS, t + 500_000).is_none());
        t += 1_000_000;
        redraws.record_flip_submitted(output, 1_000_000, t - 500_000, None, true);
        assert_eq!(
            redraws.record_flip_completed(output, t, PERIOD_60HZ_NS, false),
            FlipPacingOutcome::Kept
        );
        assert!(redraws.plan_deadline(output, PERIOD_60HZ_NS, t + 500_000).is_some());
    }

    #[test]
    fn nonzero_sequence_paces_on_first_flip() {
        let mut pacing = OutputPacing::default();
        let t0 = 1_000_000_000u64;
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t0).is_none());
        assert_eq!(
            pacing.record_flip_completed(t0, PERIOD_60HZ_NS, true),
            FlipPacingOutcome::Kept
        );
        assert!(pacing.plan_deadline(PERIOD_60HZ_NS, t0 + 500_000).is_some());
    }

    #[test]
    fn gpu_completion_duration_updates_adaptive_margin_beyond_cpu_submit_time() {
        let mut pacing = OutputPacing::default();
        let t0 = 10_000_000_000u64;
        pacing.record_flip_completed(t0, PERIOD_60HZ_NS, true);

        for i in 1..=10u64 {
            let target = t0 + i * PERIOD_60HZ_NS;
            let margin_ns = pacing.margin_ns(PERIOD_60HZ_NS).unwrap();
            pacing.record_flip_submitted(
                200_000,
                target - margin_ns,
                Some(ScheduledDraw {
                    target_blank_ns: target,
                    margin_ns,
                }),
                true,
            );
            pacing.update_gpu_draw_duration(4_000_000);
            pacing.record_flip_completed(target, PERIOD_60HZ_NS, true);
        }

        assert_eq!(pacing.margin_ns(PERIOD_60HZ_NS), Some(4_000_000 + SAFETY_ALLOWANCE_NS));
    }
}
