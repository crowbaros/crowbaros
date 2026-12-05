//! The bridge from the accessibility bus to Fulcrum's trees (ADR 0047, #530).
//!
//! Fulcrum says which windows it wants a tree for, with the process that owns
//! each, its title, and its geometry ([`Watch`]). The bridge finds the
//! window's tree among its process's on the bus, reads it, maps it into
//! AccessKit's vocabulary and the window's own logical coordinates, and gives
//! it to Fulcrum, and then what changed ([`Output`]).
//!
//! The bus knows nothing of Wayland's windows: a tree belongs to a process.
//! Where a process has several windows, the bridge matches by title, and
//! then by size. When that still leaves none, or more than one, it says it
//! cannot tell which tree is the window's, and never guesses.
//!
//! [`BridgeCore`] is written against [`Bus`], so it is tested against a fake
//! bus; [`super::dbus`] is the real one.

use std::collections::{BTreeMap, HashMap, VecDeque};

use super::vocab::{self, AtspiStates};

/// Where a node is on the bus: the app's bus name and the node's path.
pub type NodeKey = (String, String);

/// One node as the bus gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawNode {
    /// AT-SPI's role number.
    pub role: u32,
    pub name: String,
    pub states: AtspiStates,
    /// Its place in the toolkit's window coordinates, when it has a place.
    pub extents: Option<(i32, i32, i32, i32)>,
    /// The acts the bus names for it.
    pub actions: Vec<String>,
    /// Its text, when it has a text interface.
    pub text: Option<String>,
    /// Its number, when it has a value interface.
    pub value: Option<f64>,
    /// Whether its text can be set.
    pub editable_text: bool,
    pub children: Vec<NodeKey>,
}

/// What the bridge reads the bus through.
pub trait Bus {
    /// Each app on the bus: its root, and the process that owns it.
    fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String>;
    /// One node.
    fn node(&mut self, key: &NodeKey) -> Result<RawNode, String>;
}

/// A bus held in memory, as Lever's service tests give the bridge one: no
/// test on a person's machine reads their own accessibility bus.
#[derive(Clone, Debug, Default)]
pub struct StaticBus {
    pub apps: Vec<(NodeKey, u32)>,
    pub nodes: HashMap<NodeKey, RawNode>,
}

impl Bus for StaticBus {
    fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String> {
        Ok(self.apps.clone())
    }

    fn node(&mut self, key: &NodeKey) -> Result<RawNode, String> {
        self.nodes.get(key).cloned().ok_or_else(|| format!("no node {key:?}"))
    }
}

/// What Fulcrum says of a window it wants a tree for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watch {
    pub window_id: String,
    pub pid: u32,
    pub title: String,
    /// The window's geometry within its surface: corner and size.
    pub geometry: (i32, i32, i32, i32),
    pub surface: (i32, i32),
}

/// One node as Fulcrum's tree carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutNode {
    pub id: u32,
    pub parent: u32,
    pub index: u32,
    pub role: String,
    pub name: String,
    pub value: String,
    pub states: u32,
    pub actions: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// What the bridge tells Fulcrum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// The tree of a window, or what changed in it.
    Give {
        window_id: String,
        nodes: Vec<OutNode>,
        removes: Vec<u32>,
        focus: u32,
    },
    /// No tree can be read for the window, and why.
    Unavailable { window_id: String, message: String },
}

/// The most nodes the bridge gives for one window: well under Fulcrum's
/// bound, so a tree that grows a little between reads still fits.
pub const MAX_NODES: usize = 2000;
/// The most bytes of text the bridge gives for one window, under Fulcrum's
/// bound of 512 KiB.
pub const MAX_BYTES: usize = 384 * 1024;
/// The deepest the bridge reads.
const MAX_DEPTH: usize = 64;
/// What Fulcrum takes in one node's name and value.
const NAME_BYTES: usize = 1024;
const VALUE_BYTES: usize = 2048;
/// How far a frame's size may be from the window's and still be it.
const SIZE_SLACK: i32 = 2;

struct Watched {
    watch: Watch,
    frame: Option<NodeKey>,
    ids: HashMap<NodeKey, u32>,
    next_id: u32,
    sent: BTreeMap<u32, OutNode>,
    focus: u32,
    /// What Fulcrum was last told when no tree could be read.
    unavailable: Option<String>,
}

/// The bridge, without its thread or its connections.
pub struct BridgeCore<B: Bus> {
    bus: B,
    windows: BTreeMap<String, Watched>,
}

