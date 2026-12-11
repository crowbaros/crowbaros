//! Protocol-level latency probes: frame-callback animation and key-press
//! presentation timing via `wp_presentation`.

use std::{
    collections::{HashMap, VecDeque},
    io::Write,
    time::{Duration, Instant},
};

use fulcrum_wire::{
    Arg, ObjectId,
    protocol::{
        presentation_time::{wp_presentation, wp_presentation_feedback},
        wayland::{wl_keyboard, wl_surface},
    },
};

use crate::{Client, Error, PATIENCE};

const DEFAULT_FRAMES_COUNT: usize = 300;
const DEFAULT_INPUT_COUNT: usize = 80;
const DEFAULT_SIZE: (i32, i32) = (480, 320);
const CLOCK_MONOTONIC: u32 = 1;

/// Which latency probe to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatencyMode {
    /// Animate a window on frame callbacks and time each frame's presentation.
    Frames,
    /// Commit a frame on each keyboard press and time arrival and presentation.
    Input,
}

/// Configuration for [`run_frames`] and [`run_input`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LatencyConfig {
    /// Number of frames or key presses to record.
    pub count: usize,
    /// Window and buffer size in pixels.
    pub size: (i32, i32),
    /// Optional damaged region `(width, height)` from `(0, 0)`. Defaults to `size`.
    pub damage: Option<(i32, i32)>,
    /// Simulated client work per frame or key press before committing.
    pub work: Duration,
}

impl LatencyConfig {
    /// Default configuration for `mode`.
    pub fn defaults_for(mode: LatencyMode) -> Self {
        Self {
            count: match mode {
                LatencyMode::Frames => DEFAULT_FRAMES_COUNT,
                LatencyMode::Input => DEFAULT_INPUT_COUNT,
            },
            size: DEFAULT_SIZE,
            damage: None,
            work: Duration::ZERO,
        }
    }

    fn effective_damage(&self) -> (i32, i32) {
        match self.damage {
            Some((w, h)) => (w.min(self.size.0), h.min(self.size.1)),
            None => self.size,
        }
    }
}

/// One frame's monotonic timestamps and presentation metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSample {
    pub frame: usize,
    pub cb_ns: u64,
    pub commit_ns: u64,
    pub presented_ns: Option<u64>,
    pub refresh_ns: u32,
    pub seq: u64,
    pub flags: u32,
}

/// One key press's monotonic timestamps and presentation metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputSample {
    pub press: usize,
    pub key: u32,
    pub heard_ns: u64,
    pub commit_ns: u64,
    pub presented_ns: Option<u64>,
    pub refresh_ns: u32,
    pub seq: u64,
    pub flags: u32,
}

/// Current reading of `CLOCK_MONOTONIC` in nanoseconds.
pub fn monotonic_ns() -> u64 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
    let nsec = u64::try_from(ts.tv_nsec).unwrap_or(0);
    secs.saturating_mul(1_000_000_000).saturating_add(nsec)
}

/// Parses `crowbar-probe latency frames|input [--count N] [--size WxH] [--damage WxH] [--work-ms MS]`.
pub fn parse_cli(args: &[String]) -> Result<(LatencyMode, LatencyConfig), Error> {
    let mode = match args.first().map(String::as_str) {
        Some("frames") => LatencyMode::Frames,
        Some("input") => LatencyMode::Input,
        Some(other) => return Err(format!("unknown latency mode {other:?} (expected frames or input)").into()),
        None => return Err("latency requires a mode: frames or input".into()),
    };
    let mut config = LatencyConfig::defaults_for(mode);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--count" => {
                let value = args.get(i + 1).ok_or("--count requires a value")?;
                let count: usize = value.parse().map_err(|e| format!("invalid --count {value:?}: {e}"))?;
                if count == 0 {
                    return Err("--count must be at least 1".into());
                }
                config.count = count;
                i += 2;
            }
            "--size" => {
                let value = args.get(i + 1).ok_or("--size requires a value")?;
                config.size = parse_dimensions(value, "--size")?;
                i += 2;
            }
            "--damage" => {
                let value = args.get(i + 1).ok_or("--damage requires a value")?;
                config.damage = Some(parse_dimensions(value, "--damage")?);
                i += 2;
            }
            "--work-ms" => {
                let value = args.get(i + 1).ok_or("--work-ms requires a value")?;
                let ms: f64 = value.parse().map_err(|e| format!("invalid --work-ms {value:?}: {e}"))?;
                config.work = Duration::try_from_secs_f64(ms / 1000.0)
                    .map_err(|e| format!("invalid --work-ms {value:?}: {e}"))?;
                i += 2;
            }
            other => return Err(format!("unknown latency flag {other:?}").into()),
        }
    }
    Ok((mode, config))
}

