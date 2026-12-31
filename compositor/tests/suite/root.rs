//! YOLO mode and a thread's root allowance (#569): each turns on
//! only through an ask of Fulcrum's own and a real yes, turns off with one
//! act, and survives a lock. A root allowance lives in Fulcrum's memory
//! alone; YOLO mode's record is in `yolo.rs`.

use std::{thread, time::Duration};

use crowbar_compositor::{InputSource, ask::AskFace};

use super::ask::{
    RootHelperClient, THREAD, THREAD_ACT, click_rect, control_reply, drawer_rect, install_act, lengthen_ask_wait,
    open_drawer, person_ask, press_confirm_chord, restore_ask_wait, send_thread_ask, start_with_root_helper,
    wait_for_ask, wait_for_ask_ready, wait_for_no_ask,
};
use crate::common::{
    Compositor, WAIT,
    agent_ops::WaylandAgentClient,
    capture::{LeverWayland, WireFailure},
    control::Control,
    own_uid,
};

const KEY_ESC: u32 = 1;
const OTHER_THREAD: &str = "t-ba9876543210";

/// A real press on the Agent's surface, away from any ask: what the shell's
/// switch, or a thread's control, is pressed with.
pub(super) fn press_on_drawer(compositor: &Compositor) {
    compositor.click(drawer_rect().x + 20, 20);
}

