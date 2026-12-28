//! Fulcrum's self-rendered asks and root-helper socket.

use crate::common;

use std::fmt::Write as _;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use common::{Compositor, WAIT, another_uid, control::Control, json::Json, own_uid};
use crowbar_compositor::{
    ASK_DWELL, InputSource,
    ask::{ASK_AUTHORITY_MARK, ASK_CARD_BG, ASK_CARD_EDGE, ASK_ROWS_BG, AskFace, MAX_QUEUED_ASKS, VERSION},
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

/// Lengthens the wait before a yes counts, so that a yes too early for it can
/// be told however long the test takes to give it.
pub(super) fn lengthen_ask_wait(compositor: &Compositor) {
    compositor.with(|state| state.set_ask_dwell_for_tests(Duration::from_secs(60)));
}

/// Puts back the half second a yes waits, for the ask that shows too.
pub(super) fn restore_ask_wait(compositor: &Compositor) {
    compositor.with(|state| state.set_ask_dwell_for_tests(ASK_DWELL));
}

pub(super) fn wait_for_ask(compositor: &Compositor) -> crowbar_compositor::AskTestState {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if let Some(state) = compositor.with(|s| s.ask_test_state()) {
            return state;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for ask to become active");
}

pub(super) fn wait_for_ask_ready(compositor: &Compositor) -> crowbar_compositor::AskTestState {
    let deadline = Instant::now() + WAIT;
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
    let deadline = Instant::now() + WAIT;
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
    for version in [1, 99] {
        let mut bad_ver = UnixStream::connect(&socket).unwrap();
        bad_ver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write_frame(&mut bad_ver, &format!(r#"{{"version":{version}}}"#));
        assert!(
            read_frame(&mut bad_ver).is_none(),
            "version {version} must be disconnected without a reply"
        );
    }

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
    let act = install_act("ripgrep");
    lengthen_ask_wait(&compositor);
    rh.send(&person_ask("ask-1", &act));
    let shown = wait_for_ask(&compositor);
    assert!(!shown.scrollable);
    assert!(!shown.ready);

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

    restore_ask_wait(&compositor);
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""reply":"ask""#), "{reply}");
    assert!(reply.contains(r#""id":"ask-1""#), "{reply}");
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(echoes(&reply, &act), "the exact act must be echoed: {reply}");
    wait_for_no_ask(&compositor);
}

#[test]
fn real_pointer_click_on_yes_answers_after_half_second_never_sooner() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    let act = act_json(
        "Remove software",
        None,
        &[
            ("Packages", "tree", true),
            ("Command", "/usr/bin/xbps-remove -y -- tree", true),
        ],
    );
    lengthen_ask_wait(&compositor);
    rh.send(&person_ask("ask-ptr", &act));
    let shown = wait_for_ask(&compositor);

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

    restore_ask_wait(&compositor);
    wait_for_ask_ready(&compositor);
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(echoes(&reply, &act), "{reply}");
    wait_for_no_ask(&compositor);
}

#[test]
fn agent_pointer_virtual_input_and_clients_never_count() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("ask-sec", &install_act("fd")));
    let shown = wait_for_ask(&compositor);

    wait_for_ask_ready(&compositor);

    for fake in [InputSource::Agent, InputSource::Virtual] {
        press_confirm_chord(&compositor, fake);
        click_rect(&compositor, shown.yes_rect, fake);
        click_rect(&compositor, shown.no_rect, fake);
        compositor.with(move |state| {
            state.handle_key_from(fake, KEY_ESC, true, 20);
            state.handle_key_from(fake, KEY_ESC, false, 21);
        });
    }

    control.send(r#"{"op":"confirm_ask"}"#);
    let ctrl_reply = control.message();
    assert!(ctrl_reply.contains(r#""reply":"error""#), "{ctrl_reply}");

    assert!(
        rh.try_recv(Duration::from_millis(100)).is_none(),
        "non-human input answered the ask"
    );
    assert!(compositor.with(|s| s.ask_test_state().is_some()));

    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
}

#[test]
fn covered_locked_or_changed_ask_restarts_the_half_second_wait() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("ask-reset", &install_act("jq")));
    wait_for_ask(&compositor);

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

    wait_for_ask_ready(&compositor);
    let act2 = install_act("jq ripgrep");
    rh.send(&format!(r#"{{"op":"update","id":"ask-reset","act":{act2}}}"#));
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

    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(echoes(&reply, &act2), "must echo updated act: {reply}");
}

#[test]
fn a_long_act_is_answered_without_scrolling_and_scrolling_keeps_the_wait() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    let act = batch_json(
        &(1..=30)
            .map(|i| install_act(&format!("pkg-{i:02}")))
            .collect::<Vec<_>>(),
    );
    lengthen_ask_wait(&compositor);
    rh.send(&person_ask("ask-long", &act));
    let shown = wait_for_ask(&compositor);
    assert!(shown.scrollable, "a batch of 30 acts should require scrolling");
    assert!(shown.max_scroll > 0);
    assert_eq!(shown.scroll_y, 0);
    assert!(!shown.ready);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(50)).is_none(),
        "a yes before the half-second wait counts for nothing"
    );

    compositor.with(|s| s.pointer_axis_from(InputSource::Agent, 0.0, 500.0, 1));
    compositor.with(|s| s.pointer_axis_from(InputSource::Virtual, 0.0, 500.0, 2));
    assert_eq!(compositor.with(|s| s.ask_test_state().unwrap().scroll_y), 0);

    restore_ask_wait(&compositor);
    let ready = wait_for_ask_ready(&compositor);
    assert_eq!(ready.scroll_y, 0, "Yes is ready with the act at its top");

    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_END, true, 3);
        s.handle_key_from(InputSource::Human, KEY_END, false, 4);
        let at_end = s.ask_test_state().unwrap();
        assert_eq!(at_end.scroll_y, at_end.max_scroll);
        assert!(at_end.ready, "scrolling does not restart the wait");
        s.handle_key_from(InputSource::Human, KEY_UP, true, 5);
        s.handle_key_from(InputSource::Human, KEY_UP, false, 6);
        let back = s.ask_test_state().unwrap();
        assert!(back.scroll_y < back.max_scroll && back.ready);
    });
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert!(echoes(&reply, &act), "{reply}");
}

