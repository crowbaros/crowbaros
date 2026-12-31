//! YOLO mode's record: the root helper keeps it and tells
//! Fulcrum what it says, Fulcrum tells the root helper the person's on and
//! off, and a timed YOLO mode ends at its deadline.

use std::time::Duration;

use crowbar_compositor::{AskTestState, InputSource, ask::AskFace};

use crowbar_compositor::geometry::Rect;
use crowbar_probe::LayerRequest;

use super::{
    ask::{
        RootHelperClient, THREAD, THREAD_ACT, click_rect, control_reply, open_drawer, open_drawer_beside_work,
        press_confirm_chord, send_thread_ask, start_with_root_helper, wait_for_ask, wait_for_ask_ready,
        wait_for_no_ask,
    },
    root::{answered_at_once, next_root_event, press_on_drawer, send_person_ask},
};
use crate::common::{Compositor, WAIT, control::Control, own_uid};

const NOW: i64 = 1_800_000_000;
const OK: &str = r#"{"reply":"ok"}"#;

fn start() -> (Compositor, std::path::PathBuf, Control) {
    let (compositor, socket) = start_with_root_helper(own_uid());
    compositor.with(|s| s.set_wall_clock_for_tests(Some(NOW)));
    let control = Control::connect(&compositor);
    (compositor, socket, control)
}

fn record(rh: &mut RootHelperClient, record: &str) {
    rh.send(record);
    assert_eq!(rh.recv(), OK);
}

fn nothing_more(rh: &mut RootHelperClient) {
    if let Some(sent) = rh.try_recv(Duration::from_millis(150)) {
        panic!("the root helper was sent {sent}");
    }
}

