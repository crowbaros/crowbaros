//! The actions on windows and workspaces, `crowbar_windows_v1`: who is offered them, each action, the refusal while
//! the person types, the shell's surfaces out of reach, a locked desktop, a
//! window brought onto a used display, a thread's process on the person's
//! actions socket, and what a close says became of its window.

use std::time::Duration;

use crowbar_compositor::{
    InputSource,
    agent::{AGENT_APP_ID, AGENT_NAMESPACE},
};
use crowbar_probe::LayerRequest;
use fulcrum_wire::protocol::{
    crowbar_windows_v1::crowbar_windows_op_v1::reason,
    wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        self,
        anchor::{BOTTOM, LEFT, RIGHT, TOP},
        keyboard_interactivity::{EXCLUSIVE, NONE, ON_DEMAND},
    },
};

use super::focus::{close_window as close_app_window, open_child};
use crate::common::{
    Compositor,
    agent_ops::LeverOpsHarness,
    another_uid,
    control::Control,
    keys_heard, own_uid,
    windows::{Answer, Listed, ListedWindow, WindowsClient},
};

const KEY_A: u32 = 30;
const KEY_LEFTMETA: u32 = 125;
const OVERLAY: u32 = 3;
const QUIET: Duration = Duration::from_millis(300);
/// A quiet period no test outlasts.
const LONG_QUIET: Duration = Duration::from_secs(60);

fn person(compositor: &Compositor) -> WindowsClient {
    WindowsClient::connect(&compositor.person_actions_socket()).expect("the person's actions socket")
}

fn listed(client: &mut WindowsClient) -> (u32, Vec<ListedWindow>) {
    match client.list().unwrap() {
        Listed::Windows { workspace, windows } => (workspace, windows),
        refused @ Listed::Refused { .. } => panic!("the list was refused: {refused:?}"),
    }
}

fn window(client: &mut WindowsClient, title: &str) -> ListedWindow {
    listed(client)
        .1
        .into_iter()
        .find(|window| window.title == title)
        .unwrap_or_else(|| panic!("no window titled {title}"))
}

fn id_of(client: &mut WindowsClient, title: &str) -> String {
    window(client, title).id
}

fn reply(control: &mut Control, request: &str) -> String {
    control.send(request);
    loop {
        let message = control.message();
        if message.starts_with(r#"{"reply":"#) {
            return message;
        }
    }
}

fn workspace(compositor: &Compositor) -> u32 {
    compositor.with(|state| state.workspace())
}

#[test]
fn the_actions_are_offered_on_a_threads_socket_and_the_persons_actions_socket_alone() {
    let compositor = Compositor::start();
    let person = WindowsClient::globals_at(&compositor.person_actions_socket()).unwrap();
    assert_eq!(
        person,
        vec!["crowbar_windows_v1".to_string()],
        "the person's socket offers one global"
    );

    let apps = WindowsClient::globals_at(&compositor.parts.apps.socket).unwrap();
    assert!(!apps.iter().any(|global| global == "crowbar_windows_v1"), "{apps:?}");
    let shell = WindowsClient::globals_at(&compositor.parts.shell.socket).unwrap();
    assert!(!shell.iter().any(|global| global == "crowbar_windows_v1"), "{shell:?}");

    let mut lever = compositor.lever_wayland();
    assert!(!lever.globals().iter().any(|global| global == "crowbar_windows_v1"));
    let socket = lever.create_thread_socket("t-1").unwrap();
    let thread = WindowsClient::globals_at(&socket.path).unwrap();
    assert!(thread.iter().any(|global| global == "crowbar_windows_v1"), "{thread:?}");
}

#[test]
fn the_persons_actions_socket_takes_the_persons_user_id_alone() {
    let compositor = Compositor::start_trusting(own_uid(), another_uid());
    assert!(
        WindowsClient::connect(&compositor.person_actions_socket()).is_err(),
        "a peer that is not the person was served"
    );
}

#[test]
fn only_windows_with_the_same_peer_process_and_thread_are_marked_owned_from_version_six() {
    let compositor = Compositor::start();
    let mut other = compositor.app();
    let _first = other.open_toplevel("same", "viewer", (200, 120), 0xff20_4080).unwrap();
    other.roundtrip().unwrap();
    let mut client = person(&compositor);
    let first = id_of(&mut client, "same");
    compositor.with(|state| state.set_peer_pid_of_window("same", std::process::id() + 1));
    let mut own = compositor.app();
    let _second = own.open_toplevel("same", "viewer", (200, 120), 0xff20_4080).unwrap();
    own.roundtrip().unwrap();
    let (_, windows) = listed(&mut client);
    assert_eq!(windows.len(), 2);
    for window in windows {
        assert_eq!(window.owned, window.id != first);
    }
    let mut old = WindowsClient::connect_at(&compositor.person_actions_socket(), 5).unwrap();
    assert!(listed(&mut old).1.iter().all(|w| !w.owned));
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-one").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();
    assert!(listed(&mut thread).1.iter().all(|w| !w.owned));
    let mut agent = crate::common::connect(&socket.path).unwrap();
    let _agent = agent.open_toplevel("agent", "viewer", (200, 120), 0xff20_4080).unwrap();
    agent.roundtrip().unwrap();
    let owned = window(&mut thread, "agent");
    assert!(owned.owned);
    assert_eq!(owned.workspace, 0);
    assert!(!window(&mut client, "agent").owned);
    assert_eq!(client.move_window(&owned.id, 3).unwrap(), Answer::Done);
    let moved = window(&mut thread, "agent");
    assert_eq!(moved.workspace, 3);
    assert!(moved.owned);
}