#[test]
fn an_ask_draws_its_title_sentence_and_rows_in_their_slots_and_machine_text_alone_in_monospace() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    let act = act_json(
        "Copy a core dump",
        Some("Programs running as you can read the copy, the Agent among them."),
        &[
            ("Core", "core.crowbar-lever.812.1765300000", true),
            ("Program", "crowbar-lever", true),
            ("Size", "1.5 KiB (1536 bytes)", false),
            (
                "Copy to",
                "/home/crowbar/.cache/crowbaros/cores/core.crowbar-lever.812.1765300000",
                true,
            ),
        ],
    );
    rh.send(&person_ask("core", &act));
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.title, "Copy a core dump");
    assert_eq!(shown.asked_for, "Asked for by your desktop");
    assert_eq!(
        shown.body,
        [
            (
                AskFace::Words,
                "Programs running as you can read the copy, the Agent among them."
            ),
            (AskFace::Label, "Core"),
            (AskFace::Machine, "core.crowbar-lever.812.1765300000"),
            (AskFace::Label, "Program"),
            (AskFace::Machine, "crowbar-lever"),
            (AskFace::Label, "Size"),
            (AskFace::Words, "1.5 KiB (1536 bytes)"),
            (AskFace::Label, "Copy to"),
            (
                AskFace::Machine,
                "/home/crowbar/.cache/crowbaros/cores/core.crowbar-lever.812.1765300000"
            ),
        ]
        .map(|(face, text)| (face, text.to_string()))
    );
    assert!(shows_act(&shown, &act));
}

#[test]
fn a_batch_is_titled_by_its_count_and_each_act_is_a_numbered_group() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    let restart = act_json(
        "Restart the machine",
        Some("The machine restarts now, and apps close without saving."),
        &[("Command", "/usr/bin/reboot", true)],
    );
    rh.send(&person_ask("batch", &batch_json(&[install_act("tree"), restart])));
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.title, "2 acts as root");
    assert_eq!(
        shown.body,
        [
            (AskFace::Heading, "1. Install software"),
            (AskFace::Label, "Packages"),
            (AskFace::Machine, "tree"),
            (AskFace::Label, "Command"),
            (AskFace::Machine, "/usr/bin/xbps-install -y -- tree"),
            (AskFace::Heading, "2. Restart the machine"),
            (
                AskFace::Words,
                "The machine restarts now, and apps close without saving."
            ),
            (AskFace::Label, "Command"),
            (AskFace::Machine, "/usr/bin/reboot"),
        ]
        .map(|(face, text)| (face, text.to_string()))
    );
}