fn cap(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    (a.0 - b.0).abs() <= SIZE_SLACK && (a.1 - b.1).abs() <= SIZE_SLACK
}

/// Finds the frame on the bus that is this window: one of its process's,
/// with its title, and then with its size.
pub fn match_frame<B: Bus>(bus: &mut B, watch: &Watch) -> Result<(NodeKey, RawNode), String> {
    let apps = bus.apps()?;
    let mine: Vec<NodeKey> = apps
        .into_iter()
        .filter(|(_, pid)| watch.pid != 0 && *pid == watch.pid)
        .map(|(root, _)| root)
        .collect();
    if mine.is_empty() {
        return Err("The window's app gives no tree: it is not on the accessibility bus. Use a capture.".into());
    }
    let mut frames = Vec::new();
    for root in mine {
        let Ok(app) = bus.node(&root) else { continue };
        for key in app.children {
            if let Ok(frame) = bus.node(&key) {
                frames.push((key, frame));
            }
        }
    }
    let titled: Vec<_> = frames.into_iter().filter(|(_, f)| f.name == watch.title).collect();
    match titled.len() {
        0 => {
            return Err(format!(
                "No window of the app on the accessibility bus is titled {:?}, so Lever cannot tell which tree is this window's. Use a capture.",
                watch.title
            ));
        }
        1 => return Ok(titled.into_iter().next().expect("one")),
        _ => {}
    }
    let window = (watch.geometry.2, watch.geometry.3);
    let count = titled.len();
    let sized: Vec<_> = titled
        .into_iter()
        .filter(|(_, f)| {
            f.extents
                .is_some_and(|(_, _, w, h)| near((w, h), window) || near((w, h), watch.surface))
        })
        .collect();
    if sized.len() == 1 {
        return Ok(sized.into_iter().next().expect("one"));
    }
    let (count, which) = if sized.len() > 1 {
        (sized.len(), " of this size")
    } else {
        (count, "")
    };
    Err(format!(
        "The app has {count} windows titled {:?}{which}, so Lever cannot tell which tree is this window's. Use a capture.",
        watch.title
    ))
}

/// The most a toolkit's own decoration adds to a window: a title bar and a
/// border.
const DECORATION_SLACK: i32 = 64;

/// How to move a place in the toolkit's window coordinates into the
/// window's own. GTK 4 places controls from the window's corner. A toolkit
/// that draws a shadow, as Chromium does, places them from its surface's. A
/// toolkit that draws its own title bar and border round its content, as Qt 6
/// does with no decoration from the compositor, places them from the
/// content's corner, which sits inside an even border, under the title bar:
/// on Base, Qt's 400 by 300 content sat in a 406 by 333 window.
pub fn frame_offset(frame: (i32, i32, i32, i32), watch: &Watch) -> (i32, i32) {
    let (fx, fy, fw, fh) = frame;
    let window = (watch.geometry.2, watch.geometry.3);
    let (dw, dh) = (window.0 - fw, window.1 - fh);
    if near((fw, fh), window) {
        (-fx, -fy)
    } else if near((fw, fh), watch.surface) && watch.surface != window {
        (-fx - watch.geometry.0, -fy - watch.geometry.1)
    } else if (0..=DECORATION_SLACK).contains(&dw) && (dw / 2..=DECORATION_SLACK).contains(&dh) {
        let border = dw / 2;
        (-fx + border, -fy + dh - border)
    } else {
        (-fx, -fy)
    }
}

/// What a node's value is: the text of one that takes typing or has no name
/// of its own, or its number.
fn value_of(node: &RawNode) -> String {
    if let Some(text) = &node.text
        && (node.editable_text || node.states.editable() || node.name.is_empty())
    {
        return cap(text, VALUE_BYTES);
    }
    if let Some(value) = node.value {
        return format!("{value}");
    }
    String::new()
}

impl<B: Bus> BridgeCore<B> {
    pub fn new(bus: B) -> Self {
        Self {
            bus,
            windows: BTreeMap::new(),
        }
    }

    /// The windows watched now.
    pub fn watched(&self) -> Vec<String> {
        self.windows.keys().cloned().collect()
    }

