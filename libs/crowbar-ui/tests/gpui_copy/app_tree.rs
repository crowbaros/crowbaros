use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    os::unix::net::UnixStream,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use gpui::{
    A11yCallbacks, Bounds, Context, FocusHandle, Role, TestAppContext, Window,
    accesskit::{Action, Node, NodeId, Rect, Toggled, TreeId, TreeInfo, TreeUpdate},
    actions, div, point,
    prelude::*,
    px, size,
};
use gpui_linux::app_tree::{
    Adapter, AppTrees,
    wire::{self, CrowbarAppTreeV1, Limit, State},
};
use proptest::prelude::{ProptestConfig, any, prop, proptest};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::WaylandError,
    delegate_noop,
    protocol::{
        wl_compositor::WlCompositor,
        wl_registry::WlRegistry,
        wl_surface::{self, WlSurface},
    },
};

fn layout() -> (Bounds<gpui::Pixels>, f32) {
    (Bounds::new(point(px(3.), px(4.)), size(px(400.), px(300.))), 2.)
}

struct Client;
delegate_noop!(Client: ignore WlRegistry);
delegate_noop!(Client: ignore WlCompositor);
delegate_noop!(Client: ignore WlSurface);
delegate_noop!(Client: ignore CrowbarAppTreeV1);

#[derive(Default)]
struct ActClient(Vec<(String, u32, u32)>);
delegate_noop!(ActClient: ignore WlRegistry);
delegate_noop!(ActClient: ignore WlCompositor);
delegate_noop!(ActClient: ignore WlSurface);

impl Dispatch<CrowbarAppTreeV1, ()> for ActClient {
    fn event(
        this: &mut Self,
        proxy: &CrowbarAppTreeV1,
        event: wire::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wire::Event::Act {
            surface,
            serial,
            stamp,
            command,
            node,
            action,
        } = event
        else {
            panic!("expected a tree act")
        };
        assert_eq!((surface.id().protocol_id(), serial, stamp), (5, 42, 41));
        this.0.push((command, node, action));
        proxy.finished(serial, 1);
    }
}

#[test]
fn gpuis_wayland_client_reads_and_answers_fulcrums_tree_act_messages() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../compositor/tests/fixtures/tree-acts/");
    let fixture = |name: &str| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        Ok(std::fs::read_to_string(dir.join(format!("app-{name}.hex")))?
            .split_whitespace()
            .map(|s| u8::from_str_radix(s, 16))
            .collect::<Result<Vec<_>, _>>()?)
    };
    let (client, mut peer) = UnixStream::pair()?;
    peer.set_read_timeout(Some(Duration::from_secs(3)))?;
    let connection = Connection::from_socket(client)?;
    let mut queue = connection.new_event_queue::<ActClient>();
    let qh = queue.handle();
    let registry = connection.display().get_registry(&qh, ());
    let compositor: WlCompositor = registry.bind(1, 1, &qh, ());
    let tree: CrowbarAppTreeV1 = registry.bind(2, 2, &qh, ());
    let surface = compositor.create_surface(&qh, ());
    assert_eq!((tree.id().protocol_id(), surface.id().protocol_id()), (4, 5));
    tree.offer(&surface, 41);
    connection.flush()?;
    loop {
        let mut header = [0u8; 8];
        peer.read_exact(&mut header)?;
        let mut fields = header.as_slice();
        let object = word(&mut fields);
        let mut data = header.to_vec();
        data.resize((word(&mut fields) >> 16) as usize, 0);
        peer.read_exact(&mut data[8..])?;
        if object == 4 {
            assert_eq!(data, fixture("offer")?);
            break;
        }
    }
    let mut state = ActClient::default();
    for name in ["command", "control"] {
        peer.write_all(&fixture(name)?)?;
        connection
            .prepare_read()
            .ok_or("a tree event is already queued")?
            .read()?;
        assert_eq!(queue.dispatch_pending(&mut state)?, 1);
        connection.flush()?;
        let expected = fixture("finished")?;
        let mut reply = vec![0; expected.len()];
        peer.read_exact(&mut reply)?;
        assert_eq!(reply, expected);
    }
    assert_eq!(
        state.0,
        [
            ("notes::Save".into(), 0, 0),
            (String::new(), 17, wire::Action::Click.bits())
        ]
    );
    Ok(())
}

