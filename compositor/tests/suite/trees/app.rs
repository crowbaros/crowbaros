pub(super) mod acts;
use super::*;
use crate::common::agent_ops::{OpOutcome, ThreadOpsClient};
use crowbar_probe::Client;
use fulcrum_wire::{
    ObjectId,
    protocol::{
        crowbar_app_tree_v1::crowbar_app_tree_v1::{self as app_tree, Request},
        wayland::{wl_display, wl_surface},
    },
};

fn bind(app: &mut Client) -> u32 {
    app.bind(app_tree::NAME, app_tree::VERSION).unwrap()
}

fn node(surface: ObjectId, n: &TreeNode) -> Request {
    Request::Node {
        surface,
        id: n.id,
        parent: n.parent,
        index: n.index,
        role: n.role.clone(),
        name: n.name.clone(),
        value: n.value.clone(),
        states: n.states,
        actions: n.actions,
        x: n.rect.0,
        y: n.rect.1,
        width: n.rect.2,
        height: n.rect.3,
    }
}

fn stage(app: &mut Client, tree: u32, surface: ObjectId) {
    for n in small_tree() {
        app.queue(tree, node(surface, &n)).unwrap();
    }
    app.queue(tree, Request::Focus { surface, id: 3 }).unwrap();
    app.queue(
        tree,
        Request::Commands {
            surface,
            names: "notes::Open\nnotes::Save".into(),
        },
    )
    .unwrap();
    app.roundtrip().unwrap();
}

fn commit(app: &mut Client, surface: ObjectId) {
    app.request(surface.0, wl_surface::Request::Commit).unwrap();
    app.roundtrip().unwrap();
}

#[test]
fn only_the_commit_of_the_named_surface_gives_the_app_tree_and_each_change() {
    let mut w = world();
    let surface = ObjectId(w.window.surface);
    let tree = bind(&mut w.app);
    let other = ObjectId(w.app.create_surface().unwrap());
    grant(&w.compositor, &mut w.control, "window", &w.id);
    stage(&mut w.app, tree, surface);
    let read = w.reader.read(&w.id).unwrap();
    assert_eq!(watched(&w.lever.take_bridge_events().unwrap()), [w.id.as_str()]);
    commit(&mut w.app, other);
    assert!(w.reader.take(read, Duration::ZERO).unwrap().is_empty());
    w.app.redraw(&w.window, (300, 200), 0xff00_1122).unwrap();
    let events = w.reader.take(read, Duration::ZERO).unwrap();
    assert_eq!(nodes(&events), small_tree());
    assert_eq!(
        events[3..],
        [
            TreeEvent::Commands("notes::Open\nnotes::Save".into()),
            TreeEvent::Done(3)
        ]
    );
    assert_eq!(unwatched(&w.lever.take_bridge_events().unwrap()), [w.id.as_str()]);

    let mut button = small_tree()[1].clone();
    button.name = "Saved".into();
    w.app.queue(tree, node(surface, &button)).unwrap();
    w.app.queue(tree, Request::Remove { surface, id: 3 }).unwrap();
    w.app.queue(tree, Request::Focus { surface, id: 2 }).unwrap();
    w.app
        .queue(
            tree,
            Request::Commands {
                surface,
                names: String::new(),
            },
        )
        .unwrap();
    commit(&mut w.app, other);
    let again = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(again, Duration::ZERO).unwrap()), small_tree());
    assert!(w.reader.take(read, Duration::ZERO).unwrap().is_empty());
    commit(&mut w.app, surface);
    assert_eq!(
        w.reader.take(read, Duration::ZERO).unwrap(),
        [
            TreeEvent::Removed(3),
            TreeEvent::Node(button),
            TreeEvent::Commands(String::new()),
            TreeEvent::Done(2)
        ]
    );
    assert!(w.lever.take_bridge_events().unwrap().is_empty());
}