#[test]
fn the_person_lists_every_window_but_the_shells() {
    let compositor = Compositor::start();
    let mut shell = compositor.shell();
    let agent = shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 300), 0xff10_2030)
        .unwrap();
    let mut app = compositor.app();
    let _one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    let _two = app.open_toplevel("two", "editor", (200, 120), 0xff40_2080).unwrap();
    app.roundtrip().unwrap();

    let mut person = person(&compositor);
    let (shows, windows) = listed(&mut person);
    assert_eq!(shows, 1);
    assert_eq!(windows.len(), 2, "{windows:?}");
    let one = windows.iter().find(|window| window.title == "one").unwrap();
    let two = windows.iter().find(|window| window.title == "two").unwrap();
    assert_eq!((one.app_id.as_str(), one.workspace), ("foot", 1));
    assert_eq!(one.display.as_deref(), Some("TEST-1"));
    assert!(!one.focused);
    assert!(two.focused, "the newest window has the keyboard");
    assert!(windows.iter().all(|window| window.app_id != AGENT_APP_ID));

    let mut control = Control::connect(&compositor);
    let snapshot = reply(&mut control, r#"{"op":"snapshot"}"#);
    let agent_id = snapshot
        .split(r#""id":""#)
        .skip(1)
        .find(|part| part.contains(&format!(r#""app_id":"{AGENT_APP_ID}""#)))
        .and_then(|part| part.split('"').next())
        .expect("the Agent's window is in the shell's snapshot")
        .to_string();
    for answer in [
        person.focus_window(&agent_id).unwrap(),
        person.close_window(&agent_id).unwrap(),
        person.move_window(&agent_id, 2).unwrap(),
    ] {
        assert_eq!(answer.name(), "not_found", "{answer:?}");
    }
    assert_eq!(person.focus_window("0xffffff").unwrap().name(), "not_found");
    assert_eq!(person.focus_window("two").unwrap().name(), "not_found");
    shell.roundtrip().unwrap();
    assert!(shell.take_event(agent.toplevel, "close").is_none());
}

#[test]
fn the_person_shows_moves_focuses_and_closes_windows() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    let two = app.open_toplevel("two", "editor", (200, 120), 0xff40_2080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");
    let two_id = id_of(&mut person, "two");

    assert_eq!(person.show_workspace(3).unwrap(), Answer::Done);
    assert_eq!(workspace(&compositor), 3);
    for bad in [0, 10] {
        let answer = person.show_workspace(bad).unwrap();
        assert!(
            matches!(answer, Answer::Refused { reason: r, .. } if r == reason::INVALID_REQUEST),
            "{answer:?}"
        );
    }
    assert_eq!(person.move_window(&one_id, 0).unwrap().name(), "invalid_request");
    assert_eq!(workspace(&compositor), 3);
    assert_eq!(person.show_workspace(1).unwrap(), Answer::Done);

    assert_eq!(person.move_window(&one_id, 2).unwrap(), Answer::Done);
    assert_eq!(window(&mut person, "one").workspace, 2);
    assert_eq!(workspace(&compositor), 1);

    assert_eq!(person.focus_window(&one_id).unwrap(), Answer::Done);
    assert_eq!(workspace(&compositor), 2);
    assert!(window(&mut person, "one").focused);
    assert_eq!(listed(&mut person).0, 2);

    compositor.with(|state| state.set_close_wait(QUIET));
    assert_eq!(
        person.close_window(&two_id).unwrap(),
        Answer::StillOpen { dialog: None }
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
}

#[test]
fn a_thread_never_moves_the_keyboard_while_the_person_types() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(LONG_QUIET));
    let mut app = compositor.app();
    app.listen_to_keyboard().unwrap();
    let _one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    let two = app.open_toplevel("two", "editor", (200, 120), 0xff40_2080).unwrap();
    app.roundtrip().unwrap();
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");
    let two_id = id_of(&mut person, "two");
    assert!(window(&mut person, "two").focused);

    compositor.key(KEY_LEFTMETA, true);
    compositor.key(KEY_LEFTMETA, false);
    compositor.click(5, 5);
    assert!(!compositor.with(|state| state.person_is_typing()));
    assert_eq!(thread.focus_window(&one_id).unwrap(), Answer::Done);
    assert_eq!(thread.focus_window(&two_id).unwrap(), Answer::Done);
    assert!(window(&mut person, "two").focused);

    compositor.key(KEY_A, true);
    assert!(compositor.with(|state| state.person_is_typing()));
    for answer in [
        thread.focus_window(&one_id).unwrap(),
        thread.show_workspace(2).unwrap(),
        thread.move_window(&two_id, 2).unwrap(),
        thread.close_window(&two_id).unwrap(),
    ] {
        match &answer {
            Answer::Refused { reason: r, message } => {
                assert_eq!(*r, reason::TYPING);
                assert!(message.contains("typing"), "{message}");
            }
            other => panic!("a thread moved the keyboard while the person typed: {other:?}"),
        }
    }
    assert!(window(&mut person, "two").focused, "the keyboard moved");
    assert_eq!(workspace(&compositor), 1);
    app.roundtrip().unwrap();
    assert!(app.take_event(two.toplevel, "close").is_none());

    // Closing an unfocused window may open a confirmation dialog, so it still checks typing.
    assert_eq!(thread.close_window(&one_id).unwrap().name(), "typing");

    assert_eq!(thread.move_window(&one_id, 3).unwrap(), Answer::Done);
    assert_eq!(thread.focus_window(&two_id).unwrap(), Answer::Done);
    assert_eq!(thread.move_window(&one_id, 1).unwrap(), Answer::Done);

    compositor.with(|state| state.set_typing_quiet(Duration::ZERO));
    assert_eq!(thread.focus_window(&one_id).unwrap().name(), "typing");
    compositor.with(|state| state.set_typing_quiet(LONG_QUIET));

    compositor.key(KEY_A, false);
    assert_eq!(thread.focus_window(&one_id).unwrap().name(), "typing");

    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(person.focus_window(&one_id).unwrap(), Answer::Done);
    assert!(window(&mut person, "one").focused);
    let mut control = Control::connect(&compositor);
    assert_eq!(
        reply(&mut control, &format!(r#"{{"op":"focus_window","id":"{two_id}"}}"#)),
        r#"{"reply":"ok"}"#
    );

    compositor.with(|state| state.set_typing_quiet(Duration::ZERO));
    assert!(!compositor.with(|state| state.person_is_typing()));
    assert_eq!(thread.focus_window(&one_id).unwrap(), Answer::Done);
    assert!(window(&mut person, "one").focused);
}

#[test]
fn a_locked_desktop_refuses_every_window_action() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let _one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();

    compositor.with(|state| state.lock("test"));
    for client in [&mut person, &mut thread] {
        match client.list().unwrap() {
            Listed::Refused { reason: r, .. } => assert_eq!(r, reason::LOCKED),
            listed @ Listed::Windows { .. } => panic!("a locked desktop listed its windows: {listed:?}"),
        }
        for answer in [
            client.inhibit_idle().unwrap().1,
            client.show_workspace(2).unwrap(),
            client.move_window(&one_id, 2).unwrap(),
            client.focus_window(&one_id).unwrap(),
            client.close_window(&one_id).unwrap(),
            client.focus_window("0xffffff").unwrap(),
        ] {
            assert_eq!(answer.name(), "locked", "{answer:?}");
        }
    }
    assert_eq!(workspace(&compositor), 1);

    let mut control = Control::connect(&compositor);
    assert_eq!(reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    assert_eq!(listed(&mut person).1.len(), 1);
}

#[test]
fn a_window_a_thread_moves_onto_a_display_it_uses_is_under_that_use_share() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(Duration::from_millis(50)));
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    let _drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (400, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    let mut app = compositor.app();
    app.listen_to_pointer().unwrap();
    let _far = app.open_toplevel("far", "foot", (300, 200), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let far = id_of(&mut person, "far");
    assert_eq!(person.move_window(&far, 2).unwrap(), Answer::Done);

    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();

    assert_eq!(reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, true, 1));
    compositor.with(|state| state.handle_key_from(InputSource::Human, 28, false, 2));
    assert_eq!(
        reply(
            &mut control,
            r#"{"op":"grant_share","thread":"t-use","kind":"use_display","scope":"allowance","target":"TEST-1"}"#
        ),
        r#"{"reply":"ok"}"#
    );

    let refused = harness.thread("t-use").click(&far, 20, 20, 0, 1, 0).unwrap();
    assert_eq!(refused.reason_str(), Some("not_shared"), "{refused:?}");

    let path = harness.sockets["t-use"].path.clone();
    let mut thread = WindowsClient::connect(&path).unwrap();
    assert_eq!(thread.move_window(&far, 1).unwrap(), Answer::Done);
    let used = harness.thread("t-use").click(&far, 20, 20, 0, 1, 0).unwrap();
    assert!(used.is_done(), "{used:?}");
}

/// The control group this test process is in, split into its parent and its
/// last part, or none where the process sits at the top.
pub(super) fn own_cgroup() -> Option<(String, String)> {
    let file = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = file
        .lines()
        .find_map(|line| line.strip_prefix("0::"))?
        .trim()
        .to_string();
    let (parent, last) = path.rsplit_once('/')?;
    (!parent.is_empty() && !last.is_empty()).then(|| (parent.to_string(), last.to_string()))
}

#[test]
fn a_threads_process_on_the_persons_actions_socket_is_held_to_that_threads_rules() {
    let Some((parent, last)) = own_cgroup() else {
        fulcrum_sys::skip::skipped("this process sits at the top of its control group tree");
        return;
    };
    assert_eq!(
        crowbar_compositor::thread_of_cgroup(&format!("0::{parent}/{last}\n"), &parent).as_deref(),
        Some(last.as_str())
    );
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(QUIET));
    let mut app = compositor.app();
    let _one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    let _two = app.open_toplevel("two", "editor", (200, 120), 0xff40_2080).unwrap();
    app.roundtrip().unwrap();

    let mut before = person(&compositor);
    let one_id = id_of(&mut before, "one");
    compositor.with(move |state| state.set_thread_cgroups(Some(parent)));
    let mut as_thread = person(&compositor);

    compositor.key(KEY_A, true);
    assert_eq!(
        as_thread.focus_window(&one_id).unwrap().name(),
        "typing",
        "a process in a thread's control group was taken for the person"
    );
    assert_eq!(before.focus_window(&one_id).unwrap(), Answer::Done);
    compositor.key(KEY_A, false);
}

#[test]
fn a_caller_in_levers_control_group_but_no_threads_is_held_to_a_threads_rules() {
    let Some((parent, last)) = own_cgroup() else {
        fulcrum_sys::skip::skipped("this process sits at the top of its control group tree");
        return;
    };
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(QUIET));
    let mut app = compositor.app();
    let _one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    let _two = app.open_toplevel("two", "editor", (200, 120), 0xff40_2080).unwrap();
    app.roundtrip().unwrap();
    let one_id = id_of(&mut person(&compositor), "one");

    let mut shorter = parent.clone();
    shorter.pop();
    compositor.with(move |state| state.set_thread_cgroups(Some(format!("{shorter}/threads"))));
    let mut outside = person(&compositor);

    let beside = format!("{parent}/{last}-threads");
    compositor.with(move |state| state.set_thread_cgroups(Some(beside)));
    let mut under_lever = person(&compositor);
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();

    compositor.key(KEY_A, true);
    for refused in [
        under_lever.focus_window(&one_id).unwrap(),
        under_lever.show_workspace(2).unwrap(),
        thread.focus_window(&one_id).unwrap(),
    ] {
        assert_eq!(
            refused.name(),
            "typing",
            "a process in Lever's control group was taken for the person: {refused:?}"
        );
    }
    assert_eq!(under_lever.move_window(&one_id, 1).unwrap(), Answer::Done);
    assert_eq!(thread.move_window(&one_id, 1).unwrap(), Answer::Done);
    assert_eq!(
        outside.focus_window(&one_id).unwrap(),
        Answer::Done,
        "a group whose name only begins as Lever's does was taken for Lever's"
    );
    compositor.key(KEY_A, false);
}

#[test]
fn a_thread_never_hides_the_window_the_keys_go_back_to_while_the_person_types_in_a_layer() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(LONG_QUIET));
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");
    assert!(window(&mut person, "one").focused);

    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let _launcher = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: "crowbaros-launcher",
                size: (400, 300),
                anchor: TOP | LEFT,
                exclusive_zone: 0,
                keyboard: EXCLUSIVE,
            },
            0xff30_3030,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    assert!(!window(&mut person, "one").focused, "the launcher has the keyboard");
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);

    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();
    for answer in [
        thread.show_workspace(2).unwrap(),
        thread.move_window(&one_id, 2).unwrap(),
        thread.close_window(&one_id).unwrap(),
    ] {
        assert_eq!(answer.name(), "typing", "{answer:?}");
    }
    assert_eq!(workspace(&compositor), 1);
    assert_eq!(window(&mut person, "one").workspace, 1);
    app.roundtrip().unwrap();
    assert!(app.take_event(one.toplevel, "close").is_none());
}

