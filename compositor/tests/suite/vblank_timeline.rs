//! Simulated-vblank backend, protocol latency probe, debug timing summary, and
//! ignored refresh-timeline benchmarks for Fulcrum.

use std::{
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use crowbar_compositor::{
    State,
    backend::{Backend, Drawn, headless::Headless, vblank::Vblank},
    timing_enable_capture_for_tests, timing_take_captured_lines_for_tests,
};
use crowbar_probe::{
    Client, ShmBuffer, Toplevel,
    latency::{LatencyConfig, monotonic_ns, run_frames, run_input},
};
use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        presentation_time::{wp_presentation, wp_presentation_feedback},
        wayland::{wl_keyboard, wl_surface},
    },
};

use crate::common::{self, Compositor, OUTPUT_SIZE};

const REFRESH_60HZ_MHZ: i32 = 60_000;
const PERIOD_60HZ_NS: u64 = 1_000_000_000_000 / 60_000;
const EXPECTED_FLIP_FLAGS: u32 = wp_presentation_feedback::kind::VSYNC
    | wp_presentation_feedback::kind::HW_CLOCK
    | wp_presentation_feedback::kind::HW_COMPLETION;

fn start_vblank(refresh_mhz: i32, draw_cost: Duration) -> Compositor {
    Compositor::start_with(common::own_uid(), common::own_uid(), move |state| {
        state.add_output("VBLANK-1", OUTPUT_SIZE, refresh_mhz);
        Vblank::init(state, refresh_mhz, draw_cost).unwrap();
    })
}

fn commit_and_wait_presented(
    client: &mut Client,
    presentation: u32,
    window: &Toplevel,
    buffer: &ShmBuffer,
) -> (u64, u64, u32, u64, u32) {
    let fb = client.new_id(wp_presentation_feedback::NAME);
    client
        .queue(
            presentation,
            wp_presentation::Request::Feedback {
                surface: ObjectId(window.surface),
                callback: fb,
            },
        )
        .unwrap();
    client
        .queue(
            window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buffer.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .queue(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x: 0,
                y: 0,
                width: buffer.size.0,
                height: buffer.size.1,
            },
        )
        .unwrap();
    client.queue(window.surface, wl_surface::Request::Commit).unwrap();
    let commit_ns = monotonic_ns();
    client.flush().unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        while let Some(event) = client.events.pop_front() {
            if event.object == fb.0 && event.name == "presented" {
                let [
                    Arg::Uint(sec_hi),
                    Arg::Uint(sec_lo),
                    Arg::Uint(tv_nsec),
                    Arg::Uint(refresh),
                    Arg::Uint(seq_hi),
                    Arg::Uint(seq_lo),
                    Arg::Uint(flags),
                ] = event.args.as_slice()
                else {
                    panic!("unexpected presented args: {:?}", event.args);
                };
                let secs = (u64::from(*sec_hi) << 32) | u64::from(*sec_lo);
                let presented_ns = secs.saturating_mul(1_000_000_000).saturating_add(u64::from(*tv_nsec));
                let seq = (u64::from(*seq_hi) << 32) | u64::from(*seq_lo);
                return (commit_ns, presented_ns, *refresh, seq, *flags);
            }
            if event.object == fb.0 && event.name == "discarded" {
                panic!("commit feedback was unexpectedly discarded");
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for presentation");
        client.wait_for_events(Duration::from_millis(50)).unwrap();
    }
}

fn sleep_until_monotonic(target_ns: u64) {
    let now = monotonic_ns();
    if target_ns > now {
        std::thread::sleep(Duration::from_nanos(target_ns - now));
    }
}

#[derive(Clone, Copy)]
struct Stats {
    p5: f64,
    p50: f64,
    p95: f64,
}

fn percentiles(mut values: Vec<f64>) -> Stats {
    assert!(!values.is_empty());
    values.sort_by(f64::total_cmp);
    let len = values.len();
    Stats {
        p5: values[(len - 1) * 5 / 100],
        p50: values[(len - 1) * 50 / 100],
        p95: values[(len - 1) * 95 / 100],
    }
}

#[test]
fn vblank_backend_flips_on_period_with_sequence_and_flags() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("vblank", "test.vblank", (200, 120), 0xff20_4080)
        .unwrap();
    let buf_a = client.shm_buffer((200, 120), 0xff80_4020).unwrap();
    let buf_b = client.shm_buffer((200, 120), 0xff20_8040).unwrap();

    let mut prev_seq = 0u64;
    for i in 0..5 {
        let buf = if i % 2 == 0 { &buf_a } else { &buf_b };
        let (commit_ns, presented_ns, refresh_ns, seq, flags) =
            commit_and_wait_presented(&mut client, presentation, &window, buf);
        assert_eq!(flags, EXPECTED_FLIP_FLAGS);
        assert_eq!(u64::from(refresh_ns), PERIOD_60HZ_NS);
        assert!(seq > prev_seq, "seq must advance: prev={prev_seq} seq={seq}");
        assert!(
            presented_ns >= commit_ns,
            "presented ({presented_ns}) must not precede commit ({commit_ns})"
        );
        prev_seq = seq;
    }
}