#[test]
fn a_pushed_tree_needs_no_bridge_and_keeps_the_same_shares_and_lock() {
    let mut w = world();
    let surface = ObjectId(w.window.surface);
    let tree = bind(&mut w.app);
    stage(&mut w.app, tree, surface);
    commit(&mut w.app, surface);
    let refused = |reader: &mut TreeReader, window: &str, reason| {
        let read = reader.read(window).unwrap();
        let events = reader.take(read, Duration::ZERO).unwrap();
        assert!(nodes(&events).is_empty());
        assert_eq!(refusal(&events).map(|r| r.0), Some(reason));
    };
    use crowbar_agent_tree_v1::reason;
    refused(&mut w.reader, &w.id, reason::NOT_SHARED);
    grant_once(&w.compositor, &mut w.control, &w.id);
    let once = w.reader.read(&w.id).unwrap();
    let events = w.reader.take(once, Duration::ZERO).unwrap();
    assert_eq!(nodes(&events), small_tree());
    assert!(matches!(events.last(), Some(TreeEvent::Refused(reason::NOT_SHARED, _))));
    refused(&mut w.reader, &w.id, reason::NOT_SHARED);
    assert!(w.lever.take_bridge_events().unwrap().is_empty());

    grant(&w.compositor, &mut w.control, "window", &w.id);
    let live = w.reader.read(&w.id).unwrap();
    let events = w.reader.take(live, Duration::ZERO).unwrap();
    assert_eq!(nodes(&events), small_tree());
    assert_eq!(events.iter().filter(|e| matches!(e, TreeEvent::Done(_))).count(), 1);
    let mut old = TreeReader::connect_version(&w.socket, 2).unwrap();
    let read = old.read(&w.id).unwrap();
    let events = old.take(read, Duration::ZERO).unwrap();
    assert_eq!(events.len(), 4);
    assert_eq!(nodes(&events), small_tree());
    assert!(w.lever.take_bridge_events().unwrap().is_empty());
    w.lever.unbind_tree_bridge().unwrap();
    w.app
        .queue(
            tree,
            Request::Commands {
                surface,
                names: "notes::Close".into(),
            },
        )
        .unwrap();
    commit(&mut w.app, surface);
    assert_eq!(
        w.reader.take(live, Duration::ZERO).unwrap(),
        [TreeEvent::Commands("notes::Close".into()), TreeEvent::Done(3)]
    );
    assert!(old.take(read, Duration::ZERO).unwrap().is_empty());
    revoke(&mut w.control, "window", &w.id);
    assert_eq!(
        refusal(&w.reader.take(live, SHORT).unwrap()).map(|r| r.0),
        Some(reason::NOT_SHARED)
    );
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    let live = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(live, Duration::ZERO).unwrap()), small_tree());
    assert_eq!(ask_reply(&mut w.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    w.app.queue(tree, Request::Focus { surface, id: 2 }).unwrap();
    commit(&mut w.app, surface);
    let ended = w.reader.take(live, SHORT).unwrap();
    assert!(matches!(ended.as_slice(), [TreeEvent::Refused(reason::LOCKED, _)]));
    refused(&mut w.reader, &w.id, reason::LOCKED);
}

#[test]
fn an_app_takes_over_a_watched_window_once_and_late_bus_replies_do_nothing() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    assert_eq!(watched(&w.lever.take_bridge_events().unwrap()), [w.id.as_str()]);
    let bus = TreeNode::new(42, 0, 0, "window", "On the bus");
    w.lever.give_tree(&w.id, std::slice::from_ref(&bus), &[], 42).unwrap();
    let late = w.lever.abandon_tree_update(&w.id, &bus).unwrap();
    let surface = ObjectId(w.window.surface);
    let tree = bind(&mut w.app);
    stage(&mut w.app, tree, surface);
    assert_eq!(nodes(&w.reader.take(read, Duration::ZERO).unwrap()), [bus]);
    commit(&mut w.app, surface);
    let events = w.reader.take(read, Duration::ZERO).unwrap();
    assert_eq!(events.first(), Some(&TreeEvent::Removed(42)));
    assert_eq!(nodes(&events), small_tree());
    assert_eq!(unwatched(&w.lever.take_bridge_events().unwrap()), [w.id.as_str()]);
    for update in [
        w.lever.commit_tree_update(late).unwrap(),
        w.lever.give_tree(&w.id, &[], &[], 0).unwrap(),
    ] {
        assert!(matches!(
            update,
            UpdateOutcome::Refused(crowbar_agent_tree_update_v1::reason::NOT_WATCHED, _)
        ));
    }
    w.lever.tree_unavailable(&w.id, "bus lost").unwrap();
    assert!(w.reader.take(read, Duration::ZERO).unwrap().is_empty());
    let again = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(again, Duration::ZERO).unwrap()), small_tree());
    assert!(w.lever.take_bridge_events().unwrap().is_empty());
}

