//! YOLO mode and a thread's root allowance (ADR 0054, #569): each turns on
//! only through an ask of Fulcrum's own and a real yes, turns off with one
//! act, lives in Fulcrum's memory alone, and survives a lock.

use std::{thread, time::Duration};

use crowbar_compositor::InputSource;

use super::ask::{
    RootHelperClient, THREAD, THREAD_ACT, click_rect, control_reply, drawer_rect, open_drawer, press_confirm_chord,
    send_thread_ask, serde_escape, start_with_root_helper, wait_for_ask, wait_for_ask_ready, wait_for_no_ask,
};
use crate::common::{Compositor, agent_ops::WaylandAgentClient, control::Control, own_uid};

const KEY_ESC: u32 = 1;
const OTHER_THREAD: &str = "t-ba9876543210";
const PERSON_ACT: &str = "action: software install\npackages: tree\ncommand: /usr/bin/xbps-install -y -- tree";

/// A real press on the Agent's surface, away from any ask: what the shell's
/// switch, or a thread's control, is pressed with.
fn press_on_drawer(compositor: &Compositor) {
    compositor.click(drawer_rect().x + 20, 20);
}

/// The next `root` event the shell is sent, passing over every other.
fn next_root_event(control: &mut Control) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        if let Some(frame) = control.frame_within(Duration::from_millis(200))
            && frame.starts_with(r#"{"event":"root""#)
        {
            return frame;
        }
    }
    panic!("the shell was told nothing of YOLO mode or root allowances");
}

fn send_person_ask(rh: &mut RootHelperClient, id: &str) {
    rh.send(&format!(
        r#"{{"op":"ask","id":"{id}","caller":"person","act":{}}}"#,
        serde_escape(PERSON_ACT)
    ));
}

/// The answer the root helper is sent at once, with no ask drawn.
fn answered_at_once(compositor: &Compositor, rh: &mut RootHelperClient) -> String {
    let reply = rh.try_recv(Duration::from_secs(2)).expect("an answer at once");
    assert!(compositor.with(|s| s.ask_test_state()).is_none(), "an ask was drawn");
    reply
}