fn parse_dimensions(value: &str, flag: &str) -> Result<(i32, i32), Error> {
    let (w, h) = value
        .split_once('x')
        .or_else(|| value.split_once('X'))
        .ok_or_else(|| format!("invalid {flag} {value:?}: expected WxH"))?;
    let width: i32 = w.parse().map_err(|e| format!("invalid {flag} width {w:?}: {e}"))?;
    let height: i32 = h.parse().map_err(|e| format!("invalid {flag} height {h:?}: {e}"))?;
    if width <= 0 || height <= 0 {
        return Err(format!("{flag} dimensions must be positive, got {width}x{height}").into());
    }
    Ok((width, height))
}

fn bind_presentation(client: &mut Client) -> Result<u32, Error> {
    let version = client
        .globals
        .iter()
        .find(|g| g.interface == wp_presentation::NAME)
        .map(|g| g.version.min(2))
        .ok_or("wp_presentation is not offered to this client")?;
    let id = client.bind(wp_presentation::NAME, version)?;
    client.roundtrip()?;
    let event = client
        .take_event(id, "clock_id")
        .ok_or("wp_presentation did not report a clock_id")?;
    match event.args.as_slice() {
        [Arg::Uint(CLOCK_MONOTONIC)] => Ok(id),
        [Arg::Uint(other)] => Err(format!(
            "wp_presentation reported clock_id {other}, expected CLOCK_MONOTONIC ({CLOCK_MONOTONIC})"
        )
        .into()),
        other => Err(format!("unexpected wp_presentation.clock_id arguments: {other:?}").into()),
    }
}

fn decode_presented(args: &[Arg]) -> Option<(u64, u32, u64, u32)> {
    let [
        Arg::Uint(sec_hi),
        Arg::Uint(sec_lo),
        Arg::Uint(tv_nsec),
        Arg::Uint(refresh),
        Arg::Uint(seq_hi),
        Arg::Uint(seq_lo),
        Arg::Uint(flags),
    ] = args
    else {
        return None;
    };
    let secs = (u64::from(*sec_hi) << 32) | u64::from(*sec_lo);
    let presented_ns = secs.saturating_mul(1_000_000_000).saturating_add(u64::from(*tv_nsec));
    let seq = (u64::from(*seq_hi) << 32) | u64::from(*seq_lo);
    Some((presented_ns, *refresh, seq, *flags))
}

struct PendingFrame {
    frame: usize,
    cb_ns: u64,
    commit_ns: u64,
}

struct PendingInput {
    press: usize,
    key: u32,
    heard_ns: u64,
    commit_ns: u64,
    submitted_at: Instant,
}

fn wait_for_keyboard_enter(client: &mut Client, surface: u32) -> Result<(), Error> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let mut entered = false;
        let mut kept = VecDeque::new();
        while let Some(event) = client.events.pop_front() {
            if !entered
                && event.interface == "wl_keyboard"
                && event.name == "enter"
                && matches!(event.args.as_slice(), [_, Arg::Object(Some(target)), ..] if target.0 == surface)
            {
                entered = true;
            } else if entered {
                kept.push_back(event);
            }
        }
        client.events = kept;
        if entered {
            return Ok(());
        }
        if let Some(error) = &client.error {
            return Err(error.clone().into());
        }
        if client.is_eof() {
            return Err("the compositor closed the connection before keyboard focus arrived".into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timed out waiting for keyboard focus".into());
        }
        client.wait_for_events(left.min(Duration::from_millis(100)))?;
    }
}

