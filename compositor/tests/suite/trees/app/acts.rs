use super::*;
use crowbar_agent_tree_v1::action;
use fulcrum_wire::{Arg, protocol::crowbar_agent_v1::crowbar_agent_tree_bridge_v1 as bridge};

pub(crate) fn offer(app: &mut Client, window: &crowbar_probe::Toplevel) -> u32 {
    let tree = bind(app);
    let surface = ObjectId(window.surface);
    stage(app, tree, surface);
    app.request(tree, Request::Offer { surface, stamp: 41 }).unwrap();
    commit(app, surface);
    tree
}

pub(crate) fn revision(reader: &mut TreeReader, window: &str) -> String {
    let read = reader.read(window).unwrap();
    let events = reader.take(read, SHORT).unwrap();
    reader.stop(read).unwrap();
    events
        .iter()
        .find_map(|event| match event {
            TreeEvent::Revision(revision) if !revision.is_empty() => Some(revision.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no revision in {events:?}"))
}

fn receive_act(app: &mut Client, tree: u32, surface: u32, expected: (&str, u32, u32), point: (i32, i32)) -> u32 {
    let deadline = Instant::now() + WAIT;
    while !app.events.iter().any(|event| event.name == "act") {
        assert!(Instant::now() < deadline, "did not receive the act");
        app.wait_for_events(Duration::from_millis(30)).unwrap();
    }
    let at = app.events.iter().position(|event| event.name == "act").unwrap();
    let pointer = app
        .events
        .range(..at)
        .rev()
        .find(|event| event.interface == "wl_pointer" && matches!(event.name, "enter" | "motion"))
        .unwrap();
    let [.., Arg::Fixed(x), Arg::Fixed(y)] = pointer.args.as_slice() else {
        panic!()
    };
    assert_eq!((x.to_f64(), y.to_f64()), (f64::from(point.0), f64::from(point.1)));
    assert!(!app.events.iter().any(|event| matches!(event.name, "button" | "key")));
    let event = &app.events[at];
    assert_eq!(event.object, tree);
    let [
        Arg::Object(Some(id)),
        Arg::Uint(serial),
        Arg::Uint(stamp),
        Arg::String(Some(command)),
        Arg::Uint(node),
        Arg::Uint(action),
    ] = event.args.as_slice()
    else {
        panic!()
    };
    assert_eq!(*id, ObjectId(surface));
    assert_eq!(*stamp, 41);
    assert_eq!((command.as_str(), *node, *action), expected);
    *serial
}

pub(crate) fn complete_act(
    app: &mut Client,
    window: &crowbar_probe::Toplevel,
    harness: &mut crate::common::agent_ops::LeverOpsHarness,
    thread: &str,
    id: &str,
    control: bool,
) -> u32 {
    let tree = offer(app, window);
    let mut reader = TreeReader::connect(&harness.sockets[thread].path).unwrap();
    let rev = revision(&mut reader, id);
    let ops = harness.thread(thread);
    let (command, node, action) = if control {
        ("", 2, action::CLICK)
    } else {
        ("notes::Save", 0, 0)
    };
    app.events.clear();
    let op = ops.start_tree_act(id, &rev, command, node, action, 0).unwrap();
    ops.roundtrip().unwrap();
    let deadline = Instant::now() + WAIT;
    while !app.events.iter().any(|event| event.name == "act") {
        assert!(Instant::now() < deadline, "no act");
        app.wait_for_events(Duration::from_millis(30)).unwrap();
    }
    let delivery = app.events.iter().position(|event| event.name == "act").unwrap();
    assert!(app.events.range(delivery..).all(|event| event.name != "selection"));
    let event = app.take_event(tree, "act").unwrap();
    let Arg::Uint(serial) = event.args[1] else { panic!() };
    app.request(tree, Request::Finished { serial, accepted: 1 }).unwrap();
    assert!(matches!(ops.wait_op(op, WAIT).unwrap(), OpOutcome::Done { .. }));
    serial
}

#[test]
fn a_command_which_closes_its_window_keeps_its_reply_or_reports_an_unknown_result() {
    use fulcrum_wire::protocol::xdg_shell::xdg_surface;
    for finished in [Some(true), Some(false), None] {
        let mut w = world();
        grant(&w.compositor, &mut w.control, "use_window", &w.id);
        w.app.listen_to_pointer().unwrap();
        let tree = offer(&mut w.app, &w.window);
        let rev = revision(&mut w.reader, &w.id);
        let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
        let op = ops.start_tree_act(&w.id, &rev, "notes::Save", 0, 0, 500).unwrap();
        ops.roundtrip().unwrap();
        let serial = receive_act(&mut w.app, tree, w.window.surface, ("notes::Save", 0, 0), (150, 100));
        if finished == Some(true) {
            w.app.request(tree, Request::Finished { serial, accepted: 1 }).unwrap();
        }
        w.app
            .request(w.window.toplevel, xdg_toplevel::Request::Destroy)
            .unwrap();
        w.app
            .request(w.window.xdg_surface, xdg_surface::Request::Destroy)
            .unwrap();
        w.app.request(w.window.surface, wl_surface::Request::Destroy).unwrap();
        w.app.roundtrip().unwrap();
        if let Some(before_close) = finished {
            if !before_close {
                w.app.request(tree, Request::Finished { serial, accepted: 1 }).unwrap();
            }
            assert_eq!(ops.wait_op(op, WAIT).unwrap(), OpOutcome::Done { drawn: false });
        } else {
            let outcome = ops.wait_op(op, WAIT).unwrap();
            assert_eq!(outcome.reason_str(), Some("unavailable"), "{outcome:?}");
        }
    }
}

#[test]
fn a_named_command_and_a_control_reach_the_offering_window_after_the_pointer() {
    for authority in ["owned", "use_window", "use_display"] {
        let mut w = world();
        if authority == "owned" {
            w.app = crate::common::connect(&w.socket).unwrap();
            w.window = w
                .app
                .open_toplevel("Draft", "org.example.Notes", (300, 200), 0xff11_2233)
                .unwrap();
        } else if authority == "use_display" {
            let display = w.compositor.with(|s| s.outputs()[0].name.clone());
            grant(&w.compositor, &mut w.control, authority, &display);
        } else {
            grant(&w.compositor, &mut w.control, authority, &w.id);
        }
        let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
        if authority == "owned" {
            w.id = ops.context.window_by_title("Draft").unwrap().id.clone();
        }
        w.app.listen_to_pointer().unwrap();
        let tree = offer(&mut w.app, &w.window);
        let rev = revision(&mut w.reader, &w.id);
        let mut other = w.compositor.app();
        let other_tree = bind(&mut other);
        for (command, node, action, point) in [("notes::Save", 0, 0, (150, 100)), ("", 2, action::CLICK, (90, 96))] {
            w.app.events.clear();
            let op = ops.start_tree_act(&w.id, &rev, command, node, action, 1000).unwrap();
            ops.roundtrip().unwrap();
            let serial = receive_act(&mut w.app, tree, w.window.surface, (command, node, action), point);
            other
                .request(other_tree, Request::Finished { serial, accepted: 0 })
                .unwrap();
            other.roundtrip().unwrap();
            w.app.redraw(&w.window, (300, 200), 0xff44_5566).unwrap();
            w.app.request(tree, Request::Finished { serial, accepted: 1 }).unwrap();
            assert_eq!(ops.wait_op(op, WAIT).unwrap(), OpOutcome::Done { drawn: true });
        }
    }
}

fn refused(ops: &mut ThreadOpsClient, window: &str, revision: &str, choice: (&str, u32, u32), why: &str) {
    let op = ops
        .start_tree_act(window, revision, choice.0, choice.1, choice.2, 0)
        .unwrap();
    let outcome = ops.wait_op(op, WAIT).unwrap();
    assert_eq!(outcome.reason_str(), Some(why), "{outcome:?}");
}

#[test]
fn seeing_a_command_never_grants_use_and_a_personal_window_needs_a_live_share_and_unlock() {
    let mut w = world();
    offer(&mut w.app, &w.window);
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let rev = revision(&mut w.reader, &w.id);
    let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
    let command = ("notes::Save", 0, 0);
    refused(&mut ops, &w.id, &rev, command, "not_shared");
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    revoke(&mut w.control, "use_window", &w.id);
    refused(&mut ops, &w.id, &rev, ("", 2, action::CLICK), "not_shared");
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    assert_eq!(ask_reply(&mut w.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    refused(&mut ops, &w.id, &rev, command, "locked");
    w.app.roundtrip().unwrap();
    assert!(!w.app.events.iter().any(|e| e.name == "act"));
}

#[test]
fn matching_names_nodes_and_stamps_never_transfer_a_revision_to_another_window_or_a_pending_tree() {
    let mut w = world();
    w.compositor.with(|s| s.set_yolo_mode(true));
    let tree = offer(&mut w.app, &w.window);
    let first = revision(&mut w.reader, &w.id);
    let other = w
        .app
        .open_toplevel("Other", "org.example.Notes", (300, 200), 0xff11_2233)
        .unwrap();
    offer(&mut w.app, &other);
    let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
    let other_id = ops.context.window_by_title("Other").unwrap().id.clone();
    let second = revision(&mut w.reader, &other_id);
    assert_ne!(first, second);
    refused(&mut ops, &other_id, &first, ("", 2, action::CLICK), "invalid_request");
    refused(&mut ops, &w.id, &second, ("notes::Save", 0, 0), "invalid_request");

    let surface = ObjectId(w.window.surface);
    w.app.request(tree, Request::Focus { surface, id: 2 }).unwrap();
    w.app.roundtrip().unwrap();
    for pending in [true, false] {
        if !pending {
            commit(&mut w.app, surface);
        }
        let read = w.reader.read(&w.id).unwrap();
        let events = w.reader.take(read, SHORT).unwrap();
        assert_eq!(nodes(&events).len(), 3);
        assert!(!events.iter().any(|event| matches!(event, TreeEvent::Revision(_))));
        w.reader.stop(read).unwrap();
        refused(&mut ops, &w.id, &first, ("notes::Save", 0, 0), "invalid_request");
    }
    w.app.roundtrip().unwrap();
    assert!(!w.app.events.iter().any(|event| event.name == "act"));
}

#[test]
fn only_one_exact_enabled_act_in_the_offered_revision_is_usable() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    let tree = offer(&mut w.app, &w.window);
    let rev = revision(&mut w.reader, &w.id);
    let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
    for choice in [
        ("notes::save", 0, 0),
        ("notes::Save", 2, action::CLICK),
        ("", 2, action::CLICK | action::FOCUS),
        ("", 0, 0),
        ("", 9, action::CLICK),
        ("", 2, action::INCREMENT),
        ("", 3, action::SET_VALUE),
    ] {
        refused(&mut ops, &w.id, &rev, choice, "invalid_request");
    }
    let surface = ObjectId(w.window.surface);
    let mut button = small_tree()[1].clone();
    for (states, rect) in [
        (crowbar_agent_tree_v1::state::DISABLED, button.rect),
        (0, (40, 40, 0, 10)),
        (0, (i32::MAX, 0, 10, 10)),
    ] {
        button.states = states;
        button.rect = rect;
        w.app.queue(tree, node(surface, &button)).unwrap();
        w.app.queue(tree, Request::Offer { surface, stamp: 42 }).unwrap();
        commit(&mut w.app, surface);
        let current = revision(&mut w.reader, &w.id);
        assert_ne!(current, rev);
        refused(&mut ops, &w.id, &current, ("", 2, action::CLICK), "invalid_request");
        refused(&mut ops, &w.id, &rev, ("notes::Save", 0, 0), "invalid_request");
    }
    let current = revision(&mut w.reader, &w.id);
    w.app.request(tree, Request::Destroy).unwrap();
    w.app.roundtrip().unwrap();
    refused(&mut ops, &w.id, &current, ("notes::Save", 0, 0), "invalid_request");
    w.app.roundtrip().unwrap();
    assert!(!w.app.events.iter().any(|e| e.name == "act"));
}

#[test]
fn a_new_frame_a_revocation_or_a_person_interrupts_an_act_before_delivery() {
    for why in ["invalid_request", "not_shared", "stepped_in", "stopped", "locked"] {
        let mut w = world();
        grant(&w.compositor, &mut w.control, "use_window", &w.id);
        let tree = offer(&mut w.app, &w.window);
        let rev = revision(&mut w.reader, &w.id);
        let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
        w.compositor.with(|state| state.hold_agent_pace_for_tests(true));
        let op = ops.start_tree_act(&w.id, &rev, "", 2, action::CLICK, 0).unwrap();
        ops.roundtrip().unwrap();
        match why {
            "invalid_request" => {
                let surface = ObjectId(w.window.surface);
                let mut button = small_tree()[1].clone();
                button.name = "Discard".into();
                w.app.queue(tree, node(surface, &button)).unwrap();
                w.app.queue(tree, Request::Offer { surface, stamp: 42 }).unwrap();
                commit(&mut w.app, surface);
            }
            "not_shared" => revoke(&mut w.control, "use_window", &w.id),
            "stopped" => assert_eq!(ask_reply(&mut w.control, r#"{"op":"stop_agent"}"#), r#"{"reply":"ok"}"#),
            "stepped_in" => {
                assert_eq!(
                    ask_reply(&mut w.control, &format!(r#"{{"op":"focus_window","id":"{}"}}"#, w.id)),
                    r#"{"reply":"ok"}"#
                );
                human_key(&w.compositor);
            }
            _ => assert_eq!(ask_reply(&mut w.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#),
        }
        w.compositor.with(|state| state.hold_agent_pace_for_tests(false));
        let outcome = ops.wait_op(op, WAIT).unwrap();
        assert_eq!(outcome.reason_str(), Some(why), "{outcome:?}");
        w.app.roundtrip().unwrap();
        assert!(!w.app.events.iter().any(|e| e.name == "act"));
    }
}

#[test]
fn a_shell_layer_at_the_destination_blocks_delivery_even_in_yolo_mode() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::LEFT, keyboard_interactivity::NONE,
    };

    for namespace in ["crowbaros-ask", "crowbaros-bar", AGENT_NAMESPACE, "crowbaros-lock"] {
        let mut w = world();
        w.compositor.with(|state| {
            state.set_yolo_mode(true);
            state.hold_agent_pace_for_tests(true);
        });
        offer(&mut w.app, &w.window);
        let rev = revision(&mut w.reader, &w.id);
        let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
        let op = ops.start_tree_act(&w.id, &rev, "", 2, action::CLICK, 0).unwrap();
        ops.roundtrip().unwrap();
        let mut shell = w.compositor.shell();
        let _layer = shell
            .open_layer(
                LayerRequest {
                    layer: OVERLAY,
                    namespace,
                    size: (600, 400),
                    anchor: TOP | LEFT,
                    exclusive_zone: -1,
                    keyboard: NONE,
                },
                0xff11_1111,
            )
            .unwrap();
        shell.roundtrip().unwrap();
        w.compositor.with(|state| state.hold_agent_pace_for_tests(false));
        let outcome = ops.wait_op(op, WAIT).unwrap();
        assert_eq!(outcome.reason_str(), Some("not_shared"), "{namespace}: {outcome:?}");
        w.app.roundtrip().unwrap();
        assert!(!w.app.events.iter().any(|e| e.name == "act"));
    }
}

#[test]
fn a_refusal_or_an_uncertain_result_never_replays_an_act() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    w.app.listen_to_pointer().unwrap();
    let tree = offer(&mut w.app, &w.window);
    let rev = revision(&mut w.reader, &w.id);
    let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
    for (accepted, reason) in [(0, "invalid_request"), (2, "unavailable")] {
        w.app.events.clear();
        let op = ops.start_tree_act(&w.id, &rev, "notes::Save", 0, 0, 0).unwrap();
        ops.roundtrip().unwrap();
        let serial = receive_act(&mut w.app, tree, w.window.surface, ("notes::Save", 0, 0), (150, 100));
        w.app.request(tree, Request::Finished { serial, accepted }).unwrap();
        let outcome = ops.wait_op(op, WAIT).unwrap();
        assert_eq!(outcome.reason_str(), Some(reason), "{outcome:?}");
        w.app.roundtrip().unwrap();
        assert_eq!(w.app.events.iter().filter(|e| e.name == "act").count(), 1);
    }
}

fn start_bridge_click(w: &mut World) -> (ThreadOpsClient, u32) {
    let _read = w.reader.read(&w.id).unwrap();
    assert_eq!(watched(&w.lever.take_bridge_events().unwrap()), [w.id.as_str()]);
    assert_eq!(
        w.lever
            .give_offered_tree(&w.id, &small_tree(), &[], 3, true, 67)
            .unwrap(),
        UpdateOutcome::Applied(3)
    );
    let rev = revision(&mut w.reader, &w.id);
    let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
    let op = ops.start_tree_act(&w.id, &rev, "", 2, action::CLICK, 0).unwrap();
    ops.roundtrip().unwrap();
    (ops, op)
}

fn prepare_bridge_click(w: &mut World) -> (ThreadOpsClient, u32, u32) {
    let (ops, op) = start_bridge_click(w);
    let deadline = Instant::now() + WAIT;
    let serial = loop {
        let events = w.lever.take_bridge_events().unwrap();
        if let [
            BridgeEvent::Prepare {
                serial,
                window_id,
                stamp: 67,
                node: 2,
                action: action::CLICK,
            },
        ] = events.as_slice()
        {
            assert_eq!(window_id, &w.id);
            break *serial;
        }
        assert!(Instant::now() < deadline, "{events:?}");
        std::thread::sleep(Duration::from_millis(5));
    };
    (ops, op, serial)
}

fn wait_for_invoke(w: &mut World, serial: u32) {
    let deadline = Instant::now() + WAIT;
    let events = loop {
        let events = w.lever.take_bridge_events().unwrap();
        if !events.is_empty() {
            break events;
        }
        assert!(Instant::now() < deadline, "the bridge received no invoke");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(events, [BridgeEvent::Invoke { serial }]);
}

#[test]
fn a_revoked_press_cannot_write_either_of_the_persons_selections() {
    use crate::{data_device, primary_selection};
    use fulcrum_wire::protocol::wayland::wl_data_device;
    let mut w = world();
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    w.app.listen_to_pointer().unwrap();
    let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
    let [press, _] = click_serials(&mut ops, &mut w.app, &w.id);
    let (dm, d) = data_device::data_device(&mut w.app);
    let (pm, p) = primary_selection::device(&mut w.app);
    w.lever.revoke_thread_shares(THREAD).unwrap();
    w.lever.roundtrip().unwrap();
    let source = data_device::source(&mut w.app, dm, &["text/plain"]);
    w.app
        .request(
            d,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(source)),
                serial: press,
            },
        )
        .unwrap();
    let primary = primary_selection::select_types(&mut w.app, pm, p, &["text/plain"], press);
    assert_eq!(
        [source, primary].map(|id| w.app.take_event(id, "cancelled").is_some()),
        [true; 2]
    );
}

#[test]
fn a_bridge_copy_cannot_reuse_another_threads_press_for_either_selection() {
    bridge_selection(false, None, BridgeWrite::Press);
}

#[test]
fn a_bridge_copy_can_keep_the_requesting_threads_own_press_for_both_selections() {
    bridge_selection(true, None, BridgeWrite::Press);
}

#[test]
fn a_bridge_copy_follows_a_newer_native_copy_than_its_press() {
    bridge_selection(true, Some(false), BridgeWrite::Press);
}

#[test]
fn a_bridge_copy_precedes_the_late_result_of_an_earlier_native_act() {
    bridge_selection(true, Some(true), BridgeWrite::Press);
}

#[test]
fn a_bridge_copy_follows_a_newer_native_copy_than_its_release() {
    bridge_selection(true, Some(false), BridgeWrite::Release);
}

#[test]
fn a_bridge_copy_with_a_release_precedes_a_late_native_copy() {
    bridge_selection(true, Some(true), BridgeWrite::Release);
}

#[test]
fn a_bridge_copy_may_arrive_before_the_acceptance() {
    bridge_selection(true, Some(false), BridgeWrite::During);
}

#[test]
fn a_bridge_refusal_cannot_revive_a_superseded_copy() {
    bridge_selection(true, Some(false), BridgeWrite::Refused);
}

#[test]
fn a_bridge_refusal_discards_selection_changes_while_awaiting_a_reply() {
    bridge_selection(true, Some(false), BridgeWrite::DuringRefusal);
}

#[test]
fn a_bridge_copy_excludes_a_sibling_press_until_the_reply() {
    bridge_selection(true, None, BridgeWrite::Sibling);
}

#[test]
fn a_bridge_copy_from_a_closed_window_discards_held_selections() {
    bridge_selection(true, None, BridgeWrite::Closed);
}

#[test]
fn a_bridge_copy_can_arrive_without_a_prior_button_serial() {
    bridge_selection(true, Some(false), BridgeWrite::Zero);
}

#[test]
fn a_bridge_unknown_reply_does_not_release_an_outstanding_action_early() {
    for cancelled in [false, true] {
        let mut w = world();
        w.app.listen_to_keyboard().unwrap();
        w.compositor.with(|state| state.set_yolo_mode(true));
        let (mut ops, op, serial) = prepare_bridge_click(&mut w);
        w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
        wait_for_invoke(&mut w, serial);
        if cancelled {
            ops.destroy_op(op).unwrap();
            ops.roundtrip().unwrap();
        }
        w.lever
            .tree_reply(bridge::Request::Finished { serial, accepted: 2 })
            .unwrap();
        w.lever.roundtrip().unwrap();
        if !cancelled {
            let result = ops.wait_op(op, WAIT).unwrap();
            assert_eq!(result.reason_str(), Some("unavailable"), "{result:?}");
        }
        std::thread::sleep(Duration::from_millis(550));
        let next = ops.key(&w.id, "x", 0).unwrap();
        assert_eq!(next.reason_str(), Some("in_use"), "{cancelled}: {next:?}");
    }
}

#[test]
fn a_bridge_invoke_respects_a_siblings_held_virtual_button() {
    held_sibling_button(HeldAt::Invoke);
}

#[test]
fn a_bridge_glide_respects_a_siblings_held_virtual_button() {
    held_sibling_button(HeldAt::BridgeGlide);
}

#[test]
fn a_native_glide_respects_a_siblings_held_virtual_button() {
    held_sibling_button(HeldAt::NativeGlide);
}

enum HeldAt {
    NativeGlide,
    BridgeGlide,
    Invoke,
}

fn held_sibling_button(at_step: HeldAt) {
    use crate::virtual_input::Hands;
    let mut w = world();
    w.compositor.with(|state| state.set_yolo_mode(true));
    w.app.listen_to_pointer().unwrap();
    let path = w.lever.create_thread_socket("t-sibling").unwrap().path;
    let mut hands = Hands::connect(&path);
    let output = hands.client.bind("wl_output", 4).unwrap();
    hands.client.roundtrip().unwrap();
    let pointer = hands.pointer(Some(output));
    let _sibling = w
        .app
        .open_toplevel("Sibling", "org.example.Notes", (300, 200), 0xff00_0000)
        .unwrap();
    let desk = w.lever.desktop_context().unwrap();
    let display = desk.displays.values().next().unwrap();
    let sibling = desk.window_by_title("Sibling").unwrap();
    let at = (
        (sibling.x + sibling.width - 10 - display.x) as u32,
        (sibling.y + sibling.height - 10 - display.y) as u32,
    );
    let extent = (display.width as u32, display.height as u32);
    hands.move_to(pointer, at, extent);
    hands.click(pointer);
    w.app
        .wait_until(|client| client.events.iter().filter(|event| event.name == "button").count() == 2)
        .unwrap();
    w.app.events.clear();
    let (mut ops, op, serial) = match at_step {
        HeldAt::NativeGlide => {
            offer(&mut w.app, &w.window);
            let rev = revision(&mut w.reader, &w.id);
            let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
            w.compositor.with(|state| state.hold_agent_pace_for_tests(true));
            let op = ops.start_tree_act(&w.id, &rev, "notes::Save", 0, 0, 0).unwrap();
            ops.roundtrip().unwrap();
            (ops, op, None)
        }
        HeldAt::BridgeGlide => {
            w.compositor.with(|state| state.hold_agent_pace_for_tests(true));
            let (ops, op) = start_bridge_click(&mut w);
            (ops, op, None)
        }
        HeldAt::Invoke => {
            let (ops, op, serial) = prepare_bridge_click(&mut w);
            (ops, op, Some(serial))
        }
    };
    hands.button(pointer, true);
    w.app
        .wait_until(|client| client.events.iter().any(|event| event.name == "button"))
        .unwrap();
    w.app.roundtrip().unwrap();
    w.app.events.clear();
    if let Some(serial) = serial {
        w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
    } else {
        w.compositor.with(|state| state.hold_agent_pace_for_tests(false));
    }
    let outcome = ops.wait_op(op, WAIT).unwrap();
    assert_eq!(outcome.reason_str(), Some("in_use"), "{outcome:?}");
    if !matches!(at_step, HeldAt::NativeGlide) {
        assert!(w.lever.take_bridge_events().unwrap().is_empty());
    }
    w.app.roundtrip().unwrap();
    assert!(!w.app.events.iter().any(|e| e.name == "act"));
    assert!(
        !w.app
            .events
            .iter()
            .any(|e| e.interface == "wl_pointer" && matches!(e.name, "leave" | "button" | "motion"))
    );
    hands.button(pointer, false);
    w.app
        .wait_until(|client| client.events.iter().any(|event| event.name == "button"))
        .unwrap();
}

#[test]
fn a_bridge_invoke_is_refused_during_sibling_typing_on_the_same_connection() {
    let mut w = world();
    w.app.listen_to_keyboard().unwrap();
    w.compositor.with(|state| state.set_yolo_mode(true));
    let path = w.lever.create_thread_socket("t-sibling").unwrap().path;
    let mut sibling = ThreadOpsClient::connect(&path).unwrap();
    let _target = w
        .app
        .open_toplevel("Third", "org.example.Notes", (300, 200), 0xff00_0000)
        .unwrap();
    let id = w
        .lever
        .desktop_context()
        .unwrap()
        .window_by_title("Third")
        .unwrap()
        .id
        .clone();
    let (mut ops, op, serial) = prepare_bridge_click(&mut w);
    let text = sibling.start_text(&id, &"a".repeat(160), 0).unwrap();
    sibling.roundtrip().unwrap();
    let busy = sibling.key(&id, "x", 0).unwrap();
    assert_eq!(busy.reason_str(), Some("busy"), "{busy:?}");
    w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
    let outcome = ops.wait_op(op, WAIT).unwrap();
    assert_eq!(outcome.reason_str(), Some("in_use"), "{outcome:?}");
    assert!(w.lever.take_bridge_events().unwrap().is_empty());
    sibling.destroy_op(text).unwrap();
}

fn write_selections(client: &mut Client, (dm, d): (u32, u32), (pm, p): (u32, u32), press: u32) -> [u32; 2] {
    use crate::{data_device, primary_selection};
    use fulcrum_wire::protocol::wayland::wl_data_device;
    let source = data_device::source(client, dm, &["text/plain"]);
    client
        .request(
            d,
            wl_data_device::Request::SetSelection {
                source: Some(ObjectId(source)),
                serial: press,
            },
        )
        .unwrap();
    let primary = primary_selection::select_types(client, pm, p, &["text/plain"], press);
    [source, primary]
}

fn has_offer(app: &mut Client, device: u32) -> bool {
    let mut offered = false;
    while let Some(event) = app.take_event(device, "selection") {
        offered |= matches!(event.args.as_slice(), [Arg::Object(Some(_))]);
    }
    offered
}

#[test]
fn a_bridge_paste_cannot_see_a_siblings_selection_when_its_keyboard_focus_remains() {
    use crate::{data_device, primary_selection};
    let mut w = world();
    w.compositor.with(|state| state.set_yolo_mode(true));
    w.app.listen_to_keyboard().unwrap();
    let _sibling = w
        .app
        .open_toplevel("Sibling", "org.example.Notes", (300, 200), 0xff00_0000)
        .unwrap();
    let mut source = w.compositor.app();
    source.listen_to_pointer().unwrap();
    let _other = source
        .open_toplevel("Copy", "org.example.Copy", (300, 200), 0xff11_2233)
        .unwrap();
    let path = w.lever.create_thread_socket("t-sibling").unwrap().path;
    let desk = w.lever.desktop_context().unwrap();
    let sibling = &desk.window_by_title("Sibling").unwrap().id;
    let other = &desk.window_by_title("Copy").unwrap().id;
    assert_eq!(
        ask_reply(&mut w.control, &format!(r#"{{"op":"focus_window","id":"{other}"}}"#)),
        r#"{"reply":"ok"}"#
    );
    let mut first = ThreadOpsClient::connect(&path).unwrap();
    let outcome = first.key(sibling, "x", 0).unwrap();
    assert!(matches!(outcome, OpOutcome::Done { .. }), "{outcome:?}");
    let d = data_device::data_device(&mut w.app).1;
    let p = primary_selection::device(&mut w.app).1;
    let clip = data_device::data_device(&mut source);
    let primary = primary_selection::device(&mut source);
    let [press, _] = click_serials(&mut first, &mut source, other);
    let (mut ops, op, serial) = prepare_bridge_click(&mut w);
    w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
    wait_for_invoke(&mut w, serial);
    w.compositor.with(|state| state.hold_bridge_delivery_for_tests(true));
    w.lever
        .tree_reply(bridge::Request::Finished { serial, accepted: 1 })
        .unwrap();
    assert!(matches!(ops.wait_op(op, WAIT).unwrap(), OpOutcome::Done { .. }));
    w.lever.end_turn(THREAD).unwrap();
    w.lever.roundtrip().unwrap();
    write_selections(&mut source, clip, primary, press);
    source.roundtrip().unwrap();
    let late = data_device::data_device(&mut w.app).1;
    let late_primary = primary_selection::device(&mut w.app).1;
    w.app.roundtrip().unwrap();
    for device in [d, p, late, late_primary] {
        assert!(
            !has_offer(&mut w.app, device),
            "a delayed Paste received a sibling selection"
        );
    }
    w.compositor.with(|state| state.hold_bridge_delivery_for_tests(false));
    w.app.roundtrip().unwrap();
    for device in [d, p, late, late_primary] {
        assert!(
            has_offer(&mut w.app, device),
            "missing sibling selection after delivery"
        );
    }
}

#[test]
fn a_bridge_paste_cannot_see_the_persons_selections_after_the_turn_ends() {
    use crate::{data_device, primary_selection};
    let mut w = world();
    w.compositor.with(|state| state.set_yolo_mode(true));
    w.app.listen_to_keyboard().unwrap();
    assert_eq!(
        ask_reply(&mut w.control, &format!(r#"{{"op":"focus_window","id":"{}"}}"#, w.id)),
        r#"{"reply":"ok"}"#
    );
    let (dm, d) = data_device::data_device(&mut w.app);
    let (pm, p) = primary_selection::device(&mut w.app);
    let source = data_device::source(&mut w.app, dm, &["text/plain"]);
    data_device::set_selection(&mut w.app, d, Some(source));
    primary_selection::select(&mut w.app, pm, p, "text/plain");
    for device in [d, p] {
        assert!(has_offer(&mut w.app, device), "missing initial selection");
    }
    let (mut ops, op, serial) = prepare_bridge_click(&mut w);
    w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
    wait_for_invoke(&mut w, serial);
    w.app.roundtrip().unwrap();
    for device in [d, p] {
        let selection = w.app.take_event(device, "selection").unwrap();
        assert!(matches!(selection.args.as_slice(), [Arg::Object(None)]));
    }
    w.compositor.with(|state| state.hold_bridge_delivery_for_tests(true));
    w.lever
        .tree_reply(bridge::Request::Finished { serial, accepted: 1 })
        .unwrap();
    assert!(matches!(ops.wait_op(op, WAIT).unwrap(), OpOutcome::Done { .. }));
    w.lever.end_turn(THREAD).unwrap();
    w.lever.roundtrip().unwrap();
    w.app.roundtrip().unwrap();
    let other = data_device::data_device(&mut w.app).1;
    let primary = primary_selection::device(&mut w.app).1;
    w.app.roundtrip().unwrap();
    for device in [d, p, other, primary] {
        assert!(
            !has_offer(&mut w.app, device),
            "a delayed Paste received a personal selection"
        );
    }
    w.compositor.with(|state| state.hold_bridge_delivery_for_tests(false));
    w.app.roundtrip().unwrap();
    for device in [d, p, other, primary] {
        assert!(
            has_offer(&mut w.app, device),
            "the person did not get the selection back"
        );
    }
}

#[test]
fn a_bridge_invoke_outlives_cancellation_on_the_same_connection() {
    for interrupt in ["destroy", "turn", "person"] {
        let mut w = world();
        w.compositor.with(|state| state.set_yolo_mode(true));
        w.app.listen_to_pointer().unwrap();
        let path = w.lever.create_thread_socket("t-sibling").unwrap().path;
        let mut sibling = ThreadOpsClient::connect(&path).unwrap();
        let _target = w
            .app
            .open_toplevel("Third", "org.example.Notes", (300, 200), 0xff00_0000)
            .unwrap();
        let id = w
            .lever
            .desktop_context()
            .unwrap()
            .window_by_title("Third")
            .unwrap()
            .id
            .clone();
        let (mut ops, op, serial) = prepare_bridge_click(&mut w);
        w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
        wait_for_invoke(&mut w, serial);
        match interrupt {
            "destroy" => {
                ops.destroy_op(op).unwrap();
                ops.roundtrip().unwrap();
            }
            "turn" => {
                w.lever.end_turn(THREAD).unwrap();
                w.lever.roundtrip().unwrap();
            }
            _ => {
                assert_eq!(
                    ask_reply(&mut w.control, &format!(r#"{{"op":"focus_window","id":"{}"}}"#, w.id)),
                    r#"{"reply":"ok"}"#
                );
                human_key(&w.compositor);
            }
        }
        let click = sibling.click(&id, 20, 20, 0, 1, 0).unwrap();
        assert!(
            matches!(click.reason_str(), Some("in_use" | "stepped_in")),
            "{interrupt}: {click:?}"
        );
        w.lever
            .tree_reply(bridge::Request::Finished { serial, accepted: 1 })
            .unwrap();
        w.lever.roundtrip().unwrap();
        let click = sibling.click(&id, 20, 20, 0, 1, 0).unwrap();
        assert!(
            matches!(click.reason_str(), Some("in_use" | "stepped_in")),
            "{interrupt}: {click:?}"
        );
    }
}

#[derive(Clone, Copy)]
enum BridgeWrite {
    Zero,
    Closed,
    Press,
    Release,
    During,
    Refused,
    DuringRefusal,
    Sibling,
}

fn click_serials(ops: &mut ThreadOpsClient, app: &mut Client, window: &str) -> [u32; 2] {
    let click = ops.click(window, 20, 20, 0, 1, 0).unwrap();
    assert!(matches!(click, OpOutcome::Done { .. }), "{click:?}");
    app.take_pointer_events()
        .unwrap()
        .into_iter()
        .filter_map(|event| match (event.name, event.args.as_slice()) {
            ("button", [Arg::Uint(serial), ..]) => Some(*serial),
            _ => None,
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

fn bridge_selection(same_thread: bool, delayed: Option<bool>, attempt: BridgeWrite) {
    use crate::{data_device, primary_selection};
    let mut w = world();
    w.compositor.with(|state| state.set_yolo_mode(true));
    w.app.listen_to_pointer().unwrap();
    let _other = w
        .app
        .open_toplevel("Other", "org.example.Notes", (300, 200), 0xff00_0000)
        .unwrap();
    let other = w
        .lever
        .desktop_context()
        .unwrap()
        .window_by_title("Other")
        .unwrap()
        .id
        .clone();
    let path = if same_thread {
        w.socket.clone()
    } else {
        w.lever.create_thread_socket("t-other").unwrap().path
    };
    let mut first = ThreadOpsClient::connect(&path).unwrap();
    let [press, release] = click_serials(&mut first, &mut w.app, &other);
    let event = if matches!(attempt, BridgeWrite::Zero) {
        0
    } else if matches!(attempt, BridgeWrite::Release | BridgeWrite::During) {
        release
    } else {
        press
    };
    let (dm, d) = data_device::data_device(&mut w.app);
    let (pm, p) = primary_selection::device(&mut w.app);
    let original = write_selections(&mut w.app, (dm, d), (pm, p), press);
    let mut native = delayed.map(|late| {
        let mut client = w.compositor.app();
        client.listen_to_pointer().unwrap();
        let window = client
            .open_toplevel("Native", "org.example.Native", (300, 200), 0xff11_2233)
            .unwrap();
        let id = w
            .lever
            .desktop_context()
            .unwrap()
            .window_by_title("Native")
            .unwrap()
            .id
            .clone();
        let clip = data_device::data_device(&mut client);
        let primary = primary_selection::device(&mut client);
        let tree = offer(&mut client, &window);
        let rev = revision(&mut w.reader, &id);
        let op = first.start_tree_act(&id, &rev, "notes::Save", 0, 0, 0).unwrap();
        first.roundtrip().unwrap();
        let serial = receive_act(&mut client, tree, window.surface, ("notes::Save", 0, 0), (150, 100));
        client.request(tree, Request::Finished { serial, accepted: 1 }).unwrap();
        assert!(matches!(first.wait_op(op, WAIT).unwrap(), OpOutcome::Done { .. }));
        let saved = (!late).then(|| write_selections(&mut client, clip, primary, serial));
        (client, clip, primary, serial, saved)
    });
    let (mut ops, op, serial) = prepare_bridge_click(&mut w);
    w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
    wait_for_invoke(&mut w, serial);
    let sibling = matches!(attempt, BridgeWrite::Sibling).then(|| {
        let path = w.lever.create_thread_socket("t-sibling").unwrap().path;
        let mut sibling = ThreadOpsClient::connect(&path).unwrap();
        let target = w
            .app
            .open_toplevel("Third", "org.example.Notes", (300, 200), 0xff00_0000)
            .unwrap();
        let id = w
            .lever
            .desktop_context()
            .unwrap()
            .window_by_title("Third")
            .unwrap()
            .id
            .clone();
        assert_eq!(
            sibling.click(&id, 20, 20, 0, 1, 0).unwrap().reason_str(),
            Some("in_use")
        );
        (sibling, id, target)
    });
    w.app.roundtrip().unwrap();
    w.app.events.retain(|event| event.name != "selection");
    let closed = matches!(attempt, BridgeWrite::Closed);
    let early = (closed || matches!(attempt, BridgeWrite::During | BridgeWrite::DuringRefusal))
        .then(|| write_selections(&mut w.app, (dm, d), (pm, p), event));
    if closed {
        use fulcrum_wire::protocol::xdg_shell::xdg_surface;
        w.app
            .request(w.window.toplevel, xdg_toplevel::Request::Destroy)
            .unwrap();
        w.app
            .request(w.window.xdg_surface, xdg_surface::Request::Destroy)
            .unwrap();
        w.app.request(w.window.surface, wl_surface::Request::Destroy).unwrap();
        w.app.roundtrip().unwrap();
    }
    let refused = matches!(attempt, BridgeWrite::Refused | BridgeWrite::DuringRefusal);
    w.lever
        .tree_reply(bridge::Request::Finished {
            serial,
            accepted: u32::from(!refused),
        })
        .unwrap();
    let outcome = ops.wait_op(op, WAIT).unwrap();
    if refused {
        assert_eq!(outcome.reason_str(), Some("invalid_request"));
    } else {
        assert_eq!(outcome, OpOutcome::Done { drawn: false });
    }
    let attempted = early.unwrap_or_else(|| write_selections(&mut w.app, (dm, d), (pm, p), event));
    if let Some((app, clip, primary, serial, saved)) = native.as_mut() {
        let earlier = saved.unwrap_or_else(|| write_selections(app, *clip, *primary, *serial));
        app.roundtrip().unwrap();
        w.app.roundtrip().unwrap();
        assert_eq!(
            earlier.map(|id| app.take_event(id, "cancelled").is_some()),
            [!refused; 2]
        );
    }
    w.app.roundtrip().unwrap();
    if matches!(attempt, BridgeWrite::DuringRefusal) {
        for device in [d, p] {
            let restored = w
                .app
                .take_event(device, "selection")
                .expect("held selection was not restored");
            assert!(matches!(restored.args.as_slice(), [Arg::Object(Some(_))]));
        }
    }
    let mut cancelled = |id| w.app.take_event(id, "cancelled").is_some();
    assert_eq!(
        (original.map(&mut cancelled), attempted.map(cancelled)),
        ([same_thread && !closed; 2], [!same_thread || refused || closed; 2])
    );
    if let Some((mut sibling, id, _target)) = sibling {
        assert_eq!(
            sibling.click(&id, 20, 20, 0, 1, 0).unwrap().reason_str(),
            Some("in_use")
        );
        std::thread::sleep(Duration::from_millis(550));
        let click = sibling.click(&id, 20, 20, 0, 1, 0).unwrap();
        assert!(matches!(click, OpOutcome::Done { .. }), "{click:?}");
    }
}

#[test]
fn an_accessibility_act_needs_a_fresh_go_ahead_after_the_live_control_check() {
    for interrupt in ["none", "revoked", "renamed", "refused", "person stepped in"] {
        let mut w = world();
        grant(&w.compositor, &mut w.control, "use_window", &w.id);
        w.app.listen_to_pointer().unwrap();
        let (mut ops, op, serial) = prepare_bridge_click(&mut w);
        match interrupt {
            "revoked" => revoke(&mut w.control, "use_window", &w.id),
            "renamed" => {
                w.app
                    .request(
                        w.window.toplevel,
                        xdg_toplevel::Request::SetTitle {
                            title: "Different".into(),
                        },
                    )
                    .unwrap();
                w.app.roundtrip().unwrap();
            }
            "refused" => w
                .lever
                .tree_reply(bridge::Request::Finished { serial, accepted: 0 })
                .unwrap(),
            "person stepped in" => {
                w.compositor.with(|state| state.hold_agent_pace_for_tests(true));
                assert_eq!(
                    ask_reply(&mut w.control, &format!(r#"{{"op":"focus_window","id":"{}"}}"#, w.id)),
                    r#"{"reply":"ok"}"#
                );
            }
            _ => assert_eq!(ops.pointer_move(&w.id, 20, 20, 0).unwrap().reason_str(), Some("busy")),
        }
        w.lever.tree_reply(bridge::Request::Ready { serial }).unwrap();
        if interrupt == "person stepped in" {
            human_key(&w.compositor);
            w.compositor.with(|state| state.hold_agent_pace_for_tests(false));
        }
        if interrupt != "none" {
            let reason = match interrupt {
                "revoked" => "not_shared",
                "person stepped in" => "stepped_in",
                _ => "invalid_request",
            };
            assert_eq!(ops.wait_op(op, WAIT).unwrap().reason_str(), Some(reason), "{interrupt}");
            let events = w.lever.take_bridge_events().unwrap();
            assert!(!events.iter().any(|event| matches!(event, BridgeEvent::Invoke { .. })));
        } else {
            wait_for_invoke(&mut w, serial);
            w.lever
                .tree_reply(bridge::Request::Finished { serial, accepted: 1 })
                .unwrap();
            assert_eq!(ops.wait_op(op, WAIT).unwrap(), OpOutcome::Done { drawn: false });
        }
    }
}
