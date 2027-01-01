//! The line the compositor logs for the checks that run it: commits by
//! window and layer, and frames drawn.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::common;

use common::{Compositor, OUTPUT_SIZE, own_uid};
use crowbar_compositor::{
    State,
    backend::{Backend, Drawn, headless::Headless},
};
use crowbar_probe::LayerRequest;
use fulcrum_wire::{
    ObjectId,
    protocol::{
        wayland::wl_surface,
        wlr_layer_shell_unstable_v1::{
            zwlr_layer_shell_v1,
            zwlr_layer_surface_v1::{
                self,
                anchor::{LEFT, RIGHT, TOP},
            },
        },
    },
};

#[test]
fn the_report_counts_commits_by_window_and_layer_and_the_frames_drawn() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-bar",
                layer: 2,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 44),
                exclusive_zone: 44,
                keyboard: 0,
            },
            0xff20_4060,
        )
        .unwrap();
    let mut client = compositor.app();
    let window = client
        .open_toplevel("app", "com.crowbaros.StudioSettings", (100, 60), 0xffff_ffff)
        .unwrap();
    client.redraw(&window, (100, 60), 0xff00_0000).unwrap();
    compositor.wait_until_still();

    let reports = compositor.with(|state| {
        let last = state.commit_report();
        let mut reports = state.commit_reports();
        reports.push(last);
        reports
    });

    // Format consumed by the lab desktop check.
    assert!(
        reports.iter().all(|report| report.starts_with("commits so far: ")),
        "{reports:?}"
    );
    for total in ["layer crowbaros-bar: 2", " com.crowbaros.StudioSettings: 2"] {
        assert_eq!(
            reports.iter().filter(|report| report.contains(total)).count(),
            1,
            "{total} in {reports:?}"
        );
    }
    let frames: u64 = reports
        .last()
        .unwrap()
        .rsplit("frames=")
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(frames >= 1, "{reports:?}");

    let quiet = compositor.with(State::commit_report);
    assert_eq!(quiet, format!("commits so far: frames={frames}"));
}

/// After the workspaces change, the time until each layer draws is kept and
/// logged, so the desktop check can tell how soon the bar shows the change.
/// A commit that changes nothing, as for a frame callback alone, is not it.
#[test]
fn the_time_from_a_workspace_change_to_a_layers_next_drawing_is_kept() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    let bar = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-bar",
                layer: 2,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 44),
                exclusive_zone: 44,
                keyboard: 0,
            },
            0xff20_4060,
        )
        .unwrap();
    compositor.wait_until_still();
    assert!(
        compositor
            .with(|state| state.drawn_since_workspaces_changed())
            .is_empty()
    );

    compositor.with(|state| state.show_workspace(2));
    shell.commit_unchanged(bar.surface).unwrap();
    shell.roundtrip().unwrap();
    assert!(
        compositor
            .with(|state| state.drawn_since_workspaces_changed())
            .is_empty(),
        "a commit that changed nothing counted"
    );

    let size = (bar.size.0 as i32, bar.size.1 as i32);
    let buffer = shell.shm_buffer(size, 0xff40_8020).unwrap();
    shell.show(bar.surface, Some(&buffer)).unwrap();
    shell.roundtrip().unwrap();
    shell.show(bar.surface, Some(&buffer)).unwrap();
    shell.roundtrip().unwrap();

    let drawn = compositor.with(|state| state.drawn_since_workspaces_changed());
    assert_eq!(drawn.len(), 1, "once for the change: {drawn:?}");
    assert_eq!(drawn[0].0, "layer crowbaros-bar");
    assert!(drawn[0].1 < std::time::Duration::from_secs(5), "{drawn:?}");
}

#[derive(Clone, Default)]
struct FlipBackend {
    inner: Arc<Mutex<FlipState>>,
}

#[derive(Default)]
struct FlipState {
    headless: Headless,
    pending: Vec<u64>,
}

impl Backend for FlipBackend {
    fn draw(&mut self, state: &State, output: u64) -> Drawn {
        let mut inner = self.inner.lock().unwrap();
        match inner.headless.draw(state, output) {
            Drawn::Nothing => Drawn::Nothing,
            Drawn::Sent | Drawn::Flip | Drawn::CursorFlip => {
                if !inner.pending.contains(&output) {
                    inner.pending.push(output);
                }
                Drawn::Flip
            }
        }
    }
}

impl FlipBackend {
    fn flip_all(&self, compositor: &Compositor) -> usize {
        let inner = self.inner.clone();
        compositor.with(move |state| {
            let pending = std::mem::take(&mut inner.lock().unwrap().pending);
            let count = pending.len();
            for output in pending {
                state.frame_shown(output);
            }
            count
        })
    }