#[test]
fn vblank_backend_cursor_motion_is_cursor_only_flip_and_unchanged_commit_does_not_flip() {
    let draw_cost = Duration::from_millis(60);
    let compositor = start_vblank(REFRESH_60HZ_MHZ, draw_cost);
    let mut client = compositor.app();
    let window = client
        .open_toplevel("cursor", "test.cursor", (200, 120), 0xff20_4080)
        .unwrap();
    let (frames_before, _) = compositor.wait_until_still();

    let started = Instant::now();
    compositor.pointer(220, 180);
    let deadline = Instant::now() + Duration::from_secs(2);
    let frames_after_pointer = loop {
        let (frames, _) = compositor.drawing();
        if frames > frames_before {
            break frames;
        }
        assert!(Instant::now() < deadline, "cursor-only flip was never drawn");
        std::thread::sleep(Duration::from_millis(1));
    };
    let elapsed = started.elapsed();
    assert_eq!(frames_after_pointer, frames_before + 1);
    assert!(
        elapsed < draw_cost / 2,
        "cursor-only flip must not spin for draw_cost ({draw_cost:?}), took {elapsed:?}"
    );
    let (frames_settled, _) = compositor.wait_until_still();
    assert_eq!(frames_settled, frames_after_pointer);

    client.commit_unchanged(window.surface).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while client.frames_done == 0 {
        assert!(Instant::now() < deadline, "frame callback was never answered");
        client.wait_for_events(Duration::from_millis(50)).unwrap();
    }
    let (frames_after_unchanged, _) = compositor.wait_until_still();
    assert_eq!(frames_after_unchanged, frames_after_pointer);
}

#[test]
fn animating_client_presents_within_one_and_a_half_refreshes_of_callback() {
    for work in [Duration::ZERO, Duration::from_millis(4)] {
        let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
        let mut client = compositor.app();
        let warmup = 5;
        let measured = 25;
        let config = LatencyConfig {
            count: warmup + measured,
            size: (320, 200),
            damage: None,
            work,
        };
        let mut sink = std::io::sink();
        let samples = run_frames(&mut client, &config, &mut sink).unwrap();
        let period = PERIOD_60HZ_NS as f64;
        let cb_refreshes: Vec<f64> = samples[warmup..]
            .iter()
            .map(|s| s.presented_ns.unwrap().saturating_sub(s.cb_ns) as f64 / period)
            .collect();
        let intervals: Vec<f64> = samples[warmup..]
            .windows(2)
            .map(|pair| {
                pair[1]
                    .presented_ns
                    .unwrap()
                    .saturating_sub(pair[0].presented_ns.unwrap()) as f64
                    / period
            })
            .collect();
        let cb_stats = percentiles(cb_refreshes);
        let interval_stats = percentiles(intervals);
        assert!(
            cb_stats.p50 <= 1.5,
            "animating work={work:?} callback-to-presented median {:.2} exceeded 1.5 refreshes",
            cb_stats.p50
        );
        assert!(
            (0.90..=1.10).contains(&interval_stats.p50),
            "animating work={work:?} present interval median {:.2} outside 0.90..=1.10",
            interval_stats.p50
        );
    }
}

#[test]
fn commit_after_pointer_motion_coalesces_into_same_refresh() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::ZERO);
    let mut client = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("pointer-coalesce", "test.pointer-coalesce", (64, 64), 0xff20_4080)
        .unwrap();
    let buf_a = client.shm_buffer((64, 64), 0xff80_4020).unwrap();
    let buf_b = client.shm_buffer((64, 64), 0xff20_8040).unwrap();

    let (_, mut last_vblank_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, &buf_a);
    let mut latencies = Vec::with_capacity(5);
    for i in 0..5usize {
        sleep_until_monotonic(last_vblank_ns + 2 * PERIOD_60HZ_NS + 2_000_000);
        compositor.pointer(180 + (i as i32 * 4), 140);
        std::thread::sleep(Duration::from_millis(2));

        let buf = if i % 2 == 0 { &buf_b } else { &buf_a };
        let (commit_ns, presented_ns, _, _, flags) = commit_and_wait_presented(&mut client, presentation, &window, buf);
        assert_eq!(flags, EXPECTED_FLIP_FLAGS);
        latencies.push(presented_ns.saturating_sub(commit_ns) as f64);
        last_vblank_ns = presented_ns;
    }
    let stats = percentiles(latencies);
    assert!(
        stats.p50 < PERIOD_60HZ_NS as f64,
        "commit 2 ms after pointer motion median {:.0} ns (limit {PERIOD_60HZ_NS} ns)",
        stats.p50
    );
}

