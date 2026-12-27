// SPDX-License-Identifier: MIT
use super::super::agent_workspaces::{open_drawer, open_threads_window, snapshot};
use super::*;
use fulcrum_wire::protocol::crowbar_windows_v1::crowbar_windows_v1::workspace_action::{BRING_HERE, RETURN, VISIT};

fn parent(harness: &mut LeverOpsHarness) -> WindowsClient {
    harness.thread("parent");
    WindowsClient::connect(&harness.sockets["parent"].path).unwrap()
}

#[test]
fn a_stale_selection_cannot_switch_to_another_workspace_or_move_or_focus_another_window() {
    let compositor = Compositor::start();
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _first = open_threads_window(&mut harness, "one", "First");
    let _second = open_threads_window(&mut harness, "two", "Second");
    let mut app = compositor.app();
    let _mine = app.open_toplevel("Mine", "editor", (200, 120), 0xff20_4080).unwrap();
    app.roundtrip().unwrap();
    let mut person = person(&compositor);
    let mut caller = parent(&mut harness);
    let first = id_of(&mut person, "First");
    let second = id_of(&mut person, "Second");
    let mine = id_of(&mut person, "Mine");
    assert_eq!(person.move_window(&first, 3).unwrap(), Answer::Done);
    for action in [VISIT, BRING_HERE] {
        for (target, home, visiting) in [
            (Some(first.as_str()), 1, None),
            (Some(second.as_str()), 1, None),
            (Some(mine.as_str()), 1, None),
            (Some("0xffffff"), 1, None),
            (None, 1, None),
        ] {
            assert_ne!(
                caller.arrange(action, "one", target, home, visiting).unwrap(),
                Answer::Done
            );
        }
        for (home, visiting) in [(2, None), (1, Some("one")), (0, None)] {
            assert_ne!(
                caller.arrange(action, "two", Some(&second), home, visiting).unwrap(),
                Answer::Done
            );
        }
    }
    assert_eq!(workspace(&compositor), 1);
    assert!(window(&mut person, "Mine").focused);
    assert_eq!(window(&mut person, "First").workspace, 3);
    assert_eq!(window(&mut person, "Second").workspace, 0);
    compositor.with(|state| state.lock("test"));
    for action in [VISIT, RETURN, BRING_HERE] {
        assert_eq!(
            caller.arrange(action, "two", Some(&second), 1, None).unwrap().name(),
            "locked"
        );
    }
}

#[test]
fn bringing_a_sibling_ends_an_empty_visit_and_preserves_ownership() {
    let compositor = Compositor::start();
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let first = open_threads_window(&mut harness, "one", "First");
    let _second = open_threads_window(&mut harness, "two", "Second");
    let mut caller = parent(&mut harness);
    let mut person = person(&compositor);
    let first_id = id_of(&mut person, "First");
    let second = id_of(&mut person, "Second");
    assert_eq!(person.show_workspace(4).unwrap(), Answer::Done);
    assert_eq!(person.minimize_window(&first_id).unwrap(), Answer::Done);
    assert_eq!(
        caller.arrange(VISIT, "one", Some(&first_id), 4, None).unwrap(),
        Answer::Done
    );
    let shown = window(&mut person, "First");
    assert!(shown.focused && !shown.minimized);
    drop(first);
    let start = std::time::Instant::now();
    while listed(&mut person).1.len() > 1 {
        assert!(start.elapsed() < crate::common::WAIT);
    }
    let context = harness.thread("parent").refresh_context().unwrap();
    assert_eq!(context.visiting.as_deref(), Some("one"));
    assert_eq!(context.workspace, 4);
    assert_ne!(
        caller.arrange(RETURN, "two", None, 4, Some("one")).unwrap(),
        Answer::Done
    );
    assert_ne!(
        caller.arrange(BRING_HERE, "two", Some(&second), 4, None).unwrap(),
        Answer::Done
    );
    assert_eq!(person.minimize_window(&second).unwrap(), Answer::Done);
    assert_eq!(
        caller
            .arrange(BRING_HERE, "two", Some(&second), 4, Some("one"))
            .unwrap(),
        Answer::Done
    );
    let context = harness.thread("parent").refresh_context().unwrap();
    assert_eq!(context.visiting, None);
    assert_eq!(context.workspace, 4);
    let shown = context.window_by_title("Second").unwrap();
    assert_eq!(shown.thread.as_deref(), Some("two"));
    assert_eq!(shown.workspace, 4);
    assert!(!shown.minimized);
    assert!(!harness.thread("parent").text(&second, "x", 0).unwrap().is_done());
}

#[test]
fn typing_vetoes_the_whole_move_before_the_visit_or_target_changes() {
    let compositor = Compositor::start();
    compositor.with(|state| state.set_typing_quiet(LONG_QUIET));
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _first = open_threads_window(&mut harness, "one", "First");
    let _second = open_threads_window(&mut harness, "two", "Second");
    let mut caller = parent(&mut harness);
    let mut person = person(&compositor);
    let first = id_of(&mut person, "First");
    let second = id_of(&mut person, "Second");
    assert_eq!(
        caller.arrange(VISIT, "one", Some(&first), 1, None).unwrap(),
        Answer::Done
    );
    compositor.key(KEY_A, true);
    assert!(compositor.with(|state| state.person_is_typing()));
    for answer in [
        caller.arrange(RETURN, "one", None, 1, Some("one")),
        caller.arrange(VISIT, "two", Some(&second), 1, Some("one")),
        caller.arrange(BRING_HERE, "two", Some(&second), 1, Some("one")),
    ] {
        assert_eq!(answer.unwrap().name(), "typing");
    }
    assert!(window(&mut person, "First").focused);
    assert_eq!(window(&mut person, "Second").workspace, 0);
    compositor.key(KEY_A, false);
    compositor.with(|state| state.set_typing_quiet(Duration::ZERO));
    assert_eq!(
        caller.arrange(RETURN, "one", None, 1, Some("one")).unwrap(),
        Answer::Done
    );
    assert_eq!(harness.thread("parent").refresh_context().unwrap().visiting, None);
}

#[test]
fn a_drawer_visit_restores_a_minimized_window_and_keeps_the_keyboard() {
    let compositor = Compositor::start();
    let mut harness = LeverOpsHarness::connect(&compositor.agent_wayland_socket()).unwrap();
    let _child = open_threads_window(&mut harness, "one", "First");
    let mut control = Control::connect(&compositor);
    let mut drawer = open_drawer(&compositor, &mut control);
    let mut person = person(&compositor);
    let first = id_of(&mut person, "First");
    assert_eq!(person.minimize_window(&first).unwrap(), Answer::Done);
    let visit = format!(
        r#"{{"op":"arrange_agent_workspace","action":"visit","thread":"one","window":"{first}","workspace":1,"visiting":null}}"#
    );
    for stale in [visit.replace("one", "two"), visit.replace(":1,", ":2,")] {
        assert!(reply(&mut control, &stale).contains(r#""reply":"error""#));
    }
    assert!(window(&mut person, "First").minimized);
    assert_eq!(reply(&mut control, &visit), r#"{"reply":"ok"}"#);
    assert!(snapshot(&mut control).contains(r#""visiting":"one""#));
    assert!(!window(&mut person, "First").minimized);
    compositor.key(KEY_A, true);
    compositor.key(KEY_A, false);
    assert_eq!(keys_heard(&mut drawer), vec![KEY_A, KEY_A]);
}