#[derive(Debug, PartialEq)]
struct Control {
    id: u32,
    parent: u32,
    index: u32,
    role: String,
    name: String,
    value: String,
    states: State,
    actions: wire::Action,
    rect: [i32; 4],
}

#[derive(Debug, PartialEq)]
enum Change {
    Offer(u32),
    Node(Control),
    Removed(u32),
    Focus(u32),
    Commands(String),
}

fn word(bytes: &mut &[u8]) -> u32 {
    let mut word = [0; 4];
    bytes
        .read_exact(&mut word)
        .unwrap_or_else(|e| panic!("incomplete Wayland word: {e}"));
    u32::from_ne_bytes(word)
}

fn string(bytes: &mut &[u8]) -> String {
    let len = word(bytes) as usize;
    assert_ne!(len, 0, "null string");
    let field = bytes
        .split_off(..len.next_multiple_of(4))
        .unwrap_or_else(|| panic!("incomplete {len}-byte string"));
    assert_eq!(field[len - 1], 0);
    String::from_utf8(field[..len - 1].to_vec()).unwrap_or_else(|e| panic!("invalid Wayland text: {e}"))
}

fn change(opcode: u16, mut body: &[u8], surface: u32) -> Change {
    assert_eq!(word(&mut body), surface);
    let change = match opcode {
        wire::REQ_NODE_OPCODE => Change::Node(Control {
            id: word(&mut body),
            parent: word(&mut body),
            index: word(&mut body),
            role: string(&mut body),
            name: string(&mut body),
            value: string(&mut body),
            states: State::from_bits(word(&mut body)).unwrap_or_else(|| panic!("unknown state bits")),
            actions: wire::Action::from_bits(word(&mut body)).unwrap_or_else(|| panic!("unknown act bits")),
            rect: std::array::from_fn(|_| word(&mut body) as i32),
        }),
        wire::REQ_REMOVE_OPCODE => Change::Removed(word(&mut body)),
        wire::REQ_FOCUS_OPCODE => Change::Focus(word(&mut body)),
        wire::REQ_COMMANDS_OPCODE => Change::Commands(string(&mut body)),
        wire::REQ_OFFER_OPCODE => Change::Offer(word(&mut body)),
        _ => panic!("unexpected tree request {opcode}"),
    };
    assert!(body.is_empty());
    change
}

struct Wire {
    connection: Connection,
    surface: WlSurface,
    trees: Rc<AppTrees>,
    frames: Receiver<Vec<Change>>,
}

impl Wire {
    fn new() -> Self {
        Self::version(1)
    }

    fn version(version: u32) -> Self {
        let (client, mut peer) = UnixStream::pair().unwrap_or_else(|e| panic!("Wayland socket pair: {e}"));
        let connection = Connection::from_socket(client).unwrap_or_else(|e| panic!("connecting the test client: {e}"));
        let queue = connection.new_event_queue::<Client>();
        let qh = queue.handle();
        let registry = connection.display().get_registry(&qh, ());
        let compositor: WlCompositor = registry.bind(1, 1, &qh, ());
        let tree: CrowbarAppTreeV1 = registry.bind(2, version, &qh, ());
        let surface = compositor.create_surface(&qh, ());
        let proxy = tree.id().protocol_id();
        let id = surface.id().protocol_id();
        let (tx, frames) = mpsc::channel();
        std::thread::spawn(move || {
            let mut frame = Vec::new();
            let mut header = [0; 8];
            while peer.read_exact(&mut header).is_ok() {
                let mut fields = header.as_slice();
                let object = word(&mut fields);
                let encoded = word(&mut fields);
                let opcode = encoded as u16;
                let mut body = vec![0; (encoded >> 16) as usize - 8];
                peer.read_exact(&mut body)
                    .unwrap_or_else(|e| panic!("incomplete Wayland request: {e}"));
                if object == proxy {
                    frame.push(change(opcode, &body, id));
                } else if object == id {
                    assert_eq!(opcode, wl_surface::REQ_COMMIT_OPCODE);
                    if tx.send(std::mem::take(&mut frame)).is_err() {
                        return;
                    }
                }
            }
        });
        Self {
            connection,
            surface,
            trees: AppTrees::new(tree),
            frames,
        }
    }

