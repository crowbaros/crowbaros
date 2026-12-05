//! Fulcrum's self-rendered asks and root-helper socket (ADR 0054, ADR 0055).

use crate::common;

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use common::{Compositor, another_uid, control::Control, own_uid};
use crowbar_compositor::{
    ASK_DWELL, InputSource,
    ask::{ASK_AUTHORITY_STRIPE, ASK_CARD_BG, ASK_CARD_BORDER, MAX_QUEUED_ASKS, VERSION},
};
use crowbar_probe::{KeyEvent, LayerRequest};

const KEY_ESC: u32 = 1;
const KEY_ENTER: u32 = 28;
const KEY_CTRL: u32 = 29;
const KEY_A: u32 = 30;
const KEY_ALT: u32 = 56;
const KEY_UP: u32 = 103;
const KEY_END: u32 = 107;
const BTN_LEFT: u32 = 0x110;

pub(super) struct RootHelperClient {
    stream: UnixStream,
}

impl RootHelperClient {
    pub(super) fn connect(path: &Path) -> Self {
        let mut stream = UnixStream::connect(path).expect("connect to root helper socket");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        write_frame(&mut stream, &format!(r#"{{"version":{VERSION}}}"#));
        let hello = read_frame(&mut stream).expect("version handshake reply");
        assert_eq!(hello, format!(r#"{{"version":{VERSION}}}"#));
        Self { stream }
    }

    pub(super) fn send(&mut self, json: &str) {
        write_frame(&mut self.stream, json);
    }

    pub(super) fn recv(&mut self) -> String {
        read_frame(&mut self.stream).expect("reply frame")
    }

    pub(super) fn try_recv(&mut self, wait: Duration) -> Option<String> {
        self.stream.set_read_timeout(Some(wait)).unwrap();
        let res = read_frame(&mut self.stream);
        self.stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        res
    }
}

fn write_frame(stream: &mut UnixStream, body: &str) {
    let bytes = body.as_bytes();
    let len = (bytes.len() as u32).to_be_bytes();
    stream.write_all(&len).unwrap();
    stream.write_all(bytes).unwrap();
}

fn read_frame(stream: &mut UnixStream) -> Option<String> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).ok()?;
    let len = u32::from_be_bytes(header) as usize;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).ok()?;
    String::from_utf8(body).ok()
}

pub(super) fn start_with_root_helper(uid: u32) -> (Compositor, PathBuf) {
    let compositor = Compositor::start();
    let socket = compositor.dir.join("root-helper");
    let path = socket.clone();
    compositor.with(move |state| {
        state.listen_for_root_helper(&path, uid).unwrap();
    });
    (compositor, socket)
}

pub(super) fn wait_for_ask(compositor: &Compositor) -> crowbar_compositor::AskTestState {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(state) = compositor.with(|s| s.ask_test_state()) {
            return state;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for ask to become active");
}

pub(super) fn wait_for_ask_ready(compositor: &Compositor) -> crowbar_compositor::AskTestState {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(state) = compositor.with(|s| s.ask_test_state())
            && state.ready
        {
            return state;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for ask to become ready");
}

pub(super) fn wait_for_no_ask(compositor: &Compositor) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if compositor.with(|s| s.ask_test_state().is_none()) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for ask to clear");
}

pub(super) fn press_confirm_chord(compositor: &Compositor, source: InputSource) {
    compositor.with(move |state| {
        state.handle_key_from(source, KEY_CTRL, true, 1);
        state.handle_key_from(source, KEY_ALT, true, 2);
        state.handle_key_from(source, KEY_ENTER, true, 3);
        state.handle_key_from(source, KEY_ENTER, false, 4);
        state.handle_key_from(source, KEY_ALT, false, 5);
        state.handle_key_from(source, KEY_CTRL, false, 6);
    });
}

pub(super) fn click_rect(compositor: &Compositor, rect: crowbar_compositor::geometry::Rect, source: InputSource) {
    let cx = f64::from(rect.x + rect.width / 2);
    let cy = f64::from(rect.y + rect.height / 2);
    compositor.with(move |state| {
        state.pointer_moved_at(cx, cy, 10);
        state.pointer_button_from(source, BTN_LEFT, true, 11);
        state.pointer_button_from(source, BTN_LEFT, false, 12);
    });
}

#[test]
fn root_helper_socket_checks_peer_uid_and_version_handshake() {
    let (_compositor, wrong_uid_socket) = start_with_root_helper(another_uid());
    let mut refused = UnixStream::connect(&wrong_uid_socket).unwrap();
    refused.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    write_frame(&mut refused, r#"{"version":1}"#);
    assert!(
        read_frame(&mut refused).is_none(),
        "wrong UID must be disconnected without a reply"
    );

    let (_compositor, socket) = start_with_root_helper(own_uid());
    let mut bad_ver = UnixStream::connect(&socket).unwrap();
    bad_ver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    write_frame(&mut bad_ver, r#"{"version":99}"#);
    assert!(
        read_frame(&mut bad_ver).is_none(),
        "unsupported version must be disconnected without a reply"
    );

    let _ok = RootHelperClient::connect(&socket);
}

#[test]
fn confirm_chord_answers_yes_only_after_half_second_never_sooner() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("app", "test.app", (200, 120), 0xffc0_2020).unwrap();
    compositor.click(80, 80);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    let mut rh = RootHelperClient::connect(&socket);
    let act = "action: software install\npackages: ripgrep\ncommand: /usr/bin/xbps-install -Sy -- ripgrep";
    rh.send(&format!(
        r#"{{"op":"ask","id":"ask-1","caller":"person","act":{}}}"#,
        serde_escape(act)
    ));
    let shown = wait_for_ask(&compositor);
    assert!(!shown.scrollable);
    assert!(!shown.ready);

    // Confirm chord before 500 ms must not count, and keys must not leak to
    // the app underneath.
    compositor.with(|state| {
        assert!(!state.ask_test_state().unwrap().ready);
        state.handle_key_from(InputSource::Human, KEY_CTRL, true, 1);
        state.handle_key_from(InputSource::Human, KEY_ALT, true, 2);
        state.handle_key_from(InputSource::Human, KEY_ENTER, true, 3);
        state.handle_key_from(InputSource::Human, KEY_ENTER, false, 4);
        state.handle_key_from(InputSource::Human, KEY_ALT, false, 5);
        state.handle_key_from(InputSource::Human, KEY_CTRL, false, 6);
        state.handle_key_from(InputSource::Human, KEY_A, true, 7);
        state.handle_key_from(InputSource::Human, KEY_A, false, 8);
        assert!(
            state.ask_test_state().is_some(),
            "yes counted immediately before 500 ms elapsed"
        );
    });
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "yes counted before 500 ms elapsed"
    );

    app.roundtrip().unwrap();
    let app_keys: Vec<_> = app
        .take_keys()
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e, KeyEvent::Key { pressed: true, .. }))
        .collect();
    assert!(
        app_keys.is_empty(),
        "app heard keys while ask was showing: {app_keys:?}"
    );

    // Wait past the 500 ms dwell and confirm.
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""reply":"ask""#), "{reply}");
    assert!(reply.contains(r#""id":"ask-1""#), "{reply}");
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(
        reply.contains(&serde_escape(act)),
        "exact act bytes must be echoed: {reply}"
    );
    wait_for_no_ask(&compositor);
}

#[test]
fn real_pointer_click_on_yes_answers_after_half_second_never_sooner() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    let act = "action: software remove\npackages: tree";
    rh.send(&format!(
        r#"{{"op":"ask","id":"ask-ptr","caller":"person","act":{}}}"#,
        serde_escape(act)
    ));
    let shown = wait_for_ask(&compositor);

    // Clicking Yes before 500 ms must do nothing.
    compositor.with(move |state| {
        assert!(!state.ask_test_state().unwrap().ready);
        let cx = f64::from(shown.yes_rect.x + shown.yes_rect.width / 2);
        let cy = f64::from(shown.yes_rect.y + shown.yes_rect.height / 2);
        state.pointer_moved_at(cx, cy, 10);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 11);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 12);
        assert!(state.ask_test_state().is_some(), "Yes click counted before 500 ms");
    });
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "Yes click counted before 500 ms"
    );

    wait_for_ask_ready(&compositor);
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(reply.contains(&serde_escape(act)), "{reply}");
    wait_for_no_ask(&compositor);
}