#[test]
fn no_surface_but_an_apps_window_is_in_reach() {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut shell = compositor.shell();
    for (namespace, layer, anchor, size) in [
        ("crowbaros-bar", 2, TOP | LEFT | RIGHT, (0, 24)),
        (AGENT_NAMESPACE, OVERLAY, TOP | BOTTOM | RIGHT, (400, 0)),
        ("crowbaros-launcher", OVERLAY, TOP | LEFT, (300, 200)),
    ] {
        shell
            .open_layer(
                LayerRequest {
                    layer,
                    namespace,
                    size,
                    anchor,
                    exclusive_zone: 0,
                    keyboard: NONE,
                },
                0xff30_3030,
            )
            .unwrap();
    }
    let _agent = shell
        .open_toplevel("Agent", AGENT_APP_ID, (300, 300), 0xff10_2030)
        .unwrap();
    compositor.with(|state| state.lock("test"));
    shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: "crowbaros-lock",
                size: (0, 0),
                anchor: TOP | BOTTOM | LEFT | RIGHT,
                exclusive_zone: -1,
                keyboard: EXCLUSIVE,
            },
            0xff00_0000,
        )
        .unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(reply(&mut control, r#"{"op":"unlock"}"#), r#"{"reply":"ok"}"#);
    let mut app = compositor.app();
    let _one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();

    let mut person = person(&compositor);
    let apps: Vec<String> = listed(&mut person).1.into_iter().map(|window| window.id).collect();
    assert_eq!(apps.len(), 1, "{apps:?}");
    for number in 1..0x100 {
        let id = format!("0x{number:x}");
        let answer = person.move_window(&id, 1).unwrap();
        if apps.contains(&id) {
            assert_eq!(answer, Answer::Done, "{id}");
        } else {
            assert_eq!(answer.name(), "not_found", "{id} was in reach: {answer:?}");
        }
    }
}

#[test]
fn a_thread_never_hides_the_window_the_keys_go_back_to_while_the_person_types_to_the_agent() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(LONG_QUIET));
    let mut control = Control::connect(&compositor);
    let mut app = compositor.app();
    let _one = app.open_toplevel("one", "foot", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");

    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (400, 0),
                anchor: TOP | BOTTOM | RIGHT,
                exclusive_zone: -1,
                keyboard: ON_DEMAND,
            },
            0xff10_2030,
        )
        .unwrap();
    assert_eq!(reply(&mut control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    assert!(!window(&mut person, "one").focused, "the drawer has the keyboard");
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);

    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();
    for answer in [
        thread.show_workspace(2).unwrap(),
        thread.move_window(&one_id, 2).unwrap(),
    ] {
        assert_eq!(answer.name(), "typing", "{answer:?}");
    }
    assert_eq!(workspace(&compositor), 1);

    shell
        .request(drawer.layer_surface, zwlr_layer_surface_v1::Request::Destroy)
        .unwrap();
    shell.roundtrip().unwrap();
    for answer in [
        thread.show_workspace(2).unwrap(),
        thread.move_window(&one_id, 2).unwrap(),
    ] {
        assert_eq!(answer.name(), "typing", "{answer:?}");
    }

    assert_eq!(reply(&mut control, r#"{"op":"unfocus_agent"}"#), r#"{"reply":"ok"}"#);
    assert!(window(&mut person, "one").focused);
}

/// The titles of the windows in a snapshot, bottom to top.
fn stacked(control: &mut Control) -> Vec<String> {
    let snapshot = reply(control, r#"{"op":"snapshot"}"#);
    snapshot
        .split(r#""title":""#)
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(str::to_string)
        .collect()
}

fn wants_attention(control: &mut Control, title: &str) -> bool {
    let snapshot = reply(control, r#"{"op":"snapshot"}"#);
    let at = snapshot
        .find(&format!(r#""title":"{title}""#))
        .unwrap_or_else(|| panic!("{title} in {snapshot}"));
    let end = at + snapshot[at..].find('}').unwrap();
    snapshot[at..end].contains(r#""attention":true"#)
}

#[test]
fn a_window_of_the_persons_an_app_a_thread_starts_opens_never_takes_their_keyboard_while_they_type() {
    let compositor = Compositor::start();
    compositor.with(|state| {
        state.set_typing_quiet(LONG_QUIET);
        state.set_starting_app_hold(LONG_QUIET);
    });
    let mut control = Control::connect(&compositor);
    let mut typer = compositor.app();
    typer.listen_to_keyboard().unwrap();
    let _typed_in = typer
        .open_toplevel("typed-in", "foot", (200, 120), 0xff20_4080)
        .unwrap();
    typer.roundtrip().unwrap();
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();

    assert_eq!(thread.starting_app().unwrap(), Answer::Done);
    compositor.key(KEY_A, true);
    let mut started = compositor.app();
    started.listen_to_keyboard().unwrap();
    let _opened = started
        .open_toplevel("opened", "editor", (200, 120), 0xff40_2080)
        .unwrap();
    started.roundtrip().unwrap();
    compositor.key(KEY_A, false);
    assert_eq!(keys_heard(&mut typer), vec![KEY_A, KEY_A], "the person's keys moved");
    assert!(keys_heard(&mut started).is_empty());
    assert_eq!(stacked(&mut control), ["opened", "typed-in"]);
    assert!(wants_attention(&mut control, "opened"));
    assert!(!wants_attention(&mut control, "typed-in"));

    compositor.with(|state| state.set_typing_quiet(Duration::ZERO));
    let mut later = compositor.app();
    later.listen_to_keyboard().unwrap();
    let _later = later.open_toplevel("later", "viewer", (200, 120), 0xff10_6040).unwrap();
    later.roundtrip().unwrap();
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(keys_heard(&mut later), vec![KEY_A, KEY_A]);
}

#[test]
fn without_a_thread_starting_an_app_a_new_window_takes_the_keyboard_while_the_person_types() {
    let compositor = Compositor::start();
    compositor.with(|state| {
        state.set_typing_quiet(QUIET);
        state.set_starting_app_hold(Duration::from_millis(300));
    });
    let mut typer = compositor.app();
    typer.listen_to_keyboard().unwrap();
    let _typed_in = typer
        .open_toplevel("typed-in", "foot", (200, 120), 0xff20_4080)
        .unwrap();
    typer.roundtrip().unwrap();
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();

    assert_eq!(thread.starting_app().unwrap(), Answer::Done);
    std::thread::sleep(Duration::from_millis(400));
    compositor.key(KEY_A, true);
    let mut opened = compositor.app();
    opened.listen_to_keyboard().unwrap();
    let _opened = opened
        .open_toplevel("opened", "editor", (200, 120), 0xff40_2080)
        .unwrap();
    opened.roundtrip().unwrap();
    compositor.key(KEY_A, false);
    assert_eq!(keys_heard(&mut opened), vec![KEY_A]);
}

#[test]
fn a_close_is_answered_closed_when_the_window_goes() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "editor", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");

    let asked = person.ask_close(&one_id).unwrap();
    app.roundtrip().unwrap();
    assert!(
        app.take_event(one.toplevel, "close").is_some(),
        "one was not asked to close"
    );
    close_app_window(&mut app, &one);

    assert_eq!(person.answer(asked).unwrap(), Answer::Closed);
    assert!(listed(&mut person).1.is_empty());
}

#[test]
fn a_close_is_answered_still_open_with_the_dialog_its_app_opens() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "editor", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");

    let asked = person.ask_close(&one_id).unwrap();
    app.roundtrip().unwrap();
    assert!(
        app.take_event(one.toplevel, "close").is_some(),
        "one was not asked to close"
    );
    open_child(&mut app, &one);

    let answer = person.answer(asked).unwrap();
    let dialog = listed(&mut person)
        .1
        .into_iter()
        .find(|window| window.id != one_id)
        .expect("the dialog is listed")
        .id;
    assert_eq!(answer, Answer::StillOpen { dialog: Some(dialog) });
}

#[test]
fn a_close_is_answered_still_open_when_the_window_stays_past_its_wait() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_close_wait(QUIET));
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "editor", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");

    let started = std::time::Instant::now();
    assert_eq!(
        person.close_window(&one_id).unwrap(),
        Answer::StillOpen { dialog: None }
    );
    assert!(started.elapsed() >= QUIET, "answered before the wait ran out");
    app.roundtrip().unwrap();
    assert!(
        app.take_event(one.toplevel, "close").is_some(),
        "one was not asked to close"
    );
    assert_eq!(id_of(&mut person, "one"), one_id);
}

#[test]
fn a_close_on_version_two_is_answered_done_at_once() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "editor", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = WindowsClient::connect_at(&compositor.person_actions_socket(), 2).unwrap();
    let one_id = id_of(&mut person, "one");

    assert_eq!(person.close_window(&one_id).unwrap(), Answer::Done);
    app.roundtrip().unwrap();
    assert!(
        app.take_event(one.toplevel, "close").is_some(),
        "one was not asked to close"
    );
}

#[test]
fn a_close_whose_answer_object_is_destroyed_answers_no_later_object_with_its_id() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_close_wait(QUIET));
    let mut app = compositor.app();
    let one = app.open_toplevel("one", "editor", (200, 120), 0xff20_4080).unwrap();
    let _two = app.open_toplevel("two", "editor", (200, 120), 0xff40_2080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let one_id = id_of(&mut person, "one");
    let two_id = id_of(&mut person, "two");

    let asked = person.ask_close(&one_id).unwrap();
    person.destroy_op(asked).unwrap();
    person.ask_close_on(asked, &two_id).unwrap();
    app.roundtrip().unwrap();
    close_app_window(&mut app, &one);

    assert_eq!(person.answer(asked).unwrap(), Answer::StillOpen { dialog: None });
}

/// Moving a dialog takes the window it belongs to along, so a thread may not
/// move the dialog of the window the person types in.
#[test]
fn a_thread_never_moves_the_dialog_of_the_window_the_person_types_in() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(QUIET));
    let mut app = compositor.app();
    let editor = app.open_toplevel("editor", "editor", (400, 300), 0xff40_2080).unwrap();
    let _dialog = open_child(&mut app, &editor);
    app.roundtrip().unwrap();
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();
    let mut person = person(&compositor);
    let editor_id = id_of(&mut person, "editor");
    let dialog_id = listed(&mut person)
        .1
        .into_iter()
        .find(|window| window.id != editor_id)
        .expect("the dialog is listed")
        .id;
    assert_eq!(person.focus_window(&editor_id).unwrap(), Answer::Done);
    assert!(window(&mut person, "editor").focused);

    compositor.key(KEY_A, true);
    assert!(compositor.with(|state| state.person_is_typing()));
    assert_eq!(thread.move_window(&dialog_id, 2).unwrap().name(), "typing");
    assert!(window(&mut person, "editor").focused, "the keyboard moved");
    compositor.key(KEY_A, false);
}