    fn commit(&self) -> Vec<Change> {
        self.surface.commit();
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Err(error) = self.connection.flush() {
            if !matches!(&error, WaylandError::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock)
                || Instant::now() >= deadline
            {
                panic!("sending a frame: {error}");
            }
            std::thread::yield_now();
        }
        self.frames
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|e| panic!("waiting for a surface commit: {e}"))
    }

    fn present(&self, adapter: &mut Adapter<()>) -> Vec<Change> {
        let (geometry, scale) = layout();
        adapter.before_present(&self.surface, geometry, scale);
        self.commit()
    }

    fn direct(&self) -> Adapter<()> {
        let active = Arc::new(AtomicBool::new(false));
        let adapter = Adapter::new(Some(&self.trees), callbacks(active.clone()), |_| panic!("read the bus"));
        assert!(active.load(Ordering::SeqCst));
        adapter
    }
}

fn callbacks(active: Arc<AtomicBool>) -> A11yCallbacks {
    A11yCallbacks {
        activation: Box::new(move || {
            active.store(true, Ordering::SeqCst);
            None
        }),
        action: Box::new(|_| panic!("acted on a control")),
        deactivation: Box::new(|| panic!("deactivated")),
    }
}

fn stage(adapter: &mut Adapter<()>, update: TreeUpdate, names: Vec<&'static str>) {
    adapter.update(update, &|| names.clone(), |_, _| panic!("sent a tree to the bus"));
}

fn tree(mut nodes: Vec<(NodeId, Node)>) -> TreeUpdate {
    let mut root = Node::new(Role::Window);
    root.set_children(nodes.iter().map(|(id, _)| *id).collect::<Vec<_>>());
    nodes.push((NodeId(0), root));
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(NodeId(0))),
        tree_id: TreeId::ROOT,
        focus: NodeId(0),
    }
}

fn by_name<'a>(frame: &'a [Change], name: &str) -> &'a Control {
    frame
        .iter()
        .find_map(|change| match change {
            Change::Node(c) if c.name == name => Some(c),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {name:?} in {frame:?}"))
}

actions!(tree_test, [Save, Print, Undo]);

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = tree_test, no_json)]
struct Seek(u8);

struct Notes {
    focus: FocusHandle,
    draft: bool,
}

impl Render for Notes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().on_action(|_: &Print, _, _| panic!("printed")).child(
            div()
                .id("draft")
                .size(px(48.))
                .track_focus(&self.focus)
                .on_action(|_: &Seek, _, _| panic!("sought"))
                .role(Role::Button)
                .aria_label(if self.draft { "Save" } else { "Undo" })
                .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {
                    panic!("a tree act injected a pointer press")
                })
                .on_click(cx.listener(|notes, _, _, cx| {
                    notes.draft = !notes.draft;
                    cx.notify();
                }))
                .when(self.draft, |d| {
                    d.on_action(cx.listener(|notes, _: &Save, _, cx| {
                        notes.draft = false;
                        cx.notify();
                    }))
                })
                .when(!self.draft, |d| d.on_action(|_: &Undo, _, _| panic!("undid"))),
        )
    }
}