    fn cancel_all(&self, compositor: &Compositor) -> usize {
        let inner = self.inner.clone();
        compositor.with(move |state| {
            let pending = std::mem::take(&mut inner.lock().unwrap().pending);
            let count = pending.len();
            for output in pending {
                state.frame_cancelled(output);
            }
            count
        })
    }

    fn has_pending(&self, compositor: &Compositor) -> bool {
        let inner = self.inner.clone();
        compositor.with(move |_| !inner.lock().unwrap().pending.is_empty())
    }
}

#[test]
fn first_frame_shown_is_logged_once_per_window_only_after_the_frame_reaches_the_display() {
    let backend = FlipBackend::default();
    let installed = backend.clone();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(installed);
    });
    compositor.with(|_| {});
    assert_eq!(backend.flip_all(&compositor), 1, "initial empty frame flips");
    assert!(compositor.with(|state| state.first_frames_shown()).is_empty());

    let mut client = compositor.app();
    let window = client
        .open_toplevel("Calc", "com.crowbaros.Calc", (200, 120), 0xff20_4060)
        .unwrap();
    assert!(
        backend.has_pending(&compositor),
        "the window's frame should be waiting to flip"
    );
    assert!(
        compositor.with(|state| state.first_frames_shown()).is_empty(),
        "no first-frame line before the display shows the frame"
    );

    assert_eq!(backend.flip_all(&compositor), 1);
    let shown = compositor.with(|state| state.first_frames_shown());
    assert_eq!(shown.len(), 1, "{shown:?}");
    let line = &shown[0];
    assert!(line.starts_with("first frame shown: window 0x"), "{line}");
    assert!(line.contains(" com.crowbaros.Calc pid="), "{line}");
    assert!(line.contains(" ms after its client connected, "), "{line}");
    assert!(line.contains(" ms after its first commit"), "{line}");
    assert!(
        !line.contains("after the shell said it is launching"),
        "no launching request was sent: {line}"
    );

    client.redraw(&window, (200, 120), 0xff40_6080).unwrap();
    assert_eq!(backend.flip_all(&compositor), 1);
    assert_eq!(
        compositor.with(|state| state.first_frames_shown()).len(),
        1,
        "subsequent frames of the same window must not log again"
    );
}

#[test]
fn launching_time_appears_only_for_the_first_window_after_the_request_and_ignores_layers() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    common::control::launch_token(&control.ask(r#"{"op":"launching"}"#));

    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-launcher",
                layer: 3,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 200),
                exclusive_zone: 0,
                keyboard: 1,
            },
            0xff10_2030,
        )
        .unwrap();
    compositor.wait_until_still();

    let mut first_app = compositor.app();
    first_app
        .open_toplevel("Chromium", "chromium", (400, 300), 0xff22_3344)
        .unwrap();
    compositor.wait_until_still();

    let mut second_app = compositor.app();
    second_app
        .open_toplevel("Calc", "com.crowbaros.Calc", (200, 120), 0xff44_5566)
        .unwrap();
    compositor.wait_until_still();

    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 3, "{lines:?}");

    let layer_line = lines
        .iter()
        .find(|line| line.contains("layer crowbaros-launcher"))
        .expect("layer first frame line");
    assert!(
        !layer_line.contains("after the shell said it is launching"),
        "layers must not consume or log the launching mark: {layer_line}"
    );
    assert!(layer_line.contains(" ms after its first commit"), "{layer_line}");

    let first_window = lines
        .iter()
        .find(|line| line.contains(" chromium pid="))
        .expect("first window first frame line");
    assert!(
        first_window.contains(" ms after the shell said it is launching"),
        "first window after launching should carry the launching elapsed time: {first_window}"
    );

    let second_window = lines
        .iter()
        .find(|line| line.contains(" com.crowbaros.Calc pid="))
        .expect("second window first frame line");
    assert!(
        !second_window.contains("after the shell said it is launching"),
        "launching mark must be consumed by the first window: {second_window}"
    );
}

#[test]
fn a_window_mapped_while_locked_is_logged_only_after_unlock_shows_it() {
    let compositor = Compositor::start();
    compositor.with(|state| state.lock("test"));
    compositor.wait_until_still();

    let mut client = compositor.app();
    client
        .open_toplevel("Calc", "com.crowbaros.Calc", (200, 120), 0xff20_4060)
        .unwrap();
    compositor.wait_until_still();
    assert!(
        compositor
            .with(|state| state.first_frames_shown())
            .iter()
            .all(|line| !line.contains("com.crowbaros.Calc")),
        "a window hidden behind the lock screen has not reached the display"
    );

    compositor.with(State::unlock);
    compositor.wait_until_still();
    let shown = compositor.with(|state| state.first_frames_shown());
    assert_eq!(
        shown.iter().filter(|line| line.contains("com.crowbaros.Calc")).count(),
        1,
        "window should log once after unlock shows it: {shown:?}"
    );
}