#[test]
fn a_resize_off_the_shared_display_ends_the_read_before_the_new_tree() {
    const SUPER: u32 = 125;
    const LEFT: u32 = 0x110;
    const RIGHT: u32 = 0x111;
    let mut w = world();
    let boundary = crate::common::OUTPUT_SIZE.0;
    let desk = &w.compositor;
    desk.with(|state| state.add_output("TEST-2", crate::common::OUTPUT_SIZE, 60_000));
    let start = desk.with(|state| state.window_rects()[0]);
    desk.pointer(start.x + 20, start.y + 20);
    desk.key(SUPER, true);
    desk.with(|state| state.pointer_button(LEFT, true, 1));
    desk.pointer(boundary - 60, 460);
    desk.with(|state| state.pointer_button(LEFT, false, 2));
    desk.key(SUPER, false);
    let spanning = desk.with(|state| state.window_rects()[0]);
    assert!(spanning.x < boundary && spanning.x + spanning.width > boundary);

    let surface = ObjectId(w.window.surface);
    let tree = bind(&mut w.app);
    stage(&mut w.app, tree, surface);
    commit(&mut w.app, surface);
    grant(desk, &mut w.control, "use_display", "TEST-1");
    let read = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(read, SHORT).unwrap()), small_tree());

    desk.pointer(spanning.x + 10, spanning.y + 10);
    desk.key(SUPER, true);
    desk.with(|state| state.pointer_button(RIGHT, true, 3));
    desk.pointer(boundary + 40, spanning.y + 10);
    w.app.roundtrip().unwrap();
    let mut button = small_tree()[1].clone();
    button.name = "Save as".into();
    w.app.queue(tree, node(surface, &button)).unwrap();
    w.app.redraw(&w.window, (300, 200), 0xff44_5566).unwrap();
    desk.with(|state| state.pointer_button(RIGHT, false, 4));
    desk.key(SUPER, false);

    assert!(desk.with(|state| state.window_rects()[0]).x >= boundary);
    let events = w.reader.take(read, SHORT).unwrap();
    assert!(
        matches!(
            events.as_slice(),
            [TreeEvent::Refused(crowbar_agent_tree_v1::reason::NOT_SHARED, _)]
        ),
        "{events:?}"
    );
}

