//! The shell's control channel, as the shell sees it: each message a frame,
//! the version stated first, each request answered by one reply, and events
//! between them.

use crate::common;

use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
};

use common::{
    Compositor, another_uid,
    control::{Control, VERSION},
    own_uid,
};
use crowbar_probe::KeyEvent;

/// A message is a frame: its length in four bytes, the most significant
/// first, and then the JSON. The first frame each way states the version.
#[test]
fn each_message_is_a_length_and_then_json_and_the_first_states_the_version() {
    let compositor = Compositor::start();
    let mut stream = UnixStream::connect(compositor.dir.join("control")).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();

    stream.write_all(b"\0\0\0\x0d{\"version\":1}").unwrap();
    let mut answer = [0u8; 17];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"\0\0\0\x0d{\"version\":1}");

    let told = br#"{"event":"snapshot","workspace":1,"active":null,"locked":false,"visiting":null,"windows":[]}"#;
    let mut event = vec![0u8; 4 + told.len()];
    stream.read_exact(&mut event).unwrap();
    assert_eq!(event[..4], [0, 0, 0, 92]);
    assert_eq!(&event[4..], told);

    stream.write_all(b"\0\0\0\x12{\"op\":\"launching\"}").unwrap();
    let mut reply = [0u8; 18];
    stream.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"\0\0\0\x0e{\"reply\":\"ok\"}");
}

