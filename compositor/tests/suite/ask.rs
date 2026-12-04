//! Fulcrum's self-rendered system asks and root-helper socket (ADR 0054, ADR 0055).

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
    ask::{ASK_AUTHORITY_STRIPE, ASK_CARD_BG, ASK_CARD_BORDER, VERSION},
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

struct RootHelperClient {
    stream: UnixStream,
}

impl RootHelperClient {
    fn connect(path: &Path) -> Self {
        let mut stream = UnixStream::connect(path).expect("connect to root helper socket");
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        write_frame(&mut stream, &format!(r#"{{"version":{VERSION}}}"#));
        let hello = read_frame(&mut stream).expect("version handshake reply");
        assert_eq!(hello, format!(r#"{{"version":{VERSION}}}"#));
        Self { stream }
    }

    fn send(&mut self, json: &str) {
        write_frame(&mut self.stream, json);
    }

    fn recv(&mut self) -> String {
        read_frame(&mut self.stream).expect("reply frame")
    }

    fn try_recv(&mut self, wait: Duration) -> Option<String> {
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

fn start_with_root_helper(uid: u32) -> (Compositor, PathBuf) {
    let compositor = Compositor::start();
    let socket = compositor.dir.join("root-helper");
    let path = socket.clone();
    compositor.with(move |state| {
        state.listen_for_root_helper(&path, uid).unwrap();
    });
    (compositor, socket)
}

fn wait_for_ask(compositor: &Compositor) -> crowbar_compositor::AskTestState {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if let Some(state) = compositor.with(|s| s.ask_test_state()) {
            return state;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for ask to become active");
}

fn wait_for_ask_ready(compositor: &Compositor) -> crowbar_compositor::AskTestState {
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

fn wait_for_no_ask(compositor: &Compositor) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if compositor.with(|s| s.ask_test_state().is_none()) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for ask to clear");
}

fn press_confirm_chord(compositor: &Compositor, source: InputSource) {
    compositor.with(move |state| {
        state.handle_key_from(source, KEY_CTRL, true, 1);
        state.handle_key_from(source, KEY_ALT, true, 2);
        state.handle_key_from(source, KEY_ENTER, true, 3);
        state.handle_key_from(source, KEY_ENTER, false, 4);
        state.handle_key_from(source, KEY_ALT, false, 5);
        state.handle_key_from(source, KEY_CTRL, false, 6);
    });
}

fn click_rect(compositor: &Compositor, rect: crowbar_compositor::geometry::Rect, source: InputSource) {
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
    thread::sleep(ASK_DWELL + Duration::from_millis(80));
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

    thread::sleep(ASK_DWELL + Duration::from_millis(80));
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
        s.set_ask_covered_for_tests(true);
        s.set_ask_covered_for_tests(false);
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
    thread::sleep(ASK_DWELL + Duration::from_millis(80));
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

fn serde_escape(s: &str) -> String {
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