#[test]
fn damaged_commit_after_unchanged_commit_presents_within_one_refresh() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::ZERO);
    let mut client = compositor.app();
    let mut other = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("real", "test.real", (480, 320), 0xff20_4080)
        .unwrap();
    let other_window = other
        .open_toplevel("unchanged", "test.unchanged", (200, 120), 0xff40_4040)
        .unwrap();
    let buf_a = client.shm_buffer((480, 320), 0xff80_4020).unwrap();
    let buf_b = client.shm_buffer((480, 320), 0xff20_8040).unwrap();

    let (_, mut last_vblank_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, &buf_a);
    let _ = other.wait_for_events(Duration::from_millis(20));
    let mut other_frames_before = other.frames_done;
    let mut latencies = Vec::with_capacity(5);
    for i in 0..5usize {
        sleep_until_monotonic(last_vblank_ns + 2 * PERIOD_60HZ_NS + 2_000_000);
        other.commit_unchanged(other_window.surface).unwrap();
        other.roundtrip().unwrap();
        std::thread::sleep(Duration::from_millis(2));

        let buf = if i % 2 == 0 { &buf_b } else { &buf_a };
        let (commit_ns, presented_ns, _, _, flags) = commit_and_wait_presented(&mut client, presentation, &window, buf);
        assert_eq!(flags, EXPECTED_FLIP_FLAGS);
        latencies.push(presented_ns.saturating_sub(commit_ns) as f64);
        last_vblank_ns = presented_ns;

        let deadline = Instant::now() + Duration::from_secs(2);
        while other.frames_done <= other_frames_before {
            assert!(
                Instant::now() < deadline,
                "other client frame callback was never answered"
            );
            other.wait_for_events(Duration::from_millis(50)).unwrap();
        }
        other_frames_before = other.frames_done;
    }
    let stats = percentiles(latencies);
    assert!(
        stats.p50 < PERIOD_60HZ_NS as f64,
        "damaged commit 2 ms after unchanged commit median {:.0} ns (limit {PERIOD_60HZ_NS} ns)",
        stats.p50
    );
}

#[test]
fn repeated_unchanged_commits_share_one_frame_wait_and_answer_without_drawing() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut first = compositor.app();
    let mut second = compositor.app();
    let first_window = first
        .open_toplevel("first", "test.first", (200, 120), 0xff20_4080)
        .unwrap();
    let second_window = second
        .open_toplevel("second", "test.second", (200, 120), 0xff40_4040)
        .unwrap();
    let (frames_before, _) = compositor.wait_until_still();
    let _ = first.wait_for_events(Duration::from_millis(1));
    let _ = second.wait_for_events(Duration::from_millis(1));
    let first_before = first.frames_done;
    let second_before = second.frames_done;

    let started = Instant::now();
    first.commit_unchanged(first_window.surface).unwrap();
    first.roundtrip().unwrap();
    assert_eq!(
        first.frames_done, first_before,
        "unchanged commit must wait for FrameWait instead of answering immediately"
    );

    let mut second_commits = 0u32;
    let starve_deadline = Instant::now() + Duration::from_secs(1);
    while first.frames_done == first_before {
        assert!(
            Instant::now() < starve_deadline,
            "repeated unchanged commits must not push FrameWait out and starve earlier callbacks"
        );
        second.commit_unchanged(second_window.surface).unwrap();
        second.roundtrip().unwrap();
        second_commits += 1;
        let _ = first.wait_for_events(Duration::from_millis(4));
    }
    let answered_in = started.elapsed();

    let deadline = Instant::now() + Duration::from_secs(2);
    while second.frames_done < second_before + second_commits {
        assert!(Instant::now() < deadline, "second client callbacks were never answered");
        second.wait_for_events(Duration::from_millis(20)).unwrap();
    }

    assert!(
        answered_in >= Duration::from_millis(10),
        "unchanged commits should wait for FrameWait rather than answer at once: {answered_in:?}"
    );
    let (frames_after, _) = compositor.wait_until_still();
    assert_eq!(frames_after, frames_before);
}