#[test]
fn a_word_holding_a_line_break_or_a_control_is_drawn_escaped_and_forges_no_title_label_or_row() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    let act = act_json(
        "Run a command as root\nInstall software",
        Some("Runs.\nCommand: /usr/bin/true"),
        &[
            (
                "Command\u{202e}",
                "/usr/bin/sh -c 'x'\nIn: /\u{2066}\t\u{0}\u{1b}[2J\u{200b}",
                true,
            ),
            ("In", "/\r\nPackages: tree", false),
        ],
    );
    rh.send(&person_ask("forged", &act));
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.title, "Run a command as root\\u{000A}Install software");
    assert_eq!(
        shown.body,
        [
            (AskFace::Words, "Runs.\\u{000A}Command: /usr/bin/true"),
            (AskFace::Label, "Command\\u{202E}"),
            (
                AskFace::Machine,
                "/usr/bin/sh -c 'x'\\u{000A}In: /\\u{2066}\\u{0009}\\u{0000}\\u{001B}[2J\\u{200B}"
            ),
            (AskFace::Label, "In"),
            (AskFace::Words, "/\\u{000D}\\u{000A}Packages: tree"),
        ]
        .map(|(face, text)| (face, text.to_string()))
    );
    for (_, text) in &shown.body {
        assert!(!text.chars().any(char::is_control), "{text:?}");
        assert!(!text.contains('\u{202e}') && !text.contains('\u{2066}') && !text.contains('\u{200b}'));
    }
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(
        echoes(&reply, &act),
        "the act is echoed as it was sent, unescaped: {reply}"
    );
}

