//! A test backend with no rendering and a simulated periodic vertical blank.
//!
//! A periodic `timerfd` blanks every refresh period on a fixed schedule from
//! when it was armed (`arm_ns + k * period`). Draws with scene damage spin for
//! a configured draw cost and return [`Drawn::Flip`]. Moving the pointer with
//! no other scene change submits a cursor-only flip without spinning, matching
//! a display with a cursor plane. At each scheduled blank, pending flips
//! submitted on or before that blank complete via [`State::frame_shown_at`]
//! with [`Shown::flip`] stamped at the scheduled blank time; a draw that
//! finished after a missed blank completes on the next scheduled blank.

use std::{
    collections::HashMap,
    io,
    os::fd::{AsFd, OwnedFd},
    rc::Rc,
    time::{Duration, Instant},
};

use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, Timespec};

use crate::{
    State,
    cursor::PointerImage,
    model::damage::DamageTracker,
    presentation::Shown,
    state::{Backend, Drawn},
    xcursor::CursorImage,
};

const SOURCE_VBLANK: u64 = 1;

type CursorShown = (Rc<CursorImage>, (i32, i32));

#[derive(Default)]
struct OutputState {
    damage: DamageTracker,
    cursor: Option<CursorShown>,
    flip_pending_ns: Option<u64>,
}

/// Test backend that simulates page flips paced by a periodic vertical blank.
pub struct Vblank {
    timer: OwnedFd,
    arm_ns: u64,
    period_ns: u64,
    ticks: u64,
    sequence: u32,
    draw_cost: Duration,
    outputs: HashMap<u64, OutputState>,
}

impl Vblank {
    /// Installs a simulated-vblank backend on `state` with refresh rate
    /// `refresh_mhz` (in millihertz) and simulated GPU `draw_cost`.
    pub fn init(state: &mut State, refresh_mhz: i32, draw_cost: Duration) -> io::Result<()> {
        let timer = rustix::time::timerfd_create(
            TimerfdClockId::Monotonic,
            TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK,
        )?;
        let period_ns = period_from_mhz(refresh_mhz);
        let arm_ns = monotonic_ns();
        arm_periodic(&timer, arm_ns, period_ns)?;
        state.watch(timer.as_fd(), SOURCE_VBLANK)?;
        let backend = Self {
            timer,
            arm_ns,
            period_ns,
            ticks: 0,
            sequence: 0,
            draw_cost,
            outputs: HashMap::new(),
        };
        state.set_backend(backend);
        Ok(())
    }
}

impl Backend for Vblank {
    fn set_mode(&mut self, state: &mut State, output: u64, mode: (i32, i32, i32)) -> Result<(), String> {
        let period_ns = period_from_mhz(mode.2);
        let arm_ns = monotonic_ns();
        arm_periodic(&self.timer, arm_ns, period_ns).map_err(|err| err.to_string())?;
        self.arm_ns = arm_ns;
        self.period_ns = period_ns;
        self.ticks = 0;
        state.set_output_mode(output, mode);
        Ok(())
    }

    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        if self
            .outputs
            .get(&output)
            .is_some_and(|entry| entry.flip_pending_ns.is_some())
        {
            return Drawn::Nothing;
        }
        let pointer = state.pointer_image(output);
        let on_plane: Option<Option<CursorShown>> = match pointer {
            PointerImage::Own { cursor, at } => Some(Some((cursor, at))),
            PointerImage::None => Some(None),
            PointerImage::Composited => None,
        };
        let scene = if on_plane.is_some() {
            state.scene(output)
        } else {
            state.scene_with_cursor(output)
        };
        let Some(scene) = scene else {
            return Drawn::Nothing;
        };
        let entry = self.outputs.entry(output).or_default();
        let scene_changed = entry.damage.changes(state, &scene);
        if scene_changed {
            entry.damage.damage(state, &scene, 1);
        }
        let wanted = on_plane.flatten();
        let cursor_changed = !cursor_matches(entry.cursor.as_ref(), wanted.as_ref());
        if !scene_changed && !cursor_changed {
            return Drawn::Nothing;
        }
        if scene_changed {
            spin(self.draw_cost);
        }
        entry.cursor = wanted;
        entry.flip_pending_ns = Some(monotonic_ns());
        Drawn::Flip
    }

    fn ready(&mut self, state: &mut State, source: u64) {
        if source != SOURCE_VBLANK {
            return;
        }
        let mut buf = [0u8; 8];
        match rustix::io::read(&self.timer, &mut buf) {
            Ok(8) => {}
            Ok(_) | Err(_) => return,
        }
        let expirations = u64::from_ne_bytes(buf);
        if expirations == 0 {
            return;
        }
        self.ticks = self.ticks.saturating_add(expirations);
        self.sequence = self.sequence.wrapping_add(expirations as u32).max(1);
        let blank_ns = self.arm_ns.saturating_add(self.ticks.saturating_mul(self.period_ns));
        let mut completed: Vec<u64> = Vec::new();
        for (&output, entry) in &mut self.outputs {
            if let Some(submitted_ns) = entry.flip_pending_ns
                && submitted_ns <= blank_ns
            {
                entry.flip_pending_ns = None;
                completed.push(output);
            }
        }
        if completed.is_empty() {
            return;
        }
        completed.sort_unstable();
        let seconds = u32::try_from(blank_ns / 1_000_000_000).unwrap_or(u32::MAX);
        let microseconds = ((blank_ns % 1_000_000_000) / 1_000) as u32;
        let shown = Shown::flip(seconds, microseconds, self.sequence);
        for output in completed {
            state.frame_shown_at(output, shown, true);
        }
    }
}

fn period_from_mhz(refresh_mhz: i32) -> u64 {
    let mhz = u64::from(refresh_mhz.max(1_000) as u32);
    (1_000_000_000_000u64 / mhz).max(1)
}

fn timespec_from_ns(ns: u64) -> Timespec {
    Timespec {
        tv_sec: (ns / 1_000_000_000) as _,
        tv_nsec: (ns % 1_000_000_000) as _,
    }
}

fn arm_periodic(timer: &OwnedFd, arm_ns: u64, period_ns: u64) -> io::Result<()> {
    let first = arm_ns.saturating_add(period_ns);
    let spec = Itimerspec {
        it_interval: timespec_from_ns(period_ns),
        it_value: timespec_from_ns(first),
    };
    rustix::time::timerfd_settime(timer, TimerfdTimerFlags::ABSTIME, &spec)?;
    Ok(())
}

fn monotonic_ns() -> u64 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
    let nsec = u64::try_from(ts.tv_nsec).unwrap_or(0);
    secs.saturating_mul(1_000_000_000).saturating_add(nsec)
}

fn cursor_matches(current: Option<&CursorShown>, wanted: Option<&CursorShown>) -> bool {
    match (current, wanted) {
        (None, None) => true,
        (Some((a, pos_a)), Some((b, pos_b))) => Rc::ptr_eq(a, b) && pos_a == pos_b,
        _ => false,
    }
}

fn spin(duration: Duration) {
    if duration.is_zero() {
        return;
    }
    let until = Instant::now() + duration;
    while Instant::now() < until {
        std::hint::spin_loop();
    }
}