/// A peer whose first frame does not state the version, or states one the
/// compositor does not speak, is closed, and is sent nothing first.
#[test]
fn a_peer_that_states_no_version_or_one_fulcrum_does_not_speak_is_closed() {
    let compositor = Compositor::start();
    for first in [
        r#"{"op":"snapshot"}"#,
        r#"{"version":2}"#,
        r#"{"version":0}"#,
        r#"{"version":"1"}"#,
        r#"{"version":1,"op":"snapshot"}"#,
        r#"[1]"#,
        "version 1",
        "",
    ] {
        let mut control = Control::silent(&compositor.dir.join("control"));
        control.send(first);
        assert!(control.closed_without_a_word(), "{first:?} was answered, or left open");
    }
    // Unframed newline JSON fails because its first 4 bytes decode as an oversized length.
    let mut control = Control::silent(&compositor.dir.join("control"));
    control.stream.write_all(b"{\"op\":\"snapshot\"}\n").unwrap();
    assert!(control.closed_without_a_word(), "a line was answered, or left open");

    assert!(
        Control::connect(&compositor)
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
}

/// Until it states the version a peer is sent nothing, events included.
#[test]
fn a_peer_is_sent_nothing_until_it_states_the_version() {
    let compositor = Compositor::start();
    let mut control = Control::silent(&compositor.dir.join("control"));
    let _client = window(&compositor, "test.early");
    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_LEFTMETA, false);
    assert_eq!(
        control.frame_within(std::time::Duration::from_millis(300)),
        None,
        "a peer that stated no version was sent something"
    );

    control.send(VERSION);
    assert_eq!(control.frame().as_deref(), Some(VERSION));
    let told = control.frame().unwrap();
    assert!(told.starts_with(r#"{"event":"snapshot","#), "{told}");
    assert!(told.contains(r#""app_id":"test.early""#), "{told}");
    assert_eq!(control.ask(r#"{"op":"launching"}"#), r#"{"reply":"ok"}"#);
}

/// A socket carries bytes, not frames: a frame may come a byte at a time,
/// and several may come at once.
#[test]
fn a_frame_may_come_in_pieces_and_several_frames_at_once() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    assert!(control.frame().unwrap().starts_with(r#"{"event":"snapshot","#));

    for byte in b"\0\0\0\x12{\"op\":\"launching\"}" {
        control.stream.write_all(&[*byte]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(control.frame().as_deref(), Some(r#"{"reply":"ok"}"#));

    control
        .stream
        .write_all(b"\0\0\0\x12{\"op\":\"launching\"}\0\0\0\x1f{\"op\":\"focus_workspace\",\"id\":2}\0\0\0\x11")
        .unwrap();
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    control.stream.write_all(br#"{"op":"snapshot"}"#).unwrap();
    assert!(control.message().starts_with(r#"{"reply":"snapshot","workspace":2,"#));
}

/// An app with one window, listening to its keyboard.
fn window(compositor: &Compositor, app_id: &str) -> crowbar_probe::Client {
    let mut client = compositor.app();
    client.listen_to_keyboard().unwrap();
    client
        .open_toplevel(&format!("{app_id} \"title\""), app_id, (200, 100), 0xffc0_2020)
        .unwrap();
    client
}

/// The window IDs a snapshot lists, in order.
fn ids(snapshot: &str) -> Vec<String> {
    snapshot
        .split("\"id\":\"")
        .skip(1)
        .map(|rest| rest.split('"').next().unwrap().to_string())
        .collect()
}

#[test]
fn a_snapshot_lists_every_window_and_the_one_with_the_keyboard() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    assert_eq!(
        control.ask(r#"{"op":"snapshot"}"#),
        r#"{"reply":"snapshot","workspace":1,"active":null,"locked":false,"visiting":null,"windows":[]}"#
    );
    let _first = window(&compositor, "test.first");
    let _second = window(&compositor, "test.second");

    let snapshot = control.ask(r#"{"op":"snapshot"}"#);
    let ids = ids(&snapshot);
    assert_eq!(ids.len(), 2, "{snapshot}");
    assert!(
        snapshot.contains(r#""app_id":"test.first","title":"test.first \"title\"","workspace":1"#),
        "{snapshot}"
    );
    assert!(
        snapshot.contains(&format!(r#""active":"{}""#, ids[1])),
        "the newest window has the keyboard: {snapshot}"
    );

    compositor.click(60, 60);
    let snapshot = control.ask(r#"{"op":"snapshot"}"#);
    assert!(snapshot.contains(&format!(r#""active":"{}""#, ids[0])), "{snapshot}");
}

#[test]
fn the_shell_shows_a_workspace() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _client = window(&compositor, "test.one");

    assert_eq!(control.ask(r#"{"op":"focus_workspace","id":2}"#), r#"{"reply":"ok"}"#);

    assert_eq!(compositor.with(|state| state.workspace()), 2);
    assert!(compositor.with(|state| state.window_rects()).is_empty());
    assert!(
        control
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot","workspace":2,"#)
    );
}

#[test]
fn the_shell_focuses_a_window_on_another_workspace() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut client = window(&compositor, "test.one");
    let id = ids(&control.ask(r#"{"op":"snapshot"}"#)).remove(0);
    control.ask(r#"{"op":"focus_workspace","id":3}"#);
    client.take_keys().unwrap();

    assert_eq!(
        control.ask(&format!(r#"{{"op":"focus_window","id":"{id}"}}"#)),
        r#"{"reply":"ok"}"#
    );

    assert_eq!(compositor.with(|state| state.workspace()), 1);
    assert!(
        matches!(client.take_keys().unwrap()[..], [KeyEvent::Enter { .. }, ..]),
        "the window did not get the keyboard"
    );
}

#[test]
fn the_shell_asks_a_window_to_close_and_no_other() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "test.one", (200, 100), 0xffc0_2020).unwrap();
    let two = app.open_toplevel("two", "test.two", (200, 100), 0xff20_c020).unwrap();
    app.roundtrip().unwrap();
    let snapshot = control.ask(r#"{"op":"snapshot"}"#);
    let ids = ids(&snapshot);
    let two_id = ids
        .iter()
        .find(|id| snapshot.contains(&format!(r#""id":"{id}","app_id":"test.two""#)))
        .unwrap();

    assert_eq!(
        control.ask(&format!(r#"{{"op":"close_window","id":"{two_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    app.roundtrip().unwrap();
    assert!(
        app.take_event(two.toplevel, "close").is_some(),
        "two was not asked to close"
    );
    assert!(
        app.take_event(one.toplevel, "close").is_none(),
        "one was asked to close"
    );

    for request in [
        r#"{"op":"close_window","id":"0x999"}"#.to_string(),
        r#"{"op":"close_window"}"#.to_string(),
        format!(r#"{{"op":"close_window","id":"{two_id}","all":true}}"#),
    ] {
        assert!(control.ask(&request).starts_with(r#"{"reply":"error""#), "{request}");
    }
    compositor.with(|state| state.lock("test"));
    control.send(&format!(r#"{{"op":"close_window","id":"{two_id}"}}"#));
    let reply = loop {
        let message = control.message();
        if message.starts_with(r#"{"reply":"#) {
            break message;
        }
    };
    assert!(reply.starts_with(r#"{"reply":"error""#), "{reply}");
    app.roundtrip().unwrap();
    assert!(app.take_event(two.toplevel, "close").is_none(), "closed while locked");
}

#[test]
fn a_bad_request_gets_an_error_and_the_channel_goes_on() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    for request in [
        "not json",
        r#"{"op":"run","command":"rm -rf /"}"#,
        r#"{"op":"snapshot","extra":1}"#,
        r#"{"op":"focus_workspace","id":0}"#,
        r#"{"op":"focus_workspace","id":10}"#,
        r#"{"op":"focus_workspace","id":"2"}"#,
        r#"{"op":"focus_window","id":"0x999"}"#,
        r#"{"op":"focus_window","id":"window"}"#,
        r#"{"op":["snapshot"]}"#,
        r#"{"id":1}"#,
        // Version must only be sent once as the first frame.
        VERSION,
        "",
    ] {
        let reply = control.ask(request);
        assert!(
            reply.starts_with(r#"{"reply":"error","message":"#),
            "{request}: {reply}"
        );
    }
    assert!(
        control
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
}

#[test]
fn the_channel_takes_the_shells_user_id_and_no_other() {
    let compositor = Compositor::start_trusting(another_uid(), own_uid());
    let mut control = Control::silent(&compositor.dir.join("control"));
    // Compositor may have closed the socket before write, making try_send fail.
    control.try_send(VERSION).ok();
    assert!(
        control.closed_without_a_word(),
        "the compositor answered a peer that is not the shell, or left it open"
    );
}

/// The length comes first, so the compositor closes on it without waiting
/// for a body it will not read.
#[test]
fn a_frame_longer_than_the_limit_closes_the_connection() {
    let compositor = Compositor::start();
    let limit = crowbar_compositor::control::MAX_FRAME;
    assert_eq!(limit, 4096);

    let mut control = Control::connect(&compositor);
    let longest = format!("{:<4096}", r#"{"op":"launching"}"#);
    assert_eq!(control.ask(&longest), r#"{"reply":"ok"}"#);

    control.stream.write_all(&[0, 0, 0x10, 0x01]).unwrap();
    assert!(control.closed_with_no_reply(), "the connection stayed open");

    let mut control = Control::silent(&compositor.dir.join("control"));
    control.stream.write_all(&[0xff, 0xff, 0xff, 0xff]).unwrap();
    assert!(control.closed_without_a_word(), "the connection stayed open");

    assert!(
        Control::connect(&compositor)
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
}

const KEY_LEFTMETA: u32 = 125;
const KEY_LEFTSHIFT: u32 = 42;
const KEY_1: u32 = 2;
const KEY_2: u32 = 3;

/// The shell is told the snapshot when it connects, and again whenever it
/// changes, so the bar can show a workspace as soon as it shows (#273).
#[test]
fn the_shell_is_told_of_each_change_without_asking() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    assert_eq!(
        control.snapshot_event(),
        r#"{"event":"snapshot","workspace":1,"active":null,"locked":false,"visiting":null,"windows":[]}"#
    );

    let _client = window(&compositor, "test.told");
    let opened = control.snapshot_event();
    let id = ids(&opened).remove(0);
    assert!(opened.contains(&format!(r#""active":"{id}""#)), "{opened}");

    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_LEFTSHIFT, true);
    compositor.key(KEY_2, true);
    compositor.key(KEY_2, false);
    compositor.key(KEY_LEFTSHIFT, false);
    compositor.key(KEY_LEFTMETA, false);
    let moved = control.snapshot_event();
    assert!(moved.contains(r#""workspace":1,"active":null"#), "{moved}");
    assert!(moved.contains(r#""workspace":2,"attention""#), "{moved}");

    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_2, true);
    compositor.key(KEY_2, false);
    compositor.key(KEY_LEFTMETA, false);
    let shown = control.snapshot_event();
    assert!(shown.starts_with(r#"{"event":"snapshot","workspace":2,"#), "{shown}");

    control.send(r#"{"op":"launching"}"#);
    assert_eq!(control.frame().as_deref(), Some(r#"{"reply":"ok"}"#));
}

#[test]
fn super_tapped_alone_asks_the_shell_for_its_launcher() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);

    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_LEFTMETA, false);

    assert_eq!(control.message(), r#"{"event":"launcher"}"#);

    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_1, true);
    compositor.key(KEY_1, false);
    compositor.key(KEY_LEFTMETA, false);
    compositor.key(KEY_LEFTMETA, true);
    compositor.with(|state| state.pointer_button(0x110, true, 0));
    compositor.with(|state| state.pointer_button(0x110, false, 0));
    compositor.key(KEY_LEFTMETA, false);
    let reply = control.ask(r#"{"op":"snapshot"}"#);
    assert!(
        reply.starts_with(r#"{"reply":"snapshot""#),
        "an event came first: {reply}"
    );
}

#[test]
fn a_window_that_opens_while_locked_wants_attention_until_it_has_it() {
    let compositor = Compositor::start();
    compositor.with(|state| state.lock("test"));
    let _client = window(&compositor, "test.quiet");
    compositor.with(crowbar_compositor::State::unlock);

    let mut control = Control::connect(&compositor);
    let snapshot = control.ask(r#"{"op":"snapshot"}"#);
    assert!(snapshot.contains(r#""active":null"#), "{snapshot}");
    assert!(snapshot.contains(r#""attention":true"#), "{snapshot}");

    compositor.click(60, 60);
    let snapshot = control.ask(r#"{"op":"snapshot"}"#);
    assert!(snapshot.contains(r#""attention":false"#), "{snapshot}");
}

/// Every new window opens above and takes the keyboard, as on any desktop,
/// whether or not the shell said it launched an app. `launching` is still
/// answered.
#[test]
fn a_new_window_takes_the_keyboard() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _first = window(&compositor, "test.first");
    let snapshot = control.ask(r#"{"op":"snapshot"}"#);
    let first = ids(&snapshot)[0].clone();
    assert!(snapshot.contains(&format!(r#""active":"{first}""#)), "{snapshot}");

    let _second = window(&compositor, "test.second");
    assert_eq!(control.ask(r#"{"op":"launching"}"#), r#"{"reply":"ok"}"#);
    let _third = window(&compositor, "test.third");

    let snapshot = control.ask(r#"{"op":"snapshot"}"#);
    let third = ids(&snapshot)[2].clone();
    assert!(snapshot.contains(&format!(r#""active":"{third}""#)), "{snapshot}");
    assert!(!snapshot.contains(r#""attention":true"#), "{snapshot}");
}

#[test]
fn titlebars_follow_the_desktop_without_recolouring_the_launchers_icon() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _app = window(&compositor, "com.crowbaros.StudioSettings");
    let id = ids(&control.ask(r#"{"op":"snapshot"}"#))[0].clone();
    let light = r##"{"op":"set_theme","focused":"#0055bb","unfocused":"#778899","background":"#fafafa"}"##;
    let dark = r##"{"op":"set_theme","focused":"#78baff","unfocused":"#445566","background":"#212635"}"##;
    let icon = |rgba: &str| format!(r#"{{"op":"window_icon","id":"{id}","rgba":"{rgba}"}}"#);
    let ok = r#"{"reply":"ok"}"#;
    assert_eq!(control.ask(light), ok);
    compositor.wait_until_still();
    let screen = compositor.screen(0);
    let bar = screen.pixel(120, 18).unwrap();
    let ink = screen.pixel(144, 33).unwrap();
    assert!(bar & 255 > 220, "{bar:#x}");
    assert!(ink & 255 < 70, "{ink:#x}");
    assert!((25..41).any(|y| (58..74).any(|x| screen.pixel(x, y) == Some(ink))));
    assert_eq!(screen.pixel(120, 47), Some(bar));
    assert_eq!(screen.pixel(120, 48), Some(0xffc0_2020));
    assert_eq!(screen.pixel(47, 47), Some(0xff00_55bb));
    compositor.pointer(144, 33);
    let hovered = compositor.screen(0);
    assert_ne!(hovered.pixel(136, 25), Some(bar));
    assert_eq!(hovered.pixel(144, 33), Some(ink));
    compositor.pointer(228, 33);
    let close = compositor.screen(0);
    assert_eq!(close.pixel(220, 25), Some(0xffbf_3844));
    assert_eq!(close.pixel(228, 33), Some(0xffff_ffff));
    compositor.pointer(144, 33);
    assert_eq!(control.ask(&icon(&"f34113ff".repeat(256))), ok);
    assert_eq!(control.ask(dark), ok);
    compositor.wait_until_still();
    let screen = compositor.screen(0);
    assert!(screen.pixel(120, 18).unwrap() & 255 < 90);
    assert!(screen.pixel(144, 33).unwrap() & 255 > 200);
    assert_eq!(screen.pixel(64, 30), Some(0xfff3_4113));
    assert_eq!(control.ask(&icon("")), ok);
    assert_eq!(control.ask(light), ok);
    compositor.wait_until_still();
    let screen = compositor.screen(0);
    assert!((25..41).any(|y| (58..74).any(|x| screen.pixel(x, y) == Some(ink))));
}

#[test]
fn shell_theme_updates_frames_and_background_atomically() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.open_toplevel("one", "test.one", (100, 60), 0xffff0000).unwrap();
    app.open_toplevel("two", "test.two", (100, 60), 0xff0000ff).unwrap();
    let request = r##"{"op":"set_theme","focused":"#112233","unfocused":"#445566","background":"#778899"}"##;
    assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
    compositor.wait_until_still();
    let (x, y) = crowbar_compositor::NEW_WINDOW_OFFSET;
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(x - 1, y), Some(0xff445566));
    assert_eq!(screen.pixel(x + 31, y + 32), Some(0xff112233));
    assert_eq!(screen.pixel(0, 0), Some(0xff778899));
    for invalid in [
        r##"{"op":"set_theme","focused":"#ffffff","unfocused":"bad","background":"#000000"}"##,
        r##"{"op":"set_theme","focused":"#ffffff","unfocused":"#000000"}"##,
        r##"{"op":"set_theme","focused":"#ffffff","unfocused":"#000000","background":"#00000000"}"##,
    ] {
        assert!(control.ask(invalid).contains("error"));
    }
    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(0, 0), Some(0xff778899));
    assert_eq!(compositor.screen(0).pixel(x + 31, y + 32), Some(0xff112233));
    let path = compositor.dir.join("theme-authority");
    let socket = path.clone();
    compositor.with(move |state| state.listen_for_unlock_authority(&socket, own_uid()).unwrap());
    assert!(Control::at(&path).ask(request).contains("error"));
}

#[test]
fn appearance_shortcuts_open_once_and_leave_the_close_chord_alone() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let window = app.open_toplevel("work", "test.work", (120, 80), 0xff222222).unwrap();
    let mut control = Control::connect(&compositor);
    for (key, event) in [
        (20, "theme_switcher"),
        (48, "background_switcher"),
        (30, "appearance_settings"),
    ] {
        for (meta, shift) in [(KEY_LEFTMETA, KEY_LEFTSHIFT), (126, 54)] {
            compositor.key(meta, true);
            compositor.key(shift, true);
            compositor.key(key, true);
            compositor.key(key, true);
            compositor.key(key, false);
            compositor.key(shift, false);
            compositor.key(meta, false);
            assert_eq!(control.message(), format!(r#"{{"event":"{event}"}}"#));
            assert!(
                control
                    .ask(r#"{"op":"snapshot"}"#)
                    .starts_with(r#"{"reply":"snapshot""#)
            );
        }
        for extra in [29, 56] {
            compositor.chord(&[KEY_LEFTMETA, KEY_LEFTSHIFT, extra, key]);
        }
        compositor.chord(&[KEY_LEFTMETA, key]);
        assert!(
            control
                .ask(r#"{"op":"snapshot"}"#)
                .starts_with(r#"{"reply":"snapshot""#)
        );
        assert!(!common::keys_heard(&mut app).contains(&key));
    }
    for chord in [&[KEY_LEFTMETA, 17][..], &[KEY_LEFTMETA, KEY_LEFTSHIFT, 17]] {
        compositor.chord(chord);
        app.roundtrip().unwrap();
        assert!(app.take_event(window.toplevel, "close").is_some());
        assert!(!common::keys_heard(&mut app).contains(&17));
    }
    compositor.with(|s| s.lock("test"));
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    for key in [20, 48, 30] {
        compositor.chord(&[KEY_LEFTMETA, KEY_LEFTSHIFT, key]);
    }
    assert!(
        control
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
}

const RECOVERY: [u32; 4] = [KEY_LEFTMETA, 29, KEY_LEFTSHIFT, 19];

#[test]
fn recovery_restores_the_default_frames_before_the_shell_replies() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("one", "test.one", (100, 60), 0xffff0000).unwrap();
    app.open_toplevel("two", "test.two", (100, 60), 0xff0000ff).unwrap();
    let request = r##"{"op":"set_theme","focused":"#112233","unfocused":"#445566","background":"#778899"}"##;
    assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
    let (x, y) = crowbar_compositor::NEW_WINDOW_OFFSET;
    compositor.wait_until_still();
    assert_eq!(compositor.screen(0).pixel(0, 0), Some(0xff778899));
    for key in RECOVERY {
        compositor.key(key, true);
    }
    compositor.key(19, true);
    for key in RECOVERY.into_iter().rev() {
        compositor.key(key, false);
    }
    compositor.wait_until_still();
    let screen = compositor.screen(0);
    assert_eq!(screen.pixel(0, 0), Some(crowbar_compositor::BACKGROUND));
    assert_eq!(screen.pixel(x + 40, y - 29), Some(0xff18_1d22));
    assert_eq!(screen.pixel(x - 1, y), Some(crowbar_compositor::FRAME_UNFOCUSED));
    assert_eq!(screen.pixel(x + 31, y + 32), Some(crowbar_compositor::FRAME_FOCUSED));
    assert_eq!(control.message(), r#"{"event":"reset_appearance"}"#);
    assert!(
        control
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
    assert!(!common::keys_heard(&mut app).contains(&19));
    compositor.chord(&[126, 97, 54, 19]);
    assert_eq!(control.message(), r#"{"event":"reset_appearance"}"#);
}

#[test]
fn recovery_requires_the_persons_whole_chord_on_an_unlocked_desktop() {
    use crowbar_compositor::InputSource;
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    for chord in [&[125, 29, 19][..], &[125, 42, 19], &[125, 29, 42, 56, 19], &[125, 19]] {
        compositor.chord(chord);
    }
    for artificial in [InputSource::Agent, InputSource::Virtual] {
        for index in 0..RECOVERY.len() {
            compositor.with(move |state| {
                let source = |i| if index == i { artificial } else { InputSource::Human };
                for (i, key) in RECOVERY.into_iter().enumerate() {
                    state.handle_key_from(source(i), key, true, 1);
                }
                for (i, key) in RECOVERY.into_iter().enumerate().rev() {
                    state.handle_key_from(source(i), key, false, 2);
                }
            });
        }
    }
    assert!(
        control
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
    compositor.with(|state| state.lock("test"));
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    compositor.chord(&RECOVERY);
    assert!(
        control
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
}

#[test]
fn clipboard_character_and_terminal_chords_reach_only_the_unlocked_shell() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    for (key, event) in [
        (47, "clipboard"),
        (52, "characters"),
        (28, "terminal"),
        (96, "terminal"),
    ] {
        compositor.key(KEY_LEFTMETA, true);
        compositor.key(key, true);
        compositor.key(key, false);
        compositor.key(KEY_LEFTMETA, false);
        assert_eq!(control.message(), format!("{{\"event\":\"{event}\"}}"));
    }
    compositor.with(|s| s.lock("test"));
    assert_eq!(control.message(), r#"{"event":"locked"}"#);
    for key in [47, 52, 28, 96] {
        compositor.key(KEY_LEFTMETA, true);
        compositor.key(key, true);
        compositor.key(key, false);
        compositor.key(KEY_LEFTMETA, false);
    }
    assert!(
        control
            .ask(r#"{"op":"snapshot"}"#)
            .starts_with(r#"{"reply":"snapshot""#)
    );
}

#[test]
fn screenshot_shortcuts_only_request_a_persons_unlocked_display() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("Capture target", "test.capture", (300, 200), 0xffffffff)
        .unwrap();
    let mut control = Control::connect(&compositor);
    let shortcuts = [
        (&[99][..], "screenshot"),
        (&[125, 42, 31], "screenshot"),
        (&[125, 29, 56, 46], "screenshot"),
        (&[42, 99], "edit_last_screenshot"),
        (&[125, 42, 18], "edit_last_screenshot"),
        (&[126, 54, 18], "edit_last_screenshot"),
    ];
    for (chord, event) in shortcuts {
        compositor.chord(chord);
        assert_eq!(control.message(), format!(r#"{{"event":"{event}"}}"#));
        assert!(!common::keys_heard(&mut app).contains(chord.last().unwrap()));
    }
    compositor.chord(&[125, 29, 56, 42, 46]);
    compositor.chord(&[125, 18]);
    compositor.chord(&[125, 29, 42, 18]);
    compositor.chord(&[125, 56, 42, 18]);
    let reply = control.ask(r#"{"op":"prepare_screenshot"}"#);
    assert!(reply.contains(r#""output":"TEST-1""#), "{reply}");
    assert!(reply.contains(r#""windows":[[48,48,300,200]]"#), "{reply}");
    assert_eq!(control.ask(r#"{"op":"lock"}"#), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    for (chord, _) in shortcuts {
        compositor.chord(chord);
    }
    assert!(control.ask(r#"{"op":"prepare_screenshot"}"#).contains("desktop locked"));
}

#[test]
fn super_q_captures_primary_selection_clipboard_fallback_and_agent_focus() {
    use crowbar_compositor::agent::AGENT_NAMESPACE;
    use crowbar_probe::LayerRequest;
    use fulcrum_wire::{
        Arg, ObjectId,
        protocol::{
            primary_selection_unstable_v1::{
                zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1,
                zwp_primary_selection_source_v1,
            },
            wayland::{wl_data_device, wl_data_device_manager, wl_data_source, wl_seat},
            wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
                anchor::{BOTTOM, RIGHT, TOP},
                keyboard_interactivity::ON_DEMAND,
            },
        },
    };

    const KEY_Q: u32 = 16;

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _ = control.snapshot_event();

    let mut first = compositor.app();
    first.listen_to_keyboard().unwrap();
    first
        .open_toplevel("Rust docs - Chromium", "chromium", (300, 200), 0xffff_0000)
        .unwrap();
    first.roundtrip().unwrap();
    let _ = control.snapshot_event();

    let ps_mgr = first.bind(zwp_primary_selection_device_manager_v1::NAME, 1).unwrap();
    let seat_first = first.bind(wl_seat::NAME, 7).unwrap();
    let ps_dev = first.new_id(zwp_primary_selection_device_v1::NAME);
    first
        .request(
            ps_mgr,
            zwp_primary_selection_device_manager_v1::Request::GetDevice {
                id: ps_dev,
                seat: ObjectId(seat_first),
            },
        )
        .unwrap();
    let ps_src = first.new_id(zwp_primary_selection_source_v1::NAME);
    first
        .request(
            ps_mgr,
            zwp_primary_selection_device_manager_v1::Request::CreateSource { id: ps_src },
        )
        .unwrap();
    first
        .request(
            ps_src.0,
            zwp_primary_selection_source_v1::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    first
        .request(
            ps_dev.0,
            zwp_primary_selection_device_v1::Request::SetSelection {
                source: Some(ObjectId(ps_src.0)),
                serial: 0,
            },
        )
        .unwrap();
    first.roundtrip().unwrap();

    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    first.roundtrip().unwrap();
    let send = first
        .take_event(ps_src.0, "send")
        .expect("focused primary selection source asked for bytes");
    let [Arg::String(Some(_)), Arg::Fd(fd)] = send.args.as_slice() else {
        panic!("unexpected send args: {:?}", send.args);
    };
    std::fs::File::from(fd.try_clone().unwrap())
        .write_all(b"selected from chromium")
        .unwrap();
    drop(send);

    let event = control.message();
    assert!(event.contains(r#""event":"quote""#), "{event}");
    assert!(event.contains(r#""text":"selected from chromium""#), "{event}");
    assert!(event.contains(r#""app_id":"chromium""#), "{event}");
    assert!(event.contains(r#""title":"Rust docs - Chromium""#), "{event}");
    assert!(event.contains(r#""workspace":1"#), "{event}");
    assert!(!event.contains(r#""from_clipboard":true"#), "{event}");

    let mut second = compositor.app();
    second.listen_to_keyboard().unwrap();
    second
        .open_toplevel("Notes", "test.notes", (300, 200), 0xff00_00ff)
        .unwrap();
    second.roundtrip().unwrap();
    let _ = control.snapshot_event();

    let dd_mgr = second.bind(wl_data_device_manager::NAME, 3).unwrap();
    let seat_second = second.bind(wl_seat::NAME, 7).unwrap();
    let dd = second.new_id(wl_data_device::NAME);
    second
        .request(
            dd_mgr,
            wl_data_device_manager::Request::GetDataDevice {
                id: dd,
                seat: ObjectId(seat_second),
            },
        )
        .unwrap();
    let clip_src = second.new_id(wl_data_source::NAME);
    second
        .request(
            dd_mgr,
            wl_data_device_manager::Request::CreateDataSource { id: clip_src },
        )
        .unwrap();
    second
        .request(
            clip_src.0,
            wl_data_source::Request::Offer {
                mime_type: "text/plain;charset=utf-8".into(),
            },
        )
        .unwrap();
    second
        .request(
            dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(clip_src.0)),
                serial: 0,
            },
        )
        .unwrap();
    second.roundtrip().unwrap();

    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    second.roundtrip().unwrap();
    let send = second
        .take_event(clip_src.0, "send")
        .expect("clipboard fallback asked for bytes when focused window has no primary selection");
    let [Arg::String(Some(_)), Arg::Fd(fd)] = send.args.as_slice() else {
        panic!("unexpected clipboard send args: {:?}", send.args);
    };
    std::fs::File::from(fd.try_clone().unwrap())
        .write_all(b"copied note")
        .unwrap();
    drop(send);

    let event = control.message();
    assert!(event.contains(r#""event":"quote""#), "{event}");
    assert!(event.contains(r#""text":"copied note""#), "{event}");
    assert!(event.contains(r#""from_clipboard":true"#), "{event}");
    assert!(event.contains(r#""app_id":"test.notes""#), "{event}");

    let png_src = second.new_id(wl_data_source::NAME);
    second
        .request(
            dd_mgr,
            wl_data_device_manager::Request::CreateDataSource { id: png_src },
        )
        .unwrap();
    second
        .request(
            png_src.0,
            wl_data_source::Request::Offer {
                mime_type: "image/png".into(),
            },
        )
        .unwrap();
    second
        .request(
            dd.0,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(png_src.0)),
                serial: 0,
            },
        )
        .unwrap();
    second.roundtrip().unwrap();

    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    second.roundtrip().unwrap();
    let send = second
        .take_event(png_src.0, "send")
        .expect("clipboard PNG source asked for bytes");
    let [Arg::String(Some(_)), Arg::Fd(fd)] = send.args.as_slice() else {
        panic!("unexpected png send args: {:?}", send.args);
    };
    std::fs::File::from(fd.try_clone().unwrap())
        .write_all(b"\x89PNG\r\n\x1a\n")
        .unwrap();
    drop(send);

    let event = control.message();
    assert!(event.contains(r#""event":"quote""#), "{event}");
    assert!(event.contains(r#""image_mime":"image/png""#), "{event}");
    assert!(event.contains(r#""image_base64":"iVBORw0KGgo=""#), "{event}");
    assert!(event.contains(r#""from_clipboard":true"#), "{event}");

    assert_eq!(control.ask(r#"{"op":"lock"}"#), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    assert_eq!(control.ask(r#"{"op":"unlock"}"#), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);

    let mut shell = compositor.shell();
    let _drawer = shell
        .open_layer(
            LayerRequest {
                namespace: AGENT_NAMESPACE,
                layer: 3,
                anchor: TOP | BOTTOM | RIGHT,
                size: (400, 0),
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff20_2020,
        )
        .unwrap();
    assert_eq!(control.ask(r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    let event = control.message();
    assert!(event.contains(r#""event":"quote""#), "{event}");
    assert!(event.contains(r#""in_agent":true"#), "{event}");
}

#[test]
fn super_q_reports_too_large_empty_and_cancels_in_flight_capture_on_lock() {
    use fulcrum_wire::{
        Arg, ObjectId,
        protocol::wayland::{wl_data_device, wl_data_device_manager, wl_data_source, wl_seat},
    };

    const KEY_Q: u32 = 16;

    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _ = control.snapshot_event();

    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    app.open_toplevel("Big Doc", "test.big", (300, 200), 0xffff_0000)
        .unwrap();
    app.roundtrip().unwrap();
    let _ = control.snapshot_event();

    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    let empty_event = control.message();
    assert!(empty_event.contains(r#""event":"quote""#), "{empty_event}");
    assert!(empty_event.contains(r#""empty":true"#), "{empty_event}");

    let dd_mgr = app.bind(wl_data_device_manager::NAME, 3).unwrap();
    let seat = app.bind(wl_seat::NAME, 7).unwrap();
    let dd = app.new_id(wl_data_device::NAME);
    app.request(
        dd_mgr,
        wl_data_device_manager::Request::GetDataDevice {
            id: dd,
            seat: ObjectId(seat),
        },
    )
    .unwrap();
    let src = app.new_id(wl_data_source::NAME);
    app.request(dd_mgr, wl_data_device_manager::Request::CreateDataSource { id: src })
        .unwrap();
    app.request(
        src.0,
        wl_data_source::Request::Offer {
            mime_type: "text/plain;charset=utf-8".into(),
        },
    )
    .unwrap();
    app.request(
        dd.0,
        wl_data_device::Request::SetSelection {
            source: Some(ObjectId(src.0)),
            serial: 0,
        },
    )
    .unwrap();
    app.roundtrip().unwrap();

    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    app.roundtrip().unwrap();
    let send = app.take_event(src.0, "send").expect("asked for text");
    let [Arg::String(Some(_)), Arg::Fd(fd)] = send.args.as_slice() else {
        panic!("unexpected args: {:?}", send.args);
    };
    let _ = std::fs::File::from(fd.try_clone().unwrap()).write_all(&vec![b'a'; 70 * 1024]);
    drop(send);

    let too_large = control.message();
    assert!(too_large.contains(r#""event":"quote""#), "{too_large}");
    assert!(too_large.contains(r#""too_large":true"#), "{too_large}");
    assert!(!too_large.contains(r#""image_mime""#), "{too_large}");

    compositor.chord(&[KEY_LEFTMETA, KEY_Q]);
    app.roundtrip().unwrap();
    let send = app.take_event(src.0, "send").expect("in-flight quote capture");
    let [Arg::String(Some(_)), Arg::Fd(fd)] = send.args.as_slice() else {
        panic!("unexpected args: {:?}", send.args);
    };
    let mut held = std::fs::File::from(fd.try_clone().unwrap());
    drop(send);

    assert_eq!(control.ask(r#"{"op":"lock"}"#), r#"{"event":"locked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);
    assert_eq!(control.ask(r#"{"op":"unlock"}"#), r#"{"event":"unlocked"}"#);
    assert_eq!(control.message(), r#"{"reply":"ok"}"#);

    let _ = held.write_all(b"stale pre-lock text");
    drop(held);
    let reply = control.ask(r#"{"op":"snapshot"}"#);
    assert!(
        reply.starts_with(r#"{"reply":"snapshot""#),
        "lock must cancel in-flight quote capture before unlock: {reply}"
    );
}

#[test]
fn frame_materials_reject_the_whole_update_outside_the_negotiated_bounds() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _app = window(&compositor, "org.example.Frame");
    let valid = r##"{"op": "set_frame_style", "version": 1, "focused": "#49d7e8", "unfocused": "#3b4a58",
        "background": "#11161c", "border": 1, "radius": 10, "shadow": 8, "opacity": 100}"##;
    let plain = include_str!("../fixtures/shell-control/set_theme.request.json");
    let ok = r#"{"reply":"ok"}"#;
    assert_eq!(control.ask(valid), ok);
    let still = compositor.wait_until_still();
    assert_eq!(control.ask(valid), ok);
    let different = valid.replace("#11161c", "#efefef");
    for (from, to) in [
        (r#""version": 1"#, r#""version": 2"#),
        (r##""#49d7e8""##, r##""#49d7e800""##),
        (r##""#3b4a58""##, "null"),
        (r#""border": 1"#, r#""border": -1"#),
        (r#""border": 1"#, r#""border": 3"#),
        (r#""radius": 10"#, r#""radius": -1"#),
        (r#""radius": 10"#, r#""radius": 15"#),
        (r#""radius": 10,"#, ""),
        (r#""shadow": 8"#, r#""shadow": -1"#),
        (r#""shadow": 8"#, r#""shadow": 13"#),
        (r#""shadow": 8"#, r#""shadow": 4294967296"#),
        (r#""shadow": 8"#, r#""shadow": "soft""#),
        ("100", "0"),
        ("100", "90"),
        ("100", "101"),
        ("100", "true"),
        ("100", r#"100, "blur": true"#),
        ("100", r#"100, "opacity": 100"#),
        ("100", r#"100, "icons": "unknown""#),
        ("100", r#"100, "icons": 1"#),
        ("100", r#"100, "icons": null"#),
        ("100", r#"100, "icons": "solid", "icons": "outline""#),
        ("100", r#"100, "cursor_family": "solid""#),
        ("100", r#"100, "cursor_size": 32"#),
        ("100", r#"100, "cursor_family": "solid", "cursor_size": 0"#),
        ("100", r#"100, "cursor_family": "solid", "cursor_size": 23"#),
        ("100", r#"100, "cursor_family": "solid", "cursor_size": 49"#),
        ("100", r#"100, "cursor_family": "solid", "cursor_size": -24"#),
        ("100", r#"100, "cursor_family": "solid", "cursor_size": 4294967320"#),
        ("100", r#"100, "cursor_family": "solid", "cursor_size": "24""#),
        (
            "100",
            r#"100, "cursor_family": "solid", "cursor_size": 20, "cursor_size": 48"#,
        ),
        ("100", r#"100, "cursor_family": "unknown", "cursor_size": 24"#),
        ("100", r#"100, "cursor_family": "../arrow", "cursor_size": 24"#),
        ("100", r#"100, "cursor_family": null, "cursor_size": 24"#),
        (
            "100",
            r#"100, "cursor_family": "solid", "cursor_size": 24, "cursor_path": "icons""#,
        ),
    ] {
        let bad = different.replacen(from, to, 1);
        assert_ne!(bad, different);
        assert!(control.ask(&bad).contains("error"), "{bad}");
    }
    assert!(control.ask(&plain.replace('}', r#", "radius": 10}"#)).contains("error"));
    assert!(
        control
            .ask(r#"{"op":"frame_capabilities","version":1}"#)
            .contains("error")
    );
    assert_eq!(compositor.wait_until_still(), still);
    assert_eq!(compositor.screen(0).pixel(0, 0), Some(0xff11_161c));
    let path = compositor.dir.join("frame-authority");
    let socket = path.clone();
    compositor.with(move |state| state.listen_for_unlock_authority(&socket, own_uid()).unwrap());
    assert!(Control::at(&path).ask(valid).contains("error"));
}

#[test]
fn frame_materials_change_only_decoration_and_one_update_draws_one_frame() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _app = window(&compositor, "org.example.Frame");
    let request = include_str!("../fixtures/shell-control/set_frame_style.request.json");
    let legacy = include_str!("../fixtures/shell-control/set_theme.request.json");
    let ok = r#"{"reply":"ok"}"#;
    assert_eq!(control.ask(legacy), ok);
    let original = compositor.screen(0);
    let windows = compositor.with(|s| s.window_rects());
    let (frames, _) = compositor.wait_until_still();
    assert_eq!(control.ask(request), ok);
    let settled = compositor.wait_until_still();
    assert_eq!(settled.0, frames + 1);
    assert_eq!(compositor.with(|s| s.window_rects()), windows);
    let image = compositor.screen(0);
    let canvas = 0xff11_161c;
    let focus = 0xff49_d7e8;
    assert_eq!(image.pixel(120, 17), Some(focus));
    assert_eq!(image.pixel(47, 80), Some(focus));
    assert_ne!(image.pixel(46, 80), Some(focus));
    assert_ne!(image.pixel(48, 18), image.pixel(120, 18));
    assert_eq!(image.pixel(120, 18), original.pixel(120, 18));
    assert_eq!(image.pixel(144, 33), original.pixel(144, 33));
    assert_eq!(image.pixel(39, 80), Some(canvas));
    assert!(image.pixel(46, 80).unwrap() < image.pixel(43, 80).unwrap());
    assert!(image.pixel(43, 80).unwrap() < canvas);
    for y in 48..148 {
        for x in 48..248 {
            assert_eq!(image.pixel(x, y), Some(0xffc0_2020));
        }
    }
    assert_eq!(control.ask(request), ok);
    assert_eq!(compositor.wait_until_still(), settled);
    assert_eq!(control.ask(legacy), ok);
    assert_eq!(compositor.screen(0), original);
    assert_eq!(control.ask(request), ok);
    compositor.chord(&RECOVERY);
    assert_eq!(control.message(), r#"{"event":"reset_appearance"}"#);
    let recovered = compositor.screen(0);
    assert_eq!(recovered.pixel(46, 80), Some(crowbar_compositor::FRAME_FOCUSED));
    assert_eq!(recovered.pixel(45, 80), Some(crowbar_compositor::BACKGROUND));
    assert_eq!(recovered.pixel(48, 18), recovered.pixel(120, 18));
}

#[test]
fn a_borderless_window_keeps_focus_and_the_same_titlebar_targets() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _app = window(&compositor, "org.example.Frame");
    let request = r##"{"op":"set_frame_style","version":1,"focused":"#ff5577","unfocused":"#778899",
        "background":"#fbfbfb","border":0,"radius":14,"shadow":0,"opacity":100}"##;
    assert_eq!(control.ask(request), r#"{"reply":"ok"}"#);
    let frame = compositor.screen(0);
    assert_eq!(frame.pixel(48, 18), Some(0xfffb_fbfb));
    assert_eq!(frame.pixel(47, 80), Some(0xfffb_fbfb));
    assert_eq!(frame.pixel(120, 47), Some(0xffff_5577));
    assert_eq!(frame.pixel(144, 33), Some(0xff22_2222));
    compositor.pointer(228, 33);
    let close = compositor.screen(0);
    assert_eq!(close.pixel(220, 25), Some(0xffbf_3844));
    assert_eq!(close.pixel(228, 33), Some(0xffff_ffff));
    compositor.click(144, 33);
    assert!(compositor.with(|s| s.window_rects().is_empty()));
}

#[test]
fn titlebar_symbols_change_in_place_preserving_launcher_art_and_idle_frames() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let _app = window(&compositor, "com.crowbaros.Files");
    let id = ids(&control.ask(r#"{"op":"snapshot"}"#))[0].clone();
    let icon = |rgba: &str| format!(r#"{{"op":"window_icon","id":"{id}","rgba":"{rgba}"}}"#);
    let request = include_str!("../fixtures/shell-control/set_frame_style.request.json");
    let change = |style: &str| request.replace("\"icons\": \"outline\"", &format!("\"icons\": \"{style}\""));
    let read = || {
        compositor.wait_until_still();
        let image = compositor.screen(0);
        (25..41)
            .flat_map(|y| (58..74).map(move |x| (x, y)))
            .map(|(x, y)| image.pixel(x, y).unwrap())
            .collect::<Vec<_>>()
    };
    let ok = r#"{"reply":"ok"}"#;
    assert_eq!(control.ask(request), ok);
    let outline = read();
    assert_eq!(control.ask(&change("solid")), ok);
    let solid = read();
    assert_ne!(solid, outline);
    assert_eq!(control.ask(&change("duotone")), ok);
    let duotone = read();
    assert_ne!(duotone, outline);
    assert_ne!(duotone, solid);
    let still = compositor.wait_until_still();
    assert_eq!(control.ask(&change("duotone")), ok);
    assert_eq!(compositor.wait_until_still(), still);
    assert_eq!(control.ask(&icon(&"f34113ff".repeat(256))), ok);
    let custom = read();
    assert_eq!(control.ask(&change("solid")), ok);
    assert_eq!(read(), custom);
    assert_eq!(control.ask(&icon("")), ok);
    assert_eq!(read(), solid);
    let older = request.replace(",\n  \"icons\": \"outline\"", "");
    assert_ne!(older, request);
    assert_eq!(control.ask(&older), ok);
    assert_eq!(read(), outline);
}

#[test]
fn the_recovery_chord_and_a_peer_without_cursor_fields_restore_the_same_bundled_arrow() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    compositor.pointer(80, 80);
    let cursor_pixels = || compositor.with(|state| state.render_output_with_cursor(state.outputs()[0].number).unwrap());
    let fixture = include_str!("../fixtures/shell-control/set_frame_style.request.json").replace(
        "#11161c",
        &format!("#{:06x}", crowbar_compositor::BACKGROUND & 0xffffff),
    );
    let solid = fixture
        .replace("cursor_family\": \"outline", "cursor_family\": \"solid")
        .replace("cursor_size\": 24", "cursor_size\": 48");
    let legacy = fixture.replace("  \"cursor_family\": \"outline\",\n  \"cursor_size\": 24,\n", "");
    assert_ne!(fixture, legacy);
    let ok = r#"{"reply":"ok"}"#;
    assert_eq!(control.ask(&fixture), ok);
    let arrow = cursor_pixels();
    assert!(arrow.pixels.contains(&0xffff_ffff));
    assert_eq!(control.ask(&solid), ok);
    let large = cursor_pixels();
    assert_ne!(large, arrow);
    let quoted_size = fixture.replace(r#""cursor_size": 24"#, r#""cursor_size": "24""#);
    let error = control.ask(&quoted_size);
    assert!(error.contains("cursor_size must be a whole number"), "{error}");
    assert_eq!(cursor_pixels(), large);
    for malformed in [
        fixture.replace("\"shadow\": 8", "\"shadow\": 16"),
        fixture.replace("\"cursor_size\": 24", "\"cursor_size\": 25"),
        fixture.replace("\"cursor_family\": \"outline\",", ""),
        fixture.replace(
            "\"cursor_family\": \"outline\"",
            "\"cursor_family\": \"outline\", \"cursor_family\": \"solid\"",
        ),
    ] {
        assert!(control.ask(&malformed).contains("error"));
        assert_eq!(cursor_pixels(), large);
    }
    assert_eq!(control.ask(&legacy), ok);
    assert_eq!(cursor_pixels(), arrow);
    assert_eq!(control.ask(&solid), ok);
    compositor.chord(&RECOVERY);
    assert_eq!(control.message(), r#"{"event":"reset_appearance"}"#);
    assert_eq!(cursor_pixels(), arrow);
}
