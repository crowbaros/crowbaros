//! The tree of a window's controls (ADR 0047, #530): what Lever's bridge is
//! asked for and gives on Lever's own connection, and a thread's reads of it
//! on its socket, held to the shares and the lock, and bounded.

use std::time::Duration;

use crate::common::{
    Compositor,
    capture::LeverWayland,
    control::Control,
    trees::{BridgeEvent, TreeEvent, TreeNode, TreeReader, UpdateOutcome, nodes, refusal},
};
use crowbar_compositor::{InputSource, agent::AGENT_NAMESPACE, limits};
use crowbar_probe::LayerRequest;
use fulcrum_wire::protocol::{
    crowbar_agent_v1::{crowbar_agent_tree_update_v1, crowbar_agent_tree_v1},
    wlr_layer_shell_unstable_v1::zwlr_layer_surface_v1::{
        anchor::{RIGHT, TOP},
        keyboard_interactivity::ON_DEMAND,
    },
    xdg_shell::xdg_toplevel,
};

use super::agent_socket::ask_reply;

const OVERLAY: u32 = 3;
const SHORT: Duration = Duration::from_millis(300);
const THREAD: &str = "t-tree";

fn open_drawer(compositor: &Compositor, control: &mut Control) -> crowbar_probe::Client {
    let mut shell = compositor.shell();
    shell.listen_to_keyboard().unwrap();
    let _drawer = shell
        .open_layer(
            LayerRequest {
                layer: OVERLAY,
                namespace: AGENT_NAMESPACE,
                size: (400, 300),
                anchor: TOP | RIGHT,
                exclusive_zone: 0,
                keyboard: ON_DEMAND,
            },
            0xff10_1018,
        )
        .unwrap();
    assert_eq!(ask_reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    shell.roundtrip().unwrap();
    shell
}

fn human_key(compositor: &Compositor) {
    compositor.with(|state| {
        state.handle_key_from(InputSource::Human, 28, true, 1);
        state.handle_key_from(InputSource::Human, 28, false, 2);
    });
}

fn grant(compositor: &Compositor, control: &mut Control, kind: &str, target: &str) {
    // A window that opened since may have taken the keyboard from the drawer.
    assert_eq!(ask_reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    human_key(compositor);
    assert_eq!(
        ask_reply(
            control,
            &format!(
                r#"{{"op":"grant_share","thread":"{THREAD}","kind":"{kind}","scope":"allowance","target":"{target}"}}"#
            )
        ),
        r#"{"reply":"ok"}"#
    );
}

fn revoke(control: &mut Control, kind: &str, target: &str) {
    assert_eq!(
        ask_reply(
            control,
            &format!(r#"{{"op":"revoke_share","thread":"{THREAD}","kind":"{kind}","target":"{target}"}}"#)
        ),
        r#"{"reply":"ok"}"#
    );
}

/// A small tree: a window with a button and a text field.
fn small_tree() -> Vec<TreeNode> {
    let mut window = TreeNode::new(1, 0, 0, "window", "Notes");
    window.rect = (0, 0, 300, 200);
    let mut button = TreeNode::new(2, 1, 0, "button", "Save");
    button.rect = (30, 79, 120, 34);
    button.states = crowbar_agent_tree_v1::state::FOCUSABLE;
    button.actions = crowbar_agent_tree_v1::action::CLICK | crowbar_agent_tree_v1::action::FOCUS;
    let mut field = TreeNode::new(3, 1, 1, "text_input", "Title");
    field.value = "typed text".into();
    field.rect = (30, 119, 240, 34);
    field.states = crowbar_agent_tree_v1::state::EDITABLE | crowbar_agent_tree_v1::state::FOCUSED;
    field.actions = crowbar_agent_tree_v1::action::SET_VALUE;
    vec![window, button, field]
}

struct World {
    compositor: Compositor,
    control: Control,
    lever: LeverWayland,
    reader: TreeReader,
    _drawer: crowbar_probe::Client,
    app: crowbar_probe::Client,
    id: String,
}

/// One app window, Lever with its bridge bound, a thread with a socket, and
/// a reader on it.
fn world() -> World {
    let compositor = Compositor::start();
    let mut control = Control::connect(&compositor);
    let mut lever = compositor.lever_wayland();
    lever.bind_tree_bridge().unwrap();
    let mut app = compositor.app();
    app.open_toplevel("Notes", "org.example.Notes", (300, 200), 0xffee_3322)
        .unwrap();
    app.roundtrip().unwrap();
    let drawer = open_drawer(&compositor, &mut control);
    let id = lever
        .desktop_context()
        .unwrap()
        .window_by_title("Notes")
        .expect("the window")
        .id
        .clone();
    let socket = lever.create_thread_socket(THREAD).expect("thread socket");
    let reader = TreeReader::connect(&socket.path).unwrap();
    World {
        compositor,
        control,
        lever,
        reader,
        _drawer: drawer,
        app,
        id,
    }
}

fn watched(events: &[BridgeEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            BridgeEvent::Watch { window_id, .. } => Some(window_id.as_str()),
            _ => None,
        })
        .collect()
}

fn unwatched(events: &[BridgeEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            BridgeEvent::Unwatch { window_id } => Some(window_id.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_read_under_a_window_share_is_given_the_tree_and_then_each_change() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    // Nothing is watched before a thread reads.
    assert!(w.lever.take_bridge_events().unwrap().is_empty());

    let read = w.reader.read(&w.id).unwrap();
    let events = w.lever.take_bridge_events().unwrap();
    let [
        BridgeEvent::Watch {
            window_id,
            pid,
            title,
            geometry,
            surface,
        },
    ] = events.as_slice()
    else {
        panic!("one watch: {events:?}");
    };
    assert_eq!(window_id, &w.id);
    // The process that owns the window: this test's, whose thread runs the app.
    assert_eq!(*pid, std::process::id());
    assert_eq!(title, "Notes");
    assert_eq!(*geometry, (0, 0, 300, 200));
    assert_eq!(*surface, (300, 200));
    // The reader waits until the bridge gives the tree.
    assert!(w.reader.take(read, SHORT).unwrap().is_empty());

    assert_eq!(
        w.lever.give_tree(&w.id, &small_tree(), &[], 3).unwrap(),
        UpdateOutcome::Applied(3)
    );
    let events = w.reader.take(read, SHORT).unwrap();
    assert_eq!(
        nodes(&events),
        small_tree(),
        "the whole tree, root first, with each node's acts and place"
    );
    assert_eq!(events.last(), Some(&TreeEvent::Done(3)));

    // A change: the button is renamed and disabled, the field goes.
    let mut button = small_tree()[1].clone();
    button.name = "Save as".into();
    button.states |= crowbar_agent_tree_v1::state::DISABLED;
    assert_eq!(
        w.lever.give_tree(&w.id, &[button.clone()], &[3], 2).unwrap(),
        UpdateOutcome::Applied(2)
    );
    let events = w.reader.take(read, SHORT).unwrap();
    assert_eq!(
        events,
        vec![TreeEvent::Removed(3), TreeEvent::Node(button), TreeEvent::Done(2)]
    );

    // A second reader is given the tree as it is now.
    let again = w.reader.read(&w.id).unwrap();
    let events = w.reader.take(again, SHORT).unwrap();
    assert_eq!(nodes(&events).iter().map(|n| n.id).collect::<Vec<_>>(), vec![1, 2]);
    // The window was already watched: the bridge is not asked again.
    assert!(watched(&w.lever.take_bridge_events().unwrap()).is_empty());
}

#[test]
fn a_read_is_refused_without_a_share_or_while_locked_and_a_lock_ends_one() {
    let mut w = world();
    let read = w.reader.read(&w.id).unwrap();
    let (reason, message) = refusal(&w.reader.take(read, SHORT).unwrap()).expect("refused");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::NOT_SHARED, "{message}");
    // Nothing was asked of the bridge for a window no share lets it see.
    assert!(w.lever.take_bridge_events().unwrap().is_empty());

    let missing = w.reader.read("0xfffff").unwrap();
    let (reason, _) = refusal(&w.reader.take(missing, SHORT).unwrap()).expect("refused");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::NOT_FOUND);
    let garbled = w.reader.read("Notes").unwrap();
    let (reason, _) = refusal(&w.reader.take(garbled, SHORT).unwrap()).expect("refused");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::INVALID_REQUEST);

    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    assert!(refusal(&w.reader.take(read, SHORT).unwrap()).is_none());
    w.lever.take_bridge_events().unwrap();

    assert_eq!(ask_reply(&mut w.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let (reason, _) = refusal(&w.reader.take(read, SHORT).unwrap()).expect("the lock ends the read");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::LOCKED);
    assert_eq!(unwatched(&w.lever.take_bridge_events().unwrap()), vec![w.id.as_str()]);
    let locked = w.reader.read(&w.id).unwrap();
    let (reason, _) = refusal(&w.reader.take(locked, SHORT).unwrap()).expect("refused");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::LOCKED);
    // A change for a window Fulcrum no longer watches is refused.
    assert_eq!(
        w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap(),
        UpdateOutcome::Refused(
            crowbar_agent_tree_update_v1::reason::NOT_WATCHED,
            "Fulcrum is not watching that window".into()
        )
    );
}

#[test]
fn ending_the_share_or_closing_the_window_ends_the_read_and_drops_the_tree() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();
    w.lever.take_bridge_events().unwrap();

    revoke(&mut w.control, "window", &w.id);
    let (reason, _) = refusal(&w.reader.take(read, SHORT).unwrap()).expect("ended");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::NOT_SHARED);
    assert_eq!(unwatched(&w.lever.take_bridge_events().unwrap()), vec![w.id.as_str()]);

    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    // The tree was dropped: the bridge is asked again.
    assert_eq!(watched(&w.lever.take_bridge_events().unwrap()), vec![w.id.as_str()]);
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();

    drop(w.app);
    let (reason, _) = refusal(&w.reader.take(read, Duration::from_secs(2)).unwrap()).expect("ended");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::NOT_FOUND);
    assert_eq!(unwatched(&w.lever.take_bridge_events().unwrap()), vec![w.id.as_str()]);
}

