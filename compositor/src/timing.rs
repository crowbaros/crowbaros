//! Periodic debug-level timing summary for Fulcrum's event loop, draws,
//! commits, flips, shared-memory copies, and input-to-flush latency.

use std::{
    cell::RefCell,
    collections::HashMap,
    time::{Duration, Instant},
};

use crate::log;

const SUMMARY_INTERVAL: Duration = Duration::from_secs(5);
const MAX_SAMPLES: usize = 8192;
const MAX_FLIP_INTERVAL_US: u64 = 250_000;

#[derive(Clone, Copy)]
enum MetricKind {
    TurnBusy = 0,
    Draw = 1,
    GpuDrawInclFinish = 2,
    GlFinish = 3,
    KmsCommitFrame = 4,
    KmsCommitCursor = 5,
    FlipLate = 6,
    FlipInterval = 7,
    ShmCommitCopy = 8,
    InputToFlush = 9,
    GpuFenceWait = 10,
}

impl MetricKind {
    const COUNT: usize = 11;

    const ALL: [MetricKind; Self::COUNT] = [
        Self::TurnBusy,
        Self::Draw,
        Self::GpuDrawInclFinish,
        Self::GlFinish,
        Self::KmsCommitFrame,
        Self::KmsCommitCursor,
        Self::FlipLate,
        Self::FlipInterval,
        Self::ShmCommitCopy,
        Self::InputToFlush,
        Self::GpuFenceWait,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::TurnBusy => "turn_busy",
            Self::Draw => "draw",
            Self::GpuDrawInclFinish => "gpu_draw_incl_finish",
            Self::GlFinish => "gl_finish",
            Self::KmsCommitFrame => "kms_commit_frame",
            Self::KmsCommitCursor => "kms_commit_cursor",
            Self::FlipLate => "flip_late",
            Self::FlipInterval => "flip_interval",
            Self::ShmCommitCopy => "shm_commit_copy",
            Self::InputToFlush => "input_to_flush",
            Self::GpuFenceWait => "gpu_fence_wait",
        }
    }
}

#[derive(Default)]
struct Metric {
    samples: Vec<u64>,
    count: u64,
    max: u64,
}

impl Metric {
    fn record(&mut self, us: u64) {
        self.count = self.count.saturating_add(1);
        if us > self.max {
            self.max = us;
        }
        if self.samples.len() < MAX_SAMPLES {
            self.samples.push(us);
        }
    }

    fn take_summary(&mut self) -> Option<(u64, u64, u64, u64)> {
        if self.count == 0 || self.samples.is_empty() {
            self.count = 0;
            self.max = 0;
            self.samples.clear();
            return None;
        }
        self.samples.sort_unstable();
        let len = self.samples.len();
        let p50 = self.samples[(len - 1) * 50 / 100];
        let p95 = self.samples[(len - 1) * 95 / 100];
        let count = self.count;
        let max = self.max;
        self.count = 0;
        self.max = 0;
        self.samples.clear();
        Some((count, p50, p95, max))
    }
}

struct Timing {
    metrics: [Metric; MetricKind::COUNT],
    window_start: Option<Instant>,
    interval: Duration,
    last_flip_us: HashMap<u64, u64>,
    saw_input: bool,
    #[cfg(any(test, feature = "test-support"))]
    capture_for_tests: bool,
    #[cfg(any(test, feature = "test-support"))]
    captured_lines: Vec<String>,
}

impl Timing {
    fn new(interval: Duration) -> Self {
        Self {
            metrics: std::array::from_fn(|_| Metric::default()),
            window_start: None,
            interval,
            last_flip_us: HashMap::new(),
            saw_input: false,
            #[cfg(any(test, feature = "test-support"))]
            capture_for_tests: false,
            #[cfg(any(test, feature = "test-support"))]
            captured_lines: Vec::new(),
        }
    }

    fn record(&mut self, kind: MetricKind, us: u64, now: Instant) {
        if self.window_start.is_none() {
            self.window_start = Some(now);
        }
        self.metrics[kind as usize].record(us);
    }