    /// Fulcrum wants this window's tree, or told it again of a new title or
    /// geometry: match it again and give what changed.
    pub fn watch(&mut self, watch: Watch) -> Vec<Output> {
        let id = watch.window_id.clone();
        let entry = self.windows.entry(id.clone()).or_insert_with(|| Watched {
            watch: watch.clone(),
            frame: None,
            ids: HashMap::new(),
            next_id: 1,
            sent: BTreeMap::new(),
            focus: 0,
            unavailable: None,
        });
        entry.watch = watch;
        entry.frame = None;
        self.read(&id).into_iter().collect()
    }

    /// Fulcrum dropped the window's tree.
    pub fn unwatch(&mut self, window_id: &str) {
        self.windows.remove(window_id);
    }

    /// Fulcrum went: every tree went with it.
    pub fn clear(&mut self) {
        self.windows.clear();
    }

    /// Reads again every watched window whose app is `bus_name`, or every
    /// one when that is None, and every one with no tree yet, which may have
    /// come onto the bus since.
    pub fn refresh(&mut self, bus_name: Option<&str>) -> Vec<Output> {
        let ids: Vec<String> = self
            .windows
            .iter()
            .filter(|(_, w)| match (&w.frame, bus_name) {
                (None, _) | (_, None) => true,
                (Some((app, _)), Some(name)) => app == name,
            })
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter().filter_map(|id| self.read(id)).collect()
    }

    /// Reads one watched window's tree and gives what changed, or says why
    /// there is none.
    fn read(&mut self, window_id: &str) -> Option<Output> {
        let watch = self.windows.get(window_id)?.watch.clone();
        let frame = match self.windows[window_id].frame.clone() {
            Some(frame) => Some(frame),
            None => match match_frame(&mut self.bus, &watch) {
                Ok((key, _)) => Some(key),
                Err(message) => return self.unavailable(window_id, message),
            },
        };
        let frame = frame.expect("matched");
        let walked = self.walk(window_id, &frame, &watch);
        let (nodes, focus) = match walked {
            Ok(tree) => tree,
            Err(_) => {
                // The frame went: match again once.
                match match_frame(&mut self.bus, &watch) {
                    Ok((key, _)) if key != frame => match self.walk(window_id, &key, &watch) {
                        Ok(tree) => {
                            self.windows.get_mut(window_id)?.frame = Some(key);
                            tree
                        }
                        Err(message) => return self.unavailable(window_id, message),
                    },
                    Ok(_) => return self.unavailable(window_id, "The window's tree went from the bus.".into()),
                    Err(message) => return self.unavailable(window_id, message),
                }
            }
        };
        let window = self.windows.get_mut(window_id)?;
        window.frame.get_or_insert(frame);
        let first = window.sent.is_empty() || window.unavailable.is_some();
        window.unavailable = None;
        let removes: Vec<u32> = window
            .sent
            .keys()
            .filter(|id| !nodes.contains_key(id))
            .copied()
            .collect();
        let changed: Vec<OutNode> = nodes
            .values()
            .filter(|n| first || window.sent.get(&n.id) != Some(*n))
            .cloned()
            .collect();
        let focus_changed = window.focus != focus;
        window.sent = nodes;
        window.focus = focus;
        window.ids.retain(|_, id| window.sent.contains_key(id));
        if !first && changed.is_empty() && removes.is_empty() && !focus_changed {
            return None;
        }
        Some(Output::Give {
            window_id: window_id.to_string(),
            nodes: changed,
            removes: if first { Vec::new() } else { removes },
            focus,
        })
    }

    fn unavailable(&mut self, window_id: &str, message: String) -> Option<Output> {
        let window = self.windows.get_mut(window_id)?;
        window.frame = None;
        window.sent.clear();
        window.focus = 0;
        if window.unavailable.as_ref() == Some(&message) {
            return None;
        }
        window.unavailable = Some(message.clone());
        Some(Output::Unavailable {
            window_id: window_id.to_string(),
            message,
        })
    }