pub(super) fn next_root_event(control: &mut Control) -> String {
    let deadline = std::time::Instant::now() + WAIT;
    while std::time::Instant::now() < deadline {
        if let Some(frame) = control.frame_within(Duration::from_millis(200))
            && frame.starts_with(r#"{"event":"root""#)
        {
            return frame;
        }
    }
    panic!("the shell was told nothing of YOLO mode or root allowances");
}

pub(super) fn send_person_ask(rh: &mut RootHelperClient, id: &str) {
    rh.send(&person_ask(id, &install_act("tree")));
}

/// The answer the root helper is sent at once, with no ask drawn.
pub(super) fn answered_at_once(compositor: &Compositor, rh: &mut RootHelperClient) -> String {
    let reply = rh.try_recv(WAIT).expect("an answer at once");
    assert!(compositor.with(|s| s.ask_test_state()).is_none(), "an ask was drawn");
    reply
}

/// The person presses YOLO mode's switch and says yes at Fulcrum's ask.
fn turn_yolo_mode_on(compositor: &Compositor, control: &mut Control) {
    press_on_drawer(compositor);
    assert_eq!(
        control_reply(control, r#"{"op":"ask_yolo_mode","duration":"until-off"}"#),
        r#"{"reply":"ok"}"#
    );
    let shown = wait_for_ask(compositor);
    assert_eq!(shown.id, "yolo-mode");
    wait_for_ask_ready(compositor);
    press_confirm_chord(compositor, InputSource::Human);
    wait_for_no_ask(compositor);
    assert!(compositor.with(|s| s.root_state()).yolo);
}

/// The person presses a thread's root allowance control and says yes.
pub(super) fn give_root_allowance(compositor: &Compositor, control: &mut Control, thread: &str) {
    press_on_drawer(compositor);
    assert_eq!(
        control_reply(
            control,
            &format!(r#"{{"op":"ask_root_allowance","thread":"{thread}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let shown = wait_for_ask(compositor);
    assert_eq!(shown.id, "root-allowance");
    let ready = wait_for_ask_ready(compositor);
    click_rect(compositor, ready.yes_rect, InputSource::Human);
    wait_for_no_ask(compositor);
    assert!(
        compositor
            .with(|s| s.root_state())
            .allowances
            .contains(&thread.to_string())
    );
}

#[test]
fn yolo_mode_turns_on_only_through_a_real_yes_and_off_with_one_act() {
    let (compositor, _socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);

    let away = control_reply(&mut control, r#"{"op":"ask_yolo_mode","duration":"until-off"}"#);
    assert!(away.contains("real press on the shell"), "{away}");
    let _shell = open_drawer(&compositor);
    thread::sleep(Duration::from_millis(5100));
    let stale = control_reply(&mut control, r#"{"op":"ask_yolo_mode","duration":"until-off"}"#);
    assert!(stale.contains("real press on the shell"), "{stale}");
    assert!(compositor.with(|s| s.ask_test_state()).is_none());

    lengthen_ask_wait(&compositor);
    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(&mut control, r#"{"op":"ask_yolo_mode","duration":"until-off"}"#),
        r#"{"reply":"ok"}"#
    );
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.id, "yolo-mode");
    assert_eq!(shown.thread, None, "it draws as the person's own ask does");
    assert_eq!(shown.allow_rect, None);
    assert_eq!(shown.title, "Turn on YOLO mode until you switch it off");
    let again = control_reply(&mut control, r#"{"op":"ask_yolo_mode","duration":"until-off"}"#);
    assert!(again.contains("real press on the shell"), "{again}");

    press_confirm_chord(&compositor, InputSource::Human);
    restore_ask_wait(&compositor);
    let ready = wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Agent);
    press_confirm_chord(&compositor, InputSource::Virtual);
    click_rect(&compositor, ready.yes_rect, InputSource::Agent);
    assert!(!compositor.with(|s| s.root_state()).yolo);

    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 20);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 21);
    });
    wait_for_no_ask(&compositor);
    assert!(!compositor.with(|s| s.root_state()).yolo);

    turn_yolo_mode_on(&compositor, &mut control);
    assert_eq!(
        next_root_event(&mut control),
        r#"{"event":"root","yolo":true,"allowances":[]}"#
    );
    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(&mut control, r#"{"op":"ask_yolo_mode","duration":"until-off"}"#),
        r#"{"reply":"ok"}"#
    );
    thread::sleep(Duration::from_millis(100));
    assert!(compositor.with(|s| s.ask_test_state()).is_none());

    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    assert!(compositor.with(|s| s.root_state()).yolo);
    for ask in [
        r#"{"op":"ask_yolo_mode","duration":"until-off"}"#.to_string(),
        format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#),
    ] {
        let locked = control_reply(&mut control, &ask);
        assert!(locked.contains("locked"), "{locked}");
    }
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert!(compositor.with(|s| s.root_state()).yolo);

    assert_eq!(
        control_reply(&mut control, r#"{"op":"yolo_mode_off"}"#),
        r#"{"reply":"ok"}"#
    );
    assert!(compositor.with(|s| s.ask_test_state()).is_none());
    assert!(!compositor.with(|s| s.root_state()).yolo);
    assert_eq!(
        next_root_event(&mut control),
        r#"{"event":"root","yolo":false,"allowances":[]}"#
    );
}

#[test]
fn in_yolo_mode_every_act_as_root_passes_with_no_ask_locked_or_not_but_a_stop_still_holds() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor);
    turn_yolo_mode_on(&compositor, &mut control);
    let mut rh = RootHelperClient::connect(&socket);

    send_thread_ask(&mut rh, "t-1", THREAD, THREAD_ACT);
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(
        reply.contains(r#""decision":"yes""#) && reply.contains(r#""reason":"yolo-mode""#),
        "{reply}"
    );
    send_person_ask(&mut rh, "p-1");
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");

    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    send_thread_ask(&mut rh, "t-2", THREAD, THREAD_ACT);
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    assert_eq!(
        control_reply(&mut control, r#"{"op":"stop_agent"}"#),
        r#"{"reply":"ok"}"#
    );
    send_thread_ask(&mut rh, "t-3", THREAD, THREAD_ACT);
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(
        reply.contains(r#""decision":"no""#) && reply.contains(r#""reason":"stopped""#),
        "{reply}"
    );
    assert_eq!(
        control_reply(&mut control, r#"{"op":"resume_agent"}"#),
        r#"{"reply":"ok"}"#
    );

    assert_eq!(
        control_reply(&mut control, r#"{"op":"yolo_mode_off"}"#),
        r#"{"reply":"ok"}"#
    );
    send_thread_ask(&mut rh, "t-4", THREAD, THREAD_ACT);
    assert_eq!(wait_for_ask(&compositor).id, "t-4");
}

#[test]
fn a_yes_to_yolo_mode_lets_through_the_acts_that_wait() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor);
    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(&mut control, r#"{"op":"ask_yolo_mode","duration":"until-off"}"#),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(wait_for_ask(&compositor).id, "yolo-mode");

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "t-1", THREAD, THREAD_ACT);
    send_person_ask(&mut rh, "p-1");
    assert!(rh.try_recv(Duration::from_millis(150)).is_none());

    wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Human);
    let mut replies = [rh.recv(), rh.recv()];
    replies.sort();
    assert!(replies[0].contains(r#""id":"p-1""#) && replies[0].contains(r#""decision":"yes""#));
    assert!(replies[1].contains(r#""id":"t-1""#) && replies[1].contains(r#""decision":"yes""#));
    wait_for_no_ask(&compositor);
}

#[test]
fn a_threads_root_allowance_lets_its_own_acts_through_and_no_other_threads() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();
    let _shell = open_drawer(&compositor);

    press_on_drawer(&compositor);
    let bad = control_reply(&mut control, r#"{"op":"ask_root_allowance","thread":"t 1"}"#);
    assert!(bad.contains("no valid thread"), "{bad}");

    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(
            &mut control,
            &format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.id, "root-allowance");
    assert_eq!(shown.title, format!("Let thread {THREAD} act as root"));
    assert_eq!(shown.asked_for, "Asked for from the Agent's surface");
    assert_eq!(shown.act, None, "Fulcrum's own ask is sent to no one");
    assert_eq!(
        shown.body,
        [
            (
                AskFace::Words,
                format!("A root allowance for this one thread. While it is on, thread {THREAD} acts as root with no ask.")
            ),
            (AskFace::Heading, "Unchanged".into()),
            (AskFace::Words, "\u{2022}".into()),
            (AskFace::Words, "Other threads still ask. Applying files from a delegate’s system copy always asks.".into()),
            (AskFace::Words, "\u{2022}".into()),
            (AskFace::Words, "Captures, the clipboard, and use of your windows keep their own shares.".into()),
            (AskFace::Heading, "While locked".into()),
            (AskFace::Words, "It stays on.".into()),
            (AskFace::Heading, "Ends".into()),
            (
                AskFace::Words,
                "When you switch it off; when the thread ends, is archived, or is deleted; or when Fulcrum, Lever, or the machine restarts.".into()
            ),
        ]
    );
    click_rect(&compositor, shown.no_rect, InputSource::Human);
    wait_for_no_ask(&compositor);
    assert!(compositor.with(|s| s.root_state()).allowances.is_empty());

    give_root_allowance(&compositor, &mut control, THREAD);
    assert_eq!(
        next_root_event(&mut control),
        format!(r#"{{"event":"root","yolo":false,"allowances":["{THREAD}"]}}"#)
    );

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "a-1", THREAD, THREAD_ACT);
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(
        reply.contains(r#""decision":"yes""#) && reply.contains(r#""reason":"root-allowance""#),
        "{reply}"
    );
    lever.roundtrip().unwrap();
    assert!(lever.thread_asks.is_empty());
    send_thread_ask(&mut rh, "b-1", OTHER_THREAD, THREAD_ACT);
    let other = wait_for_ask(&compositor);
    assert_eq!(other.thread.as_deref(), Some(OTHER_THREAD));
    lever.roundtrip().unwrap();
    assert_eq!(lever.thread_asks, OTHER_THREAD);
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 30);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 31);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);
    lever.roundtrip().unwrap();
    assert!(lever.thread_asks.is_empty());
    send_person_ask(&mut rh, "p-1");
    assert_eq!(wait_for_ask(&compositor).id, "p-1");
    lever.roundtrip().unwrap();
    assert!(lever.thread_asks.is_empty());
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 32);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 33);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);

    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    send_thread_ask(&mut rh, "a-2", THREAD, THREAD_ACT);
    assert!(answered_at_once(&compositor, &mut rh).contains(r#""decision":"yes""#));
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    assert_eq!(
        control_reply(
            &mut control,
            &format!(r#"{{"op":"end_root_allowance","thread":"{THREAD}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(
        next_root_event(&mut control),
        r#"{"event":"root","yolo":false,"allowances":[]}"#
    );
    send_thread_ask(&mut rh, "a-3", THREAD, THREAD_ACT);
    assert_eq!(wait_for_ask(&compositor).id, "a-3");
}

#[test]
fn the_manager_keeps_thread_sockets_at_one_reports_asks_from_two_and_checks_allowances_from_three() {
    for version in 1..=3 {
        let (compositor, socket) = start_with_root_helper(own_uid());
        let _shell = open_drawer(&compositor);
        let mut lever = LeverWayland::connect_version(&compositor.agent_wayland_socket(), version).unwrap();
        let thread_socket = lever.create_thread_socket(THREAD).unwrap();
        let mut rh = RootHelperClient::connect(&socket);
        send_thread_ask(&mut rh, "waiting", THREAD, THREAD_ACT);
        assert_eq!(wait_for_ask(&compositor).id, "waiting");
        if version == 3 {
            assert!(lever.covers(OTHER_THREAD, THREAD, None));
        } else {
            lever.roundtrip().unwrap();
        }
        assert_eq!(lever.thread_asks, if version >= 2 { THREAD } else { "" });
        lever.destroy_thread_socket(&thread_socket).unwrap();
        if version < 3 {
            assert!(matches!(
                lever.check_allowances(OTHER_THREAD, THREAD, None),
                Err(WireFailure::ProtocolError { .. })
            ));
        }
    }
}

#[test]
fn the_manager_checks_root_and_shares_together_without_changing_them() {
    let (compositor, _socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor);
    let mut lever = compositor.lever_wayland();
    assert!(lever.covers(THREAD, OTHER_THREAD, None));
    assert!(!lever.covers(THREAD, THREAD, None));
    assert!(!lever.covers("", OTHER_THREAD, None));
    give_root_allowance(&compositor, &mut control, OTHER_THREAD);
    assert!(!lever.covers(THREAD, OTHER_THREAD, None));
    assert!(lever.covers(OTHER_THREAD, THREAD, None));
    give_root_allowance(&compositor, &mut control, THREAD);
    assert!(lever.covers(THREAD, OTHER_THREAD, None));
    let mut share = |thread: &str| {
        press_on_drawer(&compositor);
        assert_eq!(
            control_reply(
                &mut control,
                &format!(r#"{{"op":"grant_share","thread":"{thread}","kind":"clipboard","scope":"allowance"}}"#)
            ),
            r#"{"reply":"ok"}"#
        );
    };
    share("pending:42");
    assert!(!lever.covers(THREAD, OTHER_THREAD, Some("pending:42")));
    share(OTHER_THREAD);
    assert!(!lever.covers(THREAD, OTHER_THREAD, None));
    compositor.with(|state| state.set_yolo_mode(true));
    assert!(lever.covers(THREAD, OTHER_THREAD, None));
    compositor.with(|state| state.set_yolo_mode(false));
    assert!(!lever.covers(THREAD, OTHER_THREAD, None));
    share(THREAD);
    assert!(lever.covers(THREAD, OTHER_THREAD, Some("pending:42")));
    lever.revoke_thread_shares(THREAD).unwrap();
    assert!(!lever.covers(THREAD, OTHER_THREAD, None));
}

#[test]
fn a_root_allowance_ends_with_its_thread_and_when_lever_goes() {
    let (compositor, _socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor);

    press_on_drawer(&compositor);
    let none = control_reply(
        &mut control,
        &format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#),
    );
    assert!(none.contains("no Agent"), "{none}");

    let mut lever = compositor.lever_wayland();
    lever.roundtrip().unwrap();
    give_root_allowance(&compositor, &mut control, THREAD);
    give_root_allowance(&compositor, &mut control, OTHER_THREAD);

    lever.revoke_thread_shares(THREAD).unwrap();
    lever.roundtrip().unwrap();
    assert_eq!(
        compositor.with(|s| s.root_state()).allowances,
        vec![OTHER_THREAD.to_string()]
    );
    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(
            &mut control,
            &format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(wait_for_ask(&compositor).id, "root-allowance");
    lever.revoke_thread_shares(THREAD).unwrap();
    lever.roundtrip().unwrap();
    wait_for_no_ask(&compositor);
    assert_eq!(
        compositor.with(|s| s.root_state()).allowances,
        vec![OTHER_THREAD.to_string()]
    );

    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(
            &mut control,
            &format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(wait_for_ask(&compositor).id, "root-allowance");
    drop(lever);
    wait_for_no_ask(&compositor);
    assert!(compositor.with(|s| s.root_state()).allowances.is_empty());

    let mut lever = compositor.lever_wayland();
    lever.roundtrip().unwrap();
    assert!(compositor.with(|s| s.root_state()).allowances.is_empty());
}

#[test]
fn allow_this_thread_on_a_waiting_ask_raises_fulcrums_ask_and_its_yes_lets_the_act_through() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _lever = compositor.lever_wayland();
    let mut rh = RootHelperClient::connect(&socket);

    send_person_ask(&mut rh, "p-1");
    assert_eq!(wait_for_ask(&compositor).allow_rect, None);
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);

    lengthen_ask_wait(&compositor);
    let _shell = open_drawer(&compositor);
    send_thread_ask(&mut rh, "t-1", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    let allow = shown.allow_rect.expect("a thread's ask offers its root allowance");
    for answer in [shown.yes_rect, shown.no_rect] {
        assert!(!allow.overlaps(&answer), "{allow:?} {answer:?}");
    }

    click_rect(&compositor, allow, InputSource::Agent);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(wait_for_ask(&compositor).id, "t-1");

    click_rect(&compositor, allow, InputSource::Human);
    let own = wait_for_ask(&compositor);
    assert_eq!(own.id, "root-allowance");
    assert_eq!(own.title, format!("Let thread {THREAD} act as root"));
    assert!(!own.ready);
    click_rect(&compositor, own.no_rect, InputSource::Human);
    let back = wait_for_ask(&compositor);
    assert_eq!(back.id, "t-1");
    assert!(!back.ready);
    assert!(rh.try_recv(Duration::from_millis(100)).is_none());

    click_rect(&compositor, allow, InputSource::Human);
    restore_ask_wait(&compositor);
    let own = wait_for_ask_ready(&compositor);
    assert_eq!(own.id, "root-allowance");
    press_confirm_chord(&compositor, InputSource::Human);
    let reply = rh.recv();
    assert!(
        reply.contains(r#""id":"t-1""#)
            && reply.contains(r#""decision":"yes""#)
            && reply.contains(r#""reason":"root-allowance""#),
        "{reply}"
    );
    wait_for_no_ask(&compositor);
    assert_eq!(compositor.with(|s| s.root_state()).allowances, vec![THREAD.to_string()]);
}

#[test]
fn in_yolo_mode_the_agent_uses_and_captures_any_window_with_no_share_but_nothing_while_locked() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut agent = WaylandAgentClient::connect(&compositor.agent_wayland_socket());
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app.open_toplevel("Work", "foot", (300, 200), 0xff40_5060).unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = snap
        .split(r#""id":""#)
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("a window")
        .to_string();
    let sock = agent.harness.lever.create_thread_socket("t-yolo").unwrap();
    let mut t = crate::common::capture::ThreadWayland::connect(&sock.path).unwrap();

    let refused = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(refused.contains(r#""code":"not_shared""#), "{refused}");

    let _shell = open_drawer(&compositor);
    turn_yolo_mode_on(&compositor, &mut control);

    let used = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(used.contains(r#""reply":"input_done""#), "{used}");
    assert_eq!(agent.ask(r#"{"op":"end_turn","thread":"t-yolo"}"#), r#"{"reply":"ok"}"#);
    let listed = t.visible_window_ids().unwrap();
    assert!(!listed.is_empty());
    assert!(t.capture_window(&listed[0]).is_ok());
    assert!(
        compositor.with(|s| s.has_active_capture_outline()),
        "a take draws its outline"
    );

    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(locked.contains(r#""code":"locked""#), "{locked}");
    assert!(t.visible_window_ids().unwrap().is_empty());
    assert!(t.capture_window(&listed[0]).is_err(), "a capture while locked");
    assert!(compositor.with(|s| s.root_state()).yolo);
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    assert_eq!(
        control_reply(&mut control, r#"{"op":"yolo_mode_off"}"#),
        r#"{"reply":"ok"}"#
    );
    let off = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(off.contains(r#""code":"not_shared""#), "{off}");
}

#[test]
fn a_root_allowance_lets_a_thread_act_as_root_and_nothing_else() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut agent = WaylandAgentClient::connect(&compositor.agent_wayland_socket());
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _win = app.open_toplevel("Work", "foot", (300, 200), 0xff40_5060).unwrap();
    let snap = agent.ask(r#"{"op":"snapshot"}"#);
    let win_id = snap
        .split(r#""id":""#)
        .nth(1)
        .and_then(|s| s.split('"').next())
        .expect("a window")
        .to_string();
    let sock = agent.harness.lever.create_thread_socket(THREAD).unwrap();
    let mut t = crate::common::capture::ThreadWayland::connect(&sock.path).unwrap();
    let _shell = open_drawer(&compositor);
    give_root_allowance(&compositor, &mut control, THREAD);

    let refused = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"{THREAD}","id":"{win_id}","key":"a"}}"#
    ));
    assert!(refused.contains(r#""code":"not_shared""#), "{refused}");
    assert!(
        t.visible_window_ids().unwrap().is_empty(),
        "the thread lists the person's windows"
    );
}

#[test]
fn a_threads_ask_on_a_short_surface_keeps_let_this_thread_act_as_root_clear_of_the_answers() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{RIGHT, TOP},
        keyboard_interactivity::ON_DEMAND,
    };
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _lever = compositor.lever_wayland();
    let mut shell = compositor.shell();
    shell
        .open_layer(
            crowbar_probe::LayerRequest {
                layer: 3,
                namespace: crowbar_compositor::agent::AGENT_NAMESPACE,
                size: (400, 320),
                anchor: TOP | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "t-short", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.region.height, 320);
    let allow = shown.allow_rect.expect("a thread's ask offers its root allowance");
    assert!(
        !allow.overlaps(&shown.yes_rect) && !allow.overlaps(&shown.no_rect),
        "{allow:?}"
    );
    assert!(shown.card_rect.y + shown.card_rect.height <= shown.region.y + shown.region.height);
    assert!(
        allow.y + allow.height <= shown.card_rect.y + shown.card_rect.height,
        "{allow:?}"
    );
}

#[test]
fn a_thread_is_named_by_its_title_and_its_id_and_a_new_title_starts_the_wait_afresh() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _lever = compositor.lever_wayland();
    let _shell = open_drawer(&compositor);
    let title = |thread: &str, title: &str| format!(r#"{{"op":"thread_title","thread":"{thread}","title":"{title}"}}"#);

    let refused = control_reply(&mut control, &title("t 1", "Tidy"));
    assert!(refused.contains("thread's ID"), "{refused}");
    let refused = control_reply(&mut control, &title(THREAD, &"a".repeat(201)));
    assert!(refused.contains("at most 200"), "{refused}");
    assert_eq!(
        control_reply(&mut control, &title(OTHER_THREAD, &"a".repeat(200))),
        r#"{"reply":"ok"}"#,
        "a name the person gives a thread is as long as 200 characters"
    );
    assert_eq!(
        control_reply(&mut control, &title(THREAD, "Set up  the \u{201c}printer\u{201d}")),
        r#"{"reply":"ok"}"#
    );

    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "t-ask", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    assert_eq!(
        shown.asked_for,
        format!("Asked for by the Agent, in thread \u{201c}Set up the \"printer\"\u{201d} \u{b7} {THREAD}")
    );
    wait_for_ask_ready(&compositor);
    assert_eq!(
        control_reply(&mut control, &title(THREAD, "Print a test page")),
        r#"{"reply":"ok"}"#
    );
    let renamed = compositor.with(|s| s.ask_test_state().unwrap());
    assert_eq!(
        renamed.asked_for,
        format!("Asked for by the Agent, in thread \u{201c}Print a test page\u{201d} \u{b7} {THREAD}")
    );
    assert!(!renamed.ready, "the card changed, so its wait starts afresh");
    assert_eq!(
        control_reply(&mut control, &title(OTHER_THREAD, "Something else")),
        r#"{"reply":"ok"}"#
    );
    wait_for_ask_ready(&compositor);
    assert_eq!(
        control_reply(&mut control, &title(OTHER_THREAD, "Something new")),
        r#"{"reply":"ok"}"#
    );
    assert!(
        compositor.with(|s| s.ask_test_state().unwrap().ready),
        "another thread's title leaves this ask as it is"
    );
    click_rect(&compositor, shown.no_rect, InputSource::Human);
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);

    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(
            &mut control,
            &format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
    let allowance = wait_for_ask(&compositor);
    assert_eq!(
        allowance.title,
        "Let thread \u{201c}Print a test page\u{201d} act as root"
    );
    assert!(
        allowance
            .body
            .iter()
            .any(|(_, words)| words.contains(&format!("thread {THREAD} acts as root"))),
        "{:?}",
        allowance.body
    );
    assert_eq!(control_reply(&mut control, &title(THREAD, "")), r#"{"reply":"ok"}"#);
    assert_eq!(
        compositor.with(|s| s.ask_test_state().unwrap().title),
        format!("Let thread {THREAD} act as root")
    );
}