    fn flush_if_due(&mut self, now: Instant) -> Vec<String> {
        let Some(start) = self.window_start else {
            return Vec::new();
        };
        if now.saturating_duration_since(start) < self.interval {
            return Vec::new();
        }
        self.window_start = None;
        self.last_flip_us.clear();
        self.drain_lines()
    }

    fn record_flip_at(&mut self, output: u64, flip_us: u64, now_us: u64, now: Instant) {
        self.record(MetricKind::FlipLate, now_us.saturating_sub(flip_us), now);
        self.last_flip_us
            .retain(|&id, &mut prev| id == output || flip_us.saturating_sub(prev) <= MAX_FLIP_INTERVAL_US);
        if let Some(prev_us) = self.last_flip_us.insert(output, flip_us) {
            let interval = flip_us.saturating_sub(prev_us);
            if interval > 0 && interval <= MAX_FLIP_INTERVAL_US {
                self.record(MetricKind::FlipInterval, interval, now);
            }
        }
    }

    fn drain_lines(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        for kind in MetricKind::ALL {
            if let Some((count, p50, p95, max)) = self.metrics[kind as usize].take_summary() {
                lines.push(format!(
                    "timing_us metric={} n={count} p50={p50} p95={p95} max={max}",
                    kind.name()
                ));
            }
        }
        lines
    }
}

thread_local! {
    static TIMING: RefCell<Timing> = RefCell::new(Timing::new(SUMMARY_INTERVAL));
}

fn duration_us(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

fn monotonic_us() -> u64 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
    let nsec = u64::try_from(ts.tv_nsec).unwrap_or(0);
    secs.saturating_mul(1_000_000).saturating_add(nsec / 1_000)
}

#[cfg(any(test, feature = "test-support"))]
fn active() -> bool {
    log::enabled(log::Level::Debug) || TIMING.with(|cell| cell.borrow().capture_for_tests)
}

#[cfg(not(any(test, feature = "test-support")))]
fn active() -> bool {
    log::enabled(log::Level::Debug)
}

pub(crate) fn start() -> Option<Instant> {
    active().then(Instant::now)
}

pub(crate) fn is_active() -> bool {
    active()
}

pub(crate) fn begin_turn() -> Option<Instant> {
    if !active() {
        return None;
    }
    TIMING.with(|cell| cell.borrow_mut().saw_input = false);
    Some(Instant::now())
}

pub(crate) fn note_input() {
    if !active() {
        return;
    }
    TIMING.with(|cell| cell.borrow_mut().saw_input = true);
}

pub(crate) fn note_clients_flushed(turn_start: Option<Instant>) {
    let Some(start) = turn_start else {
        return;
    };
    let now = Instant::now();
    let elapsed = duration_us(now.saturating_duration_since(start));
    TIMING.with(|cell| {
        let mut timing = cell.borrow_mut();
        if std::mem::take(&mut timing.saw_input) {
            timing.record(MetricKind::InputToFlush, elapsed, now);
        }
    });
}

pub(crate) fn end_turn(turn_start: Option<Instant>) {
    let Some(start) = turn_start else {
        return;
    };
    let now = Instant::now();
    let elapsed = duration_us(now.saturating_duration_since(start));
    let lines = TIMING.with(|cell| {
        let mut timing = cell.borrow_mut();
        timing.saw_input = false;
        timing.record(MetricKind::TurnBusy, elapsed, now);
        let lines = timing.flush_if_due(now);
        #[cfg(any(test, feature = "test-support"))]
        if timing.capture_for_tests {
            timing.captured_lines.extend(lines.iter().cloned());
        }
        lines
    });
    for line in lines {
        log::debug!("{line}");
    }
}

fn record_span(kind: MetricKind, started: Option<Instant>) {
    let Some(start) = started else {
        return;
    };
    let now = Instant::now();
    let elapsed = duration_us(now.saturating_duration_since(start));
    TIMING.with(|cell| cell.borrow_mut().record(kind, elapsed, now));
}

pub(crate) fn record_draw(started: Option<Instant>) {
    record_span(MetricKind::Draw, started);
}

pub(crate) fn record_gpu_draw(started: Option<Instant>) {
    record_span(MetricKind::GpuDrawInclFinish, started);
}

pub(crate) fn record_gl_finish(started: Option<Instant>) {
    record_span(MetricKind::GlFinish, started);
}