#[test]
fn a_use_share_and_yolo_mode_while_unlocked_cover_the_tree() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    assert_eq!(nodes(&w.reader.take(read, SHORT).unwrap()).len(), 3);
    revoke(&mut w.control, "use_window", &w.id);
    assert!(refusal(&w.reader.take(read, SHORT).unwrap()).is_some());

    w.compositor.with(|state| state.set_yolo_mode(true));
    let read = w.reader.read(&w.id).unwrap();
    w.lever.take_bridge_events().unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    assert_eq!(nodes(&w.reader.take(read, SHORT).unwrap()).len(), 3);
    // YOLO mode never reaches past the lock.
    assert_eq!(ask_reply(&mut w.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    let (reason, _) = refusal(&w.reader.take(read, SHORT).unwrap()).expect("ended");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::LOCKED);
    w.compositor.with(|state| state.set_yolo_mode(false));
}

#[test]
fn a_tree_past_its_bound_or_malformed_is_refused_and_the_tree_is_kept() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();

    let too_large = crowbar_agent_tree_update_v1::reason::TOO_LARGE;
    let invalid = crowbar_agent_tree_update_v1::reason::INVALID_REQUEST;
    // One node too many.
    let mut many = vec![TreeNode::new(1, 0, 0, "window", "Notes")];
    many.extend((2..=limits::TREE_NODES as u32 + 1).map(|id| TreeNode::new(id, 1, id, "button", "")));
    assert!(matches!(w.lever.give_tree(&w.id, &many, &[], 0).unwrap(), UpdateOutcome::Refused(r, _) if r == too_large));
    // Within the count, past the bytes.
    let mut wide = vec![TreeNode::new(1, 0, 0, "window", "Notes")];
    wide.extend((2..=600u32).map(|id| {
        let mut node = TreeNode::new(id, 1, id, "paragraph", "");
        node.value = "x".repeat(limits::TREE_VALUE_BYTES);
        node
    }));
    assert!(matches!(w.lever.give_tree(&w.id, &wide, &[], 0).unwrap(), UpdateOutcome::Refused(r, _) if r == too_large));
    let mut long = TreeNode::new(2, 1, 0, "button", "");
    long.name = "x".repeat(limits::TREE_NAME_BYTES + 1);
    assert!(
        matches!(w.lever.give_tree(&w.id, &[long], &[], 0).unwrap(), UpdateOutcome::Refused(r, _) if r == too_large)
    );
    let bad_role = TreeNode::new(2, 1, 0, "push button", "Save");
    assert!(
        matches!(w.lever.give_tree(&w.id, &[bad_role], &[], 0).unwrap(), UpdateOutcome::Refused(r, _) if r == invalid)
    );
    let second_root = TreeNode::new(9, 0, 0, "window", "Other");
    assert!(
        matches!(w.lever.give_tree(&w.id, &[second_root], &[], 0).unwrap(), UpdateOutcome::Refused(r, _) if r == invalid)
    );

    // Each was refused whole: the reader heard nothing, and a new one is
    // given the tree as it was.
    assert!(w.reader.take(read, SHORT).unwrap().is_empty());
    let again = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(again, SHORT).unwrap()), small_tree());

    // A node whose parent went goes with it, and the reader hears both.
    let mut deeper = TreeNode::new(4, 2, 0, "image", "icon");
    deeper.rect = (32, 80, 16, 16);
    w.lever.give_tree(&w.id, &[deeper], &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();
    assert_eq!(
        w.lever.give_tree(&w.id, &[], &[2], 0).unwrap(),
        UpdateOutcome::Applied(2)
    );
    let events = w.reader.take(read, SHORT).unwrap();
    assert!(
        events.contains(&TreeEvent::Removed(2)) && events.contains(&TreeEvent::Removed(4)),
        "{events:?}"
    );
}