#[test]
fn after_input_waits_for_a_draw_the_next_read_has_that_frames_tree() {
    let mut w = world();
    let mut app = crate::common::connect(&w.socket).unwrap();
    app.listen_to_keyboard().unwrap();
    let window = app
        .open_toplevel("Draft", "org.example.Notes", (300, 200), 0xff11_2233)
        .unwrap();
    let surface = ObjectId(window.surface);
    let tree = bind(&mut app);
    stage(&mut app, tree, surface);
    commit(&mut app, surface);
    let mut ops = ThreadOpsClient::connect(&w.socket).unwrap();
    let id = ops.context.window_by_title("Draft").unwrap().id.clone();
    let read = w.reader.read(&id).unwrap();
    assert_eq!(nodes(&w.reader.take(read, Duration::ZERO).unwrap()), small_tree());
    let op = ops.start_text(&id, "x", 2000).unwrap();
    ops.roundtrip().unwrap();
    app.roundtrip().unwrap();
    assert!(app.events.iter().any(|event| event.name == "key"));
    let mut expected = small_tree();
    expected[2].value.push('x');
    app.request(tree, node(surface, &expected[2])).unwrap();
    app.roundtrip().unwrap();
    assert!(w.reader.take(read, Duration::ZERO).unwrap().is_empty());
    app.redraw(&window, (300, 200), 0xff44_5566).unwrap();
    assert_eq!(
        ops.wait_op(op, Duration::from_secs(3)).unwrap(),
        OpOutcome::Done { drawn: true }
    );
    let again = w.reader.read(&id).unwrap();
    assert_eq!(nodes(&w.reader.take(again, Duration::ZERO).unwrap()), expected);
    assert_eq!(
        w.reader.take(read, Duration::ZERO).unwrap(),
        [TreeEvent::Node(expected[2].clone()), TreeEvent::Done(3)]
    );
    assert!(w.lever.take_bridge_events().unwrap().is_empty());
    assert_eq!(ask_reply(&mut w.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let locked = w.reader.read(&id).unwrap();
    assert_eq!(nodes(&w.reader.take(locked, Duration::ZERO).unwrap()), expected);
}

#[test]
fn foreign_surfaces_and_other_objects_cannot_receive_a_tree() {
    let mut w = world();
    let mut other = w.compositor.app();
    let tree = bind(&mut other);
    other
        .queue(tree, node(ObjectId(w.window.surface), &small_tree()[0]))
        .unwrap();
    assert!(other.roundtrip().is_err());
    assert_eq!(other.error.unwrap().code, wl_display::error::INVALID_OBJECT);

    let tree = bind(&mut w.app);
    w.app
        .queue(tree, node(ObjectId(w.window.toplevel), &small_tree()[0]))
        .unwrap();
    assert!(w.app.roundtrip().is_err());
    assert_eq!(w.app.error.unwrap().code, wl_display::error::INVALID_OBJECT);
}

#[test]
fn the_client_bound_includes_uncommitted_surfaces_across_bindings_and_releases_closed_ones() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let tree = bind(&mut app);
    let root = &small_tree()[0];
    let mut first = 0;
    for i in 0..limits::CLIENT_APP_TREES {
        let surface = app.create_surface().unwrap();
        if i == 0 {
            first = surface;
        }
        app.queue(tree, node(ObjectId(surface), root)).unwrap();
    }
    app.roundtrip().unwrap();
    app.request(first, wl_surface::Request::Destroy).unwrap();
    let another = bind(&mut app);
    let surface = app.create_surface().unwrap();
    app.queue(another, node(ObjectId(surface), root)).unwrap();
    app.roundtrip().unwrap();
    let surface = app.create_surface().unwrap();
    app.queue(another, node(ObjectId(surface), root)).unwrap();
    assert!(app.roundtrip().is_err());
    assert_eq!(app.error.unwrap().code, app_tree::error::TOO_LARGE);
    let mut separate = compositor.app();
    let surface = ObjectId(separate.create_surface().unwrap());
    let tree = bind(&mut separate);
    stage(&mut separate, tree, surface);
    commit(&mut separate, surface);
}

#[test]
fn limits_apply_while_staging_and_include_commands_and_changes_to_an_existing_tree() {
    let compositor = Compositor::start();
    for text in [0, limits::TREE_VALUE_BYTES] {
        let mut app = compositor.app();
        let tree = bind(&mut app);
        let surface = ObjectId(app.create_surface().unwrap());
        let root = TreeNode::new(1, 0, 0, "window", "");
        app.request(tree, node(surface, &root)).unwrap();
        commit(&mut app, surface);
        let mut item = TreeNode::new(2, 1, 0, "label", "");
        item.value = "x".repeat(text);
        let per_node = 64 + item.role.len() + text;
        let full = ((limits::TREE_BYTES - 64 - root.role.len()) / per_node).min(limits::TREE_NODES - 1);
        for i in 0..full {
            item.id = (i + 2) as u32;
            app.queue(tree, node(surface, &item)).unwrap();
            if i % 32 == 31 {
                app.roundtrip().unwrap();
            }
        }
        commit(&mut app, surface);
        if text == 0 {
            item.id += 1;
            app.queue(tree, node(surface, &item)).unwrap();
        } else {
            let remaining = limits::TREE_BYTES - 64 - root.role.len() - full * per_node;
            app.queue(
                tree,
                Request::Commands {
                    surface,
                    names: "x".repeat(remaining),
                },
            )
            .unwrap();
            commit(&mut app, surface);
            app.queue(
                tree,
                Request::Commands {
                    surface,
                    names: "x".repeat(remaining + 1),
                },
            )
            .unwrap();
        }
        assert!(app.roundtrip().is_err());
        assert_eq!(app.error.unwrap().code, app_tree::error::TOO_LARGE);
    }
}

#[test]
fn only_complete_trees_with_valid_commands_can_be_committed() {
    let compositor = Compositor::start();
    for (commands, code) in [
        (String::new(), app_tree::error::INVALID_TREE),
        ("notes::Open\n\nnotes::Save".into(), app_tree::error::INVALID_TREE),
        ("notes::Open\t".into(), app_tree::error::INVALID_TREE),
        ("x".repeat(limits::TREE_COMMAND_BYTES + 1), app_tree::error::TOO_LARGE),
    ] {
        let mut app = compositor.app();
        let tree = bind(&mut app);
        let surface = ObjectId(app.create_surface().unwrap());
        if !commands.is_empty() {
            app.queue(tree, node(surface, &small_tree()[0])).unwrap();
        }
        app.queue(
            tree,
            Request::Commands {
                surface,
                names: commands,
            },
        )
        .unwrap();
        app.queue(surface.0, wl_surface::Request::Commit).unwrap();
        assert!(app.roundtrip().is_err());
        assert_eq!(app.error.unwrap().code, code);
    }
}

#[test]
fn an_invalid_commit_after_destroy_reports_the_error_on_the_display() {
    let compositor = Compositor::start();
    let mut app = compositor.app();
    let tree = bind(&mut app);
    let surface = ObjectId(app.create_surface().unwrap());
    app.queue(tree, Request::Reset { surface }).unwrap();
    app.request(tree, Request::Destroy).unwrap();
    app.roundtrip().unwrap();
    app.queue(surface.0, wl_surface::Request::Commit).unwrap();
    assert!(app.roundtrip().is_err());
    let error = app.error.unwrap();
    assert_eq!((error.object, error.code), (1, wl_display::error::INVALID_METHOD));
}

#[test]
fn a_replacement_tree_belongs_to_the_surface_even_after_the_binding_is_gone() {
    let mut w = world();
    let surface = ObjectId(w.window.surface);
    let tree = bind(&mut w.app);
    stage(&mut w.app, tree, surface);
    commit(&mut w.app, surface);
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let root = TreeNode::new(12, 0, 0, "window", "Another view");
    w.app.queue(tree, Request::Reset { surface }).unwrap();
    w.app.queue(tree, node(surface, &root)).unwrap();
    w.app.request(tree, Request::Destroy).unwrap();
    w.app.roundtrip().unwrap();
    let before = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(before, Duration::ZERO).unwrap()), small_tree());
    commit(&mut w.app, surface);
    let after = w.reader.read(&w.id).unwrap();
    assert_eq!(
        w.reader.take(after, Duration::ZERO).unwrap(),
        [TreeEvent::Node(root), TreeEvent::Done(0)]
    );
    assert!(w.lever.take_bridge_events().unwrap().is_empty());
}