/// Maps a window, animates it on frame callbacks for `config.count` frames,
/// writes one line per frame to `out`, and invokes `on_sample` for each.
pub fn run_frames_streaming(
    client: &mut Client,
    config: &LatencyConfig,
    out: &mut dyn Write,
    mut on_sample: impl FnMut(&FrameSample),
) -> Result<(), Error> {
    let presentation = bind_presentation(client)?;
    let window = client.open_toplevel(
        "crowbar-probe latency frames",
        "org.crowbaros.ProbeLatency",
        config.size,
        0xff22_6699,
    )?;
    let buf_a = client.shm_buffer(config.size, 0xff22_6699)?;
    let buf_b = client.shm_buffer(config.size, 0xffcc_6633)?;
    let (dw, dh) = config.effective_damage();

    let warmup_cb = client.new_id("wl_callback");
    client.queue(window.surface, wl_surface::Request::Frame { callback: warmup_cb })?;
    client.queue(
        window.surface,
        wl_surface::Request::Attach {
            buffer: Some(ObjectId(buf_a.buffer)),
            x: 0,
            y: 0,
        },
    )?;
    client.queue(
        window.surface,
        wl_surface::Request::DamageBuffer {
            x: 0,
            y: 0,
            width: dw,
            height: dh,
        },
    )?;
    client.queue(window.surface, wl_surface::Request::Commit)?;
    client.flush()?;

    let mut pending_cb: Option<u32> = Some(warmup_cb.0);
    let mut submitted: usize = 0;
    let mut completed: usize = 0;
    let mut in_flight: HashMap<u32, PendingFrame> = HashMap::new();
    let mut last_activity = Instant::now();

    while completed < config.count {
        let wake_ns = monotonic_ns();
        let mut progressed = false;

        if let Some(cb) = pending_cb
            && client.callback_done(cb)
        {
            pending_cb = None;
            progressed = true;
            if submitted < config.count {
                if !config.work.is_zero() {
                    std::thread::sleep(config.work);
                }
                let buf = if submitted.is_multiple_of(2) { &buf_b } else { &buf_a };
                if submitted + 1 < config.count {
                    let next_cb = client.new_id("wl_callback");
                    client.queue(window.surface, wl_surface::Request::Frame { callback: next_cb })?;
                    pending_cb = Some(next_cb.0);
                }
                let fb = client.new_id(wp_presentation_feedback::NAME);
                client.queue(
                    presentation,
                    wp_presentation::Request::Feedback {
                        surface: ObjectId(window.surface),
                        callback: fb,
                    },
                )?;
                client.queue(
                    window.surface,
                    wl_surface::Request::Attach {
                        buffer: Some(ObjectId(buf.buffer)),
                        x: 0,
                        y: 0,
                    },
                )?;
                client.queue(
                    window.surface,
                    wl_surface::Request::DamageBuffer {
                        x: 0,
                        y: 0,
                        width: dw,
                        height: dh,
                    },
                )?;
                client.queue(window.surface, wl_surface::Request::Commit)?;
                let commit_ns = monotonic_ns();
                client.flush()?;
                in_flight.insert(
                    fb.0,
                    PendingFrame {
                        frame: submitted,
                        cb_ns: wake_ns,
                        commit_ns,
                    },
                );
                submitted += 1;
            }
        }

        while let Some(event) = client.events.pop_front() {
            if event.interface != wp_presentation_feedback::NAME {
                continue;
            }
            match event.name {
                "presented" => {
                    if let (Some(pf), Some((presented_ns, refresh_ns, seq, flags))) =
                        (in_flight.remove(&event.object), decode_presented(&event.args))
                    {
                        let sample = FrameSample {
                            frame: pf.frame,
                            cb_ns: pf.cb_ns,
                            commit_ns: pf.commit_ns,
                            presented_ns: Some(presented_ns),
                            refresh_ns,
                            seq,
                            flags,
                        };
                        writeln!(
                            out,
                            "frame={} cb_ns={} commit_ns={} presented_ns={} refresh_ns={} seq={} flags={}",
                            sample.frame,
                            sample.cb_ns,
                            sample.commit_ns,
                            presented_ns,
                            sample.refresh_ns,
                            sample.seq,
                            sample.flags,
                        )?;
                        out.flush()?;
                        on_sample(&sample);
                        completed += 1;
                        progressed = true;
                    }
                }
                "discarded" => {
                    if let Some(pf) = in_flight.remove(&event.object) {
                        let sample = FrameSample {
                            frame: pf.frame,
                            cb_ns: pf.cb_ns,
                            commit_ns: pf.commit_ns,
                            presented_ns: None,
                            refresh_ns: 0,
                            seq: 0,
                            flags: 0,
                        };
                        writeln!(
                            out,
                            "frame={} cb_ns={} commit_ns={} discarded=1",
                            sample.frame, sample.cb_ns, sample.commit_ns,
                        )?;
                        out.flush()?;
                        on_sample(&sample);
                        completed += 1;
                        progressed = true;
                    }
                }
                _ => {}
            }
        }

        if completed >= config.count {
            break;
        }
        if progressed {
            last_activity = Instant::now();
            continue;
        }
        if let Some(error) = &client.error {
            return Err(error.clone().into());
        }
        if client.is_eof() {
            return Err(format!(
                "the compositor closed the connection after {completed} of {} frames",
                config.count
            )
            .into());
        }
        if last_activity.elapsed() > PATIENCE {
            return Err("timed out waiting for frame presentation".into());
        }
        client.wait_for_events(Duration::from_millis(100))?;
    }
    Ok(())
}