/// A window of the shell's stays where it is when an app's dialog over it
/// moves, so the move takes no keys from the person typing there.
#[test]
fn a_thread_may_move_an_apps_dialog_off_the_shells_window_the_person_types_in() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(QUIET));
    let mut shell = compositor.shell();
    let panel = shell
        .open_toplevel("panel", "test.panel", (600, 400), 0xff80_0000)
        .unwrap();
    let (_, handle) = super::xdg_foreign::export(&mut shell, &panel);
    let mut portal = compositor.app();
    let imported = super::xdg_foreign::import(&mut portal, &handle);
    super::xdg_foreign::open_dialog(&mut portal, imported, "picker", (200, 100));
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-1").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();
    let mut person = person(&compositor);
    let picker_id = id_of(&mut person, "picker");
    let rects = compositor.with(|state| state.window_rects());
    let panel_rect = rects[0];
    compositor.click(panel_rect.x + 5, panel_rect.y + 5);

    compositor.key(KEY_A, true);
    assert!(compositor.with(|state| state.person_is_typing()));
    assert_eq!(thread.move_window(&picker_id, 2).unwrap(), Answer::Done);
    compositor.key(KEY_A, false);
    assert_eq!(compositor.with(|state| state.window_rects()).len(), 1);
    assert!(shell.roundtrip().is_ok());
}