    /// Reads the tree under `frame`, breadth first: what is drawn, within
    /// the bounds, with each node's place in the window's own coordinates.
    fn walk(
        &mut self,
        window_id: &str,
        frame: &NodeKey,
        watch: &Watch,
    ) -> Result<(BTreeMap<u32, OutNode>, u32), String> {
        let root = self.bus.node(frame)?;
        let offset = frame_offset(root.extents.unwrap_or_default(), watch);
        let mut out = BTreeMap::new();
        let mut bytes = 0usize;
        let mut focus = 0;
        let mut queue: VecDeque<(NodeKey, Option<RawNode>, u32, u32, usize)> =
            VecDeque::from([(frame.clone(), Some(root), 0, 0, 0)]);
        while let Some((key, node, parent, index, depth)) = queue.pop_front() {
            if out.len() >= MAX_NODES {
                break;
            }
            let node = match node {
                Some(node) => node,
                None => match self.bus.node(&key) {
                    Ok(node) => node,
                    // A node that went while it was read is left out.
                    Err(_) => continue,
                },
            };
            if parent != 0 && !node.states.showing() {
                continue;
            }
            let id = self.id_for(window_id, &key);
            let role = vocab::role(node.role, node.states);
            let focusable = node.states.focusable();
            let takes_value = node.editable_text || node.value.is_some() && node.states.editable();
            let (x, y, w, h) = node.extents.unwrap_or_default();
            let out_node = OutNode {
                id,
                parent,
                index,
                role: vocab::role_name(role),
                name: cap(&node.name, NAME_BYTES),
                value: value_of(&node),
                states: vocab::states(node.states),
                actions: vocab::actions(&node.actions, focusable, takes_value),
                x: x + offset.0,
                y: y + offset.1,
                width: w.max(0),
                height: h.max(0),
            };
            let size = 64 + out_node.role.len() + out_node.name.len() + out_node.value.len();
            if bytes + size > MAX_BYTES {
                break;
            }
            bytes += size;
            if node.states.focused() {
                focus = id;
            }
            out.insert(id, out_node);
            if depth < MAX_DEPTH {
                for (i, child) in node.children.into_iter().enumerate() {
                    queue.push_back((child, None, id, i as u32, depth + 1));
                }
            }
        }
        Ok((out, focus))
    }

    fn id_for(&mut self, window_id: &str, key: &NodeKey) -> u32 {
        let window = self.windows.get_mut(window_id).expect("watched");
        if let Some(id) = window.ids.get(key) {
            return *id;
        }
        let id = window.next_id;
        window.next_id = window.next_id.wrapping_add(1).max(1);
        window.ids.insert(key.clone(), id);
        id
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tree::vocab::atspi_state as st;
    use fulcrum_wire::protocol::crowbar_agent_v1::crowbar_agent_tree_v1::{action, state};

    /// A bus with these apps and nodes.
    #[derive(Default)]
    pub(crate) struct FakeBus {
        pub apps: Vec<(NodeKey, u32)>,
        pub nodes: HashMap<NodeKey, RawNode>,
        pub reads: usize,
    }

    impl Bus for FakeBus {
        fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String> {
            Ok(self.apps.clone())
        }

        fn node(&mut self, key: &NodeKey) -> Result<RawNode, String> {
            self.reads += 1;
            self.nodes.get(key).cloned().ok_or_else(|| format!("no node {key:?}"))
        }
    }

    pub(crate) fn key(app: &str, path: &str) -> NodeKey {
        (app.to_string(), path.to_string())
    }

    fn shown(bits: &[u32]) -> AtspiStates {
        let mut all = vec![st::SHOWING, st::VISIBLE, st::SENSITIVE];
        all.extend_from_slice(bits);
        AtspiStates::of(&all)
    }

    impl FakeBus {
        /// An app with one window as GTK 4 gives one: a frame named with
        /// the title, the window's size, and a button, an entry, and a
        /// hidden popover under it.
        pub(crate) fn gtk_window(&mut self, app: &str, pid: u32, path: &str, title: &str, size: (i32, i32)) {
            let root = key(app, "/root");
            if !self.apps.iter().any(|(r, _)| *r == root) {
                self.apps.push((root.clone(), pid));
                self.nodes.insert(
                    root.clone(),
                    RawNode {
                        role: 75,
                        name: "python3".into(),
                        ..RawNode::default()
                    },
                );
            }
            let frame = key(app, path);
            self.nodes.get_mut(&root).unwrap().children.push(frame.clone());
            let button = key(app, &format!("{path}/button"));
            let entry = key(app, &format!("{path}/entry"));
            let hidden = key(app, &format!("{path}/popover"));
            self.nodes.insert(
                frame,
                RawNode {
                    role: 23,
                    name: title.into(),
                    states: shown(&[]),
                    extents: Some((0, 0, size.0, size.1)),
                    actions: vec!["window.close".into()],
                    children: vec![button.clone(), entry.clone(), hidden.clone()],
                    ..RawNode::default()
                },
            );
            self.nodes.insert(
                button,
                RawNode {
                    role: 43,
                    name: format!("Press {title}"),
                    states: shown(&[st::FOCUSABLE]),
                    extents: Some((30, 79, 370, 34)),
                    actions: vec!["click".into()],
                    ..RawNode::default()
                },
            );
            self.nodes.insert(
                entry,
                RawNode {
                    role: 61,
                    name: String::new(),
                    states: shown(&[st::FOCUSABLE, st::EDITABLE, st::FOCUSED]),
                    extents: Some((30, 119, 370, 34)),
                    actions: vec!["activate".into()],
                    text: Some("typed text".into()),
                    editable_text: true,
                    ..RawNode::default()
                },
            );
            self.nodes.insert(
                hidden,
                RawNode {
                    role: 33,
                    name: "Hidden menu".into(),
                    states: AtspiStates::of(&[st::SENSITIVE]),
                    ..RawNode::default()
                },
            );
        }
    }

    fn watch(id: &str, pid: u32, title: &str, size: (i32, i32)) -> Watch {
        Watch {
            window_id: id.into(),
            pid,
            title: title.into(),
            geometry: (0, 0, size.0, size.1),
            surface: size,
        }
    }

    fn given(outputs: &[Output]) -> (&[OutNode], &[u32], u32) {
        match outputs {
            [
                Output::Give {
                    nodes, removes, focus, ..
                },
            ] => (nodes, removes, *focus),
            other => panic!("one Give: {other:?}"),
        }
    }

    #[test]
    fn a_windows_tree_is_given_in_accesskits_vocabulary_with_its_acts_and_places() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x9", 700, "Notes", (400, 300)));
        let (nodes, removes, focus) = given(&outputs);
        assert!(removes.is_empty());
        // The hidden popover is left out.
        assert_eq!(nodes.len(), 3, "{nodes:?}");
        let root = &nodes[0];
        assert_eq!(
            (root.parent, root.role.as_str(), root.name.as_str()),
            (0, "window", "Notes")
        );
        let button = nodes.iter().find(|n| n.role == "button").unwrap();
        assert_eq!(button.name, "Press Notes");
        assert_eq!(button.parent, root.id);
        assert_eq!((button.x, button.y, button.width, button.height), (30, 79, 370, 34));
        assert_eq!(button.actions, action::CLICK);
        assert_eq!(button.states, state::FOCUSABLE);
        let entry = nodes.iter().find(|n| n.role == "text_input").unwrap();
        assert_eq!(entry.value, "typed text");
        assert_eq!(entry.actions, action::CLICK | action::SET_VALUE);
        assert_eq!(entry.states, state::FOCUSABLE | state::FOCUSED | state::EDITABLE);
        assert_eq!(focus, entry.id);
    }