#[test]
fn the_bridge_hears_each_windows_process_title_and_geometry_and_their_changes() {
    let mut w = world();
    // A second window of the same process.
    let second = w
        .app
        .open_toplevel("Notes", "org.example.Notes", (200, 150), 0xff22_cc44)
        .unwrap();
    w.app.roundtrip().unwrap();
    let ids: Vec<String> = w
        .lever
        .desktop_context()
        .unwrap()
        .windows
        .keys()
        .filter(|id| **id != w.id)
        .cloned()
        .collect();
    let second_id = ids[0].clone();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    grant(&w.compositor, &mut w.control, "window", &second_id);
    w.reader.read(&w.id).unwrap();
    w.reader.read(&second_id).unwrap();
    let events = w.lever.take_bridge_events().unwrap();
    let watches: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            BridgeEvent::Watch {
                window_id,
                pid,
                title,
                geometry,
                ..
            } => Some((window_id.clone(), *pid, title.clone(), *geometry)),
            _ => None,
        })
        .collect();
    // One process, one title, two sizes: what the bridge matches a tree by.
    assert_eq!(
        watches,
        vec![
            (w.id.clone(), std::process::id(), "Notes".to_string(), (0, 0, 300, 200)),
            (
                second_id.clone(),
                std::process::id(),
                "Notes".to_string(),
                (0, 0, 200, 150)
            ),
        ]
    );

    // A new title is told again.
    w.app
        .request(
            second.toplevel,
            xdg_toplevel::Request::SetTitle {
                title: "Notes — draft".into(),
            },
        )
        .unwrap();
    w.app.roundtrip().unwrap();
    let events = w.lever.take_bridge_events().unwrap();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BridgeEvent::Watch { window_id, title, .. }
            if *window_id == second_id && title == "Notes — draft")),
        "{events:?}"
    );
}