/// Runs [`run_frames_streaming`] and returns every recorded [`FrameSample`].
pub fn run_frames(client: &mut Client, config: &LatencyConfig, out: &mut dyn Write) -> Result<Vec<FrameSample>, Error> {
    let mut samples = Vec::with_capacity(config.count);
    run_frames_streaming(client, config, out, |sample| samples.push(*sample))?;
    Ok(samples)
}

/// Maps a window, takes keyboard focus, commits once per key press for
/// `config.count` presses, writes one line per press to `out`, and invokes
/// `on_ready` once focused and `on_sample` for each completed press.
pub fn run_input_streaming(
    client: &mut Client,
    config: &LatencyConfig,
    out: &mut dyn Write,
    on_ready: impl FnOnce(),
    mut on_sample: impl FnMut(&InputSample),
) -> Result<(), Error> {
    let presentation = bind_presentation(client)?;
    client.listen_to_keyboard()?;
    let window = client.open_toplevel(
        "crowbar-probe latency input",
        "org.crowbaros.ProbeLatency",
        config.size,
        0xff22_6699,
    )?;
    let buf_a = client.shm_buffer(config.size, 0xff22_6699)?;
    let buf_b = client.shm_buffer(config.size, 0xffcc_6633)?;
    let (dw, dh) = config.effective_damage();
    wait_for_keyboard_enter(client, window.surface)?;
    on_ready();

    let mut submitted: usize = 0;
    let mut completed: usize = 0;
    let mut in_flight: HashMap<u32, PendingInput> = HashMap::new();

    while completed < config.count {
        if client.events.is_empty() {
            if let Some(error) = &client.error {
                return Err(error.clone().into());
            }
            if client.is_eof() {
                return Err(format!(
                    "the compositor closed the connection after {completed} of {} key presses",
                    config.count
                )
                .into());
            }
            if in_flight
                .values()
                .any(|pending| pending.submitted_at.elapsed() > PATIENCE)
            {
                return Err("timed out waiting for key press presentation".into());
            }
            client.wait_for_events(Duration::from_millis(100))?;
        }
        let heard_ns = monotonic_ns();

        while let Some(event) = client.events.pop_front() {
            match (event.interface, event.name, event.args.as_slice()) {
                ("wl_keyboard", "key", [_, _, Arg::Uint(key), Arg::Uint(state)])
                    if *state == wl_keyboard::key_state::PRESSED && submitted < config.count =>
                {
                    let key = *key;
                    if !config.work.is_zero() {
                        std::thread::sleep(config.work);
                    }
                    let buf = if submitted.is_multiple_of(2) { &buf_a } else { &buf_b };
                    let fb = client.new_id(wp_presentation_feedback::NAME);
                    client.queue(
                        presentation,
                        wp_presentation::Request::Feedback {
                            surface: ObjectId(window.surface),
                            callback: fb,
                        },
                    )?;
                    client.queue(
                        window.surface,
                        wl_surface::Request::Attach {
                            buffer: Some(ObjectId(buf.buffer)),
                            x: 0,
                            y: 0,
                        },
                    )?;
                    client.queue(
                        window.surface,
                        wl_surface::Request::DamageBuffer {
                            x: 0,
                            y: 0,
                            width: dw,
                            height: dh,
                        },
                    )?;
                    client.queue(window.surface, wl_surface::Request::Commit)?;
                    let commit_ns = monotonic_ns();
                    client.flush()?;
                    in_flight.insert(
                        fb.0,
                        PendingInput {
                            press: submitted,
                            key,
                            heard_ns,
                            commit_ns,
                            submitted_at: Instant::now(),
                        },
                    );
                    submitted += 1;
                }
                ("wp_presentation_feedback", "presented", args) => {
                    if let (Some(pi), Some((presented_ns, refresh_ns, seq, flags))) =
                        (in_flight.remove(&event.object), decode_presented(args))
                    {
                        let sample = InputSample {
                            press: pi.press,
                            key: pi.key,
                            heard_ns: pi.heard_ns,
                            commit_ns: pi.commit_ns,
                            presented_ns: Some(presented_ns),
                            refresh_ns,
                            seq,
                            flags,
                        };
                        writeln!(
                            out,
                            "press={} key={} heard_ns={} commit_ns={} presented_ns={} refresh_ns={} seq={} flags={}",
                            sample.press,
                            sample.key,
                            sample.heard_ns,
                            sample.commit_ns,
                            presented_ns,
                            sample.refresh_ns,
                            sample.seq,
                            sample.flags,
                        )?;
                        out.flush()?;
                        on_sample(&sample);
                        completed += 1;
                    }
                }
                ("wp_presentation_feedback", "discarded", _) => {
                    if let Some(pi) = in_flight.remove(&event.object) {
                        let sample = InputSample {
                            press: pi.press,
                            key: pi.key,
                            heard_ns: pi.heard_ns,
                            commit_ns: pi.commit_ns,
                            presented_ns: None,
                            refresh_ns: 0,
                            seq: 0,
                            flags: 0,
                        };
                        writeln!(
                            out,
                            "press={} key={} heard_ns={} commit_ns={} discarded=1",
                            sample.press, sample.key, sample.heard_ns, sample.commit_ns,
                        )?;
                        out.flush()?;
                        on_sample(&sample);
                        completed += 1;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Runs [`run_input_streaming`] and returns every recorded [`InputSample`].
pub fn run_input(
    client: &mut Client,
    config: &LatencyConfig,
    out: &mut dyn Write,
    on_ready: impl FnOnce(),
) -> Result<Vec<InputSample>, Error> {
    let mut samples = Vec::with_capacity(config.count);
    run_input_streaming(client, config, out, on_ready, |sample| samples.push(*sample))?;
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_defaults_and_all_flags() {
        let (mode, cfg) = parse_cli(&args(&["frames"])).unwrap();
        assert_eq!(mode, LatencyMode::Frames);
        assert_eq!(cfg.count, 300);
        assert_eq!(cfg.size, (480, 320));
        assert_eq!(cfg.damage, None);
        assert_eq!(cfg.work, Duration::ZERO);

        let (mode, cfg) = parse_cli(&args(&[
            "input",
            "--count",
            "80",
            "--size",
            "1280x880",
            "--damage",
            "2x40",
            "--work-ms",
            "4.5",
        ]))
        .unwrap();
        assert_eq!(mode, LatencyMode::Input);
        assert_eq!(cfg.count, 80);
        assert_eq!(cfg.size, (1280, 880));
        assert_eq!(cfg.damage, Some((2, 40)));
        assert_eq!(cfg.work, Duration::from_micros(4500));
    }

    #[test]
    fn rejects_invalid_arguments() {
        assert!(parse_cli(&args(&[])).is_err());
        assert!(parse_cli(&args(&["other"])).is_err());
        assert!(parse_cli(&args(&["frames", "--count", "0"])).is_err());
        assert!(parse_cli(&args(&["frames", "--size", "0x100"])).is_err());
        assert!(parse_cli(&args(&["frames", "--damage", "bad"])).is_err());
        assert!(parse_cli(&args(&["frames", "--work-ms", "-1"])).is_err());
        assert!(parse_cli(&args(&["frames", "--work-ms", "1e300"])).is_err());
        assert!(parse_cli(&args(&["frames", "--work-ms", "inf"])).is_err());
        assert!(parse_cli(&args(&["frames", "--work-ms", "NaN"])).is_err());
        assert!(parse_cli(&args(&["frames", "--unknown"])).is_err());
    }
}