#[test]
fn idle_inhibition_tracks_visibility_and_ends_on_destroy_or_disconnect() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let _window = app.open_toplevel("video", "viewer", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut client = person(&compositor);
    let window = id_of(&mut client, "video");
    let (op, answer) = client.inhibit_idle().unwrap();
    assert_eq!(answer, Answer::Done);
    assert!(compositor.with(|state| state.idle_inhibited()));
    assert_eq!(client.minimize_window(&window).unwrap(), Answer::Done);
    assert!(!compositor.with(|state| state.idle_inhibited()));
    assert_eq!(compositor.with(|state| state.idle_inhibitor_count()), 1);
    assert_eq!(client.unminimize_window(&window).unwrap(), Answer::Done);
    assert!(compositor.with(|state| state.idle_inhibited()));
    client.destroy_op(op).unwrap();
    listed(&mut client);
    assert_eq!(compositor.with(|state| state.idle_inhibitor_count()), 0);
    assert_eq!(client.inhibit_idle().unwrap().1, Answer::Done);
    drop(client);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while compositor.with(|state| state.idle_inhibitor_count()) > 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(compositor.with(|state| state.idle_inhibitor_count()), 0);
}

#[test]
fn idle_inhibition_requires_one_reachable_window_of_the_same_process_and_thread() {
    let compositor = Compositor::start();
    let mut client = person(&compositor);
    assert_eq!(client.inhibit_idle().unwrap().1.name(), "not_found");
    let mut shell = compositor.shell();
    let _agent = shell
        .open_toplevel("Agent", AGENT_APP_ID, (200, 120), 0xff20_4080)
        .unwrap();
    shell.roundtrip().unwrap();
    assert_eq!(client.inhibit_idle().unwrap().1.name(), "not_found");
    let mut app = compositor.app();
    let _window = app.open_toplevel("video", "viewer", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut lever = compositor.lever_wayland();
    let socket = lever.create_thread_socket("t-video").unwrap();
    let mut thread = WindowsClient::connect(&socket.path).unwrap();
    assert_eq!(thread.inhibit_idle().unwrap().1.name(), "not_found");
    for pid in [0, std::process::id() + 1] {
        compositor.with(move |state| state.set_peer_pid_of_window("video", pid));
        assert_eq!(client.inhibit_idle().unwrap().1.name(), "not_found");
    }
    compositor.with(|state| state.set_peer_pid_of_window("video", std::process::id()));
    let _second = app.open_toplevel("video", "viewer", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    assert_eq!(client.inhibit_idle().unwrap().1.name(), "not_found");
    assert_eq!(compositor.with(|state| state.idle_inhibitor_count()), 0);
    let mut old = WindowsClient::connect_at(&compositor.person_actions_socket(), 4).unwrap();
    assert_eq!(old.starting_app().unwrap(), Answer::Done);
    assert!(old.inhibit_idle().is_err());
}

#[test]
fn geometry_lists_the_visible_frame_and_mode_and_preserves_older_clients() {
    use fulcrum_wire::protocol::crowbar_windows_v1::crowbar_windows_list_v1::placement_state;
    use fulcrum_wire::protocol::xdg_shell::xdg_toplevel;
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let first = app
        .open_toplevel("One", "org.example.Editor", (636, 366), 0xff22_4455)
        .unwrap();
    let mut actions = person(&compositor);
    let mut older = WindowsClient::connect_at(&compositor.person_actions_socket(), 6).unwrap();
    assert!(window(&mut older, "One").geometry.is_none());
    let info = window(&mut actions, "One");
    let frame = info.geometry.unwrap();
    assert_eq!(frame.state, placement_state::FLOATING);
    assert_eq!(frame.rect, (46, 16, 640, 400));
    assert_eq!(frame.usable, (1280, 800));
    assert_eq!(frame.bp, (359, 200, 5000, 5000));
    compositor.chord(&[KEY_LEFTMETA, 105]);
    let left = window(&mut actions, "One").geometry.unwrap();
    assert_eq!(left.state, placement_state::SNAPPED);
    use crate::common::json::Json;
    let snapped = Json::read(include_str!("../fixtures/window-geometry/snapped.json"));
    assert_eq!(snapped.field("state").text(), "snapped");
    for (name, value) in [
        ("x", i64::from(left.rect.0)),
        ("y", i64::from(left.rect.1)),
        ("width", i64::from(left.rect.2)),
        ("height", i64::from(left.rect.3)),
        ("usable_width", i64::from(left.usable.0)),
        ("usable_height", i64::from(left.usable.1)),
        ("x_bp", i64::from(left.bp.0)),
        ("y_bp", i64::from(left.bp.1)),
        ("width_bp", i64::from(left.bp.2)),
        ("height_bp", i64::from(left.bp.3)),
    ] {
        assert_eq!(snapped.field(name), &Json::Number(value), "{name}");
    }
    for (request, state, rect) in [
        (
            xdg_toplevel::Request::SetMaximized,
            placement_state::MAXIMIZED,
            (0, 0, 640, 400),
        ),
        (
            xdg_toplevel::Request::SetFullscreen { output: None },
            placement_state::FULLSCREEN,
            (0, 0, 636, 366),
        ),
    ] {
        app.request(first.toplevel, request).unwrap();
        app.roundtrip().unwrap();
        let current = window(&mut actions, "One").geometry.unwrap();
        assert_eq!(current.state, state);
        assert_eq!(current.rect, rect);
    }
    assert_eq!(actions.minimize_window(&info.id).unwrap(), Answer::Done);
    assert_eq!(
        window(&mut actions, "One").geometry.unwrap().state,
        placement_state::MINIMIZED
    );
}

#[test]
fn every_way_a_window_frees_a_slot_lets_the_next_window_backfill_it() {
    use fulcrum_wire::protocol::xdg_shell::xdg_toplevel;
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let mut actions = person(&compositor);
    for action in ["snap", "maximize", "minimize", "move", "close", "workspace"] {
        let first = app
            .open_toplevel(action, "org.example.Editor", (240, 140), 0xff33_4455)
            .unwrap();
        let info = window(&mut actions, action);
        assert_eq!(info.geometry.unwrap().rect, (46, 16, 244, 174), "{action}");
        match action {
            "snap" => compositor.chord(&[KEY_LEFTMETA, 105]),
            "maximize" => app
                .request(first.toplevel, xdg_toplevel::Request::SetMaximized)
                .unwrap(),
            "minimize" => assert_eq!(actions.minimize_window(&info.id).unwrap(), Answer::Done),
            "move" => {
                compositor.pointer(62, 62);
                compositor.key(KEY_LEFTMETA, true);
                compositor.with(|state| state.pointer_button(0x110, true, 0));
                compositor.pointer(400, 300);
                compositor.with(|state| state.pointer_button(0x110, false, 0));
                compositor.key(KEY_LEFTMETA, false);
            }
            "close" => close_app_window(&mut app, &first),
            "workspace" => assert_eq!(actions.move_window(&info.id, 2).unwrap(), Answer::Done),
            _ => unreachable!(),
        }
        app.roundtrip().unwrap();
    }
    app.open_toplevel("Last", "org.example.Editor", (240, 140), 0xff33_4455)
        .unwrap();
    assert_eq!(window(&mut actions, "Last").geometry.unwrap().rect, (46, 16, 244, 174));
}

mod agent_workspace;