#[test]
fn unchanged_commit_presentation_feedback_waits_and_presents_without_drawing() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("still-fb", "test.still-fb", (200, 120), 0xff20_4080)
        .unwrap();
    let (frames_before, _) = compositor.wait_until_still();
    let _ = client.wait_for_events(Duration::from_millis(1));
    let frames_done_before = client.frames_done;

    let fb = client.new_id(wp_presentation_feedback::NAME);
    client
        .queue(
            presentation,
            wp_presentation::Request::Feedback {
                surface: ObjectId(window.surface),
                callback: fb,
            },
        )
        .unwrap();
    let commit_ns = monotonic_ns();
    client.commit_unchanged(window.surface).unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    let (presented_ns, seq, flags) = 'done: loop {
        while let Some(event) = client.events.pop_front() {
            if event.object == fb.0 && event.name == "presented" {
                let [
                    Arg::Uint(sec_hi),
                    Arg::Uint(sec_lo),
                    Arg::Uint(tv_nsec),
                    Arg::Uint(_refresh),
                    Arg::Uint(seq_hi),
                    Arg::Uint(seq_lo),
                    Arg::Uint(flags),
                ] = event.args.as_slice()
                else {
                    panic!("unexpected presented args: {:?}", event.args);
                };
                let secs = (u64::from(*sec_hi) << 32) | u64::from(*sec_lo);
                let presented_ns = secs.saturating_mul(1_000_000_000).saturating_add(u64::from(*tv_nsec));
                let seq = (u64::from(*seq_hi) << 32) | u64::from(*seq_lo);
                break 'done (presented_ns, seq, *flags);
            }
            if event.object == fb.0 && event.name == "discarded" {
                panic!("unchanged commit feedback was unexpectedly discarded");
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for unchanged presentation"
        );
        client.wait_for_events(Duration::from_millis(20)).unwrap();
    };

    while client.frames_done <= frames_done_before {
        assert!(Instant::now() < deadline, "frame callback was never answered");
        client.wait_for_events(Duration::from_millis(20)).unwrap();
    }
    assert_eq!(flags, 0);
    assert_eq!(seq, 0);
    assert!(
        presented_ns.saturating_sub(commit_ns) >= PERIOD_60HZ_NS / 2,
        "unchanged presentation should wait for FrameWait, not answer immediately"
    );
    let (frames_after, _) = compositor.wait_until_still();
    assert_eq!(frames_after, frames_before);
}

#[test]
fn vblank_backend_draw_finishing_after_missed_blank_completes_on_next_blank() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(20));
    let mut client = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("missed", "test.missed", (200, 120), 0xff20_4080)
        .unwrap();
    let buf_a = client.shm_buffer((200, 120), 0xff80_4020).unwrap();
    let buf_b = client.shm_buffer((200, 120), 0xff20_8040).unwrap();

    let (_, prev_vblank_ns, _, prev_seq, _) = commit_and_wait_presented(&mut client, presentation, &window, &buf_a);
    let (commit_ns, presented_ns, _, seq, flags) =
        commit_and_wait_presented(&mut client, presentation, &window, &buf_b);
    assert_eq!(flags, EXPECTED_FLIP_FLAGS);
    assert!(
        seq >= prev_seq + 2,
        "a 20 ms draw at 60 Hz must miss at least one blank: prev_seq={prev_seq} seq={seq}"
    );
    assert!(
        presented_ns >= commit_ns + 20_000_000,
        "presented ({presented_ns}) must follow commit ({commit_ns}) plus draw cost"
    );
    let delta = presented_ns.saturating_sub(prev_vblank_ns);
    let expected = (seq - prev_seq) * PERIOD_60HZ_NS;
    assert!(
        delta.abs_diff(expected) <= 2_000,
        "scheduled blank timestamp drifted: delta={delta} expected={expected}"
    );
}