#[test]
fn layer_first_counted_commit_starts_at_mapping_not_initial_bufferless_commit() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    let layer_shell = shell.bind(zwlr_layer_shell_v1::NAME, 4).unwrap();
    let surface = shell.create_surface().unwrap();
    let layer = shell.new_id(zwlr_layer_surface_v1::NAME);
    shell
        .request(
            layer_shell,
            zwlr_layer_shell_v1::Request::GetLayerSurface {
                id: layer,
                surface: ObjectId(surface),
                output: None,
                layer: zwlr_layer_shell_v1::layer::TOP,
                namespace: "crowbaros-bar".into(),
            },
        )
        .unwrap();
    shell
        .request(
            layer.0,
            zwlr_layer_surface_v1::Request::SetSize { width: 200, height: 44 },
        )
        .unwrap();
    shell
        .request(
            layer.0,
            zwlr_layer_surface_v1::Request::SetAnchor { anchor: TOP | LEFT },
        )
        .unwrap();
    shell.request(surface, wl_surface::Request::Commit).unwrap();
    shell.roundtrip().unwrap();
    assert!(
        shell.take_event(layer.0, "configure").is_some(),
        "layer configure after initial commit"
    );

    std::thread::sleep(Duration::from_millis(60));

    let buffer = shell.shm_buffer((200, 44), 0xff20_4060).unwrap();
    shell.show(surface, Some(&buffer)).unwrap();
    shell.roundtrip().unwrap();
    compositor.wait_until_still();

    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    let after_connect: f64 = line
        .split("pid=")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let after_commit: f64 = line
        .split("after its client connected, ")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        after_connect - after_commit >= 50.0,
        "first_counted_commit should be recorded at mapping commit, not initial bufferless commit: {line}"
    );
}

#[test]
fn cancelled_flip_does_not_log_first_frame_or_consume_launching() {
    let backend = FlipBackend::default();
    let installed = backend.clone();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(installed);
    });
    compositor.with(|_| {});
    assert_eq!(backend.flip_all(&compositor), 1);

    let mut control = common::control::Control::connect(&compositor);
    common::control::launch_token(&control.ask(r#"{"op":"launching"}"#));

    let mut client = compositor.app();
    let window = client
        .open_toplevel("Calc", "com.crowbaros.Calc", (200, 120), 0xff20_4060)
        .unwrap();
    assert!(backend.has_pending(&compositor));
    assert_eq!(backend.cancel_all(&compositor), 1);
    assert!(
        compositor.with(|state| state.first_frames_shown()).is_empty(),
        "cancelled flip must not log first frame shown"
    );

    client.redraw(&window, (200, 120), 0xff40_6080).unwrap();
    assert_eq!(backend.flip_all(&compositor), 1);
    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("after the shell said it is launching"),
        "cancelled flip must not consume launching mark: {}",
        lines[0]
    );
}

#[test]
fn destroyed_window_before_flip_logs_nothing_and_preserves_launching() {
    let backend = FlipBackend::default();
    let installed = backend.clone();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(installed);
    });
    compositor.with(|_| {});
    assert_eq!(backend.flip_all(&compositor), 1);

    let mut control = common::control::Control::connect(&compositor);
    common::control::launch_token(&control.ask(r#"{"op":"launching"}"#));

    let mut gone_client = compositor.app();
    gone_client
        .open_toplevel("Gone", "com.crowbaros.Gone", (200, 120), 0xff20_4060)
        .unwrap();
    assert!(backend.has_pending(&compositor));
    drop(gone_client);
    compositor.with(|_| {});

    assert_eq!(backend.flip_all(&compositor), 1);
    assert!(
        compositor.with(|state| state.first_frames_shown()).is_empty(),
        "a window whose client disconnected before flip must not log"
    );
    compositor.with(|_| {});
    let _ = backend.flip_all(&compositor);

    let mut next_client = compositor.app();
    next_client
        .open_toplevel("Calc", "com.crowbaros.Calc", (200, 120), 0xff40_6080)
        .unwrap();
    assert_eq!(backend.flip_all(&compositor), 1);
    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("com.crowbaros.Calc"), "{lines:?}");
    assert!(
        lines[0].contains("after the shell said it is launching"),
        "a destroyed window must not consume the launching mark: {}",
        lines[0]
    );
}

