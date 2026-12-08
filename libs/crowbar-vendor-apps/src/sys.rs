//! What the installer asks of the kernel that safe Rust has no call for: a
//! hook that runs in a step's process between fork and exec, and the
//! handlers of the signals that stop the installing program while a step
//! runs.

use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicI32, Ordering};

use rustix::process::{Pid, Signal};

/// Has the kernel kill `command`'s process when this one ends, and ends it
/// at once where this one ended before the hook ran.
pub(crate) fn end_with_this_process(command: &mut Command) {
    let parent = Pid::from_raw(std::process::id() as i32);
    // SAFETY: prctl(2), getppid(2), and _exit(2) are async-signal-safe between fork and exec.
    unsafe {
        command.pre_exec(move || {
            let _ = rustix::process::set_parent_process_death_signal(Some(Signal::KILL));
            if rustix::process::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        });
    }
}

/// The process group the step runs in, while it runs, for the handler of
/// a signal that stops the installing program. 0 when no step runs.
static STEP_GROUP: AtomicI32 = AtomicI32::new(0);

/// Stops the step, and all it started, with the installing program. The next run
/// undoes what it made, from the install's journal.
extern "C" fn stop_step(signal: libc::c_int) {
    let group = STEP_GROUP.load(Ordering::SeqCst);
    if group > 0
        && let Some(group) = Pid::from_raw(group)
    {
        let _ = rustix::process::kill_process_group(group, Signal::KILL);
    }
    // SAFETY: signal(2) and raise(3) are async-signal-safe in a signal handler.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

const STOPPING: [libc::c_int; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// Whether this process ignores `signal`.
fn ignored(signal: libc::c_int) -> bool {
    // SAFETY: zeroed sigaction is valid; null newact only queries the current action.
    unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut current) == 0 && current.sa_sigaction == libc::SIG_IGN
    }
}

/// The handlers that the signals which stop the installing program had before a
/// step ran.
pub(crate) struct StopSignals {
    replaced: Vec<(libc::c_int, libc::sigaction)>,
}

impl StopSignals {
    /// Has Ctrl-C, a hang-up, and SIGTERM stop the step's group with
    /// the installing program, but one of them that this process ignores.
    pub(crate) fn take() -> Self {
        // Preserve ignored signals (e.g. nohup SIGHUP); use sigaction so in-process callers keep flags/masks.
        // SAFETY: an all-zero sigaction is a valid value.
        let mut new_action: libc::sigaction = unsafe { std::mem::zeroed() };
        new_action.sa_sigaction = stop_step as extern "C" fn(libc::c_int) as libc::sighandler_t;
        let mut replaced: Vec<(libc::c_int, libc::sigaction)> = Vec::new();
        for signal in STOPPING {
            if ignored(signal) {
                continue;
            }
            // SAFETY: an all-zero sigaction is a valid value to be filled in.
            let mut old_action: libc::sigaction = unsafe { std::mem::zeroed() };
            // SAFETY: `stop_step` does only async-signal-safe atomic/kill operations.
            if unsafe { libc::sigaction(signal, &new_action, &mut old_action) } == 0 {
                replaced.push((signal, old_action));
            }
        }
        Self { replaced }
    }

    /// Names the group a stopping signal stops.
    pub(crate) fn stop_group(&self, group: i32) {
        STEP_GROUP.store(group, Ordering::SeqCst);
    }

    /// Puts each handler back as it was, with no group left to stop.
    pub(crate) fn put_back(&self) {
        for &(signal, ref was) in &self.replaced {
            // SAFETY: restores the exact sigaction saved before the step ran.
            unsafe { libc::sigaction(signal, was, std::ptr::null_mut()) };
        }
        STEP_GROUP.store(0, Ordering::SeqCst);
    }
}

/// Ends the process at once with `code`, as a kill would: no destructor
/// runs.
#[cfg(feature = "test-stop-points")]
pub(crate) fn exit_at_once(code: i32) -> ! {
    // SAFETY: _exit(2) ends the process at once, as a kill does.
    unsafe { libc::_exit(code) }
}