    #[test]
    fn a_toolkit_that_places_from_its_surface_is_moved_into_the_windows_coordinates() {
        // Chromium: a frame the size of its surface, with a 10 px shadow.
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.7", 800, "/w", "page - Chromium", (1050, 940));
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(Watch {
            window_id: "0x4".into(),
            pid: 800,
            title: "page - Chromium".into(),
            geometry: (10, 10, 1030, 920),
            surface: (1050, 940),
        });
        let (nodes, _, _) = given(&outputs);
        let button = nodes.iter().find(|n| n.role == "button").unwrap();
        assert_eq!((button.x, button.y), (20, 69));
        assert_eq!(frame_offset((0, 0, 400, 300), &watch("0x1", 1, "", (400, 300))), (0, 0));
        // Qt 6 decorating its own window, as on Base: a 3 px border and a
        // 30 px title bar round its 400 by 300 content.
        assert_eq!(
            frame_offset((0, 0, 400, 300), &watch("0x1", 1, "", (406, 333))),
            (3, 30)
        );
        // A frame far from the window's size is left where it says.
        assert_eq!(frame_offset((0, 0, 100, 100), &watch("0x1", 1, "", (406, 333))), (0, 0));
    }

    #[test]
    fn a_window_is_matched_among_its_processs_by_title_then_size_and_never_guessed() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        bus.gtk_window(":1.5", 700, "/w2", "Other", (420, 320));
        bus.gtk_window(":1.5", 700, "/w3", "Notes", (300, 220));
        // Another process with the same title is never this window.
        bus.gtk_window(":1.9", 900, "/w1", "Other", (420, 320));
        let mut bridge = BridgeCore::new(bus);