#[test]
fn a_commit_that_unmaps_the_window_ends_the_read_without_showing_its_changes() {
    let mut w = world();
    let surface = ObjectId(w.window.surface);
    let tree = bind(&mut w.app);
    stage(&mut w.app, tree, surface);
    commit(&mut w.app, surface);
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(read, Duration::ZERO).unwrap()), small_tree());
    let mut hidden = small_tree()[1].clone();
    hidden.name = "Never drawn".into();
    w.app.queue(tree, node(surface, &hidden)).unwrap();
    w.app
        .queue(
            surface.0,
            wl_surface::Request::Attach {
                buffer: None,
                x: 0,
                y: 0,
            },
        )
        .unwrap();
    commit(&mut w.app, surface);
    let events = w.reader.take(read, SHORT).unwrap();
    assert!(matches!(events.as_slice(), [TreeEvent::Refused(_, _)]), "{events:?}");
}

#[test]
fn a_fence_holds_the_committed_tree_apart_from_later_pending_changes() {
    use rustix::event::{EventfdFlags, eventfd};

    let mut w = world();
    let surface = ObjectId(w.window.surface);
    let tree = bind(&mut w.app);
    stage(&mut w.app, tree, surface);
    commit(&mut w.app, surface);
    grant(&w.compositor, &mut w.control, "window", &w.id);
    assert_eq!(
        ask_reply(&mut w.control, &format!(r#"{{"op":"focus_window","id":"{}"}}"#, w.id)),
        r#"{"reply":"ok"}"#
    );
    let read = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(read, Duration::ZERO).unwrap()), small_tree());
    let fence = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap();
    let trigger = fence.try_clone().unwrap();
    assert!(
        w.compositor
            .with(move |state| state.hold_focused_commit_for_test(fence))
    );
    let mut held = small_tree()[1].clone();
    held.name = "First".into();
    w.app.request(tree, node(surface, &held)).unwrap();
    commit(&mut w.app, surface);
    w.app.request(tree, Request::Focus { surface, id: 2 }).unwrap();
    commit(&mut w.app, surface);
    let mut pending = held.clone();
    pending.name = "Second".into();
    w.app.request(tree, node(surface, &pending)).unwrap();
    w.app.roundtrip().unwrap();
    assert!(w.reader.take(read, Duration::ZERO).unwrap().is_empty());
    rustix::io::write(&trigger, &1u64.to_ne_bytes()).unwrap();
    assert_eq!(
        w.reader.take(read, SHORT).unwrap(),
        [TreeEvent::Node(held), TreeEvent::Done(2)]
    );
    commit(&mut w.app, surface);
    assert_eq!(
        w.reader.take(read, Duration::ZERO).unwrap(),
        [TreeEvent::Node(pending), TreeEvent::Done(2)]
    );
}