#[test]
fn agent_pointer_virtual_input_and_clients_never_count() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    let act = "action: software install\npackages: fd";
    rh.send(&format!(
        r#"{{"op":"ask","id":"ask-sec","caller":"person","act":{}}}"#,
        serde_escape(act)
    ));
    let shown = wait_for_ask(&compositor);

    // Wait past 500 ms so the ask is armed and ready.
    wait_for_ask_ready(&compositor);

    // Neither Agent nor Virtual input may confirm or refuse.
    for fake in [InputSource::Agent, InputSource::Virtual] {
        press_confirm_chord(&compositor, fake);
        click_rect(&compositor, shown.yes_rect, fake);
        click_rect(&compositor, shown.no_rect, fake);
        compositor.with(move |state| {
            state.handle_key_from(fake, KEY_ESC, true, 20);
            state.handle_key_from(fake, KEY_ESC, false, 21);
        });
    }

    // Shell control channel has no op to confirm or dismiss asks.
    control.send(r#"{"op":"confirm_ask"}"#);
    let ctrl_reply = control.message();
    assert!(ctrl_reply.contains(r#""reply":"error""#), "{ctrl_reply}");

    assert!(
        rh.try_recv(Duration::from_millis(100)).is_none(),
        "non-human input answered the ask"
    );
    assert!(compositor.with(|s| s.ask_test_state().is_some()));

    // Now a real human click on Yes succeeds immediately.
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
}

#[test]
fn covered_locked_or_changed_ask_restarts_the_half_second_wait() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    let act1 = "action: software install\npackages: jq";
    rh.send(&format!(
        r#"{{"op":"ask","id":"ask-reset","caller":"person","act":{}}}"#,
        serde_escape(act1)
    ));
    wait_for_ask(&compositor);

    // 1. Wait until the ask is armed (ready == true), then covering and
    //    uncovering must disarm it and restart the 500 ms wait.
    wait_for_ask_ready(&compositor);
    compositor.with(|s| {
        s.ask_set_covered(true);
        s.ask_set_covered(false);
        assert!(!s.ask_test_state().unwrap().ready, "covered/uncovered ask stayed ready");
        s.handle_key_from(InputSource::Human, KEY_CTRL, true, 1);
        s.handle_key_from(InputSource::Human, KEY_ALT, true, 2);
        s.handle_key_from(InputSource::Human, KEY_ENTER, true, 3);
        s.handle_key_from(InputSource::Human, KEY_ENTER, false, 4);
        s.handle_key_from(InputSource::Human, KEY_ALT, false, 5);
        s.handle_key_from(InputSource::Human, KEY_CTRL, false, 6);
        assert!(
            s.ask_test_state().is_some(),
            "covered/uncovered ask did not restart dwell"
        );
    });
    assert!(
        rh.try_recv(Duration::from_millis(50)).is_none(),
        "covered/uncovered ask did not restart dwell"
    );

    // 2. Wait until armed again, then locking and unlocking must disarm it
    //    and restart the 500 ms wait.
    wait_for_ask_ready(&compositor);
    control.send(r#"{"op":"lock"}"#);
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    control.send(r#"{"op":"unlock"}"#);
    assert_eq!(control.message(), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    compositor.with(|s| {
        assert!(!s.ask_test_state().unwrap().ready, "lock/unlock stayed ready");
        s.handle_key_from(InputSource::Human, KEY_CTRL, true, 10);
        s.handle_key_from(InputSource::Human, KEY_ALT, true, 11);
        s.handle_key_from(InputSource::Human, KEY_ENTER, true, 12);
        s.handle_key_from(InputSource::Human, KEY_ENTER, false, 13);
        s.handle_key_from(InputSource::Human, KEY_ALT, false, 14);
        s.handle_key_from(InputSource::Human, KEY_CTRL, false, 15);
        assert!(s.ask_test_state().is_some(), "lock/unlock did not restart dwell");
    });
    assert!(
        rh.try_recv(Duration::from_millis(50)).is_none(),
        "lock/unlock did not restart dwell"
    );

    // 3. Wait until armed again, then updating the ask text must disarm it,
    //    restart the 500 ms wait, and echo the new bytes once confirmed.
    wait_for_ask_ready(&compositor);
    let act2 = "action: software install\npackages: jq ripgrep";
    rh.send(&format!(
        r#"{{"op":"update","id":"ask-reset","act":{}}}"#,
        serde_escape(act2)
    ));
    assert_eq!(rh.recv(), r#"{"reply":"ok"}"#);
    compositor.with(|s| {
        assert!(!s.ask_test_state().unwrap().ready, "update stayed ready");
        s.handle_key_from(InputSource::Human, KEY_CTRL, true, 20);
        s.handle_key_from(InputSource::Human, KEY_ALT, true, 21);
        s.handle_key_from(InputSource::Human, KEY_ENTER, true, 22);
        s.handle_key_from(InputSource::Human, KEY_ENTER, false, 23);
        s.handle_key_from(InputSource::Human, KEY_ALT, false, 24);
        s.handle_key_from(InputSource::Human, KEY_CTRL, false, 25);
        assert!(s.ask_test_state().is_some(), "update did not restart dwell");
    });
    assert!(
        rh.try_recv(Duration::from_millis(50)).is_none(),
        "changed ask did not restart dwell"
    );

    // 4. Wait until armed again, then a display that changes scale under the
    //    ask must disarm it and restart the 500 ms wait.
    wait_for_ask_ready(&compositor);
    compositor.with(|s| {
        s.set_output_scale(s.outputs()[0].number, 150).unwrap();
        assert!(!s.ask_test_state().unwrap().ready, "a rescaled display stayed ready");
        s.handle_key_from(InputSource::Human, KEY_CTRL, true, 30);
        s.handle_key_from(InputSource::Human, KEY_ALT, true, 31);
        s.handle_key_from(InputSource::Human, KEY_ENTER, true, 32);
        s.handle_key_from(InputSource::Human, KEY_ENTER, false, 33);
        s.handle_key_from(InputSource::Human, KEY_ALT, false, 34);
        s.handle_key_from(InputSource::Human, KEY_CTRL, false, 35);
        assert!(s.ask_test_state().is_some(), "a rescaled display did not restart dwell");
    });
    assert!(
        rh.try_recv(Duration::from_millis(50)).is_none(),
        "a rescaled display did not restart dwell"
    );

    // Wait until a full 500 ms has elapsed since the change, then confirm.
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(reply.contains(&serde_escape(act2)), "must echo updated act: {reply}");
}

#[test]
fn long_scrolling_ask_needs_end_in_view_before_wait_starts() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    let mut act = String::from("batch (45 acts):\n");
    for i in 1..=45 {
        act.push_str(&format!("{i}. action: software install pkg-{i:02}\n"));
    }
    rh.send(&format!(
        r#"{{"op":"ask","id":"ask-long","caller":"person","act":{}}}"#,
        serde_escape(&act)
    ));
    let shown = wait_for_ask(&compositor);
    assert!(shown.scrollable, "45-line ask should require scrolling");
    assert!(shown.max_scroll > 0);
    assert_eq!(shown.scroll_y, 0);

    // Even after waiting > 500 ms without scrolling to the end, confirm must fail.
    thread::sleep(ASK_DWELL + Duration::from_millis(100));
    assert!(!compositor.with(|s| s.ask_test_state().unwrap().ready));
    press_confirm_chord(&compositor, InputSource::Human);
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "scrolling ask confirmed before end was seen"
    );

    // Non-human scroll does not scroll the ask.
    compositor.with(|s| s.pointer_axis_from(InputSource::Agent, 0.0, 500.0, 1));
    compositor.with(|s| s.pointer_axis_from(InputSource::Virtual, 0.0, 500.0, 2));
    assert_eq!(compositor.with(|s| s.ask_test_state().unwrap().scroll_y), 0);

    // Real human End key scrolls to the bottom, starting the 500 ms wait afresh.
    // Confirming immediately upon reaching the end must be refused.
    let at_end = compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_END, true, 3);
        s.handle_key_from(InputSource::Human, KEY_END, false, 4);
        let at_end = s.ask_test_state().unwrap();
        assert_eq!(at_end.scroll_y, at_end.max_scroll);
        assert!(!at_end.ready, "must still wait 500 ms after reaching end");
        s.handle_key_from(InputSource::Human, KEY_CTRL, true, 10);
        s.handle_key_from(InputSource::Human, KEY_ALT, true, 11);
        s.handle_key_from(InputSource::Human, KEY_ENTER, true, 12);
        s.handle_key_from(InputSource::Human, KEY_ENTER, false, 13);
        s.handle_key_from(InputSource::Human, KEY_ALT, false, 14);
        s.handle_key_from(InputSource::Human, KEY_CTRL, false, 15);
        assert!(s.ask_test_state().is_some(), "confirmed immediately upon reaching end");
        at_end
    });
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "confirmed before 500 ms after reaching end"
    );

    // Scrolling back up cancels the dwell wait.
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_UP, true, 5);
        s.handle_key_from(InputSource::Human, KEY_UP, false, 6);
    });
    assert!(compositor.with(|s| {
        let st = s.ask_test_state().unwrap();
        st.scroll_y < st.max_scroll && !st.ready
    }));

    // Scroll back to end via real pointer wheel, wait 500 ms, then confirm.
    compositor.with(|s| s.pointer_axis_from(InputSource::Human, 0.0, 200.0, 7));
    assert_eq!(
        compositor.with(|s| {
            let st = s.ask_test_state().unwrap();
            (st.scroll_y, st.max_scroll)
        }),
        (at_end.max_scroll, at_end.max_scroll)
    );
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(reply.contains(&serde_escape(&act)), "{reply}");
}