#[gpui::test]
fn the_presented_command_and_control_reach_the_same_window_and_stale_acts_do_not(cx: &mut TestAppContext) {
    let wire = Wire::version(2);
    let mut adapter = wire.direct();
    let (notes, window) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Notes { focus, draft: true }
    });
    let first = window.activate_a11y().unwrap();
    stage(&mut adapter, first.clone(), window.last_a11y_commands());
    let frame = wire.present(&mut adapter);
    let save = by_name(&frame, "Save");
    let Some(Change::Offer(stamp)) = frame.last() else {
        panic!("no offer")
    };
    let click = wire::Action::Click.bits();
    assert!(
        adapter
            .action(layout(), *stamp, "tree_test::Undo".into(), 0, 0)
            .is_none()
    );
    assert!(
        adapter
            .action(layout(), *stamp, String::new(), save.id, wire::Action::Expand.bits())
            .is_none()
    );
    assert!(
        adapter
            .action(
                layout(),
                *stamp,
                String::new(),
                save.id,
                click | wire::Action::Focus.bits()
            )
            .is_none()
    );
    let (geometry, _) = layout();
    assert!(
        adapter
            .action((geometry, 1.), *stamp, "tree_test::Save".into(), 0, 0)
            .is_none()
    );
    stage(&mut adapter, first, window.last_a11y_commands());
    assert!(window.update(|w, cx| {
        w.refresh();
        w.dispatch_tree_action(|| adapter.action(layout(), *stamp, "tree_test::Save".into(), 0, 0), cx)
    }));
    window.run_until_parked();
    assert!(!notes.read_with(window, |notes, _| notes.draft));
    stage(
        &mut adapter,
        window.last_a11y_tree_update().unwrap(),
        window.last_a11y_commands(),
    );
    assert!(
        adapter
            .action(layout(), *stamp, String::new(), save.id, click)
            .is_none()
    );
    let next = wire.present(&mut adapter);
    let Some(Change::Offer(updated)) = next.last() else {
        panic!("no new offer")
    };
    assert_ne!(stamp, updated);
    assert!(
        adapter
            .action(layout(), *stamp, String::new(), save.id, click)
            .is_none()
    );
    assert!(
        adapter
            .action(layout(), *updated, "tree_test::Save".into(), 0, 0)
            .is_none()
    );
    let undo = by_name(&next, "Undo").id;
    assert!(window.update(|w, cx| {
        w.dispatch_tree_action(|| adapter.action(layout(), *updated, String::new(), undo, click), cx)
    }));
    window.run_until_parked();
    assert!(notes.read_with(window, |notes, _| notes.draft));
}

#[gpui::test]
fn only_the_presented_frames_controls_and_commands_reach_the_windows_surface(cx: &mut TestAppContext) {
    let wire = Wire::new();
    let mut adapter = wire.direct();
    let (notes, window) = cx.add_window_view(|window, cx| {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Notes { focus, draft: true }
    });
    let first = window.activate_a11y().unwrap();
    let commands = window.last_a11y_commands();
    assert!(commands.contains(&"tree_test::Save"), "{commands:?}");
    assert!(commands.contains(&"tree_test::Print"), "{commands:?}");
    assert!(!commands.contains(&"tree_test::Seek"), "{commands:?}");
    stage(&mut adapter, first.clone(), commands.clone());
    assert!(wire.commit().is_empty());
    let frame = wire.present(&mut adapter);
    let save = by_name(&frame, "Save");
    assert_eq!(save.role, "button");
    assert!(save.actions.contains(wire::Action::Click | wire::Action::Focus));
    assert!(frame.contains(&Change::Commands(commands.join("\n"))));
    stage(&mut adapter, first, commands);
    assert!(wire.present(&mut adapter).is_empty());

    stage(&mut adapter, tree(vec![]), vec!["skipped"]);
    notes.update(window, |view, cx| {
        view.draft = false;
        cx.notify();
    });
    window.run_until_parked();
    let next = window.last_a11y_tree_update().unwrap();
    let commands = window.last_a11y_commands();
    assert!(commands.contains(&"tree_test::Undo"), "{commands:?}");
    assert!(!commands.contains(&"tree_test::Save"), "{commands:?}");
    stage(&mut adapter, next, commands.clone());
    assert!(wire.commit().is_empty());
    let changed = wire.present(&mut adapter);
    assert_eq!(changed.len(), 2, "{changed:?}");
    assert_eq!(by_name(&changed, "Undo").id, save.id);
    assert!(changed.contains(&Change::Commands(commands.join("\n"))));
}