fn raise(compositor: &Compositor, control: &mut Control, duration: &str) -> AskTestState {
    press_on_drawer(compositor);
    assert_eq!(
        control_reply(control, &format!(r#"{{"op":"ask_yolo_mode","duration":"{duration}"}}"#)),
        OK
    );
    let shown = wait_for_ask(compositor);
    assert_eq!(shown.id, "yolo-mode");
    shown
}

fn say_yes(compositor: &Compositor) {
    wait_for_ask_ready(compositor);
    press_confirm_chord(compositor, InputSource::Human);
    wait_for_no_ask(compositor);
}

fn root_event_where(control: &mut Control, yolo: bool) -> String {
    loop {
        let told = next_root_event(control);
        if told.contains(&format!(r#""yolo":{yolo}"#)) {
            return told;
        }
    }
}

#[test]
fn a_record_that_says_on_turns_yolo_mode_on_with_no_ask_for_a_time_or_until_off() {
    let (compositor, socket, mut control) = start();
    let mut rh = RootHelperClient::connect(&socket);

    record(
        &mut rh,
        &format!(r#"{{"op":"yolo","state":"on","until":{}}}"#, NOW + 600),
    );
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
    let root = compositor.with(|s| s.root_state());
    assert!(root.yolo);
    assert_eq!(root.until, Some(NOW + 600));
    assert_eq!(
        root_event_where(&mut control, true),
        format!(
            r#"{{"event":"root","yolo":true,"until":{},"allowances":[]}}"#,
            NOW + 600
        )
    );
    send_person_ask(&mut rh, "p-1");
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(reply.contains(r#""reason":"yolo-mode""#), "{reply}");
    nothing_more(&mut rh);

    record(&mut rh, r#"{"op":"yolo","state":"off"}"#);
    assert!(!compositor.with(|s| s.root_state()).yolo);
    assert_eq!(
        root_event_where(&mut control, false),
        r#"{"event":"root","yolo":false,"allowances":[]}"#
    );

    record(&mut rh, r#"{"op":"yolo","state":"on"}"#);
    let root = compositor.with(|s| s.root_state());
    assert!(root.yolo);
    assert_eq!(root.until, None);
    assert_eq!(
        root_event_where(&mut control, true),
        r#"{"event":"root","yolo":true,"allowances":[]}"#
    );
    nothing_more(&mut rh);
}

#[test]
fn a_record_whose_deadline_has_passed_is_off() {
    let (compositor, socket, mut control) = start();
    let mut rh = RootHelperClient::connect(&socket);

    record(&mut rh, &format!(r#"{{"op":"yolo","state":"on","until":{}}}"#, NOW - 1));
    let root = compositor.with(|s| s.root_state());
    assert!(!root.yolo);
    assert_eq!(root.until, None);
    nothing_more(&mut rh);

    let _shell = open_drawer(&compositor);
    raise(&compositor, &mut control, "1-hour");
}

#[test]
fn a_record_must_say_on_or_off_with_a_positive_whole_until_and_nothing_else() {
    let (compositor, socket, _control) = start();
    let mut rh = RootHelperClient::connect(&socket);
    for bad in [
        r#"{"op":"yolo"}"#,
        r#"{"op":"yolo","state":"maybe"}"#,
        r#"{"op":"yolo","state":true}"#,
        r#"{"op":"yolo","state":"on","until":0}"#,
        r#"{"op":"yolo","state":"on","until":-5}"#,
        r#"{"op":"yolo","state":"on","until":"1765310400"}"#,
        r#"{"op":"yolo","state":"on","until":null}"#,
        r#"{"op":"yolo","state":"off","until":1765310400}"#,
        r#"{"op":"yolo","state":"on","for":"ever"}"#,
    ] {
        rh.send(bad);
        let reply = rh.recv();
        assert!(reply.contains(r#""reply":"error""#), "{bad}: {reply}");
    }
    assert!(!compositor.with(|s| s.root_state()).yolo);
    nothing_more(&mut rh);
}

#[test]
fn the_persons_yes_and_off_are_sent_to_the_root_helper_that_keeps_the_record() {
    let (compositor, socket, mut control) = start();
    let _shell = open_drawer(&compositor);
    let mut first = RootHelperClient::connect(&socket);
    record(&mut first, r#"{"op":"yolo","state":"off"}"#);
    let mut keeper = RootHelperClient::connect(&socket);
    record(&mut keeper, r#"{"op":"yolo","state":"off"}"#);

    for (duration, seconds) in [("15-minutes", 900), ("1-hour", 3600), ("1-day", 86_400)] {
        raise(&compositor, &mut control, duration);
        say_yes(&compositor);
        let until = NOW + seconds;
        assert_eq!(
            keeper.recv(),
            format!(r#"{{"event":"yolo","state":"on","until":{until}}}"#)
        );
        assert_eq!(compositor.with(|s| s.root_state()).until, Some(until));
        assert_eq!(
            root_event_where(&mut control, true),
            format!(r#"{{"event":"root","yolo":true,"until":{until},"allowances":[]}}"#)
        );
        record(&mut keeper, &format!(r#"{{"op":"yolo","state":"on","until":{until}}}"#));
        assert_eq!(control_reply(&mut control, r#"{"op":"yolo_mode_off"}"#), OK);
        assert!(!compositor.with(|s| s.root_state()).yolo);
        assert_eq!(keeper.recv(), r#"{"event":"yolo","state":"off"}"#);
        record(&mut keeper, r#"{"op":"yolo","state":"off"}"#);
    }

    raise(&compositor, &mut control, "until-off");
    say_yes(&compositor);
    assert_eq!(keeper.recv(), r#"{"event":"yolo","state":"on"}"#);
    let root = compositor.with(|s| s.root_state());
    assert!(root.yolo && root.until.is_none(), "{root:?}");
    record(&mut keeper, r#"{"op":"yolo","state":"on"}"#);
    nothing_more(&mut keeper);
    nothing_more(&mut first);
}

#[test]
fn yolo_mode_turned_on_with_no_keeper_is_recorded_when_one_comes_and_says_off() {
    let (compositor, socket, mut control) = start();
    let _shell = open_drawer(&compositor);
    raise(&compositor, &mut control, "1-hour");
    say_yes(&compositor);
    assert!(compositor.with(|s| s.root_state()).yolo);

    let mut rh = RootHelperClient::connect(&socket);
    record(&mut rh, r#"{"op":"yolo","state":"off"}"#);
    assert_eq!(
        rh.recv(),
        format!(r#"{{"event":"yolo","state":"on","until":{}}}"#, NOW + 3600)
    );
    assert!(compositor.with(|s| s.root_state()).yolo);
    drop(rh);

    let mut next = RootHelperClient::connect(&socket);
    record(&mut next, r#"{"op":"yolo","state":"off"}"#);
    assert_eq!(
        next.recv(),
        format!(r#"{{"event":"yolo","state":"on","until":{}}}"#, NOW + 3600)
    );
    assert!(compositor.with(|s| s.root_state()).yolo);
    record(
        &mut next,
        &format!(r#"{{"op":"yolo","state":"on","until":{}}}"#, NOW + 3600),
    );
    nothing_more(&mut next);

    record(&mut next, r#"{"op":"yolo","state":"off"}"#);
    assert!(!compositor.with(|s| s.root_state()).yolo);
    nothing_more(&mut next);
}

#[test]
fn an_off_the_keeper_could_not_record_leaves_yolo_mode_on_as_its_record_says() {
    let (compositor, socket, mut control) = start();
    let mut rh = RootHelperClient::connect(&socket);
    record(&mut rh, r#"{"op":"yolo","state":"on"}"#);
    root_event_where(&mut control, true);

    assert_eq!(control_reply(&mut control, r#"{"op":"yolo_mode_off"}"#), OK);
    assert_eq!(rh.recv(), r#"{"event":"yolo","state":"off"}"#);
    assert_eq!(
        root_event_where(&mut control, false),
        r#"{"event":"root","yolo":false,"allowances":[]}"#
    );
    record(&mut rh, r#"{"op":"yolo","state":"on"}"#);
    assert!(compositor.with(|s| s.root_state()).yolo);
    assert_eq!(
        root_event_where(&mut control, true),
        r#"{"event":"root","yolo":true,"allowances":[]}"#
    );
    send_thread_ask(&mut rh, "t-1", THREAD, THREAD_ACT);
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(reply.contains(r#""reason":"yolo-mode""#), "{reply}");
    nothing_more(&mut rh);
}

#[test]
fn an_on_the_keeper_could_not_record_leaves_yolo_mode_off_as_its_record_says() {
    let (compositor, socket, mut control) = start();
    let _shell = open_drawer(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    record(&mut rh, r#"{"op":"yolo","state":"off"}"#);

    raise(&compositor, &mut control, "1-hour");
    say_yes(&compositor);
    assert_eq!(
        rh.recv(),
        format!(r#"{{"event":"yolo","state":"on","until":{}}}"#, NOW + 3600)
    );
    root_event_where(&mut control, true);
    record(&mut rh, r#"{"op":"yolo","state":"off"}"#);
    assert!(!compositor.with(|s| s.root_state()).yolo);
    assert_eq!(
        root_event_where(&mut control, false),
        r#"{"event":"root","yolo":false,"allowances":[]}"#
    );
    nothing_more(&mut rh);
}

#[test]
fn only_the_answer_to_the_last_word_counts_and_an_earlier_answer_lets_no_act_through() {
    let (compositor, socket, mut control) = start();
    let _shell = open_drawer(&compositor);
    let mut rh = RootHelperClient::connect(&socket);
    record(&mut rh, r#"{"op":"yolo","state":"off"}"#);

    raise(&compositor, &mut control, "until-off");
    say_yes(&compositor);
    assert_eq!(control_reply(&mut control, r#"{"op":"yolo_mode_off"}"#), OK);
    assert_eq!(rh.recv(), r#"{"event":"yolo","state":"on"}"#);
    assert_eq!(rh.recv(), r#"{"event":"yolo","state":"off"}"#);

    send_thread_ask(&mut rh, "t-1", THREAD, THREAD_ACT);
    record(&mut rh, r#"{"op":"yolo","state":"on"}"#);
    assert!(!compositor.with(|s| s.root_state()).yolo);
    assert!(rh.try_recv(Duration::from_millis(150)).is_none(), "the act passed");

    record(&mut rh, r#"{"op":"yolo","state":"off"}"#);
    assert!(!compositor.with(|s| s.root_state()).yolo);
    nothing_more(&mut rh);
}

#[test]
fn the_link_that_keeps_the_record_takes_no_place_of_the_root_helpers_sixteen_callers() {
    let (_compositor, socket, _control) = start();
    let mut link = RootHelperClient::connect(&socket);
    record(&mut link, r#"{"op":"yolo","state":"off"}"#);
    let callers: Vec<RootHelperClient> = (0..16).map(|_| RootHelperClient::connect(&socket)).collect();

    let mut one_too_many = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    one_too_many.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let hello = br#"{"version":1}"#;
    let _ = std::io::Write::write_all(&mut one_too_many, &u32::try_from(hello.len()).unwrap().to_be_bytes());
    let _ = std::io::Write::write_all(&mut one_too_many, hello);
    let mut byte = [0u8; 1];
    assert!(
        matches!(std::io::Read::read(&mut one_too_many, &mut byte), Ok(0) | Err(_)),
        "an eighteenth connection was taken"
    );
    drop(callers);
}

#[test]
fn a_timed_yolo_mode_ends_at_its_deadline_and_the_keeper_and_the_shell_are_told() {
    let (compositor, socket, mut control) = start();
    let mut rh = RootHelperClient::connect(&socket);
    record(&mut rh, &format!(r#"{{"op":"yolo","state":"on","until":{}}}"#, NOW + 1));
    assert_eq!(
        root_event_where(&mut control, true),
        format!(r#"{{"event":"root","yolo":true,"until":{},"allowances":[]}}"#, NOW + 1)
    );

    compositor.with(|s| s.set_wall_clock_for_tests(Some(NOW + 1)));
    assert!(!compositor.with(|s| s.root_state()).yolo, "on past its deadline");
    assert_eq!(rh.try_recv(WAIT).as_deref(), Some(r#"{"event":"yolo","state":"off"}"#));
    assert_eq!(
        root_event_where(&mut control, false),
        r#"{"event":"root","yolo":false,"allowances":[]}"#
    );
    record(&mut rh, r#"{"op":"yolo","state":"off"}"#);
    nothing_more(&mut rh);
}

#[test]
fn the_ask_for_yolo_mode_says_what_it_opens_and_when_it_ends_in_the_words_of_its_duration() {
    let (compositor, _socket, mut control) = start();
    let _shell = open_drawer(&compositor);
    for (duration, title, ends) in [
        (
            "15-minutes",
            "Turn on YOLO mode for 15 minutes",
            "In 15 minutes, when you switch it off, or when the machine restarts.",
        ),
        (
            "1-hour",
            "Turn on YOLO mode for 1 hour",
            "In 1 hour, when you switch it off, or when the machine restarts.",
        ),
        (
            "1-day",
            "Turn on YOLO mode for 1 day",
            "In 1 day, when you switch it off, or when the machine restarts.",
        ),
        (
            "until-off",
            "Turn on YOLO mode until you switch it off",
            "Only when you switch it off. It stays on through every restart of Fulcrum and of the machine.",
        ),
    ] {
        let shown = raise(&compositor, &mut control, duration);
        assert_eq!(shown.title, title);
        assert_eq!(shown.asked_for, "Asked for from the bar");
        assert_eq!(shown.act, None, "Fulcrum's own ask is sent to no one");
        assert_eq!(
            shown.body,
            [
                (
                    AskFace::Words,
                    "For the whole machine. The Agent still asks to use your microphone or apply a delegate’s system copy."
                ),
                (AskFace::Heading, "Opens"),
                (AskFace::Words, "\u{2022}"),
                (
                    AskFace::Words,
                    "Every thread and every program of yours may act as root."
                ),
                (AskFace::Words, "\u{2022}"),
                (
                    AskFace::Words,
                    "sudo takes no password, at a console and over SSH. Anything running as you has full root."
                ),
                (AskFace::Words, "\u{2022}"),
                (
                    AskFace::Words,
                    "The Agent may take the clipboard and captures, record the screen with what it plays, and use any app's window, with no share. Only you can use an app that keeps your secrets, such as 1Password."
                ),
                (AskFace::Heading, "Still shown"),
                (
                    AskFace::Words,
                    "Each take and each use draws its outline and shows in the mark."
                ),
                (AskFace::Heading, "While locked"),
                (AskFace::Words, "Nothing of yours is taken or used. Acts as root go on."),
                (AskFace::Heading, "Ends"),
                (AskFace::Words, ends),
            ]
            .map(|(face, text)| (face, text.to_string()))
        );
        super::ask::click_rect(&compositor, shown.no_rect, InputSource::Human);
        wait_for_no_ask(&compositor);
    }
    assert!(!compositor.with(|s| s.root_state()).yolo);
}

#[test]
fn ask_yolo_mode_names_one_of_the_four_durations() {
    let (compositor, _socket, mut control) = start();
    let _shell = open_drawer(&compositor);
    for bad in [
        r#"{"op":"ask_yolo_mode"}"#,
        r#"{"op":"ask_yolo_mode","duration":"2-hours"}"#,
        r#"{"op":"ask_yolo_mode","duration":3600}"#,
        r#"{"op":"ask_yolo_mode","duration":"1-hour","until":1}"#,
    ] {
        press_on_drawer(&compositor);
        let reply = control_reply(&mut control, bad);
        assert!(reply.contains(r#""reply":"error""#), "{bad}: {reply}");
    }
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
}

const PRESS_REFUSED: &str = "asking for YOLO mode requires a recent real press on the shell";
const ONE_HOUR: &str = r#"{"op":"ask_yolo_mode","duration":"1-hour"}"#;
const KEY_ESC: u32 = 1;

/// The shell's YOLO menu, a small layer of its own at the bottom left,
/// apart from the Agent's surface and the person's windows.
fn open_yolo_menu(compositor: &Compositor) -> (crowbar_probe::Client, Rect) {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::anchor::{BOTTOM, LEFT};
    let mut shell = compositor.shell();
    shell
        .open_layer(
            LayerRequest {
                layer: 2,
                namespace: "crowbaros-yolo",
                size: (200, 160),
                anchor: BOTTOM | LEFT,
                exclusive_zone: 0,
                keyboard: 0,
            },
            0xff20_3040,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    (shell, Rect::new(0, crate::common::OUTPUT_SIZE.1 - 160, 200, 160))
}

fn press(compositor: &Compositor, rect: Rect) {
    click_rect(compositor, rect, InputSource::Human);
}

fn refused(control: &mut Control, request: &str, why: &str) {
    let reply = control_reply(control, request);
    assert!(
        reply.contains(r#""reply":"error""#) && reply.contains(why),
        "{request}: {reply}"
    );
}

#[test]
fn a_real_press_on_the_shells_yolo_menu_raises_the_ask_with_the_agents_surface_hidden_once() {
    let (compositor, _socket, mut control) = start();
    let (_menu, menu) = open_yolo_menu(&compositor);

    press(&compositor, menu);
    assert_eq!(control_reply(&mut control, ONE_HOUR), OK);
    assert_eq!(wait_for_ask(&compositor).id, "yolo-mode");
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    wait_for_no_ask(&compositor);

    refused(&mut control, ONE_HOUR, PRESS_REFUSED);
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
    assert!(!compositor.with(|s| s.root_state()).yolo);
}

#[test]
fn the_yolo_ask_is_refused_with_no_press_after_synthetic_input_after_a_press_elsewhere_and_while_locked() {
    let (compositor, _socket, mut control) = start();
    let (_menu, menu) = open_yolo_menu(&compositor);
    let mut app = compositor.app();
    let _window = app
        .open_toplevel("Work", "org.example.Editor", (300, 200), 0xff40_5060)
        .unwrap();
    app.roundtrip().unwrap();
    let window = compositor
        .with(|s| s.window_rects())
        .into_iter()
        .next()
        .expect("the app's window");

    refused(&mut control, ONE_HOUR, PRESS_REFUSED);

    for source in [InputSource::Agent, InputSource::Virtual] {
        press(&compositor, menu);
        click_rect(&compositor, menu, source);
        refused(&mut control, ONE_HOUR, PRESS_REFUSED);
    }

    press(&compositor, menu);
    press(&compositor, window);
    refused(&mut control, ONE_HOUR, PRESS_REFUSED);

    press(&compositor, menu);
    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), OK);
    refused(&mut control, ONE_HOUR, "locked");
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), OK);
    refused(&mut control, ONE_HOUR, PRESS_REFUSED);
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
}

#[test]
fn a_press_on_the_shell_that_is_not_the_agents_surface_gives_no_root_allowance_or_share() {
    let (compositor, _socket, mut control) = start();
    let _drawer = open_drawer_beside_work(&compositor);
    let (_menu, menu) = open_yolo_menu(&compositor);

    press(&compositor, menu);
    refused(
        &mut control,
        &format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#),
        "real human input on the Agent's surface",
    );
    press(&compositor, menu);
    refused(
        &mut control,
        &format!(r#"{{"op":"grant_share","thread":"{THREAD}","kind":"clipboard","scope":"once"}}"#),
        "real human input on the Agent's surface",
    );
    press(&compositor, menu);
    refused(
        &mut control,
        &format!(r#"{{"op":"grant_shares","thread":"{THREAD}","clipboard_scope":"once"}}"#),
        "real human input on the Agent's surface",
    );
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
}
