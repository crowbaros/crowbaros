//! The real shell, run against this compositor, while its only output goes
//! away and comes back, unlocked (#271) and locked.
//!
//! The shell's binary needs a GPU with Vulkan, which CI has not, so this runs
//! only when `CROWBAR_SHELL` names the binary. From `compositor/`:
//!
//! ```sh
//! (cd .. && python3 third_party/gpui/packaging/prepare-gpui.py && cargo build -p crowbaros-shell)
//! CROWBAR_SHELL=$PWD/../target/debug/crowbaros-shell \
//!     cargo test --test shell_outputs
//! ```
//!
//! On an NVIDIA GPU, a shell without the fix panics in GPUI's Vulkan backend
//! when the output goes away, as it did on real hardware.

mod common;

use std::{
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

use common::{Compositor, OUTPUT_SIZE, own_uid};

const KEY_A: u32 = 30;

/// Starts the shell as its service does: with a connection to the shell's
/// socket in `WAYLAND_SOCKET` and one to the control channel in
/// `CROWBAR_SHELL_CONTROL_FD`. What it says goes to `log`.
fn start_shell(compositor: &Compositor, binary: &str, log: &Path) -> Child {
    let wayland = UnixStream::connect(&compositor.parts.shell.socket).unwrap();
    let control = UnixStream::connect(compositor.dir.join("control")).unwrap();
    for fd in [&wayland, &control] {
        rustix::io::fcntl_setfd(fd, rustix::io::FdFlags::empty()).unwrap();
    }
    Command::new(binary)
        .env("WAYLAND_SOCKET", wayland.as_raw_fd().to_string())
        .env("CROWBAR_SHELL_CONTROL_FD", control.as_raw_fd().to_string())
        // GPUI picks its Wayland backend by WAYLAND_DISPLAY while connecting via WAYLAND_SOCKET.
        .env("WAYLAND_DISPLAY", "wayland-unused")
        .env("XDG_RUNTIME_DIR", &compositor.dir)
        .env("CROWBAR_UNLOCK_SOCKET", compositor.dir.join("unlock"))
        .env("RUST_LOG", "crowbaros_shell=info")
        .env("RUST_BACKTRACE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(log).unwrap())
        .spawn()
        .unwrap()
}

fn layers(compositor: &Compositor) -> usize {
    compositor.with(|state| {
        if state.outputs().is_empty() {
            return 0;
        }
        state.layer_rects_by_namespace().len()
    })
}

/// Waits for `probe`, and fails with the shell's log if it never holds or
/// the shell stops first.
fn wait_for(what: &str, shell: &mut Child, log: &Path, mut probe: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !probe() {
        let stopped = shell.try_wait().unwrap();
        assert!(
            stopped.is_none() && Instant::now() <= deadline,
            "{what} never happened; the shell {}:\n{}",
            stopped.map_or("is still running".into(), |status| format!("stopped: {status}")),
            std::fs::read_to_string(log).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn stops_within(shell: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(status) = shell.try_wait().unwrap() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

#[test]
fn the_shell_waits_for_an_output_and_draws_again_on_it() {
    let Ok(binary) = std::env::var("CROWBAR_SHELL") else {
        fulcrum_sys::skip::skipped("CROWBAR_SHELL does not name the shell's binary");
        return;
    };
    // 1.5x scale triggers GPUI's scale-drop resize path when the output is removed.
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        let output = state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_output_scale(output, 180).unwrap();
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let first_log = compositor.dir.join("shell-1.log");
    let mut shell = start_shell(&compositor, &binary, &first_log);
    wait_for("the shell's three layers", &mut shell, &first_log, || {
        layers(&compositor) == 3
    });

    let number = compositor.with(|state| state.outputs()[0].number);
    compositor.with(move |state| state.remove_output(number));
    let status = stops_within(&mut shell, Duration::from_secs(10));
    if status.is_none() {
        let _ = shell.kill();
    }
    let said = std::fs::read_to_string(&first_log).unwrap();
    assert!(!said.contains("panicked"), "the shell panicked:\n{said}");
    assert!(
        status.is_some_and(|status| status.success()),
        "the shell did not stop cleanly once its layers were closed ({status:?}):\n{said}"
    );

    let second_log = compositor.dir.join("shell-2.log");
    let mut shell = start_shell(&compositor, &binary, &second_log);
    let stopped = stops_within(&mut shell, Duration::from_secs(3));
    let said = std::fs::read_to_string(&second_log).unwrap();
    assert!(
        stopped.is_none(),
        "the shell stopped with no output ({stopped:?}):\n{said}"
    );
    assert!(said.contains("SHELL waits for a display"), "{said}");
    let made = compositor.with(|state| state.layer_rects_by_namespace().len());
    assert_eq!(made, 0, "the shell made layers with no output");

    compositor.with(|state| {
        let output = state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_output_scale(output, 180).unwrap();
    });
    wait_for("the shell's layers on the output", &mut shell, &second_log, || {
        layers(&compositor) == 3
    });
    let _ = shell.kill();
    let _ = shell.wait();
}

fn lock_surfaces(compositor: &Compositor) -> usize {
    compositor.with(|state| {
        let layers = state.layer_rects_by_namespace();
        layers.iter().filter(|(name, _)| name == "crowbaros-lock").count()
    })
}

fn start_locked(binary: &str) -> (Compositor, Child, PathBuf) {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(crowbar_compositor::backend::headless::Headless::default());
    });
    let log = compositor.dir.join("shell.log");
    let mut shell = start_shell(&compositor, binary, &log);
    wait_for("the shell's three layers", &mut shell, &log, || {
        layers(&compositor) == 3
    });
    compositor.with(|state| state.lock("the test"));
    wait_for("the lock screen", &mut shell, &log, || lock_surfaces(&compositor) == 1);
    compositor.wait_until_still();
    (compositor, shell, log)
}

fn assert_stops_cleanly(shell: &mut Child, log: &Path, when: &str) {
    let status = stops_within(shell, Duration::from_secs(10));
    if status.is_none() {
        let _ = shell.kill();
    }
    let said = std::fs::read_to_string(log).unwrap();
    assert!(
        status.is_some_and(|status| status.success()),
        "the shell did not stop cleanly {when} ({status:?}):\n{said}"
    );
}

#[test]
fn a_locked_shell_with_nothing_typed_starts_again_as_its_last_output_goes() {
    let Ok(binary) = std::env::var("CROWBAR_SHELL") else {
        fulcrum_sys::skip::skipped("CROWBAR_SHELL does not name the shell's binary");
        return;
    };
    let (compositor, mut shell, log) = start_locked(&binary);
    let number = compositor.with(|state| state.outputs()[0].number);
    compositor.with(move |state| state.remove_output(number));
    assert_stops_cleanly(&mut shell, &log, "once its last output went");
}

#[test]
fn a_locked_shell_keeps_what_was_typed_without_an_output_and_starts_again_after_unlock() {
    let Ok(binary) = std::env::var("CROWBAR_SHELL") else {
        fulcrum_sys::skip::skipped("CROWBAR_SHELL does not name the shell's binary");
        return;
    };
    let (compositor, mut shell, log) = start_locked(&binary);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    compositor.wait_until_still();

    let number = compositor.with(|state| state.outputs()[0].number);
    compositor.with(move |state| state.remove_output(number));
    let stopped = stops_within(&mut shell, Duration::from_secs(2));
    let said = std::fs::read_to_string(&log).unwrap();
    assert!(
        stopped.is_none(),
        "the locked shell stopped with no output ({stopped:?}):\n{said}"
    );
    compositor.with(|state| {
        state.add_output("TEST-2", OUTPUT_SIZE, 60_000);
        state.add_output("TEST-3", OUTPUT_SIZE, 60_000);
    });
    wait_for("the lock screen on both outputs", &mut shell, &log, || {
        lock_surfaces(&compositor) == 2
    });

    compositor.with(crowbar_compositor::State::unlock);
    assert_stops_cleanly(&mut shell, &log, "after unlock");
}