#[test]
fn the_label_budget_preserves_readable_descendants_and_withholds_unverified_controls() {
    let wire = Wire::version(2);
    let mut adapter = wire.direct();
    let mut first = Node::new(Role::Group);
    first.set_label("a".repeat(300 * 1024));
    let mut second = Node::new(Role::Group);
    second.set_label("b".repeat(300 * 1024));
    second.add_action(Action::Expand);
    second.set_children([NodeId(3)]);
    let mut row = Node::new(Role::Group);
    row.set_label("Row");
    row.add_child_action(Action::Focus);
    row.set_children([NodeId(4)]);
    let mut button = Node::new(Role::Button);
    button.set_label("Keep readable");
    button.set_bounds(Rect::new(26., 48., 146., 98.));
    button.add_action(Action::Click);
    let mut sibling = button.clone();
    sibling.set_label("Independent");
    let mut update = tree(vec![(NodeId(1), first), (NodeId(2), second), (NodeId(5), sibling)]);
    update.nodes.extend([(NodeId(3), row), (NodeId(4), button)]);
    stage(&mut adapter, update, vec![]);
    let frame = wire.present(&mut adapter);
    let child = by_name(&frame, "Keep readable");
    let row = by_name(&frame, "Row");
    let parent = by_name(&frame, &"b".repeat(Limit::NameBytes as usize));
    assert_eq!(child.parent, row.id);
    assert_eq!(row.parent, parent.id);
    assert!(parent.actions.is_empty());
    assert!(child.states.contains(State::Focusable));
    assert!(child.actions.is_empty());
    let Some(Change::Offer(stamp)) = frame.last() else {
        panic!()
    };
    let click = wire::Action::Click.bits();
    assert!(
        adapter
            .action(layout(), *stamp, String::new(), child.id, click)
            .is_none()
    );
    let sibling = by_name(&frame, "Independent");
    assert!(
        adapter
            .action(layout(), *stamp, String::new(), sibling.id, click)
            .is_some()
    );
}

#[test]
fn a_new_suffix_of_a_capped_label_retires_the_presented_control() {
    let wire = Wire::version(2);
    let mut adapter = wire.direct();
    let prefix = "a".repeat(Limit::NameBytes as usize);
    let frame_for = |suffix: &str| {
        let mut button = Node::new(Role::Button);
        button.set_label(format!("{prefix}{suffix}"));
        button.set_bounds(Rect::new(26., 48., 146., 98.));
        button.add_action(Action::Click);
        tree(vec![(NodeId(3), button)])
    };
    stage(&mut adapter, frame_for("A"), vec![]);
    let first = wire.present(&mut adapter);
    let id = by_name(&first, &prefix).id;
    let Some(Change::Offer(stamp)) = first.last() else {
        panic!()
    };
    let click = wire::Action::Click.bits();
    assert!(adapter.action(layout(), *stamp, String::new(), id, click).is_some());
    for suffix in ["B", ""] {
        stage(&mut adapter, frame_for(suffix), vec![]);
        assert!(adapter.action(layout(), *stamp, String::new(), id, click).is_none());
        let changed = wire.present(&mut adapter);
        assert!(matches!(changed.last(), Some(Change::Offer(next)) if *next != *stamp));
        assert!(adapter.action(layout(), *stamp, String::new(), id, click).is_none());
    }
}

