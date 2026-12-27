//! Runs the compositor inside the test process, on a thread of its own, and
//! hands out real client connections to it.
//!
//! Clients connect the ways the compositor allows, each at the socket made
//! for it. There is no other way in to give a test.
#![allow(dead_code, reason = "not all integration binaries use every helper")]

pub(crate) mod agent_ops;
pub(crate) mod capture;
pub(crate) mod contract;
pub(crate) mod control;
pub(crate) mod dice;
pub(crate) mod json;
pub(crate) mod trees;
pub(crate) mod windows;

use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};

use crowbar_compositor::{
    State,
    connections::{TrustedPart, TrustedParts},
    event_loop::Remote,
};
use crowbar_probe::{self as probe, Client};

/// The `dev_t` the test compositor names as its GPU: `/dev/dri/renderD128`,
/// major 226 and minor 128.
pub(crate) const TEST_DEVICE: u64 = (226 << 8) | 128;

/// The test output.
pub(crate) const OUTPUT_SIZE: (i32, i32) = (1280, 800);
/// The longest a test waits for something that must come.
pub(crate) const WAIT: std::time::Duration = std::time::Duration::from_secs(20);
/// One frame on the test output, which runs at 60 Hz.
pub(crate) const FRAME: std::time::Duration = std::time::Duration::from_millis(17);

pub(crate) struct Compositor {
    /// A directory of this compositor's own. It holds the shell's socket,
    /// the apps' socket, and the control channel's.
    pub dir: PathBuf,
    pub parts: TrustedParts,
    remote: Remote<State>,
    thread: Option<JoinHandle<()>>,
}

/// This process's user ID. In a test it plays the shell and the person.
pub(crate) fn own_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// A user ID that no process in the tests has.
pub(crate) fn another_uid() -> u32 {
    own_uid().wrapping_add(1)
}

/// The directory `XDG_RUNTIME_DIR` names for this process: where a compositor
/// with a public socket would put it. The tests leave it empty.
#[expect(
    unsafe_code,
    reason = "XDG_RUNTIME_DIR is set once for the test process, before any compositor thread starts"
)]
pub(crate) fn runtime_dir() -> PathBuf {
    static SET: OnceLock<PathBuf> = OnceLock::new();
    let dir = SET.get_or_init(|| {
        let dir = base_dir().join("runtime");
        // Safety: set once, before any compositor thread starts.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };
        dir
    });
    std::fs::create_dir_all(dir).unwrap();
    dir.clone()
}

fn base_dir() -> PathBuf {
    std::env::temp_dir().join(format!("fulcrum-test-{}", std::process::id()))
}

/// How many compositors of this process are running. The last one to stop
/// removes the process's directory.
static RUNNING: Mutex<u32> = Mutex::new(0);

impl Compositor {
    /// A compositor that takes this process for both the shell and the
    /// person.
    pub(crate) fn start() -> Self {
        Self::start_trusting(own_uid(), own_uid())
    }

    /// A compositor that takes these user IDs for the shell and the person.
    pub(crate) fn start_trusting(shell_uid: u32, apps_uid: u32) -> Self {
        Self::start_with(shell_uid, apps_uid, |state| {
            state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
            state.set_backend(crowbar_compositor::backend::headless::Headless::default());
        })
    }

    /// A compositor whose outputs and backend `setup` gives it.
    pub(crate) fn start_with(shell_uid: u32, apps_uid: u32, setup: impl FnOnce(&mut State) + Send + 'static) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = base_dir().join(format!("compositor-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
        {
            let mut running = RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            *running += 1;
            runtime_dir();
            std::fs::create_dir_all(&dir).unwrap();
        }
        let parts = TrustedParts {
            shell: TrustedPart {
                socket: dir.join("shell"),
                uid: shell_uid,
            },
            apps: TrustedPart {
                socket: dir.join("apps"),
                uid: apps_uid,
            },
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let listen_on = parts.clone();
        let control_socket = dir.join("control");
        let agent_wayland_socket = dir.join("agent-wl");
        let person_actions_socket = dir.join("actions");
        let recorder_socket = dir.join("recorder");
        let thread = std::thread::spawn(move || {
            // The tests provoke refusals on purpose; their warnings are noise.
            crowbar_compositor::log::set_level(crowbar_compositor::log::Level::Error);
            let mut state = State::new().unwrap();
            setup(&mut state);
            state.offer_dmabuf(TEST_DEVICE);
            state.listen(&listen_on).unwrap();
            state.listen_for_control(&control_socket, listen_on.shell.uid).unwrap();
            state
                .listen_for_agent_wayland(&agent_wayland_socket, listen_on.apps.uid)
                .unwrap();
            state
                .listen_for_person_actions(&person_actions_socket, listen_on.apps.uid)
                .unwrap();
            state.listen_for_recorder(&recorder_socket, listen_on.apps.uid).unwrap();
            ready_tx.send(state.remote()).unwrap();
            state.run().unwrap();
        });
        let remote = ready_rx.recv().unwrap();
        Compositor {
            dir,
            parts,
            remote,
            thread: Some(thread),
        }
    }

    /// Runs `f` on the compositor thread and returns its result.
    pub(crate) fn with<T: Send + 'static>(&self, f: impl FnOnce(&mut State) -> T + Send + 'static) -> T {
        let (tx, rx) = mpsc::channel();
        self.remote.send(Box::new(move |state| {
            let _ = tx.send(f(state));
        }));
        rx.recv().unwrap()
    }