#[test]
fn escape_and_no_button_refuse_immediately() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);

    // Escape refuses immediately without waiting 500 ms.
    rh.send(r#"{"op":"ask","id":"esc-1","caller":"person","act":"action: software install\npackages: htop"}"#);
    wait_for_ask(&compositor);
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    let reply = rh.recv();
    assert!(reply.contains(r#""id":"esc-1""#), "{reply}");
    assert!(reply.contains(r#""decision":"no""#), "{reply}");
    wait_for_no_ask(&compositor);

    // No button refuses immediately even on an unscrolled long ask.
    let long_act = (0..40).map(|i| format!("line {i}\n")).collect::<String>();
    rh.send(&format!(
        r#"{{"op":"ask","id":"no-btn","caller":"person","act":{}}}"#,
        serde_escape(&long_act)
    ));
    let shown = wait_for_ask(&compositor);
    click_rect(&compositor, shown.no_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""id":"no-btn""#), "{reply}");
    assert!(reply.contains(r#""decision":"no""#), "{reply}");
    wait_for_no_ask(&compositor);
}

#[test]
fn caller_disconnect_and_cancel_end_the_ask() {
    let (compositor, socket) = start_with_root_helper(own_uid());

    // Disconnecting drops the active ask immediately.
    {
        let mut rh = RootHelperClient::connect(&socket);
        rh.send(r#"{"op":"ask","id":"drop-1","caller":"person","act":"action: software install\npackages: bat"}"#);
        wait_for_ask(&compositor);
    }
    wait_for_no_ask(&compositor);

    // Explicit cancel removes the active ask immediately.
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"cancel-1","caller":"person","act":"action: software install\npackages: bat"}"#);
    wait_for_ask(&compositor);
    rh.send(r#"{"op":"cancel","id":"cancel-1"}"#);
    assert_eq!(rh.recv(), r#"{"reply":"ok"}"#);
    wait_for_no_ask(&compositor);
}

#[test]
fn ask_renders_from_root_owned_fonts_above_overlays_and_cannot_be_themed() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);

    // Open a full-screen red shell OVERLAY layer underneath.
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "test-overlay",
                layer: 3, // OVERLAY
                anchor: 1 | 2 | 4 | 8,
                size: (0, 0),
                exclusive_zone: -1,
                keyboard: 0,
            },
            0xffdd_2222,
        )
        .unwrap();
    shell.roundtrip().unwrap();

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"render-1","caller":"person","act":"action: software install\npackages: ripgrep"}"#);
    let shown = wait_for_ask(&compositor);

    // Fonts came exclusively from root-owned system directories, never /home or /tmp.
    let paths = compositor.with(|s| s.ask_loaded_font_paths());
    assert!(!paths.is_empty(), "expected loaded root-owned system fonts");
    for path in &paths {
        assert!(
            !path.starts_with("/home") && !path.starts_with("/tmp"),
            "loaded font from untrusted path: {}",
            path.display()
        );
    }

    // Wait for dwell to finish and render the armed card so the card is
    // stationary, then compare pixels before and after changing the desktop
    // theme via set_theme.
    wait_for_ask_ready(&compositor);
    let before = compositor.screen(0);
    let card = shown.card_rect;
    // Top border and authority stripe appear above the red OVERLAY layer.
    assert_eq!(before.pixel(card.x + 10, card.y), Some(ASK_CARD_BORDER));
    assert_eq!(before.pixel(card.x + 10, card.y + 3), Some(ASK_AUTHORITY_STRIPE));
    // Act box contains rasterized text pixels (not flat card background).
    let mut act_text_pixels = 0usize;
    for y in shown.act_box_rect.y + 4..shown.act_box_rect.y + shown.act_box_rect.height - 4 {
        for x in shown.act_box_rect.x + 4..shown.act_box_rect.x + shown.act_box_rect.width - 4 {
            if let Some(p) = before.pixel(x, y)
                && p != crowbar_compositor::ask::ASK_ACT_BG
                && p != ASK_CARD_BG
            {
                act_text_pixels += 1;
            }
        }
    }
    assert!(
        act_text_pixels > 80,
        "expected self-rendered text pixels in ask act box, found {act_text_pixels}"
    );

    // Changing desktop theme must not alter a single pixel inside the ask card.
    control.send(r##"{"op":"set_theme","focused":"#ff00ff","unfocused":"#00ff00","background":"#ffff00"}"##);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    let after = compositor.screen(0);
    for y in card.y..card.y + card.height {
        for x in card.x..card.x + card.width {
            assert_eq!(
                before.pixel(x, y),
                after.pixel(x, y),
                "set_theme changed ask card pixel at ({x},{y})"
            );
        }
    }
}

#[test]
fn yes_pressed_during_the_wait_and_let_go_after_it_does_not_count() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"early","caller":"person","act":"action: software install\npackages: jq"}"#);
    let shown = wait_for_ask(&compositor);
    let (cx, cy) = (
        f64::from(shown.yes_rect.x + shown.yes_rect.width / 2),
        f64::from(shown.yes_rect.y + shown.yes_rect.height / 2),
    );

    // The button goes down on Yes while the wait runs, and comes up after it.
    compositor.with(move |state| {
        assert!(!state.ask_test_state().unwrap().ready);
        state.pointer_moved_at(cx, cy, 10);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 11);
    });
    wait_for_ask_ready(&compositor);
    compositor.with(|state| state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 12));
    assert!(
        rh.try_recv(Duration::from_millis(100)).is_none(),
        "a press made before the wait was over counted as a yes"
    );
    assert!(compositor.with(|s| s.ask_test_state().is_some()));

    // A whole click made after the wait counts.
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
}

#[test]
fn keys_and_buttons_held_when_an_ask_appears_do_not_stick() {
    const KEY_SUPER: u32 = 125;
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("app", "test.app", (200, 120), 0xffc0_2020).unwrap();
    compositor.click(80, 80);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    // Enter and the left button go down in the app, as when the person runs
    // `crowbar software install` in a terminal, and the ask appears before
    // either comes up.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ENTER, true, 1);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 2);
    });
    app.roundtrip().unwrap();
    let before = app.take_keys().unwrap();
    assert!(
        before.contains(&KeyEvent::Key {
            key: KEY_ENTER,
            pressed: true
        }),
        "{before:?}"
    );

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"held","caller":"person","act":"action: software install\npackages: jq"}"#);
    wait_for_ask(&compositor);
    app.roundtrip().unwrap();
    let during = app.take_keys().unwrap();
    assert_eq!(
        during,
        vec![KeyEvent::Leave],
        "the app keeps the keyboard under an ask, so its held key repeats"
    );

    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ENTER, false, 3);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 4);
        assert_eq!(
            state.held_keys_and_buttons(),
            (Vec::new(), Vec::new()),
            "a key or button let go under an ask stayed held"
        );
        // Super tapped alone under an ask opens no launcher.
        state.handle_key_from(InputSource::Human, KEY_SUPER, true, 5);
        state.handle_key_from(InputSource::Human, KEY_SUPER, false, 6);
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 7);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 8);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);

    // The app has the keyboard back with nothing held, and heard no key from
    // under the ask.
    app.roundtrip().unwrap();
    let after = app.take_keys().unwrap();
    assert_eq!(after, vec![KeyEvent::Enter { keys: Vec::new() }]);

    control.send(r#"{"op":"confirm_ask"}"#);
    loop {
        let message = control.message();
        assert!(!message.contains("launcher"), "Super under an ask opened the launcher");
        if message.contains(r#""reply":"#) {
            break;
        }
    }
}