#[test]
fn probe_latency_frames_prints_one_line_per_frame() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let config = LatencyConfig {
        count: 6,
        size: (200, 120),
        damage: Some((20, 20)),
        work: Duration::ZERO,
    };
    let mut buf = Vec::new();
    let samples = run_frames(&mut client, &config, &mut buf).unwrap();
    let output = String::from_utf8(buf).unwrap();
    let lines: Vec<&str> = output.lines().collect();

    assert_eq!(samples.len(), 6);
    assert_eq!(lines.len(), 6);
    let mut prev_seq = 0u64;
    for (idx, (sample, line)) in samples.iter().zip(lines.iter()).enumerate() {
        assert_eq!(sample.frame, idx);
        let presented_ns = sample.presented_ns.expect("frame should be presented");
        assert!(sample.cb_ns <= sample.commit_ns);
        assert!(sample.commit_ns <= presented_ns);
        assert_eq!(u64::from(sample.refresh_ns), PERIOD_60HZ_NS);
        assert_eq!(sample.flags, EXPECTED_FLIP_FLAGS);
        assert!(sample.seq > prev_seq);
        prev_seq = sample.seq;
        assert!(line.starts_with(&format!("frame={idx} cb_ns=")), "{line}");
        assert!(line.contains("commit_ns="), "{line}");
        assert!(line.contains("presented_ns="), "{line}");
        assert!(line.contains(&format!("refresh_ns={PERIOD_60HZ_NS}")), "{line}");
        assert!(line.contains(&format!("seq={}", sample.seq)), "{line}");
        assert!(line.contains(&format!("flags={EXPECTED_FLIP_FLAGS}")), "{line}");
    }
}

#[test]
fn probe_latency_input_prints_one_line_per_press() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let config = LatencyConfig {
            count: 4,
            size: (200, 120),
            damage: None,
            work: Duration::ZERO,
        };
        let mut buf = Vec::new();
        let samples = run_input(&mut client, &config, &mut buf, || {
            let _ = ready_tx.send(());
        })
        .unwrap();
        (samples, String::from_utf8(buf).unwrap())
    });

    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 0..4 {
        compositor.key(30, true);
        compositor.key(30, false);
        std::thread::sleep(Duration::from_millis(35));
    }

    let (samples, output) = handle.join().unwrap();
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(samples.len(), 4);
    assert_eq!(lines.len(), 4);
    for (idx, (sample, line)) in samples.iter().zip(lines.iter()).enumerate() {
        assert_eq!(sample.press, idx);
        assert_eq!(sample.key, 30);
        let presented_ns = sample.presented_ns.expect("press frame should be presented");
        assert!(sample.heard_ns <= sample.commit_ns);
        assert!(sample.commit_ns <= presented_ns);
        assert_eq!(sample.flags, EXPECTED_FLIP_FLAGS);
        assert!(line.starts_with(&format!("press={idx} key=30 heard_ns=")), "{line}");
        assert!(line.contains("presented_ns="), "{line}");
    }
}

#[test]
fn probe_latency_input_errors_on_premature_disconnect() {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let config = LatencyConfig {
            count: 4,
            size: (200, 120),
            damage: None,
            work: Duration::ZERO,
        };
        let mut buf = Vec::new();
        run_input(&mut client, &config, &mut buf, || {
            let _ = ready_tx.send(());
        })
    });

    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(compositor);

    let err = handle.join().unwrap().expect_err("premature disconnect must fail");
    assert!(
        err.to_string().contains("closed the connection"),
        "unexpected error: {err}"
    );
}