    /// Connects to the shell's socket.
    pub(crate) fn try_shell(&self) -> Result<Client, probe::Error> {
        Client::connect(&self.parts.shell.socket)
    }

    /// The shell: a client of the shell's socket.
    pub(crate) fn shell(&self) -> Client {
        self.try_shell().expect("the compositor refused the shell")
    }

    /// Connects to the apps' socket.
    pub(crate) fn try_app(&self) -> Result<Client, probe::Error> {
        Client::connect(&self.parts.apps.socket)
    }

    /// An app: a client of the apps' socket.
    pub(crate) fn app(&self) -> Client {
        self.try_app().expect("the compositor refused an app")
    }

    /// Path of Lever's Wayland manager socket.
    pub(crate) fn agent_wayland_socket(&self) -> PathBuf {
        self.dir.join("agent-wl")
    }

    /// Path of the person's actions socket.
    pub(crate) fn person_actions_socket(&self) -> PathBuf {
        self.dir.join("actions")
    }

    /// Path of the recorder's socket.
    pub(crate) fn recorder_socket(&self) -> PathBuf {
        self.dir.join("recorder")
    }

    /// Connects the person's recorder to `--recorder-socket`.
    pub(crate) fn recorder(&self) -> capture::RecorderWayland {
        capture::RecorderWayland::connect(&self.recorder_socket()).expect("the compositor refused the recorder")
    }

    /// Connects Lever's Wayland manager client to `--agent-wayland-socket`.
    pub(crate) fn lever_wayland(&self) -> capture::LeverWayland {
        capture::LeverWayland::connect(&self.agent_wayland_socket())
            .expect("the compositor refused Lever's Wayland manager client")
    }

    /// How many clients the compositor holds.
    pub(crate) fn client_count(&self) -> usize {
        self.with(|state| state.client_count())
    }

    /// Frames that reached the display, and times the compositor looked for
    /// something to draw.
    pub(crate) fn drawing(&self) -> (u64, u64) {
        self.with(|state| state.drawing())
    }

    /// Waits until the compositor has stopped drawing: no frame and no look
    /// for one in several frame times. A compositor that never stops fails
    /// the test.
    pub(crate) fn wait_until_still(&self) -> (u64, u64) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let before = self.drawing();
            std::thread::sleep(FRAME * 6);
            if self.drawing() == before {
                return before;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the compositor is still drawing after ten seconds with nothing changing"
            );
        }
    }

    /// The pointer moves to a place on the desktop.
    pub(crate) fn pointer(&self, x: i32, y: i32) {
        self.with(move |state| state.pointer_moved(f64::from(x), f64::from(y)));
    }

    /// A key goes down or up on the compositor's keyboard. `evdev` is the
    /// `KEY_*` code from `linux/input-event-codes.h`.
    pub(crate) fn key(&self, evdev: u32, pressed: bool) {
        self.with(move |state| state.handle_key(evdev, pressed, 0));
    }

    /// The keys go down in order and come up in reverse, as a person
    /// presses a chord such as Super+Shift+1.
    pub(crate) fn chord(&self, keys: &[u32]) {
        for key in keys {
            self.key(*key, true);
        }
        for key in keys.iter().rev() {
            self.key(*key, false);
        }
    }

    /// The pointer moves to a place on the desktop, and its left button is
    /// pressed and let go.
    pub(crate) fn click(&self, x: i32, y: i32) {
        const BTN_LEFT: u32 = 0x110;
        self.pointer(x, y);
        self.with(|state| {
            state.pointer_button(BTN_LEFT, true, 0);
            state.pointer_button(BTN_LEFT, false, 0);
        });
    }

    /// What an output shows now, drawn by the CPU renderer.
    pub(crate) fn screen(&self, output: usize) -> crowbar_compositor::image::Image {
        self.with(move |state| {
            let number = state.outputs()[output].number;
            state.render_output(number).unwrap()
        })
    }
}

/// The keys a client heard go down or up since it was last asked.
pub(crate) fn keys_heard(client: &mut Client) -> Vec<u32> {
    client.roundtrip().unwrap();
    client
        .take_keys()
        .unwrap()
        .into_iter()
        .filter_map(|event| match event {
            probe::KeyEvent::Key { key, .. } => Some(key),
            _ => None,
        })
        .collect()
}

/// Connects to a socket by its path, as a program that found it would.
pub(crate) fn connect(path: &Path) -> Result<Client, probe::Error> {
    Client::connect(path)
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.remote.send(Box::new(crowbar_compositor::State::stop));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        // Recover poisoned lock so a panicked test still decrements RUNNING.
        let mut running = RUNNING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *running -= 1;
        if *running == 0 {
            let _ = std::fs::remove_dir_all(base_dir());
        }
    }
}