#[test]
fn a_button_held_past_the_end_of_an_ask_leaves_the_pointer_free() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.open_toplevel("app", "test.app", (200, 120), 0xffc0_2020).unwrap();
    compositor.pointer(80, 80);
    compositor.with(|state| state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 1));
    let before: Vec<_> = app.take_pointer_events().unwrap().into_iter().map(|e| e.name).collect();
    assert!(before.contains(&"button"), "the app heard no press: {before:?}");

    // The ask comes and goes while the button stays down.
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"held","caller":"person","act":"action: software install\npackages: jq"}"#);
    wait_for_ask(&compositor);
    compositor.with(|state| {
        assert_eq!(
            state.held_keys_and_buttons().1,
            Vec::new(),
            "a button the app was told it lost is still held"
        );
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 2);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 3);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);
    let during: Vec<_> = app.take_pointer_events().unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(
        during,
        ["leave", "enter"],
        "the pointer found no window after the ask, with the button still down"
    );

    // The button comes up: the app heard `leave` for it, so it hears no release.
    compositor.with(|state| state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 4));
    let after: Vec<_> = app.take_pointer_events().unwrap().into_iter().map(|e| e.name).collect();
    assert!(!after.contains(&"button"), "{after:?}");
}

#[test]
fn no_trusted_font_refuses_every_ask() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    compositor.with(|state| state.ask_forget_fonts_for_tests());
    let mut rh = RootHelperClient::connect(&socket);
    let act = "action: software install\npackages: jq";
    rh.send(&format!(
        r#"{{"op":"ask","id":"blind","caller":"person","act":{}}}"#,
        serde_escape(act)
    ));
    let reply = rh.recv();
    assert!(reply.contains(r#""id":"blind""#), "{reply}");
    assert!(reply.contains(r#""decision":"no""#), "{reply}");
    assert!(reply.contains(r#""reason":"no-trusted-fonts""#), "{reply}");
    assert!(reply.contains(&serde_escape(act)), "{reply}");
    assert!(
        compositor.with(|s| s.ask_test_state().is_none()),
        "an ask with no act to read was shown"
    );
}

#[test]
fn asks_waiting_behind_the_one_shown_are_bounded() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    for index in 0..=MAX_QUEUED_ASKS {
        rh.send(&format!(
            r#"{{"op":"ask","id":"q-{index}","caller":"person","act":"action: software install"}}"#
        ));
    }
    wait_for_ask(&compositor);
    assert!(
        rh.try_recv(Duration::from_millis(100)).is_none(),
        "a queued ask was answered"
    );
    rh.send(r#"{"op":"ask","id":"one-too-many","caller":"person","act":"action: software install"}"#);
    let reply = rh.recv();
    assert!(reply.contains(r#""reply":"error""#), "{reply}");
}

/// A display that takes each frame and never says it was shown, until the
/// test says so with `State::frame_shown`.
struct SlowDisplay;

impl crowbar_compositor::backend::Backend for SlowDisplay {
    fn draw(&mut self, state: &crowbar_compositor::State, output: u64) -> crowbar_compositor::backend::Drawn {
        match state.render_output(output) {
            Some(_) => crowbar_compositor::backend::Drawn::Flip,
            None => crowbar_compositor::backend::Drawn::Nothing,
        }
    }
}

#[test]
fn the_wait_starts_when_a_display_shows_the_ask_not_when_it_is_drawn() {
    let compositor = Compositor::start_with(own_uid(), own_uid(), |state| {
        state.add_output("TEST-1", crate::common::OUTPUT_SIZE, 60_000);
        state.set_backend(SlowDisplay);
    });
    let socket = compositor.dir.join("root-helper");
    let path = socket.clone();
    compositor.with(move |state| state.listen_for_root_helper(&path, own_uid()).unwrap());
    let show_frame = || {
        compositor.with(|state| {
            let number = state.outputs()[0].number;
            state.frame_shown(number);
        })
    };
    // Whatever was on its way before the ask is shown, so the next frame is
    // the first that can hold the card.
    show_frame();

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"slow","caller":"person","act":"action: software install\npackages: jq"}"#);
    wait_for_ask(&compositor);

    // The card is drawn and on its way, and the display has not shown it:
    // however long that takes, no time counts toward the half second.
    thread::sleep(ASK_DWELL + Duration::from_millis(150));
    assert!(!compositor.with(|s| s.ask_test_state().unwrap().ready));
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "a yes counted for an ask no display had shown"
    );

    // The display shows it: the wait starts now, and is a whole half second.
    show_frame();
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "a yes counted as soon as the ask was shown"
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while !compositor.with(|s| s.ask_test_state().unwrap().ready) {
        assert!(Instant::now() < deadline, "the ask never became ready");
        show_frame();
        thread::sleep(Duration::from_millis(20));
    }
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(rh.recv().contains(r#""decision":"yes""#));
}

#[test]
fn an_ask_that_follows_another_waits_its_own_half_second() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    for id in ["first", "second"] {
        rh.send(&format!(
            r#"{{"op":"ask","id":"{id}","caller":"person","act":"action: software install\npackages: {id}"}}"#
        ));
    }
    assert_eq!(wait_for_ask_ready(&compositor).id, "first");

    // The chord answers the first, and with Ctrl and Alt still down Enter is
    // pressed again at once, then Yes is clicked: the second has only just
    // appeared, and neither counts for it.
    let second = compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_CTRL, true, 1);
        state.handle_key_from(InputSource::Human, KEY_ALT, true, 2);
        state.handle_key_from(InputSource::Human, KEY_ENTER, true, 3);
        state.handle_key_from(InputSource::Human, KEY_ENTER, false, 4);
        let second = state.ask_test_state().expect("the second ask follows the first");
        assert_eq!(second.id, "second");
        assert!(!second.ready, "the second ask took the first one's wait");
        state.handle_key_from(InputSource::Human, KEY_ENTER, true, 5);
        state.handle_key_from(InputSource::Human, KEY_ENTER, false, 6);
        state.handle_key_from(InputSource::Human, KEY_ALT, false, 7);
        state.handle_key_from(InputSource::Human, KEY_CTRL, false, 8);
        second
    });
    click_rect(&compositor, second.yes_rect, InputSource::Human);
    let first_reply = rh.recv();
    assert!(first_reply.contains(r#""id":"first""#), "{first_reply}");
    assert!(first_reply.contains(r#""decision":"yes""#), "{first_reply}");
    assert!(
        rh.try_recv(Duration::from_millis(100)).is_none(),
        "the second ask was answered before its own half second"
    );
    assert_eq!(
        compositor.with(|s| s.ask_test_state().map(|ask| ask.id)),
        Some("second".into())
    );

    // After its own wait, the person's click counts.
    wait_for_ask_ready(&compositor);
    click_rect(&compositor, second.yes_rect, InputSource::Human);
    let second_reply = rh.recv();
    assert!(second_reply.contains(r#""id":"second""#), "{second_reply}");
    assert!(second_reply.contains(r#""decision":"yes""#), "{second_reply}");
    wait_for_no_ask(&compositor);
}

#[test]
fn no_client_has_the_keyboard_back_when_the_desktop_unlocks_under_an_ask() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("app", "test.app", (200, 120), 0xffc0_2020).unwrap();
    compositor.click(80, 80);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"locked","caller":"person","act":"action: software install\npackages: jq"}"#);
    wait_for_ask(&compositor);
    app.roundtrip().unwrap();
    assert_eq!(app.take_keys().unwrap(), vec![KeyEvent::Leave]);

    control.send(r#"{"op":"lock"}"#);
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    control.send(r#"{"op":"unlock"}"#);
    assert_eq!(control.message(), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);

    // The ask is still open, so the app hears nothing: not the keyboard
    // coming back, and no key the person types at the ask.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_A, true, 1);
        state.handle_key_from(InputSource::Human, KEY_A, false, 2);
    });
    app.roundtrip().unwrap();
    assert_eq!(
        app.take_keys().unwrap(),
        Vec::new(),
        "the app heard the keyboard under an ask"
    );

    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 3);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 4);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);
    app.roundtrip().unwrap();
    assert_eq!(app.take_keys().unwrap(), vec![KeyEvent::Enter { keys: Vec::new() }]);
}

/// Copies `rect` of the first output through `wlr-screencopy`, as premultiplied ARGB.
fn screencopy(compositor: &Compositor, rect: crowbar_compositor::geometry::Rect) -> Vec<u32> {
    use fulcrum_wire::{
        ObjectId,
        protocol::wlr_screencopy_unstable_v1::{
            zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager,
        },
    };
    let mut client = compositor.app();
    let manager = client.bind(manager::NAME, 1).unwrap();
    let output = client.bind("wl_output", 4).unwrap();
    let frame = client.new_id(frame::NAME);
    client
        .request(
            manager,
            manager::Request::CaptureOutputRegion {
                frame,
                overlay_cursor: 0,
                output: ObjectId(output),
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(frame.0, "buffer").is_some());
    let buffer = client.shm_buffer((rect.width, rect.height), 0).unwrap();
    client
        .request(
            frame.0,
            frame::Request::Copy {
                buffer: ObjectId(buffer.buffer),
            },
        )
        .unwrap();
    client.roundtrip().unwrap();
    assert!(client.take_event(frame.0, "ready").is_some(), "the copy did not finish");
    let mut bytes = vec![0_u8; (rect.width * rect.height * 4) as usize];
    assert_eq!(rustix::io::pread(&buffer.file, &mut bytes[..], 0).unwrap(), bytes.len());
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| u32::from_le_bytes(*pixel))
        .collect()
}

/// How many pixels differ between two captures of the same display, apart
/// from the window's frame: no client has the keyboard under an ask, so the
/// frame of the window that had it is drawn as unfocused.
fn changed_beyond_the_frame(before: &[u32], during: &[u32]) -> usize {
    use crowbar_compositor::{FRAME_FOCUSED, FRAME_UNFOCUSED};
    assert_eq!(before.len(), during.len());
    let rgb = |pixel: u32| pixel & 0x00ff_ffff;
    before
        .iter()
        .zip(during)
        .filter(|(a, b)| rgb(**a) != rgb(**b) && (rgb(**a), rgb(**b)) != (rgb(FRAME_FOCUSED), rgb(FRAME_UNFOCUSED)))
        .count()
}

#[test]
fn ask_is_left_out_of_screencopy_and_a_threads_display_capture() {
    use crate::common::capture::ThreadWayland;

    let (compositor, socket) = start_with_root_helper(own_uid());
    compositor.with(|state| state.set_yolo_mode(true));
    let mut lever = compositor.lever_wayland();
    let thread_socket = lever.create_thread_socket("t-1").expect("create t-1 socket");
    let mut thread = ThreadWayland::connect(&thread_socket.path).expect("connect t-1");
    let mut app = compositor.app();
    app.open_toplevel("app", "test.app", (900, 600), 0xff20_8040).unwrap();
    app.roundtrip().unwrap();
    // The pointer rests over no window, so its image is the same throughout.
    compositor.pointer(crate::common::OUTPUT_SIZE.0 - 4, crate::common::OUTPUT_SIZE.1 - 4);
    let whole =
        crowbar_compositor::geometry::Rect::new(0, 0, crate::common::OUTPUT_SIZE.0, crate::common::OUTPUT_SIZE.1);
    let mut rh = RootHelperClient::connect(&socket);
    // YOLO mode lets the thread capture the display. Turned on with a yes it
    // would let the act through with no ask too, so the tests' hook turns it
    // off while each ask is raised.
    let raise = |rh: &mut RootHelperClient, id: &str| {
        compositor.with(|state| state.set_yolo_mode(false));
        rh.send(&format!(
            r#"{{"op":"ask","id":"{id}","caller":"person","act":"action: software install\npackages: jq"}}"#
        ));
        let shown = wait_for_ask_ready(&compositor);
        compositor.with(|state| state.set_yolo_mode(true));
        shown
    };
    let refuse = |rh: &mut RootHelperClient| {
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
            state.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
        });
        assert!(rh.recv().contains(r#""decision":"no""#));
        wait_for_no_ask(&compositor);
    };

    // wlr-screencopy, which the person's own capture tools use.
    let copy_before = screencopy(&compositor, whole);
    let shown = raise(&mut rh, "copy");
    let card = shown.card_rect;
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(card.x + 10, card.y), Some(ASK_CARD_BORDER));
    assert_ne!(
        screen.pixel(4, 4),
        copy_before.get(4 * whole.width as usize + 4).copied(),
        "the scrim dims the display itself"
    );
    let copy_during = screencopy(&compositor, whole);
    assert_eq!(
        changed_beyond_the_frame(&copy_before, &copy_during),
        0,
        "wlr-screencopy shows the ask or its scrim"
    );
    refuse(&mut rh);

    // A thread's capture of the display.
    let capture_before = thread
        .capture_display("TEST-1")
        .expect("display capture before the ask");
    raise(&mut rh, "capture");
    let capture_during = thread
        .capture_display("TEST-1")
        .expect("display capture during the ask");
    assert_eq!(
        (capture_before.width, capture_before.height),
        (capture_during.width, capture_during.height)
    );
    let argb = |frame: &crate::common::capture::CapturedFrame| -> Vec<u32> {
        frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| u32::from_le_bytes(*pixel))
            .collect()
    };
    assert_eq!(
        changed_beyond_the_frame(&argb(&capture_before), &argb(&capture_during)),
        0,
        "a thread's display capture shows the ask or its scrim"
    );
    let [r, g, b, _] = capture_during.pixel_rgba((card.x + 10) as u32, card.y as u32);
    assert_ne!(
        0xff00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b),
        ASK_CARD_BORDER
    );
}

#[test]
fn the_agents_click_and_keys_never_answer_an_ask() {
    use crate::common::agent_ops::WaylandAgentClient;

    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut agent = WaylandAgentClient::connect(&compositor.agent_wayland_socket());
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.listen_to_pointer().unwrap();
    app.open_toplevel("app", "test.app", (1000, 700), 0xff20_8040).unwrap();
    app.roundtrip().unwrap();
    let snapshot = agent.ask(r#"{"op":"snapshot"}"#);
    let window_id = snapshot
        .split(r#""id":""#)
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("window id in snapshot")
        .to_string();

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(r#"{"op":"ask","id":"agent","caller":"person","act":"action: software install\npackages: jq"}"#);
    let shown = wait_for_ask_ready(&compositor);
    // The Agent may use the window. YOLO mode turned on with a yes would let
    // the act through with no ask; the tests' hook only lets the Agent in.
    compositor.with(|state| state.set_yolo_mode(true));

    // The Agent clicks its window exactly where Yes is drawn above it, and
    // types the confirm chord and Escape into it.
    let window = compositor.with(|state| state.window_rects()[0]);
    let (x, y) = (
        shown.yes_rect.x + shown.yes_rect.width / 2 - window.x,
        shown.yes_rect.y + shown.yes_rect.height / 2 - window.y,
    );
    assert!(
        x >= 0 && y >= 0 && x < window.width && y < window.height,
        "the window is not under Yes: {window:?}"
    );
    let click = agent.ask(&format!(
        r#"{{"op":"input_click","thread":"t-1","id":"{window_id}","x":{x},"y":{y}}}"#
    ));
    assert!(click.contains(r#""reply":"input_done""#), "{click}");
    for key in ["Ctrl+Alt+Return", "Escape"] {
        let typed = agent.ask(&format!(
            r#"{{"op":"input_key","thread":"t-1","id":"{window_id}","key":"{key}"}}"#
        ));
        assert!(typed.contains(r#""reply":"input_done""#), "{typed}");
    }
    assert!(
        rh.try_recv(Duration::from_millis(150)).is_none(),
        "the Agent's input answered the ask"
    );
    assert!(compositor.with(|s| s.ask_test_state().is_some_and(|ask| ask.ready)));

    // The person's own chord still does.
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(rh.recv().contains(r#""decision":"yes""#));
}

pub(super) fn serde_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

// A thread's ask (ADR 0054, #566): drawn only over the Agent's surface.

const OVERLAY_LAYER: u32 = 3;
pub(super) const THREAD: &str = "t-0123456789ab";
pub(super) const THREAD_ACT: &str =
    "action: software install\npackages: ripgrep\ncommand: /usr/bin/xbps-install -y -- ripgrep";

pub(super) fn send_thread_ask(rh: &mut RootHelperClient, id: &str, thread: &str, act: &str) {
    rh.send(&format!(
        r#"{{"op":"ask","id":"{id}","caller":"thread","thread":"{thread}","act":{}}}"#,
        serde_escape(act)
    ));
}

/// The shell's drawer, the Agent's surface, 400 wide on the right, with the
/// keyboard: the person has summoned it.
pub(super) fn open_drawer(compositor: &Compositor) -> crowbar_probe::Client {
    let shell = open_drawer_beside_work(compositor);
    compositor.click(drawer_rect().x + 20, 20);
    shell
}

/// The drawer, pinned beside the person's work, without the keyboard.
fn open_drawer_beside_work(compositor: &Compositor) -> crowbar_probe::Client {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{BOTTOM, RIGHT, TOP},
        keyboard_interactivity::ON_DEMAND,
    };
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: crowbar_compositor::agent::AGENT_NAMESPACE,
                size: (400, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    shell
}

pub(super) fn drawer_rect() -> crowbar_compositor::geometry::Rect {
    let (w, h) = common::OUTPUT_SIZE;
    crowbar_compositor::geometry::Rect::new(w - 400, 0, 400, h)
}

/// The next `asks` event the shell is sent, passing over every other.
fn next_asks_event(control: &mut Control) -> String {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(frame) = control.frame_within(Duration::from_millis(200))
            && frame.starts_with(r#"{"event":"asks""#)
        {
            return frame;
        }
    }
    panic!("the shell was told of no asks");
}

pub(super) fn control_reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let message = control.frame().expect("a reply");
        if message.starts_with(r#"{"reply":"#) {
            return message;
        }
    }
}

fn rect_inside(inner: crowbar_compositor::geometry::Rect, outer: crowbar_compositor::geometry::Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

#[test]
fn a_threads_ask_waits_for_the_agents_surface_never_brings_it_up_and_shows_in_the_mark() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-t1", THREAD, THREAD_ACT);

    // The shell is told the thread waits, for the mark, and nothing shows:
    // no card over the person's work, and nothing asks for the surface.
    assert_eq!(
        next_asks_event(&mut control),
        format!(r#"{{"event":"asks","threads":["{THREAD}"]}}"#)
    );
    thread::sleep(Duration::from_millis(150));
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
    assert_eq!(
        compositor.with(|s| s.ask_waiting_threads_for_tests()),
        vec![THREAD.to_string()]
    );
    while let Some(frame) = control.frame_within(Duration::from_millis(100)) {
        assert!(!frame.contains("summon") && !frame.contains("agent"), "{frame}");
    }

    // The person opens the Agent's surface: the ask is there, over it alone.
    let _shell = open_drawer(&compositor);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.thread.as_deref(), Some(THREAD));
    assert_eq!(shown.act, THREAD_ACT);
    assert_eq!(shown.region, drawer_rect());
    assert!(rect_inside(shown.card_rect, drawer_rect()), "{:?}", shown.card_rect);
    assert!(!shown.ready);
    // On the narrow card the hint wraps, and every line of it is above the
    // buttons, none under them.
    assert!(shown.hint_rect.height > 15, "{:?}", shown.hint_rect);
    assert!(
        shown.hint_rect.y + shown.hint_rect.height <= shown.yes_rect.y.min(shown.no_rect.y),
        "hint {:?} runs under the buttons {:?}",
        shown.hint_rect,
        shown.yes_rect
    );

    // The same yes as the person's own ask: the confirm chord, once ready.
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(
        reply.contains(r#""decision":"yes""#) && reply.contains(r#""id":"ask-t1""#),
        "{reply}"
    );
    wait_for_no_ask(&compositor);
    assert_eq!(next_asks_event(&mut control), r#"{"event":"asks","threads":[]}"#);
}

#[test]
fn a_threads_ask_takes_the_keyboard_only_from_the_agents_surface_and_the_pointer_only_over_it() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.listen_to_pointer().unwrap();
    app.open_toplevel("app", "test.app", (300, 200), 0xffc0_2020).unwrap();
    compositor.click(80, 80);
    app.roundtrip().unwrap();
    app.take_keys().unwrap();

    // A pinned drawer that does not have the keyboard.
    let _shell = open_drawer_beside_work(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-t2", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);

    // Typing goes on in the person's window, and Escape there is the app's.
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_A, true, 1);
        state.handle_key_from(InputSource::Human, KEY_A, false, 2);
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 3);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 4);
    });
    let heard: Vec<_> = app
        .take_keys()
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e, KeyEvent::Key { pressed: true, .. }))
        .collect();
    assert_eq!(
        heard,
        vec![
            KeyEvent::Key {
                key: KEY_A,
                pressed: true
            },
            KeyEvent::Key {
                key: KEY_ESC,
                pressed: true
            }
        ]
    );
    assert!(
        compositor.with(|s| s.ask_test_state()).is_some(),
        "Escape in a window refused the ask"
    );

    // The confirm chord pressed in the window says no yes to the thread's
    // act: the person may mean it for an ask of their own to come.
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(150)).is_none(),
        "the chord pressed in a window answered a thread's ask"
    );
    // A click on Yes, from the person's pointer, once ready, is a yes.
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    wait_for_no_ask(&compositor);

    // With the keyboard in the Agent's surface, the ask takes it: Escape is a no.
    send_thread_ask(&mut rh, "ask-t3", THREAD, THREAD_ACT);
    wait_for_ask(&compositor);
    // A click on the ask, away from its buttons, gives the surface the keyboard.
    let surface_click = (drawer_rect().x + 20, 40);
    compositor.click(surface_click.0, surface_click.1);
    app.roundtrip().unwrap();
    assert!(
        app.take_keys().unwrap().contains(&KeyEvent::Leave),
        "the window keeps the keyboard"
    );
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 5);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 6);
    });
    let reply = rh.recv();
    assert!(
        reply.contains(r#""decision":"no""#) && reply.contains(r#""id":"ask-t3""#),
        "{reply}"
    );
}