#[test]
fn timing_summary_logs_when_busy_and_stays_silent_when_still() {
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), |state| {
        timing_enable_capture_for_tests(Duration::from_millis(80));
        state.add_output("VBLANK-1", OUTPUT_SIZE, REFRESH_60HZ_MHZ);
        Vblank::init(state, REFRESH_60HZ_MHZ, Duration::from_millis(1)).unwrap();
    });

    let mut client = compositor.app();
    let config = LatencyConfig {
        count: 10,
        size: (200, 120),
        damage: None,
        work: Duration::ZERO,
    };
    compositor.pointer(150, 150);
    compositor.key(30, true);
    compositor.key(30, false);
    let mut sink = Vec::new();
    run_frames(&mut client, &config, &mut sink).unwrap();
    compositor.wait_until_still();

    let busy_lines = compositor.with(|_| timing_take_captured_lines_for_tests());
    assert!(
        !busy_lines.is_empty(),
        "expected timing_us lines while animating, got none"
    );
    for line in &busy_lines {
        assert!(line.starts_with("timing_us metric="), "{line}");
        assert!(line.contains(" n="), "{line}");
        assert!(line.contains(" p50="), "{line}");
        assert!(line.contains(" p95="), "{line}");
        assert!(line.contains(" max="), "{line}");
    }
    for metric in [
        "metric=turn_busy",
        "metric=draw",
        "metric=flip_late",
        "metric=flip_interval",
        "metric=shm_commit_copy",
        "metric=input_to_flush",
    ] {
        assert!(
            busy_lines.iter().any(|line| line.contains(metric)),
            "missing {metric} in {busy_lines:?}"
        );
    }

    let still_compositor = Compositor::start_with(common::own_uid(), common::own_uid(), |state| {
        timing_enable_capture_for_tests(Duration::from_millis(80));
        state.add_output("TEST-1", OUTPUT_SIZE, REFRESH_60HZ_MHZ);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    still_compositor.wait_until_still();
    still_compositor.with(|_| {
        timing_enable_capture_for_tests(Duration::from_millis(80));
    });
    std::thread::sleep(Duration::from_millis(200));
    let still_lines = still_compositor.with(|_| timing_take_captured_lines_for_tests());
    assert!(
        still_lines.is_empty(),
        "expected no timing_us lines while desktop is still, got {still_lines:?}"
    );
}

#[test]
fn key_in_same_turn_as_due_draw_reaches_client_before_draw_finishes() {
    let draw_cost = Duration::from_millis(20);
    let compositor = start_vblank(REFRESH_60HZ_MHZ, draw_cost);
    let mut client = compositor.app();
    client.listen_to_keyboard().unwrap();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("input-flush", "test.input_flush", (200, 120), 0xff20_4080)
        .unwrap();
    let buf = client.shm_buffer((200, 120), 0xff40_8020).unwrap();
    commit_and_wait_presented(&mut client, presentation, &window, &buf);
    compositor.wait_until_still();
    let _ = client.take_keys().unwrap();
    client.events.clear();

    compositor.with(|_| timing_enable_capture_for_tests(Duration::ZERO));
    let sent_at = compositor.with(|state| {
        let output = state.outputs()[0].number;
        state.frame_cancelled(output);
        state.resize_output(output, (OUTPUT_SIZE.0, OUTPUT_SIZE.1 + 1));
        let now = Instant::now();
        state.handle_key(30, true, 0);
        now
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    let key_elapsed = loop {
        client.wait_for_events(Duration::from_millis(50)).unwrap();
        let saw_key = std::mem::take(&mut client.events).into_iter().any(|event| {
            event.interface == "wl_keyboard"
                && event.name == "key"
                && matches!(
                    event.args.as_slice(),
                    [_, _, Arg::Uint(30), Arg::Uint(state)]
                        if *state == wl_keyboard::key_state::PRESSED
                )
        });
        if saw_key {
            break sent_at.elapsed();
        }
        assert!(Instant::now() < deadline, "timed out waiting for key press event");
    };

    let timing_lines = compositor.with(|_| timing_take_captured_lines_for_tests());

    let parse_max_us = |metric: &str| -> u64 {
        timing_lines
            .iter()
            .find(|line| line.contains(&format!("metric={metric} ")))
            .and_then(|line| line.split("max=").nth(1))
            .and_then(|val| val.parse().ok())
            .unwrap_or_else(|| panic!("missing {metric} in {timing_lines:?}"))
    };
    let input_to_flush_us = parse_max_us("input_to_flush");
    let draw_us = parse_max_us("draw");
    assert!(
        draw_us >= 20_000,
        "expected draw >= 20000 us, got {draw_us} us ({timing_lines:?})"
    );
    assert!(
        key_elapsed < draw_cost / 2,
        "key reached client in {key_elapsed:?}, expected < {:?} (draw_us={draw_us})",
        draw_cost / 2
    );
    assert!(
        input_to_flush_us < 10_000,
        "expected input_to_flush < 10000 us, got {input_to_flush_us} us ({timing_lines:?})"
    );
}

#[derive(Default)]
struct RecordedState {
    headless: Headless,
    control: Option<common::control::Control>,
    draws: Vec<(usize, Vec<String>)>,
}

#[derive(Clone, Default)]
struct RecordingBackend {
    inner: Arc<Mutex<RecordedState>>,
}

impl Backend for RecordingBackend {
    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        let mut inner = self.inner.lock().unwrap();
        let drawn = inner.headless.draw(state, output);
        if drawn != Drawn::Nothing {
            let mut frames = Vec::new();
            if let Some(control) = inner.control.as_mut() {
                while let Some(frame) = control.frame_within(Duration::from_millis(10)) {
                    frames.push(frame);
                }
            }
            inner.draws.push((state.window_rects().len(), frames));
        }
        drawn
    }
}

#[test]
fn disconnect_found_by_pre_draw_flush_is_reconciled_before_drawing() {
    let recorder = RecordingBackend::default();
    let installed = recorder.clone();
    let compositor = Compositor::start_with(common::own_uid(), common::own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, REFRESH_60HZ_MHZ);
        state.set_backend(installed);
    });
    let mut control = common::control::Control::connect(&compositor);
    let mut client = compositor.app();
    let window = client
        .open_toplevel("doomed", "test.doomed", (200, 120), 0xff20_4080)
        .unwrap();
    let buf = client.shm_buffer((200, 120), 0xff80_4020).unwrap();
    compositor.wait_until_still();

    let mut saw_doomed = false;
    while let Some(frame) = control.frame_within(Duration::from_millis(50)) {
        if frame.starts_with(r#"{"event":"snapshot","#) && frame.contains(r#""title":"doomed""#) {
            saw_doomed = true;
        }
    }
    assert!(saw_doomed, "expected initial snapshot event containing doomed window");

    {
        let mut inner = recorder.inner.lock().unwrap();
        inner.draws.clear();
        inner.control = Some(control);
    }

    client
        .queue(
            window.surface,
            wl_surface::Request::Attach {
                buffer: Some(ObjectId(buf.buffer)),
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    client
        .queue(
            window.surface,
            wl_surface::Request::DamageBuffer {
                x: 0,
                y: 0,
                width: buf.size.0,
                height: buf.size.1,
            },
        )
        .unwrap();
    client.queue(window.surface, wl_surface::Request::Commit).unwrap();
    let invalid_display_opcode: Vec<u8> = [1u32, (8u32 << 16) | 99u32]
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .collect();
    client.send_raw(invalid_display_opcode, Vec::new()).unwrap();

    compositor.wait_until_still();
    let draws = recorder.inner.lock().unwrap().draws.clone();
    let counts: Vec<usize> = draws.iter().map(|(count, _)| *count).collect();
    assert_eq!(
        counts,
        vec![0],
        "doomed client must be disconnected and reconciled before drawing: {counts:?}"
    );
    let frames_at_draw = &draws[0].1;
    assert!(
        frames_at_draw
            .iter()
            .any(|frame| frame.starts_with(r#"{"event":"snapshot","#) && frame.contains(r#""windows":[]"#)),
        "expected reconciled empty snapshot event before draw, got {frames_at_draw:?}"
    );
}

fn measure_animating(work: Duration) -> (Stats, Stats, Stats) {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let warmup = 5;
    let measured = 115;
    let config = LatencyConfig {
        count: warmup + measured,
        size: (480, 320),
        damage: None,
        work,
    };
    let mut sink = std::io::sink();
    let samples = run_frames(&mut client, &config, &mut sink).unwrap();
    let period = PERIOD_60HZ_NS as f64;
    let cb_refreshes: Vec<f64> = samples[warmup..]
        .iter()
        .map(|s| s.presented_ns.unwrap().saturating_sub(s.cb_ns) as f64 / period)
        .collect();
    let commit_refreshes: Vec<f64> = samples[warmup..]
        .iter()
        .map(|s| s.presented_ns.unwrap().saturating_sub(s.commit_ns) as f64 / period)
        .collect();
    let intervals: Vec<f64> = samples[warmup..]
        .windows(2)
        .map(|pair| {
            pair[1]
                .presented_ns
                .unwrap()
                .saturating_sub(pair[0].presented_ns.unwrap()) as f64
                / period
        })
        .collect();
    (
        percentiles(cb_refreshes),
        percentiles(commit_refreshes),
        percentiles(intervals),
    )
}

fn measure_single_idle() -> Stats {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("idle", "test.idle", (480, 320), 0xff20_4080)
        .unwrap();
    let buf_a = client.shm_buffer((480, 320), 0xff80_4020).unwrap();
    let buf_b = client.shm_buffer((480, 320), 0xff20_8040).unwrap();
    let (_, mut last_vblank_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, &buf_a);

    let count = 60usize;
    let mut refreshes = Vec::with_capacity(count);
    for i in 0..count {
        let phase_ns = (i as u64 * PERIOD_60HZ_NS) / count as u64;
        sleep_until_monotonic(last_vblank_ns + PERIOD_60HZ_NS + phase_ns);
        let buf = if i % 2 == 0 { &buf_b } else { &buf_a };
        let (commit_ns, presented_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, buf);
        refreshes.push(presented_ns.saturating_sub(commit_ns) as f64 / PERIOD_60HZ_NS as f64);
        last_vblank_ns = presented_ns;
    }
    percentiles(refreshes)
}

fn measure_after_pointer_motion() -> Stats {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("motion", "test.motion", (480, 320), 0xff20_4080)
        .unwrap();
    let buf_a = client.shm_buffer((480, 320), 0xff80_4020).unwrap();
    let buf_b = client.shm_buffer((480, 320), 0xff20_8040).unwrap();
    let (_, mut last_vblank_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, &buf_a);

    let count = 60usize;
    let mut refreshes = Vec::with_capacity(count);
    for i in 0..count {
        let phase_ns = (i as u64 * PERIOD_60HZ_NS) / count as u64;
        sleep_until_monotonic(last_vblank_ns + PERIOD_60HZ_NS + phase_ns);
        compositor.pointer(100 + (i % 40) as i32, 100);
        std::thread::sleep(Duration::from_millis(2));
        let buf = if i % 2 == 0 { &buf_b } else { &buf_a };
        let (commit_ns, presented_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, buf);
        refreshes.push(presented_ns.saturating_sub(commit_ns) as f64 / PERIOD_60HZ_NS as f64);
        last_vblank_ns = presented_ns;
    }
    percentiles(refreshes)
}

fn measure_after_unchanged_commit() -> Stats {
    let compositor = start_vblank(REFRESH_60HZ_MHZ, Duration::from_millis(1));
    let mut client = compositor.app();
    let mut other = compositor.app();
    let presentation = client.bind(wp_presentation::NAME, 2).unwrap();
    let window = client
        .open_toplevel("real", "test.real", (480, 320), 0xff20_4080)
        .unwrap();
    let other_window = other
        .open_toplevel("unchanged", "test.unchanged", (200, 120), 0xff40_4040)
        .unwrap();
    let buf_a = client.shm_buffer((480, 320), 0xff80_4020).unwrap();
    let buf_b = client.shm_buffer((480, 320), 0xff20_8040).unwrap();
    let (_, mut last_vblank_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, &buf_a);

    let count = 60usize;
    let mut refreshes = Vec::with_capacity(count);
    for i in 0..count {
        let phase_ns = (i as u64 * PERIOD_60HZ_NS) / count as u64;
        sleep_until_monotonic(last_vblank_ns + 2 * PERIOD_60HZ_NS + phase_ns);
        other.commit_unchanged(other_window.surface).unwrap();
        other.roundtrip().unwrap();
        std::thread::sleep(Duration::from_millis(2));
        let buf = if i % 2 == 0 { &buf_b } else { &buf_a };
        let (commit_ns, presented_ns, _, _, _) = commit_and_wait_presented(&mut client, presentation, &window, buf);
        refreshes.push(presented_ns.saturating_sub(commit_ns) as f64 / PERIOD_60HZ_NS as f64);
        last_vblank_ns = presented_ns;
        let _ = other.wait_for_events(Duration::from_millis(1));
    }
    percentiles(refreshes)
}

#[test]
#[ignore = "simulated 60 Hz refresh-timeline benchmark; run with --release --features test-support -- --ignored --nocapture"]
fn vblank_timeline() {
    let (anim_cb_0, anim_commit_0, interval_0) = measure_animating(Duration::ZERO);
    let (anim_cb_4, anim_commit_4, interval_4) = measure_animating(Duration::from_millis(4));
    let (anim_cb_10, anim_commit_10, interval_10) = measure_animating(Duration::from_millis(10));
    let idle = measure_single_idle();
    let after_motion = measure_after_pointer_motion();
    let after_unchanged = measure_after_unchanged_commit();

    println!("{:<62} | Time to screen, in refreshes", "Case, simulated 60 Hz display");
    println!("{:-<63}+{:-<34}", "", "");
    println!(
        "{:<62} | {:.2}, {:.2}, {:.2} (0ms p5 {:.2}, p95 {:.2})",
        "Animating on frame callbacks, from callback (0, 4, 10 ms)",
        anim_cb_0.p50,
        anim_cb_4.p50,
        anim_cb_10.p50,
        anim_cb_0.p5,
        anim_cb_0.p95
    );
    println!(
        "{:<62} | {:.2}, {:.2}, {:.2}",
        "The same, from its commit, with 0, 4 or 10 ms of client work",
        anim_commit_0.p50,
        anim_commit_4.p50,
        anim_commit_10.p50
    );
    println!(
        "{:<62} | {:.2}, {:.2}, {:.2}",
        "The same, present interval (0, 4, 10 ms)", interval_0.p50, interval_4.p50, interval_10.p50
    );
    println!(
        "{:<62} | {:.2} (p5 {:.2}, p95 {:.2})",
        "A single commit to an idle desktop", idle.p50, idle.p5, idle.p95
    );
    println!(
        "{:<62} | {:.2} (p5 {:.2}, p95 {:.2})",
        "A single commit 2 ms after a pointer motion", after_motion.p50, after_motion.p5, after_motion.p95
    );
    println!(
        "{:<62} | {:.2} (p5 {:.2}, p95 {:.2})",
        "A single commit 2 ms after another client's unchanged commit",
        after_unchanged.p50,
        after_unchanged.p5,
        after_unchanged.p95
    );
}