/// The person presses YOLO mode's switch and says yes at Fulcrum's ask.
fn turn_yolo_mode_on(compositor: &Compositor, control: &mut Control) {
    press_on_drawer(compositor);
    assert_eq!(control_reply(control, r#"{"op":"ask_yolo_mode"}"#), r#"{"reply":"ok"}"#);
    let shown = wait_for_ask(compositor);
    assert_eq!(shown.id, "yolo-mode");
    wait_for_ask_ready(compositor);
    press_confirm_chord(compositor, InputSource::Human);
    wait_for_no_ask(compositor);
    assert!(compositor.with(|s| s.root_state()).yolo);
}

/// The person presses a thread's root allowance control and says yes.
fn give_root_allowance(compositor: &Compositor, control: &mut Control, thread: &str) {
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

    // With the Agent's surface away, or no press of the person's on it, the
    // switch raises nothing.
    let away = control_reply(&mut control, r#"{"op":"ask_yolo_mode"}"#);
    assert!(away.contains("not shown"), "{away}");
    let _shell = open_drawer(&compositor);
    thread::sleep(Duration::from_millis(5100));
    let stale = control_reply(&mut control, r#"{"op":"ask_yolo_mode"}"#);
    assert!(stale.contains("real human input"), "{stale}");
    assert!(compositor.with(|s| s.ask_test_state()).is_none());

    // The switch raises Fulcrum's own ask, which says what YOLO mode opens.
    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(&mut control, r#"{"op":"ask_yolo_mode"}"#),
        r#"{"reply":"ok"}"#
    );
    let shown = wait_for_ask(&compositor);
    assert_eq!(shown.id, "yolo-mode");
    assert_eq!(shown.thread, None, "it draws as the person's own ask does");
    assert_eq!(shown.allow_rect, None);
    assert!(shown.act.contains("nothing asks"), "{}", shown.act);
    assert!(shown.act.contains("without a share"), "{}", shown.act);
    // Each press is good for one ask.
    let again = control_reply(&mut control, r#"{"op":"ask_yolo_mode"}"#);
    assert!(again.contains("real human input"), "{again}");

    // Neither the chord before the half second, nor the Agent's or a
    // virtual input's chord, nor a click that is not real, turns it on.
    press_confirm_chord(&compositor, InputSource::Human);
    let ready = wait_for_ask_ready(&compositor);
    press_confirm_chord(&compositor, InputSource::Agent);
    press_confirm_chord(&compositor, InputSource::Virtual);
    click_rect(&compositor, ready.yes_rect, InputSource::Agent);
    assert!(!compositor.with(|s| s.root_state()).yolo);

    // Escape is a no.
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 20);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 21);
    });
    wait_for_no_ask(&compositor);
    assert!(!compositor.with(|s| s.root_state()).yolo);

    // A real yes turns it on, and the shell is told.
    turn_yolo_mode_on(&compositor, &mut control);
    assert_eq!(
        next_root_event(&mut control),
        r#"{"event":"root","yolo":true,"allowances":[]}"#
    );
    // While it is on, the switch raises nothing more.
    press_on_drawer(&compositor);
    assert_eq!(
        control_reply(&mut control, r#"{"op":"ask_yolo_mode"}"#),
        r#"{"reply":"ok"}"#
    );
    thread::sleep(Duration::from_millis(100));
    assert!(compositor.with(|s| s.ask_test_state()).is_none());

    // It survives a lock, and while locked nothing is asked for.
    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    assert!(compositor.with(|s| s.root_state()).yolo);
    for ask in [
        r#"{"op":"ask_yolo_mode"}"#.to_string(),
        format!(r#"{{"op":"ask_root_allowance","thread":"{THREAD}"}}"#),
    ] {
        let locked = control_reply(&mut control, &ask);
        assert!(locked.contains("locked"), "{locked}");
    }
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert!(compositor.with(|s| s.root_state()).yolo);

    // One act turns it off, with no ask and no press.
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

    // Locked, nothing is drawn, and acts as root go on.
    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    send_thread_ask(&mut rh, "t-2", THREAD, THREAD_ACT);
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(reply.contains(r#""decision":"yes""#), "{reply}");
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    // A Stop holds the Agent's hands in YOLO mode too.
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

    // Off, a thread's act asks again.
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
        control_reply(&mut control, r#"{"op":"ask_yolo_mode"}"#),
        r#"{"reply":"ok"}"#
    );
    assert_eq!(wait_for_ask(&compositor).id, "yolo-mode");

    // A thread's act and the person's come while YOLO mode's ask shows.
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
    let _lever = compositor.lever_wayland();
    let _shell = open_drawer(&compositor);

    // A bad thread ID raises nothing.
    press_on_drawer(&compositor);
    let bad = control_reply(&mut control, r#"{"op":"ask_root_allowance","thread":"t 1"}"#);
    assert!(bad.contains("no valid thread"), "{bad}");

    // Fulcrum's own ask names the thread and what the allowance opens; a no
    // gives nothing.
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
    assert!(shown.act.contains(THREAD), "{}", shown.act);
    assert!(shown.act.contains("Other threads still ask"), "{}", shown.act);
    click_rect(&compositor, shown.no_rect, InputSource::Human);
    wait_for_no_ask(&compositor);
    assert!(compositor.with(|s| s.root_state()).allowances.is_empty());

    give_root_allowance(&compositor, &mut control, THREAD);
    assert_eq!(
        next_root_event(&mut control),
        format!(r#"{{"event":"root","yolo":false,"allowances":["{THREAD}"]}}"#)
    );

    // Its acts pass, and another thread's still ask.
    let mut rh = RootHelperClient::connect(&socket);
    send_thread_ask(&mut rh, "a-1", THREAD, THREAD_ACT);
    let reply = answered_at_once(&compositor, &mut rh);
    assert!(
        reply.contains(r#""decision":"yes""#) && reply.contains(r#""reason":"root-allowance""#),
        "{reply}"
    );
    send_thread_ask(&mut rh, "b-1", OTHER_THREAD, THREAD_ACT);
    let other = wait_for_ask(&compositor);
    assert_eq!(other.thread.as_deref(), Some(OTHER_THREAD));
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 30);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 31);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);
    // The person's own act still asks too.
    send_person_ask(&mut rh, "p-1");
    assert_eq!(wait_for_ask(&compositor).id, "p-1");
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 32);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 33);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);

    // It survives a lock, and its acts go on while locked.
    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    send_thread_ask(&mut rh, "a-2", THREAD, THREAD_ACT);
    assert!(answered_at_once(&compositor, &mut rh).contains(r#""decision":"yes""#));
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    // One act turns it off, with no ask, and the thread asks again.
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
fn a_root_allowance_ends_with_its_thread_and_when_lever_goes() {
    let (compositor, _socket) = start_with_root_helper(own_uid());
    let mut control = Control::connect(&compositor);
    let _shell = open_drawer(&compositor);

    // With no Lever, there is no thread to give one to.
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

    // The thread ends, or is archived or deleted: Lever ends its shares, and
    // its root allowance goes with them.
    lever.revoke_thread_shares(THREAD).unwrap();
    lever.roundtrip().unwrap();
    assert_eq!(
        compositor.with(|s| s.root_state()).allowances,
        vec![OTHER_THREAD.to_string()]
    );
    // An ask for one, open when its thread ends, is withdrawn.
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

    // An ask for one that waits when Lever goes is withdrawn, and Lever
    // going ends every allowance.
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

    // A new Lever starts with none.
    let mut lever = compositor.lever_wayland();
    lever.roundtrip().unwrap();
    assert!(compositor.with(|s| s.root_state()).allowances.is_empty());
}

#[test]
fn allow_this_thread_on_a_waiting_ask_raises_fulcrums_ask_and_its_yes_lets_the_act_through() {
    let (compositor, socket) = start_with_root_helper(own_uid());
    let _lever = compositor.lever_wayland();
    let mut rh = RootHelperClient::connect(&socket);

    // The person's own ask has no such control.
    send_person_ask(&mut rh, "p-1");
    assert_eq!(wait_for_ask(&compositor).allow_rect, None);
    compositor.with(|s| {
        s.handle_key_from(InputSource::Human, KEY_ESC, true, 1);
        s.handle_key_from(InputSource::Human, KEY_ESC, false, 2);
    });
    assert!(rh.recv().contains(r#""decision":"no""#));
    wait_for_no_ask(&compositor);

    let _shell = open_drawer(&compositor);
    send_thread_ask(&mut rh, "t-1", THREAD, THREAD_ACT);
    let shown = wait_for_ask(&compositor);
    let allow = shown.allow_rect.expect("a thread's ask offers its root allowance");
    assert!(
        allow.y + allow.height <= shown.yes_rect.y,
        "{allow:?} {:?}",
        shown.yes_rect
    );
    assert!(
        shown.hint_rect.y + shown.hint_rect.height <= allow.y,
        "{:?} {allow:?}",
        shown.hint_rect
    );

    // The Agent's click on it raises nothing.
    click_rect(&compositor, allow, InputSource::Agent);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(wait_for_ask(&compositor).id, "t-1");

    // The person's click raises Fulcrum's ask, at once and with no wait; a
    // no goes back to the act's ask, which waits its half second afresh.
    click_rect(&compositor, allow, InputSource::Human);
    let own = wait_for_ask(&compositor);
    assert_eq!(own.id, "root-allowance");
    assert!(own.act.contains(THREAD));
    assert!(!own.ready);
    click_rect(&compositor, own.no_rect, InputSource::Human);
    let back = wait_for_ask(&compositor);
    assert_eq!(back.id, "t-1");
    assert!(!back.ready);
    assert!(rh.try_recv(Duration::from_millis(100)).is_none());

    // A yes gives the thread its allowance, and the act that waited passes.
    click_rect(&compositor, allow, InputSource::Human);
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

    // With no share, nothing.
    let refused = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(refused.contains(r#""code":"not_shared""#), "{refused}");

    let _shell = open_drawer(&compositor);
    turn_yolo_mode_on(&compositor, &mut control);

    // In YOLO mode, the Agent uses and captures the window with no share.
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

    // Locked, YOLO mode stays on, and nothing of the person's is used or
    // taken.
    assert_eq!(control_reply(&mut control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked = agent.ask(&format!(
        r#"{{"op":"input_key","thread":"t-yolo","id":"{win_id}","key":"a"}}"#
    ));
    assert!(locked.contains(r#""code":"locked""#), "{locked}");
    assert!(t.visible_window_ids().unwrap().is_empty());
    assert!(t.capture_window(&listed[0]).is_err(), "a capture while locked");
    assert!(compositor.with(|s| s.root_state()).yolo);
    assert_eq!(control_reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);

    // Off with one act: the Agent needs a share again.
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

    // Captures and the use of the person's windows keep their own shares.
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
fn a_threads_ask_on_a_surface_too_short_for_allow_this_thread_shows_without_it() {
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
    assert_eq!(shown.allow_rect, None, "no room for Allow this thread…");
    assert!(shown.card_rect.y + shown.card_rect.height <= shown.region.y + shown.region.height);
    assert!(shown.hint_rect.y + shown.hint_rect.height <= shown.yes_rect.y);
}