/// The camera's preview, a result card and the recording's own layers are kept
/// from a thread's picture of a display. Their controls are no more to be had,
/// whichever ID a thread asks for, though the shell were to give them.
#[test]
fn no_share_gives_a_thread_the_controls_of_a_layer() {
    use fulcrum_wire::protocol::wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::keyboard_interactivity::NONE;
    let mut w = world();
    let tree = bind(&mut w.app);
    let window = ObjectId(w.window.surface);
    stage(&mut w.app, tree, window);
    commit(&mut w.app, window);
    let mut shell = w.compositor.shell();
    let tree = bind(&mut shell);
    for namespace in [
        "crowbaros-recording-camera",
        "crowbaros-recording-mark",
        "crowbaros-recording-floating-mark",
        "crowbaros-recording-menu",
        "crowbaros-recording-countdown",
        "crowbaros-capture-notice",
        "crowbaros-capture-pins",
    ] {
        let request = LayerRequest {
            layer: OVERLAY,
            namespace,
            size: (80, 80),
            anchor: TOP,
            exclusive_zone: 0,
            keyboard: NONE,
        };
        let layer = shell.open_layer(request, 0xffc8_6410).unwrap();
        stage(&mut shell, tree, ObjectId(layer.surface));
        commit(&mut shell, ObjectId(layer.surface));
    }
    for kind in ["display", "use_display"] {
        grant(&w.compositor, &mut w.control, kind, "TEST-1");
    }
    let mut given = Vec::new();
    for number in 0..64 {
        let id = format!("0x{number:x}");
        let read = w.reader.read(&id).unwrap();
        let events = w.reader.take(read, Duration::ZERO).unwrap();
        if nodes(&events).is_empty() {
            assert!(refusal(&events).is_some(), "{id}: {events:?}");
        } else {
            given.push(id);
        }
    }
    assert_eq!(given, [w.id.clone()]);
}