#[test]
fn an_act_that_is_one_string_or_holds_a_field_fulcrum_does_not_know_is_refused() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);
    for act in [
        r#""action: software install\npackages: tree""#.to_string(),
        r#"{"title":"Install software"}"#.into(),
        r#"{"title":"Install software","rows":[{"label":"Packages","value":"tree"}]}"#.into(),
        r#"{"title":"Install software","rows":[{"label":"Packages","value":"tree","machine":true,"x":1}]}"#.into(),
        r#"{"title":"Install software","rows":[{"label":"Packages","value":"tree","machine":true}],"icon":"x"}"#.into(),
    ] {
        rh.send(&person_ask("bad", &act));
        let reply = rh.recv();
        assert!(reply.contains(r#""reply":"error""#), "{act}: {reply}");
        assert!(reply.contains("ask requires an act"), "{act}: {reply}");
    }
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
}

#[test]
fn escape_and_no_button_refuse_immediately() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut rh = RootHelperClient::connect(&socket);

    rh.send(&person_ask("esc-1", &install_act("htop")));
    wait_for_ask(&compositor);
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    let reply = rh.recv();
    assert!(reply.contains(r#""id":"esc-1""#), "{reply}");
    assert!(reply.contains(r#""decision":"no""#), "{reply}");
    wait_for_no_ask(&compositor);

    let long_act = batch_json(&(0..30).map(|i| install_act(&format!("pkg-{i}"))).collect::<Vec<_>>());
    rh.send(&person_ask("no-btn", &long_act));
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

    {
        let mut rh = RootHelperClient::connect(&socket);
        rh.send(&person_ask("drop-1", &install_act("bat")));
        wait_for_ask(&compositor);
    }
    wait_for_no_ask(&compositor);

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("cancel-1", &install_act("bat")));
    wait_for_ask(&compositor);
    rh.send(r#"{"op":"cancel","id":"cancel-1"}"#);
    assert_eq!(rh.recv(), r#"{"reply":"ok"}"#);
    wait_for_no_ask(&compositor);
}

fn set_canvas(control: &mut Control, background: &str) {
    let request =
        format!(r##"{{"op":"set_theme","focused":"#ff00ff","unfocused":"#00ff00","background":"{background}"}}"##);
    assert_eq!(control_reply(control, &request), r#"{"reply":"ok"}"#);
}

#[test]
fn a_waiting_ask_takes_the_desktop_tone_when_it_opens() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    for id in ["first", "second", "third", "fourth"] {
        rh.send(&person_ask(id, &install_act("tree")));
    }
    let deadline = Instant::now() + WAIT;
    while wait_for_ask(&compositor).count.as_deref() != Some("3 more waiting") {
        assert!(Instant::now() < deadline, "asks did not queue");
        thread::sleep(Duration::from_millis(10));
    }
    for (id, next_canvas, ground, well) in [
        ("first", "#fefefe", ASK_CARD_BG, ASK_ROWS_BG),
        ("second", "#111111", 0xfff7_f8fb, 0xffe9_edf4),
        ("third", "#ff0000", 0xff1c_1c1c, 0xff12_1212),
        ("fourth", "#feeeee", ASK_CARD_BG, ASK_ROWS_BG),
    ] {
        set_canvas(&mut control, next_canvas);
        let shown = wait_for_ask(&compositor);
        assert_eq!(shown.id, id);
        let card = shown.card_rect;
        let image = compositor.screen(0);
        assert_eq!(image.pixel(card.x + 4, card.y + 32), Some(ground));
        assert!(image.pixels.contains(&well));
        compositor.with(|state| {
            state.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
            state.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
        });
        assert!(rh.recv().contains(r#""decision":"no""#));
    }
    wait_for_no_ask(&compositor);
}

#[test]
fn ask_renders_from_root_owned_fonts_above_overlays_and_keeps_its_colours() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);

    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                namespace: "test-overlay",
                layer: 3,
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
    rh.send(&person_ask("render-1", &install_act("ripgrep")));
    let shown = wait_for_ask(&compositor);

    let paths = compositor.with(crowbar_compositor::State::ask_loaded_font_paths);
    assert!(!paths.is_empty(), "expected loaded root-owned system fonts");
    for path in &paths {
        assert!(
            !path.starts_with("/home") && !path.starts_with("/tmp"),
            "loaded font from untrusted path: {}",
            path.display()
        );
    }

    wait_for_ask_ready(&compositor);
    let before = compositor.screen(0);
    let card = shown.card_rect;
    assert_eq!(
        before.pixel(card.x + card.width / 2, card.y + 1),
        Some(ASK_AUTHORITY_MARK)
    );
    assert_eq!(before.pixel(card.x, card.y + card.height / 2), Some(ASK_CARD_EDGE));
    let mut act_text_pixels = 0usize;
    for y in shown.act_box_rect.y + 4..shown.act_box_rect.y + shown.act_box_rect.height - 4 {
        for x in shown.act_box_rect.x + 4..shown.act_box_rect.x + shown.act_box_rect.width - 4 {
            if let Some(p) = before.pixel(x, y)
                && p != ASK_ROWS_BG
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
    rh.send(&person_ask("early", &install_act("jq")));
    let shown = wait_for_ask(&compositor);
    let (cx, cy) = (
        f64::from(shown.yes_rect.x + shown.yes_rect.width / 2),
        f64::from(shown.yes_rect.y + shown.yes_rect.height / 2),
    );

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
    rh.send(&person_ask("held", &install_act("jq")));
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
        state.handle_key_from(InputSource::Human, KEY_SUPER, true, 5);
        state.handle_key_from(InputSource::Human, KEY_SUPER, false, 6);
        state.handle_key_from(InputSource::Human, KEY_ESC, true, 7);
        state.handle_key_from(InputSource::Human, KEY_ESC, false, 8);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);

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

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("held", &install_act("jq")));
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

    compositor.with(|state| state.pointer_button_from(InputSource::Human, BTN_LEFT, false, 4));
    let after: Vec<_> = app.take_pointer_events().unwrap().into_iter().map(|e| e.name).collect();
    assert!(!after.contains(&"button"), "{after:?}");
}

#[test]
fn no_trusted_font_refuses_every_ask() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    compositor.with(crowbar_compositor::State::ask_forget_fonts_for_tests);
    let mut rh = RootHelperClient::connect(&socket);
    let act = install_act("jq");
    rh.send(&person_ask("blind", &act));
    let reply = rh.recv();
    assert!(reply.contains(r#""id":"blind""#), "{reply}");
    assert!(reply.contains(r#""decision":"no""#), "{reply}");
    assert!(reply.contains(r#""reason":"no-trusted-fonts""#), "{reply}");
    assert!(echoes(&reply, &act), "{reply}");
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
        rh.send(&person_ask(&format!("q-{index}"), &install_act("jq")));
    }
    wait_for_ask(&compositor);
    assert!(
        rh.try_recv(Duration::from_millis(100)).is_none(),
        "a queued ask was answered"
    );
    rh.send(&person_ask("one-too-many", &install_act("jq")));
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
        });
    };
    // Flush SlowDisplay's initial pending frame before raising the ask.
    show_frame();

    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("slow", &install_act("jq")));
    wait_for_ask(&compositor);

    thread::sleep(ASK_DWELL + Duration::from_millis(150));
    assert!(!compositor.with(|s| s.ask_test_state().unwrap().ready));
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "a yes counted for an ask no display had shown"
    );

    show_frame();
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(80)).is_none(),
        "a yes counted as soon as the ask was shown"
    );
    let deadline = Instant::now() + WAIT;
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
        rh.send(&person_ask(id, &install_act(id)));
    }
    assert_eq!(wait_for_ask_ready(&compositor).id, "first");

    let shown_from = Instant::now();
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

    wait_for_ask_ready(&compositor);
    assert!(
        shown_from.elapsed() >= ASK_DWELL,
        "the second ask took the first one's wait"
    );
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
    rh.send(&person_ask("locked", &install_act("jq")));
    wait_for_ask(&compositor);
    app.roundtrip().unwrap();
    assert_eq!(app.take_keys().unwrap(), vec![KeyEvent::Leave]);

    control.send(r#"{"op":"lock"}"#);
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    control.send(r#"{"op":"unlock"}"#);
    assert_eq!(control.message(), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);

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
pub(super) fn screencopy(compositor: &Compositor, rect: crowbar_compositor::geometry::Rect) -> Vec<u32> {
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
    // Park pointer off any window so pointer-cursor pixels never vary between captures.
    compositor.pointer(crate::common::OUTPUT_SIZE.0 - 4, crate::common::OUTPUT_SIZE.1 - 4);
    let whole =
        crowbar_compositor::geometry::Rect::new(0, 0, crate::common::OUTPUT_SIZE.0, crate::common::OUTPUT_SIZE.1);
    let mut rh = RootHelperClient::connect(&socket);
    // Clear YOLO mode while raising each ask so it is not auto-approved.
    let raise = |rh: &mut RootHelperClient, id: &str| {
        compositor.with(|state| state.set_yolo_mode(false));
        rh.send(&person_ask(id, &install_act("jq")));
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

    let copy_before = screencopy(&compositor, whole);
    let shown = raise(&mut rh, "copy");
    let card = shown.card_rect;
    let screen = compositor.screen(0);
    assert_eq!(
        screen.pixel(card.x + card.width / 2, card.y + 1),
        Some(ASK_AUTHORITY_MARK)
    );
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
    let [r, g, b, _] = capture_during.pixel_rgba((card.x + card.width / 2) as u32, (card.y + 1) as u32);
    assert_ne!(
        0xff00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b),
        ASK_AUTHORITY_MARK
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
    rh.send(&person_ask("agent", &install_act("jq")));
    let shown = wait_for_ask_ready(&compositor);
    // Enable YOLO mode after the ask is shown so the Agent may access the window.
    compositor.with(|state| state.set_yolo_mode(true));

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
            control if (control as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", control as u32);
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

const OVERLAY_LAYER: u32 = 3;
pub(super) const THREAD: &str = "t-0123456789ab";
pub(super) const THREAD_ACT: &str = r#"{"title":"Install software","rows":[{"label":"Packages","value":"ripgrep","machine":true},{"label":"Command","value":"/usr/bin/xbps-install -y -- ripgrep","machine":true}]}"#;

/// An act as the root helper sends it: a title, a sentence when there is
/// one, and rows of label, value, and whether the value is machine text.
pub(super) fn act_json(title: &str, sentence: Option<&str>, rows: &[(&str, &str, bool)]) -> String {
    let sentence = sentence.map_or(String::new(), |sentence| {
        format!(r#","sentence":{}"#, serde_escape(sentence))
    });
    let rows = rows
        .iter()
        .map(|(label, value, machine)| {
            format!(
                r#"{{"label":{},"value":{},"machine":{machine}}}"#,
                serde_escape(label),
                serde_escape(value)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(r#"{{"title":{}{sentence},"rows":[{rows}]}}"#, serde_escape(title))
}

/// The act of installing `packages`, as the root helper words it.
pub(super) fn install_act(packages: &str) -> String {
    act_json(
        "Install software",
        None,
        &[
            ("Packages", packages, true),
            ("Command", &format!("/usr/bin/xbps-install -y -- {packages}"), true),
        ],
    )
}

pub(super) fn update_act() -> String {
    act_json(
        "Update all software",
        None,
        &[
            ("Command", "/usr/bin/xbps-install -Suy xbps", true),
            ("Then", "/usr/bin/xbps-install -Suy", true),
        ],
    )
}

/// A batch of `acts`, in order, titled by its count.
pub(super) fn batch_json(acts: &[String]) -> String {
    format!(
        r#"{{"title":"{} acts as root","acts":[{}]}}"#,
        acts.len(),
        acts.join(",")
    )
}

/// The person's own ask for `act`.
pub(super) fn person_ask(id: &str, act: &str) -> String {
    format!(
        r#"{{"op":"ask","id":{},"caller":"person","act":{act}}}"#,
        serde_escape(id)
    )
}

/// Whether `reply` echoes `act`, every word of it.
pub(super) fn echoes(reply: &str, act: &str) -> bool {
    Json::read(reply).get("act") == Some(&Json::read(act))
}

/// Whether the ask shows `act`, as the root helper sent it.
pub(super) fn shows_act(shown: &crowbar_compositor::AskTestState, act: &str) -> bool {
    shown.act.as_deref().map(Json::read) == Some(Json::read(act))
}

pub(super) fn send_thread_ask(rh: &mut RootHelperClient, id: &str, thread: &str, act: &str) {
    rh.send(&format!(
        r#"{{"op":"ask","id":"{id}","caller":"thread","thread":"{thread}","act":{act}}}"#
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
pub(super) fn open_drawer_beside_work(compositor: &Compositor) -> crowbar_probe::Client {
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

fn next_asks_event(control: &mut Control) -> String {
    let deadline = Instant::now() + WAIT;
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
fn recovery_does_not_disturb_a_person_or_thread_ask() {
    for thread in [false, true] {
        let (compositor, socket) = start_with_root_helper(own_uid());
        let mut rh = RootHelperClient::connect(&socket);
        let _shell = thread.then(|| open_drawer_beside_work(&compositor));
        let mut control = Control::connect(&compositor);
        let act = if thread {
            THREAD_ACT.to_owned()
        } else {
            install_act("ripgrep")
        };
        if thread {
            send_thread_ask(&mut rh, "recover-test", THREAD, &act);
            next_asks_event(&mut control);
        } else {
            rh.send(&person_ask("recover-test", &act));
        }
        assert!(shows_act(&wait_for_ask(&compositor), &act));
        compositor.chord(&[125, KEY_CTRL, 42, 19]);
        for key in [20, 48, 30] {
            compositor.chord(&[125, 42, key]);
        }
        assert!(
            control
                .ask(r#"{"op":"snapshot"}"#)
                .starts_with(r#"{"reply":"snapshot""#)
        );
        assert!(shows_act(&wait_for_ask(&compositor), &act));
        assert!(rh.try_recv(Duration::from_millis(50)).is_none());
    }
}

#[test]
fn the_mark_counts_each_protected_ask_while_lever_tracks_each_thread_once() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "first", THREAD, THREAD_ACT);
    let one = format!(r#"{{"event":"asks","threads":["{THREAD}"]}}"#);
    assert_eq!(next_asks_event(&mut control), one);
    send_thread_ask(&mut rh, "second", THREAD, THREAD_ACT);
    assert_eq!(
        next_asks_event(&mut control),
        format!(r#"{{"event":"asks","threads":["{THREAD}","{THREAD}"]}}"#)
    );
    assert_eq!(compositor.with(|s| s.ask_waiting_threads_for_tests()), [THREAD]);
    let _shell = open_drawer(&compositor);
    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(rh.recv().contains(r#""id":"first""#));
    assert_eq!(next_asks_event(&mut control), one);
    wait_for_ask_ready(&compositor);
    assert!(rh.try_recv(Duration::from_millis(50)).is_none());
    drop(rh);
    assert_eq!(next_asks_event(&mut control), r#"{"event":"asks","threads":[]}"#);
}

#[test]
fn a_threads_ask_waits_for_the_agents_surface_never_brings_it_up_and_shows_in_the_mark() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-t1", THREAD, THREAD_ACT);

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

    let shown_from = Instant::now();
    let _shell = open_drawer(&compositor);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.thread.as_deref(), Some(THREAD));
    assert!(shows_act(&shown, THREAD_ACT), "{:?}", shown.act);
    assert_eq!(shown.asked_for, format!("Asked for by the Agent, in thread {THREAD}"));
    assert_eq!(shown.region, drawer_rect());
    assert!(rect_inside(shown.card_rect, drawer_rect()), "{:?}", shown.card_rect);

    wait_for_ask_ready(&compositor);
    assert!(
        shown_from.elapsed() >= ASK_DWELL,
        "the ask waited its half second out of sight"
    );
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

    let _shell = open_drawer_beside_work(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-t2", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);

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

    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(
        rh.try_recv(Duration::from_millis(150)).is_none(),
        "the chord pressed in a window answered a thread's ask"
    );
    click_rect(&compositor, shown.yes_rect, InputSource::Human);
    let reply = rh.recv();
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    wait_for_no_ask(&compositor);

    send_thread_ask(&mut rh, "ask-t3", THREAD, THREAD_ACT);
    wait_for_ask(&compositor);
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
    person_rh.send(&person_ask("ask-p1", &update_act()));
    let deadline = Instant::now() + WAIT;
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
    let shown_from = Instant::now();
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(person_rh.recv().contains(r#""decision":"yes""#));
    assert!(
        thread_rh.try_recv(Duration::from_millis(100)).is_none(),
        "the chord answered the person's ask alone"
    );

    let again = wait_for_ask_ready(&compositor);
    assert_eq!(again.thread.as_deref(), Some(THREAD));
    assert!(
        shown_from.elapsed() >= ASK_DWELL,
        "the thread's ask waits its half second afresh"
    );
}

#[test]
fn a_thread_ask_keeps_its_light_card_when_it_returns_on_a_dark_desktop() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let shell = open_drawer(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    set_canvas(&mut control, "#ffffff");
    send_thread_ask(&mut rh, "light", THREAD, THREAD_ACT);
    let check = || {
        let shown = wait_for_ask(&compositor);
        assert_eq!(shown.id, "light");
        let card = shown.card_rect;
        let image = compositor.screen(0);
        assert_eq!(image.pixel(card.x + 4, card.y + 32), Some(0xfff7_f8fb));
        assert_eq!(
            image.pixel(card.x + card.width / 2, card.y + 1),
            Some(ASK_AUTHORITY_MARK)
        );
    };
    check();
    drop(shell);
    wait_for_no_ask(&compositor);
    set_canvas(&mut control, "#10141c");
    let _shell = open_drawer(&compositor);
    check();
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

    let shown_from = Instant::now();
    let _shell = open_drawer(&compositor);
    let again = wait_for_ask_ready(&compositor);
    assert_eq!(again.id, "ask-t5");
    assert!(
        shown_from.elapsed() >= ASK_DWELL,
        "a re-shown ask waits its half second afresh"
    );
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

    drop(before);
    wait_for_no_ask(&compositor);
    assert_eq!(next_asks_event(&mut control), r#"{"event":"asks","threads":[]}"#);
    let mut after = RootHelperClient::connect(&socket);
    let shown_from = Instant::now();
    send_thread_ask(&mut after, "rh-2-1", THREAD, THREAD_ACT);
    let shown = wait_for_ask_ready(&compositor);
    assert!(shows_act(&shown, THREAD_ACT), "{:?}", shown.act);
    assert!(
        shown_from.elapsed() >= ASK_DWELL,
        "a re-shown ask waits its half second afresh"
    );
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
    let command = act_json(
        "Run a command as root",
        None,
        &[("Command", "/usr/bin/true", true), ("In", "/", true)],
    );
    send_thread_ask(&mut rh, "ask-t7", "t-aaaaaaaaaaaa", &command);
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
}

#[test]
fn at_the_narrowest_region_a_threads_ask_keeps_its_act_clear_of_the_buttons() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{RIGHT, TOP},
        keyboard_interactivity::ON_DEMAND,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: crowbar_compositor::agent::AGENT_NAMESPACE,
                size: (240, 300),
                anchor: TOP | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let command = act_json(
        "Run a command as root",
        None,
        &[("Command", "/usr/bin/true", true), ("In", "/", true)],
    );
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-narrowest", THREAD, &command);
    let shown = wait_for_ask(&compositor);
    assert_eq!((shown.region.width, shown.region.height), (240, 300));
    assert!(
        rect_inside(shown.card_rect, shown.region),
        "{:?} in {:?}",
        shown.card_rect,
        shown.region
    );
    let act_bottom = shown.act_box_rect.y + shown.act_box_rect.height;
    for button in [shown.yes_rect, shown.no_rect].into_iter().chain(shown.allow_rect) {
        assert!(act_bottom <= button.y, "{:?} over {button:?}", shown.act_box_rect);
    }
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
    person.send(&person_ask("ask-person", &update_act()));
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
    rh.send(&person_ask("ask-person", &update_act()));
    assert_eq!(wait_for_ask(&compositor).id, "ask-person");
}

#[test]
fn a_threads_ask_waits_for_the_launcher_to_reveal_the_new_drawer() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{BOTTOM, LEFT, RIGHT, TOP},
        keyboard_interactivity::EXCLUSIVE,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut launcher = compositor.shell();
    let layer = launcher
        .open_layer(
            LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: "crowbaros-launcher",
                size: (0, 0),
                anchor: TOP | RIGHT | BOTTOM | LEFT,
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            0xff30_3030,
        )
        .unwrap();
    launcher.roundtrip().unwrap();
    let _drawer = open_drawer_beside_work(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "opening", THREAD, THREAD_ACT);
    assert_eq!(
        next_asks_event(&mut control),
        format!(r#"{{"event":"asks","threads":["{THREAD}"]}}"#)
    );
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
    launcher.show(layer.surface, None).unwrap();
    launcher.roundtrip().unwrap();
    assert_eq!(wait_for_ask(&compositor).id, "opening");
}

#[test]
fn a_threads_ask_waits_while_a_shell_layer_above_the_drawer_covers_it() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{RIGHT, TOP},
        keyboard_interactivity::NONE,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _drawer = open_drawer(&compositor);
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
    // Dock height (76) exceeds exclusive_zone (48) so it overlaps the maximized window.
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

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "ask-two-displays", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    assert!(
        shown.region.x + shown.region.width <= 0,
        "the card left the window's display: {:?}",
        shown.region
    );
}

#[test]
fn frame_materials_cannot_change_an_open_ask_or_its_confirmation() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.open_toplevel("work", "org.example.Work", (250, 140), 0xff20_8040)
        .unwrap();
    let mut rh = RootHelperClient::connect(&socket);
    rh.send(&person_ask("frames", &install_act("tree")));
    let pending = wait_for_ask(&compositor);
    assert!(!pending.ready);
    let request = include_str!("../fixtures/shell-control/set_frame_style.request.json");
    assert_eq!(control_reply(&mut control, request), r#"{"reply":"ok"}"#);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(rh.try_recv(Duration::from_millis(60)).is_none());
    let ready = wait_for_ask_ready(&compositor);
    let with_pointer = || compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    let steady = compositor.wait_until_still();
    let protected = with_pointer();
    let cursor = request
        .replace("cursor_family\": \"outline", "cursor_family\": \"solid")
        .replace("cursor_size\": 24", "cursor_size\": 48");
    assert_ne!(cursor, request);
    assert_eq!(control_reply(&mut control, &cursor), r#"{"reply":"ok"}"#);
    assert_eq!(compositor.wait_until_still(), steady);
    assert_eq!(with_pointer(), protected);
    let before = compositor.screen(0);
    let light = r##"{"op":"set_frame_style","version":1,"focused":"#ee1144","unfocused":"#666666",
        "background":"#eeeeee","border":0,"radius":14,"shadow":12,"opacity":100}"##;
    assert_eq!(control_reply(&mut control, light), r#"{"reply":"ok"}"#);
    assert_eq!(wait_for_ask(&compositor), ready);
    let after = compositor.screen(0);
    let card = ready.card_rect;
    for y in card.y..card.y + card.height {
        for x in card.x + 20..card.x + card.width - 20 {
            assert_eq!(before.pixel(x, y), after.pixel(x, y), "{x}, {y}");
        }
    }
    for source in [InputSource::Agent, InputSource::Virtual] {
        press_confirm_chord(&compositor, source);
        assert!(rh.try_recv(Duration::from_millis(60)).is_none());
    }
    assert_eq!(wait_for_ask(&compositor), ready);
    press_confirm_chord(&compositor, InputSource::Human);
    assert!(rh.recv().contains(r#""decision":"yes""#));
    wait_for_no_ask(&compositor);
}

#[test]
fn screenshot_pins_leave_thread_asks_available_on_both_agent_surfaces() {
    for popped_out in [false, true] {
        let (compositor, socket) = start_with_root_helper(own_uid());
        let _agent = if popped_out {
            let mut shell = compositor.shell();
            shell
                .open_toplevel(
                    "Agent",
                    crowbar_compositor::agent::AGENT_APP_ID,
                    (500, 400),
                    0xff20_6040,
                )
                .unwrap();
            shell
        } else {
            open_drawer(&compositor)
        };
        let mut pins = compositor.shell();
        pins.open_layer(super::layers::pin_layer(), 0x0000_0000).unwrap();
        pins.roundtrip().unwrap();
        let mut rh = RootHelperClient::connect(&socket);
        send_thread_ask(&mut rh, "ask-with-pins", THREAD, THREAD_ACT);
        assert_eq!(wait_for_ask(&compositor).id, "ask-with-pins");
    }
}

#[test]
fn a_threads_ask_shows_over_the_persons_picture_of_themselves_on_the_drawer_and_the_popped_out_surface() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{LEFT, TOP},
        keyboard_interactivity::NONE,
    };
    for (popped_out, comes_later) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("popped out {popped_out}, a bubble that comes later {comes_later}");
        let (compositor, socket) = start_with_root_helper(own_uid());
        let mut agent = if popped_out {
            compositor.shell()
        } else {
            open_drawer(&compositor)
        };
        if popped_out {
            agent
                .open_toplevel(
                    "Agent",
                    crowbar_compositor::agent::AGENT_APP_ID,
                    (500, 400),
                    0xff20_6040,
                )
                .unwrap();
            agent.roundtrip().unwrap();
        }
        let surface = if popped_out {
            compositor.with(|s| s.window_rects()[0])
        } else {
            drawer_rect()
        };
        let mut shell = compositor.shell();
        let mut show_the_bubble = || {
            let request = LayerRequest {
                layer: OVERLAY_LAYER,
                namespace: "crowbaros-recording-camera",
                size: ((surface.x + surface.width) as u32, (surface.y + 200) as u32),
                anchor: TOP | LEFT,
                exclusive_zone: -1,
                keyboard: NONE,
            };
            shell.open_layer(request, 0xffc8_6410).unwrap();
            shell.roundtrip().unwrap();
        };
        if !comes_later {
            show_the_bubble();
        }
        let mut rh = RootHelperClient::connect(&socket);
        send_thread_ask(&mut rh, "beside-the-camera", THREAD, THREAD_ACT);
        assert_eq!(wait_for_ask(&compositor).id, "beside-the-camera", "{case}");
        if comes_later {
            show_the_bubble();
            thread::sleep(Duration::from_millis(200));
        }
        let shown = compositor.with(|s| s.ask_test_state());
        assert_eq!(shown.map(|ask| ask.id), Some("beside-the-camera".into()), "{case}");
    }
}