#[test]
fn the_persons_own_ask_goes_first_and_the_threads_waits_again_its_half_second_afresh() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _shell = open_drawer(&compositor);
    let mut thread_rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut thread_rh, "ask-t4", THREAD, THREAD_ACT);
    wait_for_ask_ready(&compositor);

    let mut person_rh = RootHelperClient::connect(&socket);
    person_rh.send(r#"{"op":"ask","id":"ask-p1","caller":"person","act":"action: software update"}"#);
    let deadline = Instant::now() + Duration::from_secs(2);
    let person = loop {
        if let Some(state) = compositor.with(|s| s.ask_test_state())
            && state.thread.is_none()
        {
            break state;
        }
        assert!(Instant::now() < deadline, "the person's ask did not go first");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(
        person.region.width,
        common::OUTPUT_SIZE.0,
        "the person's ask is over the display"
    );
    assert_eq!(
        compositor.with(|s| s.ask_waiting_threads_for_tests()),
        vec![THREAD.to_string()]
    );
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(person_rh.recv().contains(r#""decision":"yes""#));
    assert!(
        thread_rh.try_recv(Duration::from_millis(100)).is_none(),
        "the chord answered the person's ask alone"
    );

    let again = wait_for_ask(&compositor);
    assert_eq!(again.thread.as_deref(), Some(THREAD));
    assert!(!again.ready, "the thread's ask waits its half second afresh");
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        thread_rh.try_recv(Duration::from_millis(100)).is_none(),
        "a chord before the wait counts for nothing"
    );
}

#[test]
fn a_threads_ask_goes_back_to_wait_when_the_agents_surface_goes_and_shows_again_when_it_returns() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let shell = open_drawer(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-t5", THREAD, THREAD_ACT);
    wait_for_ask_ready(&compositor);

    drop(shell);
    wait_for_no_ask(&compositor);
    assert_eq!(
        compositor.with(|s| s.ask_waiting_threads_for_tests()),
        vec![THREAD.to_string()]
    );
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(100)).is_none(),
        "nothing answers an ask that is not shown"
    );

    let _shell = open_drawer(&compositor);
    let again = wait_for_ask(&compositor);
    assert_eq!(again.id, "ask-t5");
    assert!(!again.ready);
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(rh.recv().contains(r#""decision":"yes""#));
}

#[test]
fn a_threads_ask_sent_again_after_a_restart_waits_its_half_second_afresh() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _shell = open_drawer(&compositor);
    let mut control = Control::connect(&compositor);
    let mut before = RootHelperClient::connect(&socket);
    send_thread_ask(&mut before, "rh-1-1", THREAD, THREAD_ACT);
    wait_for_ask_ready(&compositor);
    assert_eq!(
        next_asks_event(&mut control),
        format!(r#"{{"event":"asks","threads":["{THREAD}"]}}"#)
    );

    // The root helper's side goes away and comes back with the same act.
    drop(before);
    wait_for_no_ask(&compositor);
    assert_eq!(next_asks_event(&mut control), r#"{"event":"asks","threads":[]}"#);
    let mut after = RootHelperClient::connect(&socket);
    send_thread_ask(&mut after, "rh-2-1", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.act, THREAD_ACT);
    assert!(!shown.ready, "a re-shown ask waits its half second afresh");
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(after.try_recv(Duration::from_millis(100)).is_none());
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(after.recv().contains(r#""id":"rh-2-1""#));
}

#[test]
fn a_stop_refuses_every_threads_ask_and_leaves_the_persons() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-t6", THREAD, THREAD_ACT);
    send_thread_ask(&mut rh, "ask-t7", "t-aaaaaaaaaaaa", "command: /usr/bin/true\nin: /");
    wait_for_ask(&compositor);
    assert_eq!(
        compositor.with(|s| s.ask_waiting_threads_for_tests()),
        vec![THREAD.to_string(), "t-aaaaaaaaaaaa".to_string()]
    );

    assert_eq!(
        control_reply(&mut control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let mut replies = [rh.recv(), rh.recv()];
    replies.sort();
    for (reply, id) in replies.iter().zip(["ask-t6", "ask-t7"]) {
        assert!(
            reply.contains(&format!(r#""id":"{id}""#))
                && reply.contains(r#""decision":"no""#)
                && reply.contains(r#""reason":"stopped""#),
            "{reply}"
        );
    }
    wait_for_no_ask(&compositor);
    assert!(compositor.with(|s| s.ask_waiting_threads_for_tests()).is_empty());
}

#[test]
fn a_threads_ask_must_name_a_valid_thread_and_the_persons_none() {
    let (_compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    for (request, expected) in [
        (
            r#"{"op":"ask","id":"a","caller":"thread","act":"x"}"#,
            "names its thread",
        ),
        (
            r#"{"op":"ask","id":"a","caller":"person","thread":"t-0123456789ab","act":"x"}"#,
            "names no thread",
        ),
        (
            r#"{"op":"ask","id":"a","caller":"thread","thread":"t 1","act":"x"}"#,
            "no valid thread",
        ),
        (
            r#"{"op":"ask","id":"a","caller":"thread","thread":7,"act":"x"}"#,
            "thread",
        ),
        (r#"{"op":"ask","id":"a","caller":"lever","act":"x"}"#, "caller"),
    ] {
        rh.send(request);
        let reply = rh.recv();
        assert!(
            reply.contains(r#""reply":"error""#) && reply.contains(expected),
            "{request}: {reply}"
        );
    }
}

#[test]
fn a_threads_ask_waits_while_another_window_covers_the_popped_out_agents_surface() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut shell = compositor.shell();
    let _agent_win = shell
        .open_toplevel(
            "Agent",
            crowbar_compositor::agent::AGENT_APP_ID,
            (500, 400),
            0xff20_6040,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let mut app = compositor.app();
    let _cover = app
        .open_toplevel_maximized("cover", "test.cover", (300, 200), 0xffc0_2020, true)
        .unwrap();
    app.roundtrip().unwrap();

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-cov", THREAD, THREAD_ACT);
    thread::sleep(Duration::from_millis(200));
    assert!(
        compositor.with(|s| s.ask_test_state()).is_none(),
        "a thread's ask drew over the window that covers the Agent's surface"
    );
    assert_eq!(
        compositor.with(|s| s.ask_waiting_threads_for_tests()),
        vec![THREAD.to_string()]
    );

    // The window over it goes: the ask shows over the Agent's surface.
    drop(app);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.thread.as_deref(), Some(THREAD));
}

#[test]
fn a_threads_ask_waits_while_too_little_of_the_agents_surface_shows_for_its_card() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{BOTTOM, RIGHT, TOP},
        keyboard_interactivity::ON_DEMAND,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: crowbar_compositor::agent::AGENT_NAMESPACE,
                size: (200, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-narrow", THREAD, THREAD_ACT);
    thread::sleep(Duration::from_millis(200));
    assert!(
        compositor.with(|s| s.ask_test_state()).is_none(),
        "a thread's ask showed in a surface too narrow for its card"
    );
    assert_eq!(
        compositor.with(|s| s.ask_waiting_threads_for_tests()),
        vec![THREAD.to_string()]
    );
    drop(shell);

    // A drawer as narrow as the narrowest card, as on a small display at a
    // high scale, shows it.
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: crowbar_compositor::agent::AGENT_NAMESPACE,
                size: (256, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let shown = wait_for_ask(&compositor);
    assert!(
        rect_inside(shown.card_rect, shown.region),
        "{:?} in {:?}",
        shown.card_rect,
        shown.region
    );
    assert!(shown.hint_rect.y + shown.hint_rect.height <= shown.yes_rect.y);
}

#[test]
fn a_window_moved_across_a_threads_ask_follows_the_pointer_and_lets_go_with_it() {
    const KEY_SUPER: u32 = 125;
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    app.open_toplevel("app", "test.app", (200, 100), 0xffc0_2020).unwrap();
    app.roundtrip().unwrap();
    let _shell = open_drawer(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-move", THREAD, THREAD_ACT);
    let shown = wait_ask_ready_then(&compositor);
    let start = compositor.with(|s| s.window_rects()[0]);

    // Super and the left button move the window; the pointer is carried
    // over the ask and let go over its Yes.
    let grab_at = (f64::from(start.x + 20), f64::from(start.y + 20));
    let yes = (
        f64::from(shown.yes_rect.x + shown.yes_rect.width / 2),
        f64::from(shown.yes_rect.y + shown.yes_rect.height / 2),
    );
    compositor.with(move |state| {
        state.pointer_moved_at(grab_at.0, grab_at.1, 20);
        state.handle_key_from(InputSource::Human, KEY_SUPER, true, 21);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 22);
        state.pointer_moved_at(yes.0, yes.1, 23);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 24);
        state.handle_key_from(InputSource::Human, KEY_SUPER, false, 25);
    });
    let moved = compositor.with(|s| s.window_rects()[0]);
    assert_ne!(
        (moved.x, moved.y),
        (start.x, start.y),
        "the window did not follow the pointer over the ask"
    );
    // The release ended the move: the window stays when the pointer goes on.
    compositor.with(|state| state.pointer_moved_at(40.0, 40.0, 26));
    assert_eq!(
        compositor.with(|s| s.window_rects()[0]),
        moved,
        "the move went on after the button was let go"
    );
    assert!(
        rh.try_recv(Duration::from_millis(150)).is_none(),
        "a move's release counted as a yes"
    );
    assert!(compositor.with(|s| s.ask_test_state()).is_some());
}

fn wait_ask_ready_then(compositor: &Compositor) -> crowbar_compositor::AskTestState {
    wait_for_ask(compositor);
    wait_for_ask_ready(compositor)
}

#[test]
fn threads_asks_have_a_bound_of_their_own_and_the_persons_ask_still_goes_through() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    for n in 0..crowbar_compositor::ask::MAX_QUEUED_THREAD_ASKS {
        send_thread_ask(&mut rh, &format!("ask-full-{n}"), THREAD, THREAD_ACT);
    }
    send_thread_ask(&mut rh, "ask-one-too-many", THREAD, THREAD_ACT);
    let refused = rh.recv();
    assert!(refused.contains("too many asks are waiting"), "{refused}");

    let mut person = RootHelperClient::connect(&socket);
    person.send(r#"{"op":"ask","id":"ask-person","caller":"person","act":"action: software update"}"#);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.id, "ask-person");
    assert!(shown.thread.is_none());
}

#[test]
fn a_threads_ask_that_comes_while_the_agent_is_stopped_is_refused() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor);
    assert_eq!(
        control_reply(&mut control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-after-stop", THREAD, THREAD_ACT);
    let reply = rh.recv();
    assert!(
        reply.contains(r#""decision":"no""#) && reply.contains(r#""reason":"stopped""#),
        "{reply}"
    );
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
    // The person's own ask is theirs to answer, stopped Agent or not.
    rh.send(r#"{"op":"ask","id":"ask-person","caller":"person","act":"action: software update"}"#);
    assert_eq!(wait_for_ask(&compositor).id, "ask-person");
}

#[test]
fn a_threads_ask_waits_while_a_shell_layer_above_the_drawer_covers_it() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{RIGHT, TOP},
        keyboard_interactivity::NONE,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _drawer = open_drawer(&compositor);
    // The launcher, say, opened over the drawer's top.
    let mut launcher = compositor.shell();
    launcher
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: "crowbaros-launcher",
                size: (500, 300),
                anchor: TOP | RIGHT,
                exclusive_zone: -1,
                keyboard: NONE,
            },
            0xff30_3030,
        )
        .unwrap();
    launcher.roundtrip().unwrap();

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-under-launcher", THREAD, THREAD_ACT);
    thread::sleep(Duration::from_millis(200));
    assert!(
        compositor.with(|s| s.ask_test_state()).is_none(),
        "a thread's ask drew over the launcher"
    );
    drop(launcher);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.id, "ask-under-launcher");
}

#[test]
fn a_threads_ask_waits_while_the_launcher_covers_the_popped_out_agents_surface() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{LEFT, TOP},
        keyboard_interactivity::NONE,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut shell = compositor.shell();
    let _agent_win = shell
        .open_toplevel(
            "Agent",
            crowbar_compositor::agent::AGENT_APP_ID,
            (500, 400),
            0xff20_6040,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let agent = compositor.with(|s| s.window_rects()[0]);
    let mut launcher = compositor.shell();
    launcher
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: "crowbaros-launcher",
                size: (agent.x as u32 + 200, agent.y as u32 + 200),
                anchor: TOP | LEFT,
                exclusive_zone: -1,
                keyboard: NONE,
            },
            0xff30_3030,
        )
        .unwrap();
    launcher.roundtrip().unwrap();
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-launcher-win", THREAD, THREAD_ACT);
    thread::sleep(Duration::from_millis(200));
    assert!(
        compositor.with(|s| s.ask_test_state()).is_none(),
        "a thread's ask drew over the launcher on the popped-out surface"
    );
    drop(launcher);
    assert_eq!(wait_for_ask(&compositor).id, "ask-launcher-win");
}

#[test]
fn a_shell_layer_that_holds_the_keyboard_keeps_the_chord_from_a_threads_ask() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{BOTTOM, LEFT, TOP},
        keyboard_interactivity::EXCLUSIVE,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _drawer = open_drawer(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-exclusive", THREAD, THREAD_ACT);
    wait_for_ask_ready(&compositor);
    // The launcher opens on the other side, and takes the keyboard.
    let mut launcher = compositor.shell();
    launcher.listen_to_keyboard().unwrap();
    launcher
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: "crowbaros-launcher",
                size: (300, 0),
                anchor: TOP | BOTTOM | LEFT,
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            0xff30_3030,
        )
        .unwrap();
    launcher.roundtrip().unwrap();
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(150)).is_none(),
        "the chord pressed in the launcher answered a thread's ask"
    );
    drop(launcher);
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(rh.recv().contains(r#""decision":"yes""#));
}

#[test]
fn a_fullscreen_popped_out_agents_surface_shows_its_ask_over_the_bar_and_the_mark() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{LEFT, RIGHT, TOP},
        keyboard_interactivity::NONE,
    };
    const KEY_SUPER: u32 = 125;
    const KEY_F: u32 = 33;
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut bar = compositor.shell();
    bar.open_layer(
        LayerRequest {
            namespace: "test-bar",
            layer: 2,
            anchor: TOP | LEFT | RIGHT,
            size: (0, 30),
            exclusive_zone: 30,
            keyboard: NONE,
        },
        0xff20_2020,
    )
    .unwrap();
    let mut shell = compositor.shell();
    let agent_win = shell
        .open_toplevel(
            "Agent",
            crowbar_compositor::agent::AGENT_APP_ID,
            (500, 400),
            0xff20_6040,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    // The person makes the Agent's window fullscreen; the shell's mark
    // floats over it, as it does over any fullscreen window.
    compositor.click(200, 200);
    for (key, pressed) in [(KEY_SUPER, true), (KEY_F, true), (KEY_F, false), (KEY_SUPER, false)] {
        compositor.with(move |s| s.handle_key_from(InputSource::Human, key, pressed, 1));
    }
    shell.roundtrip().unwrap();
    shell.redraw(&agent_win, (1, 1), 0xff20_6040).unwrap();
    let mut mark = compositor.shell();
    mark.open_layer(
        LayerRequest {
            namespace: crowbar_compositor::agent::MARK_NAMESPACE,
            layer: OVERLAY_LAYER,
            anchor: TOP | RIGHT,
            size: (160, 40),
            exclusive_zone: -1,
            keyboard: NONE,
        },
        0xff40_4040,
    )
    .unwrap();
    mark.roundtrip().unwrap();

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-fullscreen", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.id, "ask-fullscreen");
    assert_eq!((shown.region.width, shown.region.height), common::OUTPUT_SIZE);
}

#[test]
fn a_maximized_popped_out_agents_surface_shows_its_ask_beside_the_dock() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::BOTTOM, keyboard_interactivity::NONE,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    // The dock: a TOP layer taller than the room it keeps, so it reaches
    // into a maximized window's rectangle.
    let mut dock = compositor.shell();
    dock.open_layer(
        LayerRequest {
            namespace: "test-dock",
            layer: 2,
            anchor: BOTTOM,
            size: (260, 76),
            exclusive_zone: 48,
            keyboard: NONE,
        },
        0xff20_2020,
    )
    .unwrap();
    dock.roundtrip().unwrap();
    let mut shell = compositor.shell();
    let _agent_win = shell
        .open_toplevel_maximized(
            "Agent",
            crowbar_compositor::agent::AGENT_APP_ID,
            (500, 400),
            0xff20_6040,
            true,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let agent = compositor.with(|s| s.window_rects()[0]);
    let dock_top = common::OUTPUT_SIZE.1 - 76;
    assert!(
        agent.y + agent.height > dock_top,
        "the window does not reach the dock: {agent:?}"
    );

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-dock", THREAD, THREAD_ACT);
    assert_eq!(wait_for_ask(&compositor).id, "ask-dock");
}

#[test]
fn only_a_layer_on_the_agents_surfaces_own_display_holds_its_ask_back() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{LEFT, TOP},
        keyboard_interactivity::NONE,
    };
    const KEY_SUPER: u32 = 125;
    let (compositor, socket) = start_with_root_helper(own_uid());
    let (w, _) = common::OUTPUT_SIZE;
    // A second display to the left of the first.
    compositor.with(move |state| {
        let ext = state.add_output("EXT-2", common::OUTPUT_SIZE, 60_000);
        state.set_output_position(ext, (-w, 0));
    });
    let mut shell = compositor.shell();
    let _agent_win = shell
        .open_toplevel(
            "Agent",
            crowbar_compositor::agent::AGENT_APP_ID,
            (500, 400),
            0xff20_6040,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    // The person moves the Agent's window across the edge: its corner, and
    // 300 pixels, on the second display, and the rest on the first.
    let start = compositor.with(|s| s.window_rects()[0]);
    let grab = (f64::from(start.x + 20), f64::from(start.y + 20));
    let dx = f64::from(-300 - start.x);
    compositor.with(move |state| {
        state.pointer_moved_at(grab.0, grab.1, 1);
        state.handle_key_from(InputSource::Human, KEY_SUPER, true, 2);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, true, 3);
        state.pointer_moved_at(grab.0 + dx, grab.1, 4);
        state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 5);
        state.handle_key_from(InputSource::Human, KEY_SUPER, false, 6);
    });
    let agent = compositor.with(|s| s.window_rects()[0]);
    assert!(
        agent.x < 0 && agent.x + agent.width > 0,
        "the window does not span the edge: {agent:?}"
    );

    // The launcher opens on the first display, over the window's part there.
    let mut launcher = compositor.shell();
    launcher
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: "crowbaros-launcher",
                size: (600, 600),
                anchor: TOP | LEFT,
                exclusive_zone: -1,
                keyboard: NONE,
            },
            0xff30_3030,
        )
        .unwrap();
    launcher.roundtrip().unwrap();
    let launcher_rect = compositor.with(|s| {
        s.layer_rects_by_namespace()
            .into_iter()
            .find(|(namespace, _)| namespace == "crowbaros-launcher")
            .map(|(_, rect)| rect)
    });
    let launcher_rect = launcher_rect.expect("the launcher is shown");
    assert!(
        launcher_rect.overlaps(&agent) && launcher_rect.x >= 0,
        "{launcher_rect:?} {agent:?}"
    );

    // The ask shows on the window's own display, where nothing covers it.
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-two-displays", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    assert!(
        shown.region.x + shown.region.width <= 0,
        "the card left the window's display: {:?}",
        shown.region
    );
}