#[test]
fn ids_stay_distinct_and_stable_and_only_visible_safe_fields_are_sent() {
    let wire = Wire::new();
    let mut adapter = wire.direct();
    let key = NodeId(1 << 32);
    let mut check = Node::new(Role::CheckBox);
    check.set_label("Remember");
    check.add_action(Action::Click);
    check.set_toggled(Toggled::Mixed);
    check.set_selected(true);
    check.set_bounds(Rect::new(26., 48., 146., 98.));
    let mut password = Node::new(Role::PasswordInput);
    password.set_label("Code");
    password.set_value("omitted");
    password.set_children([NodeId(3)]);
    let mut hidden = Node::new(Role::Group);
    hidden.set_hidden();
    hidden.set_children([NodeId(4)]);
    let mut offscreen = Node::new(Role::Button);
    offscreen.set_label("Outside");
    offscreen.set_bounds(Rect::new(810., 10., 824., 15.));
    let mut update = tree(vec![
        (key, check.clone()),
        (NodeId(1), password),
        (NodeId(2), hidden),
        (NodeId(5), offscreen),
    ]);
    for id in [3, 4] {
        let mut child = Node::new(Role::TextRun);
        child.set_value("omitted");
        update.nodes.push((NodeId(id), child));
    }
    update.focus = key;
    stage(&mut adapter, update, vec!["notes::Open", "bad\nname", ""]);
    let frame = wire.present(&mut adapter);
    let root = by_name(&frame, "");
    let code = by_name(&frame, "Code");
    let remembered = by_name(&frame, "Remember");
    assert_eq!(frame.len(), 5, "{frame:?}");
    assert_eq!(root.rect, [0, 0, 400, 300]);
    assert_ne!(root.id, 0);
    assert_eq!(remembered.parent, root.id);
    assert_ne!(remembered.id, root.id);
    assert_eq!(remembered.role, "check_box");
    assert_eq!(remembered.rect, [10, 20, 60, 25]);
    assert!(
        remembered
            .states
            .contains(State::Focused | State::Mixed | State::Selected)
    );
    assert_eq!(code.value, "");
    assert!(frame.contains(&Change::Focus(remembered.id)));
    assert!(frame.contains(&Change::Commands("notes::Open".into())));
    let mut next = tree(vec![(key, check)]);
    next.focus = key;
    stage(&mut adapter, next, Vec::new());
    let changed = wire.present(&mut adapter);
    assert_eq!(changed, [Change::Removed(code.id), Change::Commands(String::new())]);
}

#[test]
fn clipping_to_a_fractional_window_keeps_every_target_within_the_wire_root() {
    let wire = Wire::new();
    let mut adapter = wire.direct();
    let mut edge = Node::new(Role::Button);
    edge.set_label("Edge");
    edge.set_bounds(Rect::new(390., 289., 410., 305.));
    let mut outside = Node::new(Role::Button);
    outside.set_label("Outside");
    outside.set_bounds(Rect::new(400., 292., 410., 305.));
    stage(
        &mut adapter,
        tree(vec![(NodeId(1), edge), (NodeId(2), outside)]),
        vec![],
    );
    adapter.before_present(
        &wire.surface,
        Bounds::new(point(px(0.), px(0.)), size(px(400.25), px(300.25))),
        1.,
    );
    let frame = wire.commit();
    assert_eq!(by_name(&frame, "").rect, [0, 0, 400, 300]);
    assert_eq!(by_name(&frame, "Edge").rect, [390, 289, 10, 11]);
    assert!(
        !frame
            .iter()
            .any(|c| matches!(c, Change::Node(n) if n.name == "Outside"))
    );
}

#[test]
fn text_runs_leave_room_for_controls_after_a_long_document() {
    let wire = Wire::new();
    let mut adapter = wire.direct();
    let mut field = Node::new(Role::MultilineTextInput);
    field.set_label("Editor");
    field.set_value("é".repeat(1500));
    field.set_children((10..5010).map(NodeId).collect::<Vec<_>>());
    let mut menu = Node::new(Role::Group);
    menu.set_label("Spelling");
    menu.set_children([NodeId(3)]);
    let mut update = tree(vec![(NodeId(1), field), (NodeId(2), menu)]);
    let mut replace = Node::new(Role::Button);
    replace.set_label("Replace");
    replace.add_action(Action::Click);
    update.nodes.push((NodeId(3), replace));
    for key in 10..5010 {
        let mut run = Node::new(Role::TextRun);
        run.set_value("An internal line\n");
        update.nodes.push((NodeId(key), run));
    }
    stage(&mut adapter, update.clone(), vec![]);
    let frame = wire.present(&mut adapter);
    assert_eq!(frame.iter().filter(|c| matches!(c, Change::Node(_))).count(), 4);
    assert_eq!(
        by_name(&frame, "Editor").value,
        "é".repeat(Limit::ValueBytes as usize / 2)
    );
    let button = by_name(&frame, "Replace");
    assert_eq!(button.parent, by_name(&frame, "Spelling").id);
    assert!(button.actions.contains(wire::Action::Click));
    update.nodes.last_mut().unwrap().1.set_value("Another internal line\n");
    stage(&mut adapter, update, vec![]);
    assert!(wire.present(&mut adapter).is_empty());
}