        let other = bridge.watch(watch("0x2", 700, "Other", (420, 320)));
        assert_eq!(given(&other).0[0].name, "Other");
        bridge.watch(watch("0x3", 700, "Notes", (300, 220)));
        assert_eq!(bridge.windows["0x3"].frame, Some(key(":1.5", "/w3")));
        bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        assert_eq!(bridge.windows["0x1"].frame, Some(key(":1.5", "/w1")));

        // Same title, same size: no guess.
        bridge.bus.gtk_window(":1.5", 700, "/w4", "Notes", (400, 300));
        let outputs = bridge.watch(watch("0x5", 700, "Notes", (400, 300)));
        let [Output::Unavailable { window_id, message }] = outputs.as_slice() else {
            panic!("{outputs:?}");
        };
        assert_eq!(window_id, "0x5");
        assert!(message.contains("2 windows titled \"Notes\" of this size"), "{message}");

        // No window of that title.
        let outputs = bridge.watch(watch("0x6", 700, "Gone", (400, 300)));
        assert!(matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("titled \"Gone\"")));
        // An app not on the bus at all, as foot is.
        let outputs = bridge.watch(watch("0x7", 4242, "foot", (400, 300)));
        assert!(
            matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("not on the accessibility bus"))
        );
        // It is said once, not on every refresh.
        assert!(
            bridge
                .refresh(None)
                .iter()
                .all(|o| !matches!(o, Output::Unavailable { window_id, .. } if window_id == "0x7"))
        );
    }

    #[test]
    fn a_change_is_given_as_what_changed_and_what_went() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        let mut bridge = BridgeCore::new(bus);
        let first = bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        let ids: HashMap<String, u32> = given(&first).0.iter().map(|n| (n.role.clone(), n.id)).collect();
        // Nothing changed: nothing is said.
        assert!(bridge.refresh(Some(":1.5")).is_empty());
        // Another app's change does not read this one.
        let reads = bridge.bus.reads;
        assert!(bridge.refresh(Some(":1.9")).is_empty());
        assert_eq!(bridge.bus.reads, reads);

        let button = key(":1.5", "/w1/button");
        bridge.bus.nodes.get_mut(&button).unwrap().name = "Saved".into();
        let entry = key(":1.5", "/w1/entry");
        bridge.bus.nodes.remove(&entry);
        let outputs = bridge.refresh(Some(":1.5"));
        let (nodes, removes, focus) = given(&outputs);
        assert_eq!(nodes.len(), 1);
        assert_eq!((nodes[0].id, nodes[0].name.as_str()), (ids["button"], "Saved"));
        assert_eq!(removes, &[ids["text_input"]]);
        assert_eq!(focus, 0);
    }

    #[test]
    fn a_window_with_no_tree_yet_is_read_once_its_app_comes() {
        let mut bridge = BridgeCore::new(FakeBus::default());
        let outputs = bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        assert!(matches!(&outputs[..], [Output::Unavailable { .. }]));
        bridge.bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        let outputs = bridge.refresh(Some(":1.5"));
        assert_eq!(given(&outputs).0.len(), 3);
        bridge.unwatch("0x1");
        assert!(bridge.watched().is_empty());
    }

    #[test]
    fn a_tree_is_given_within_its_bounds() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Big", (400, 300));
        let frame = key(":1.5", "/w1");
        let mut children = Vec::new();
        for i in 0..(MAX_NODES + 50) {
            let k = key(":1.5", &format!("/w1/item{i}"));
            children.push(k.clone());
            bus.nodes.insert(
                k,
                RawNode {
                    role: 32,
                    name: "é".repeat(NAME_BYTES),
                    states: shown(&[]),
                    extents: Some((0, i as i32, 10, 1)),
                    ..RawNode::default()
                },
            );
        }
        bus.nodes.get_mut(&frame).unwrap().children = children;
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x1", 700, "Big", (400, 300)));
        let (nodes, _, _) = given(&outputs);
        assert!(nodes.len() <= MAX_NODES);
        let bytes: usize = nodes
            .iter()
            .map(|n| 64 + n.role.len() + n.name.len() + n.value.len())
            .sum();
        assert!(bytes <= MAX_BYTES, "{bytes}");
        // Names are cut on a character's boundary, within Fulcrum's bound.
        assert!(
            nodes
                .iter()
                .filter(|n| n.parent != 0)
                .all(|n| n.name.len() <= NAME_BYTES && n.name.chars().all(|c| c == 'é'))
        );
    }
}