#[test]
fn launching_mark_older_than_sixty_seconds_is_dropped_by_state() {
    let compositor = Compositor::start();
    let mut control = common::control::Control::connect(&compositor);
    common::control::launch_token(&control.ask(r#"{"op":"launching"}"#));
    if !compositor.with(|state| state.backdate_launching(Duration::from_secs(61))) {
        return;
    }

    let mut client = compositor.app();
    client
        .open_toplevel("Calc", "com.crowbaros.Calc", (200, 120), 0xff20_4060)
        .unwrap();
    compositor.wait_until_still();

    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        !lines[0].contains("after the shell said it is launching"),
        "stale launching mark (>60s) must be dropped: {}",
        lines[0]
    );
}

#[test]
fn kept_layer_logs_shown_again_on_remap_and_clears_buffer_on_unmap() {
    use crowbar_probe::KeyEvent;
    use fulcrum_wire::protocol::{wayland::wl_surface, wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1};

    const KEY_A: u32 = 30;
    let backend = FlipBackend::default();
    let installed = backend.clone();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(installed);
    });
    compositor.with(|_| {});
    assert_eq!(backend.flip_all(&compositor), 1);

    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let layer = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-launcher",
                layer: 3,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 200),
                exclusive_zone: 0,
                keyboard: 1,
            },
            0xff10_2030,
        )
        .unwrap();
    assert!(
        compositor.with(|state| state.first_frames_shown()).is_empty(),
        "no first-frame line before the display shows the frame"
    );
    assert_eq!(backend.flip_all(&compositor), 1);

    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("first frame shown: layer crowbaros-launcher pid="),
        "{}",
        lines[0]
    );
    assert!(lines[0].contains(" ms after its first commit"), "{}", lines[0]);
    assert!(
        compositor
            .with(|state| state.layer_rects_by_namespace())
            .iter()
            .any(|(ns, _)| ns == "crowbaros-launcher")
    );
    let _ = shell.take_keys().unwrap();

    shell
        .request(
            layer.layer_surface,
            zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                keyboard_interactivity: 0,
            },
        )
        .unwrap();
    shell.show(layer.surface, None).unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(backend.flip_all(&compositor), 1);
    assert!(
        !compositor
            .with(|state| state.layer_rects_by_namespace())
            .iter()
            .any(|(ns, _)| ns == "crowbaros-launcher"),
        "closing a kept layer must leave its surface unmapped"
    );
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert!(
        !shell.take_keys().unwrap().contains(&KeyEvent::Key {
            key: KEY_A,
            pressed: true
        }),
        "an unmapped kept layer must not receive keyboard input"
    );
    assert_eq!(compositor.with(|state| state.first_frames_shown()).len(), 1);

    let remap = |shell: &mut crowbar_probe::Client, argb: u32| {
        shell.layer_sizes.remove(&layer.layer_surface);
        shell
            .request(
                layer.layer_surface,
                zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                    keyboard_interactivity: 1,
                },
            )
            .unwrap();
        shell.request(layer.surface, wl_surface::Request::Commit).unwrap();
        shell
            .wait_until(|client| client.layer_sizes.contains_key(&layer.layer_surface))
            .unwrap();
        let size = shell.layer_sizes[&layer.layer_surface];
        let buffer = shell.shm_buffer((size.0 as i32, size.1 as i32), argb).unwrap();
        shell.show(layer.surface, Some(&buffer)).unwrap();
        shell.roundtrip().unwrap();
    };

    remap(&mut shell, 0xff20_3040);
    assert_eq!(
        compositor.with(|state| state.first_frames_shown()).len(),
        1,
        "shown again must wait for the display flip"
    );
    assert_eq!(backend.flip_all(&compositor), 1);
    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[1].starts_with("layer crowbaros-launcher shown again pid="),
        "{}",
        lines[1]
    );
    assert!(lines[1].contains(" ms after its first commit"), "{}", lines[1]);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert!(
        shell.take_keys().unwrap().contains(&KeyEvent::Key {
            key: KEY_A,
            pressed: true
        }),
        "remapping a kept layer must restore keyboard focus"
    );

    let redraw_buffer = shell
        .shm_buffer((layer.size.0 as i32, layer.size.1 as i32), 0xff30_4050)
        .unwrap();
    shell.show(layer.surface, Some(&redraw_buffer)).unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(backend.flip_all(&compositor), 1);
    assert_eq!(
        compositor.with(|state| state.first_frames_shown()).len(),
        2,
        "subsequent frames while mapped must not log shown again"
    );

    shell
        .request(
            layer.layer_surface,
            zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                keyboard_interactivity: 0,
            },
        )
        .unwrap();
    shell.show(layer.surface, None).unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(backend.flip_all(&compositor), 1);

    remap(&mut shell, 0xff40_5060);
    assert_eq!(backend.flip_all(&compositor), 1);
    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines[2].starts_with("layer crowbaros-launcher shown again pid="),
        "{}",
        lines[2]
    );
}