#[test]
fn a_document_without_a_value_gets_one_bounded_visible_excerpt() {
    let wire = Wire::new();
    let mut adapter = wire.direct();
    let mut document = Node::new(Role::Document);
    document.set_label("Preview");
    document.set_children((2..8).map(NodeId).collect::<Vec<_>>());
    let mut update = tree(vec![(NodeId(1), document)]);
    let tail = "é".repeat(Limit::ValueBytes as usize);
    for (id, value) in [
        (2, "First\n"),
        (3, "hidden"),
        (4, "outside"),
        (5, "A\0B"),
        (6, tail.as_str()),
        (7, "end"),
    ] {
        let mut run = Node::new(Role::TextRun);
        run.set_value(value);
        if id == 3 {
            run.set_hidden();
        }
        if id == 4 {
            run.set_bounds(Rect::new(900., 10., 950., 90.));
        }
        update.nodes.push((NodeId(id), run));
    }
    stage(&mut adapter, update, vec![]);
    let frame = wire.present(&mut adapter);
    let value = &by_name(&frame, "Preview").value;
    let prefix = "First\nA\u{fffd}B";
    assert_eq!(
        *value,
        format!(
            "{prefix}{}",
            "é".repeat((Limit::ValueBytes as usize - prefix.len()) / 2)
        )
    );
    assert!(
        !frame
            .iter()
            .any(|c| matches!(c, Change::Node(n) if n.role == "text_run"))
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn applying_the_changes_reconstructs_every_frame_with_live_ids_intact(
        frames in prop::collection::vec((any::<u8>(), any::<u8>(), 0_u8..=8), 1..10)
    ) {
        let wire = Wire::new();
        let mut adapter = wire.direct();
        let mut current: HashMap<u32, Control> = HashMap::new();
        let mut focus = 0;
        for (mask, checked, selected) in frames {
            let mut controls = Vec::new();
            let mut expected = Vec::new();
            for key in 0..8 {
                if mask & (1 << key) == 0 {
                    continue;
                }
                let label = format!("Choice {key}");
                let mut node = Node::new(Role::CheckBox);
                node.set_label(label.clone());
                let on = checked & (1 << key) != 0;
                node.set_toggled(if on { Toggled::True } else { Toggled::False });
                controls.push((NodeId(key + 1), node));
                expected.push((label, on, key + 1 == u64::from(selected)));
            }
            let mut update = tree(controls);
            update.focus = NodeId(u64::from(selected));
            stage(&mut adapter, update, vec![]);
            let previous: HashMap<_, _> = current.values().map(|n| (n.name.clone(), n.id)).collect();
            for change in wire.present(&mut adapter) {
                match change {
                    Change::Node(n) => {
                        if let Some(&id) = previous.get(&n.name) {
                            assert_eq!(n.id, id);
                        }
                        assert_ne!(n.id, 0);
                        assert_ne!(current.get(&n.id), Some(&n));
                        current.insert(n.id, n);
                    }
                    Change::Removed(id) => assert!(current.remove(&id).is_some()),
                    Change::Focus(id) => {
                        assert_ne!(focus, id);
                        focus = id;
                    }
                    Change::Commands(_) | Change::Offer(_) => panic!("no commands or offers"),
                }
            }
            let root = current.values().find(|n| n.parent == 0).unwrap();
            let mut children: Vec<_> = current.values().filter(|n| n.parent == root.id).collect();
            children.sort_by_key(|n| n.index);
            assert_eq!(current.len(), expected.len() + 1);
            assert_eq!(children.len(), expected.len());
            let mut expected_focus = if selected == 0 { root.id } else { 0 };
            for (i, (child, (label, on, active))) in children.iter().zip(expected).enumerate() {
                assert_eq!(child.index as usize, i);
                assert_eq!(child.name, label);
                assert_eq!(child.states.contains(State::Checked), on);
                assert_eq!(child.states.contains(State::Focused), active);
                if active {
                    expected_focus = child.id;
                }
            }
            assert_eq!(focus, expected_focus);
        }
    }
}

#[test]
fn updates_fit_even_when_the_tree_is_full_and_replacements_shrink_after_their_neighbors_grow() {
    let wire = Wire::new();
    let mut adapter = wire.direct();
    let update = |count, swap: bool| {
        let nodes = (1..=count)
            .map(|id| {
                let mut field = Node::new(Role::TextInput);
                field.set_label(format!("Entry {id}"));
                let large = if swap { id != 2 } else { id != 1 };
                field.set_value(if large { "é".repeat(1200) } else { "x\0y".into() });
                (NodeId(id), field)
            })
            .collect();
        tree(nodes)
    };
    let mut full = Vec::new();
    let mut ids = HashSet::new();
    for count in (16..=400).step_by(16) {
        stage(&mut adapter, update(count, false), vec!["notes::Open"]);
        let additions = wire.present(&mut adapter);
        for change in &additions {
            match change {
                Change::Node(node) => assert!(ids.insert(node.id)),
                Change::Commands(_) | Change::Focus(_) => assert_eq!(count, 16),
                Change::Removed(_) | Change::Offer(_) => panic!("unexpected removal or offer"),
            }
        }
        full.extend(additions);
    }
    let large = by_name(&full, "Entry 2");
    let small = by_name(&full, "Entry 1");
    assert_eq!(large.value.len(), Limit::ValueBytes as usize);
    assert_eq!(small.value, "x\u{fffd}y");
    let bytes = full
        .iter()
        .map(|change| match change {
            Change::Node(n) => Limit::NodeOverhead as usize + n.role.len() + n.name.len() + n.value.len(),
            Change::Commands(c) => c.len(),
            _ => 0,
        })
        .sum::<usize>();
    assert!(bytes <= Limit::Bytes as usize && bytes + large.value.len() + 100 > Limit::Bytes as usize);
    stage(&mut adapter, update(400, true), vec!["notes::Open"]);
    let next = wire.present(&mut adapter);
    assert_eq!(next.len(), 2);
    assert!(matches!(&next[0],Change::Node(n) if n.id == large.id && n.value == small.value));
    assert!(matches!(&next[1],Change::Node(n) if n.id == small.id && n.value == large.value));
}

#[test]
fn without_the_global_the_bus_controls_activation_and_gets_the_unmodified_accesskit_tree() {
    let active = Arc::new(AtomicBool::new(false));
    let mut adapter = Adapter::new(None, callbacks(active.clone()), |callbacks| (callbacks, Vec::new()));
    assert!(!active.load(Ordering::SeqCst));
    (adapter.bus_mut().unwrap().0.activation)();
    assert!(active.load(Ordering::SeqCst));
    let update = tree(vec![(NodeId(1), Node::new(Role::TextInput))]);
    adapter.update(update.clone(), &|| panic!("requested commands"), |bus, tree| {
        bus.1.push(tree);
    });
    assert_eq!(adapter.bus_mut().unwrap().1, [update]);
}

#[test]
fn extra_windows_stay_on_the_bus_until_a_surface_slot_is_released() {
    let wire = Wire::new();
    let mut windows: Vec<_> = (0..Limit::Surfaces as usize).map(|_| wire.direct()).collect();
    let mut extra = Adapter::new(Some(&wire.trees), callbacks(Arc::default()), |_| ());
    assert!(extra.bus_mut().is_some());
    windows.pop();
    assert!(wire.direct().bus_mut().is_none());
}
