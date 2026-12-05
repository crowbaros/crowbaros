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

fn grant_once(compositor: &Compositor, control: &mut Control, target: &str) {
    assert_eq!(ask_reply(control, r#"{"op":"focus_agent"}"#), r#"{"reply":"ok"}"#);
    human_key(compositor);
    assert_eq!(
        ask_reply(
            control,
            &format!(
                r#"{{"op":"grant_share","thread":"{THREAD}","kind":"window","scope":"once","target":"{target}"}}"#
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
    socket: std::path::PathBuf,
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
    let socket = socket.path;
    World {
        compositor,
        control,
        lever,
        reader,
        _drawer: drawer,
        app,
        id,
        socket,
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
            alike,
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
    assert_eq!(*alike, 1);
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
                alike,
                geometry,
                ..
            } => Some((window_id.clone(), *pid, title.clone(), *alike, *geometry)),
            _ => None,
        })
        .collect();
    // One process, one title, two windows of it titled alike, two sizes:
    // what the bridge matches a tree by.
    assert_eq!(
        watches,
        vec![
            (
                w.id.clone(),
                std::process::id(),
                "Notes".to_string(),
                2,
                (0, 0, 300, 200)
            ),
            (
                second_id.clone(),
                std::process::id(),
                "Notes".to_string(),
                2,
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

#[test]
fn a_reads_first_tree_is_a_take_and_a_one_time_share_allows_one_read() {
    let mut w = world();
    grant_once(&w.compositor, &mut w.control, &w.id);
    let read = w.reader.read(&w.id).unwrap();
    assert!(!w.compositor.with(|s| s.has_active_capture_outline()));
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    let events = w.reader.take(read, SHORT).unwrap();
    // The tree, and then the read ends: the share was for one read.
    assert_eq!(nodes(&events), small_tree());
    let (reason, message) = refusal(&events).expect("the read ends");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::NOT_SHARED, "{message}");
    assert!(
        events.iter().position(|e| matches!(e, TreeEvent::Done(_)))
            < events.iter().position(|e| matches!(e, TreeEvent::Refused(..)))
    );
    // It was a take: the window's brief outline is drawn.
    assert!(w.compositor.with(|s| s.has_active_capture_outline()));
    // And the share is spent: the next read is refused.
    let again = w.reader.read(&w.id).unwrap();
    assert_eq!(
        refusal(&w.reader.take(again, SHORT).unwrap()).map(|r| r.0),
        Some(crowbar_agent_tree_v1::reason::NOT_SHARED)
    );
}

#[test]
fn a_change_committed_in_the_same_turn_as_a_lock_reaches_no_reader() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();
    let mut renamed = small_tree()[1].clone();
    renamed.name = "Secret after the lock".into();
    // Hold the compositor's loop while the lock and then the change arrive,
    // so that it takes both in one turn, the lock first.
    let compositor = &w.compositor;
    let control = &mut w.control;
    let lever = &mut w.lever;
    let id = w.id.clone();
    let outcome = std::thread::scope(|scope| {
        let pause = scope.spawn(|| compositor.with(|_| std::thread::sleep(Duration::from_millis(400))));
        std::thread::sleep(Duration::from_millis(50));
        let lock = scope.spawn(move || ask_reply(control, r#"{"op":"lock"}"#));
        std::thread::sleep(Duration::from_millis(100));
        let outcome = lever.give_tree(&id, &[renamed], &[], 0).unwrap();
        pause.join().unwrap();
        assert_eq!(lock.join().unwrap(), r#"{"reply":"ok"}"#);
        outcome
    });
    assert!(
        matches!(outcome, UpdateOutcome::Refused(r, _) if r == crowbar_agent_tree_update_v1::reason::NOT_WATCHED),
        "{outcome:?}"
    );
    let events = w.reader.take(read, SHORT).unwrap();
    assert!(
        nodes(&events).is_empty(),
        "a change reached a reader after the lock: {events:?}"
    );
    assert_eq!(
        refusal(&events).map(|r| r.0),
        Some(crowbar_agent_tree_v1::reason::LOCKED)
    );
}

#[test]
fn a_window_no_one_reads_is_dropped_after_a_while_and_read_again_on_the_next_read() {
    let mut w = world();
    w.compositor
        .with(|s| s.set_tree_timeouts_for_test(Duration::from_secs(5), Duration::from_millis(200)));
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();
    w.lever.take_bridge_events().unwrap();
    // Reading again while another reads keeps it.
    let second = w.reader.read(&w.id).unwrap();
    w.reader.stop(read).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert!(unwatched(&w.lever.take_bridge_events().unwrap()).is_empty());
    w.reader.stop(second).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(unwatched(&w.lever.take_bridge_events().unwrap()), vec![w.id.as_str()]);
    let id = w.id.clone();
    assert!(!w.compositor.with(move |s| s.tree_is_watched(&id)));
    w.reader.read(&w.id).unwrap();
    assert_eq!(watched(&w.lever.take_bridge_events().unwrap()), vec![w.id.as_str()]);
}

#[test]
fn a_replacing_change_is_the_whole_tree_and_removed_names_one_node() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    // root 1 -> A 2 -> B 3 -> C 4
    let tree = vec![
        TreeNode::new(1, 0, 0, "window", "Notes"),
        TreeNode::new(2, 1, 0, "group", "A"),
        TreeNode::new(3, 2, 0, "group", "B"),
        TreeNode::new(4, 3, 0, "button", "C"),
    ];
    w.lever.give_tree(&w.id, &tree, &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();
    // A goes, and B moves to the root, taking C with it.
    let moved = TreeNode::new(3, 1, 0, "group", "B");
    assert_eq!(
        w.lever.give_tree(&w.id, std::slice::from_ref(&moved), &[2], 0).unwrap(),
        UpdateOutcome::Applied(3)
    );
    let events = w.reader.take(read, SHORT).unwrap();
    assert_eq!(
        events,
        vec![TreeEvent::Removed(2), TreeEvent::Node(moved), TreeEvent::Done(0)]
    );

    // The whole tree again, after the bridge lost track: what it leaves out goes.
    let whole = vec![
        TreeNode::new(1, 0, 0, "window", "Notes"),
        TreeNode::new(7, 1, 0, "button", "Save"),
    ];
    assert_eq!(
        w.lever.give_tree_with(&w.id, &whole, &[], 0, true).unwrap(),
        UpdateOutcome::Applied(2)
    );
    let events = w.reader.take(read, SHORT).unwrap();
    let mut removed: Vec<u32> = events
        .iter()
        .filter_map(|e| match e {
            TreeEvent::Removed(id) => Some(*id),
            _ => None,
        })
        .collect();
    removed.sort_unstable();
    assert_eq!(removed, vec![3, 4]);
    let again = w.reader.read(&w.id).unwrap();
    assert_eq!(nodes(&w.reader.take(again, SHORT).unwrap()), whole);
}

#[test]
fn reads_are_capped_and_a_tree_that_does_not_come_is_said_so() {
    let mut w = world();
    w.compositor
        .with(|s| s.set_tree_timeouts_for_test(Duration::from_millis(200), Duration::from_secs(30)));
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let reads: Vec<u32> = (0..limits::CLIENT_TREE_READS)
        .map(|_| w.reader.read(&w.id).unwrap())
        .collect();
    let over = w.reader.read(&w.id).unwrap();
    assert_eq!(
        refusal(&w.reader.take(over, SHORT).unwrap()).map(|r| r.0),
        Some(crowbar_agent_tree_v1::reason::BUSY)
    );
    // No tree came in time: each waiting read is told.
    let (reason, message) = refusal(&w.reader.take(reads[0], Duration::from_secs(2)).unwrap()).expect("refused");
    assert_eq!(reason, crowbar_agent_tree_v1::reason::UNAVAILABLE);
    assert!(message.contains("in time"), "{message}");
}

#[test]
fn a_one_time_share_left_behind_keeps_no_read_going_once_its_lasting_share_ends() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "use_window", &w.id);
    grant_once(&w.compositor, &mut w.control, &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    assert_eq!(nodes(&w.reader.take(read, SHORT).unwrap()).len(), 3);
    // The use share ends; a one-time share for the window is left.
    revoke(&mut w.control, "use_window", &w.id);
    let mut renamed = small_tree()[1].clone();
    renamed.name = "Secret after the share".into();
    let _ = w.lever.give_tree(&w.id, &[renamed], &[], 0).unwrap();
    let events = w.reader.take(read, SHORT).unwrap();
    assert!(nodes(&events).is_empty(), "{events:?}");
    assert_eq!(
        refusal(&events).map(|r| r.0),
        Some(crowbar_agent_tree_v1::reason::NOT_SHARED)
    );
}

#[test]
fn changes_the_bridge_left_open_for_a_window_never_block_its_next() {
    let mut w = world();
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    let root = small_tree()[0].clone();
    let first = w.lever.abandon_tree_update(&w.id, &root).unwrap();
    for _ in 0..(limits::CLIENT_TREE_UPDATES + 2) {
        w.lever.abandon_tree_update(&w.id, &root).unwrap();
    }
    assert_eq!(
        w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap(),
        UpdateOutcome::Applied(3)
    );
    assert_eq!(nodes(&w.reader.take(read, SHORT).unwrap()).len(), 3);
    // A superseded change still gets its answer, once: it is refused.
    assert!(matches!(
        w.lever.commit_tree_update(first).unwrap(),
        UpdateOutcome::Refused(r, m) if r == crowbar_agent_tree_update_v1::reason::NOT_WATCHED && m.contains("superseded")
    ));
}

#[test]
fn a_change_begun_for_a_window_no_longer_watched_is_never_applied_to_a_new_watch() {
    let mut w = world();
    w.compositor
        .with(|s| s.set_tree_timeouts_for_test(Duration::from_secs(5), Duration::from_millis(100)));
    grant(&w.compositor, &mut w.control, "window", &w.id);
    let read = w.reader.read(&w.id).unwrap();
    w.lever.give_tree(&w.id, &small_tree(), &[], 0).unwrap();
    w.reader.take(read, SHORT).unwrap();
    // A change left open, then the window goes unwatched, and a late change
    // is begun for it.
    let mut stale = small_tree()[1].clone();
    stale.name = "Stale".into();
    let open = w.lever.abandon_tree_update(&w.id, &stale).unwrap();
    w.reader.stop(read).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let id = w.id.clone();
    assert!(!w.compositor.with(move |s| s.tree_is_watched(&id)));
    let late = w.lever.abandon_tree_update(&w.id, &stale).unwrap();
    // Watched again: neither is applied to the new tree.
    let again = w.reader.read(&w.id).unwrap();
    for update in [open, late] {
        assert!(matches!(
            w.lever.commit_tree_update(update).unwrap(),
            UpdateOutcome::Refused(r, _) if r == crowbar_agent_tree_update_v1::reason::NOT_WATCHED
        ));
    }
    w.lever.give_tree_with(&w.id, &small_tree(), &[], 0, true).unwrap();
    let tree = nodes(&w.reader.take(again, SHORT).unwrap());
    assert!(tree.iter().all(|n| n.name != "Stale"), "{tree:?}");
}

#[test]
fn a_threads_own_window_is_read_with_no_share_and_while_locked_with_no_take() {
    let mut w = world();
    // A window the thread opened, on its own socket.
    let mut own = crate::common::connect(&w.socket).unwrap();
    let _window = own
        .open_toplevel("Agent page", "org.example.Page", (300, 200), 0xff33_6699)
        .unwrap();
    own.roundtrip().unwrap();
    let id = w
        .lever
        .desktop_context()
        .unwrap()
        .window_by_title("Agent page")
        .expect("the thread's window")
        .id
        .clone();
    let read = w.reader.read(&id).unwrap();
    w.lever.give_tree(&id, &small_tree(), &[], 0).unwrap();
    assert_eq!(nodes(&w.reader.take(read, SHORT).unwrap()).len(), 3);
    assert_eq!(ask_reply(&mut w.control, r#"{"op":"lock"}"#), r#"{"reply":"ok"}"#);
    // Locked: still read, and changes still come.
    let mut renamed = small_tree()[1].clone();
    renamed.name = "Saved".into();
    assert_eq!(
        w.lever.give_tree(&id, std::slice::from_ref(&renamed), &[], 0).unwrap(),
        UpdateOutcome::Applied(3)
    );
    let events = w.reader.take(read, SHORT).unwrap();
    assert_eq!(nodes(&events), vec![renamed]);
    assert!(refusal(&events).is_none(), "{events:?}");
    let again = w.reader.read(&id).unwrap();
    assert_eq!(nodes(&w.reader.take(again, SHORT).unwrap()).len(), 3);
    // The person's window is still refused.
    let theirs = w.reader.read(&w.id).unwrap();
    assert_eq!(
        refusal(&w.reader.take(theirs, SHORT).unwrap()).map(|r| r.0),
        Some(crowbar_agent_tree_v1::reason::LOCKED)
    );
}