#[test]
fn a_surface_hidden_before_its_frame_was_drawn_is_still_told_to_draw_the_next() {
    use fulcrum_wire::protocol::wayland::{wl_callback, wl_surface};

    let backend = FlipBackend::default();
    let installed = backend.clone();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(installed);
    });
    compositor.with(|_| {});
    assert_eq!(backend.flip_all(&compositor), 1);

    let mut shell = compositor.shell();
    let layer = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-agent",
                layer: 2,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 200),
                exclusive_zone: 0,
                keyboard: 0,
            },
            0xff10_2030,
        )
        .unwrap();
    let mut app = compositor.app();
    let window = app.open_toplevel("Hides", "test.hides", (50, 50), 0xff10_2030).unwrap();
    let parent = app.open_toplevel("Holds", "test.holds", (50, 50), 0xff10_2030).unwrap();
    let child = app.create_surface().unwrap();
    app.subsurface(child, parent.surface).unwrap();
    assert!(backend.has_pending(&compositor));

    let hide = |client: &mut crowbar_probe::Client, shown, root| {
        let buffer = client.shm_buffer((50, 50), 0xff20_3040).unwrap();
        let callback = client.new_id(wl_callback::NAME);
        client.request(shown, wl_surface::Request::Frame { callback }).unwrap();
        client.show(shown, Some(&buffer)).unwrap();
        client.request(root, wl_surface::Request::Commit).unwrap();
        client.roundtrip().unwrap();
        assert!(!client.callback_done(callback.0), "{shown} was not drawn yet");
        client.show(root, None).unwrap();
        client.roundtrip().unwrap();
        assert!(
            client.callback_done(callback.0),
            "{shown} waits for a frame that never comes"
        );
    };
    hide(&mut shell, layer.surface, layer.surface);
    hide(&mut app, window.surface, window.surface);
    hide(&mut app, child, parent.surface);
}

#[test]
fn unmapping_a_layer_before_its_flip_drops_its_pending_first_draw() {
    use fulcrum_wire::protocol::{wayland::wl_surface, wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1};

    let backend = FlipBackend::default();
    let installed = backend.clone();
    let compositor = Compositor::start_with(own_uid(), own_uid(), move |state| {
        state.add_output("TEST-1", OUTPUT_SIZE, 60_000);
        state.set_backend(installed);
    });
    compositor.with(|_| {});
    assert_eq!(backend.flip_all(&compositor), 1);

    let mut shell = compositor.shell();
    let layer = shell
        .open_layer(
            LayerRequest {
                namespace: "crowbaros-launcher",
                layer: 3,
                anchor: TOP | LEFT | RIGHT,
                size: (0, 200),
                exclusive_zone: 0,
                keyboard: 1,
            },
            0xff10_2030,
        )
        .unwrap();
    assert!(backend.has_pending(&compositor));

    shell.show(layer.surface, None).unwrap();
    shell.roundtrip().unwrap();

    shell.layer_sizes.remove(&layer.layer_surface);
    shell
        .request(
            layer.layer_surface,
            zwlr_layer_surface_v1::Request::SetKeyboardInteractivity {
                keyboard_interactivity: 1,
            },
        )
        .unwrap();
    shell.request(layer.surface, wl_surface::Request::Commit).unwrap();
    shell
        .wait_until(|client| client.layer_sizes.contains_key(&layer.layer_surface))
        .unwrap();
    let size = shell.layer_sizes[&layer.layer_surface];
    let buffer = shell.shm_buffer((size.0 as i32, size.1 as i32), 0xff20_3040).unwrap();
    shell.show(layer.surface, Some(&buffer)).unwrap();
    shell.roundtrip().unwrap();

    assert_eq!(backend.flip_all(&compositor), 1);
    assert!(
        compositor.with(|state| state.first_frames_shown()).is_empty(),
        "the prior frame's flip must not log for a rapid reopen whose own frame has not flipped yet"
    );

    assert_eq!(backend.flip_all(&compositor), 1);
    let lines = compositor.with(|state| state.first_frames_shown());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("first frame shown: layer crowbaros-launcher pid="),
        "{}",
        lines[0]
    );
}