#[test]
fn with_no_bridge_or_no_tree_a_read_is_unavailable_with_the_reason() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever
        .tree_unavailable(&w.id, "the window's app is not on the accessibility bus")
        .unwrap();
    let (reason, message) = refusal(&w.reader.take(read, SHORT).unwrap()).expect("refused");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::UNAVAILABLE);
    assert_eq!(message, "the window's app is not on the accessibility bus");
    // Still watched: a read now is told the same at once.
    let again = w.reader.read(&w.id).unwrap();
    assert_eq!(
        refusal(&w.reader.take(again, SHORT).unwrap()).map(|r| r.0),
        Some(crowbar_agent_tree_v1::reason::UNAVAILABLE)
    );
    // When the app comes onto the bus, the bridge gives its tree.
    let late = w.reader.read(&w.id).unwrap();
    let _ = w.reader.take(late, SHORT).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();

    // Without the bridge, every read is unavailable.
    let live = w.reader.read(&w.id).unwrap();
    w.reader.take(live, SHORT).unwrap();
    w.lever.unbind_tree_bridge().unwrap();
    assert_eq!(
        refusal(&w.reader.take(live, SHORT).unwrap()).map(|r| r.0),
        Some(crowbar_agent_tree_v1::reason::UNAVAILABLE)
    );
    let none = w.reader.read(&w.id).unwrap();
    let (reason, message) = refusal(&w.reader.take(none, SHORT).unwrap()).expect("refused");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::UNAVAILABLE);
    assert!(message.contains("bridge"), "{message}");
}

#[test]
fn a_second_bridge_is_refused() {
    let compositor = Compositor::start();
    let mut lever = compositor.lever_wayland();
    lever.bind_tree_bridge().unwrap();
    assert!(lever.bind_tree_bridge().is_err());
}