pub(crate) fn record_gpu_fence_wait(started: Option<Instant>) {
    record_span(MetricKind::GpuFenceWait, started);
}

pub(crate) fn record_kms_commit(started: Option<Instant>, is_frame: bool) {
    let kind = if is_frame {
        MetricKind::KmsCommitFrame
    } else {
        MetricKind::KmsCommitCursor
    };
    record_span(kind, started);
}

pub(crate) fn record_shm_copy(started: Option<Instant>) {
    record_span(MetricKind::ShmCommitCopy, started);
}

pub(crate) fn record_flip(output: u64, seconds: u64, nanoseconds: u32) {
    if !active() {
        return;
    }
    let flip_us = seconds
        .saturating_mul(1_000_000)
        .saturating_add(u64::from(nanoseconds / 1_000));
    let now_us = monotonic_us();
    let now = Instant::now();
    TIMING.with(|cell| {
        cell.borrow_mut().record_flip_at(output, flip_us, now_us, now);
    });
}

/// Enables per-thread timing capture with a custom reporting interval on the
/// current thread, without altering the process-wide log level.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn enable_capture_for_tests(interval: Duration) {
    TIMING.with(|cell| {
        let mut timing = cell.borrow_mut();
        *timing = Timing::new(interval);
        timing.capture_for_tests = true;
    });
}

/// Returns and clears every `timing_us` line emitted on the current thread
/// while capture was enabled.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn take_captured_lines_for_tests() -> Vec<String> {
    TIMING.with(|cell| std::mem::take(&mut cell.borrow_mut().captured_lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reports_count_p50_p95_max_and_resets_window() {
        let mut timing = Timing::new(Duration::from_secs(5));
        let t0 = Instant::now();
        for v in 1..=100u64 {
            timing.record(MetricKind::TurnBusy, v * 10, t0);
        }
        assert!(timing.flush_if_due(t0 + Duration::from_secs(4)).is_empty());

        let lines = timing.flush_if_due(t0 + Duration::from_secs(5));
        assert_eq!(lines, vec!["timing_us metric=turn_busy n=100 p50=500 p95=950 max=1000"]);

        assert!(timing.flush_if_due(t0 + Duration::from_secs(15)).is_empty());
    }

    #[test]
    fn empty_window_emits_no_lines() {
        let mut timing = Timing::new(Duration::from_secs(5));
        let now = Instant::now();
        assert!(timing.flush_if_due(now + Duration::from_secs(10)).is_empty());
    }

    #[test]
    fn sample_cap_still_tracks_exact_count_and_max() {
        let mut timing = Timing::new(Duration::from_secs(1));
        let t0 = Instant::now();
        for i in 0..(MAX_SAMPLES as u64 + 25) {
            timing.record(MetricKind::ShmCommitCopy, i + 1, t0);
        }
        let lines = timing.flush_if_due(t0 + Duration::from_secs(1));
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains(&format!("n={}", MAX_SAMPLES + 25)));
        assert!(lines[0].contains(&format!("max={}", MAX_SAMPLES + 25)));
    }

    #[test]
    fn flip_interval_skips_idle_gaps_and_prunes_stale_outputs() {
        let mut timing = Timing::new(Duration::from_secs(5));
        let t0 = Instant::now();
        timing.record_flip_at(99, 1_000_000, 1_000_050, t0);
        timing.record_flip_at(1, 1_000_000, 1_000_050, t0);
        timing.record_flip_at(1, 1_016_667, 1_016_717, t0);
        timing.record_flip_at(1, 3_016_667, 3_016_717, t0);
        timing.record_flip_at(1, 3_033_334, 3_033_384, t0);

        assert!(!timing.last_flip_us.contains_key(&99));
        let lines = timing.flush_if_due(t0 + Duration::from_secs(5));
        assert!(timing.last_flip_us.is_empty());
        let interval_line = lines
            .iter()
            .find(|line| line.contains("metric=flip_interval"))
            .expect("flip_interval line");
        assert_eq!(
            interval_line,
            "timing_us metric=flip_interval n=2 p50=16667 p95=16667 max=16667"
        );
    }
}
