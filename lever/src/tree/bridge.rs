//! The bridge from the accessibility bus to Fulcrum's trees (#530).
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

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

use super::vocab::{self, AtspiStates};
pub use crate::wayland::{OutNode, Output, SCALE_ONE, Watch};
use sha2::{Digest, Sha256};

/// Where a node is on the bus: the app's bus name and the node's path.
pub type NodeKey = (String, String);

/// One node as the bus gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RawNode {
    /// AT-SPI's role number.
    pub role: u32,
    pub name: String,
    pub name_unavailable: bool,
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

/// What the bridge needs of a window's frame, or an app's root, to match a
/// window to its tree: no more of it than that is read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub name: String,
    pub extents: Option<(i32, i32, i32, i32)>,
    pub children: Vec<NodeKey>,
}

/// What the bridge reads the bus through.
pub trait Bus {
    /// Each app on the bus: its root, and the process that owns it.
    fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String>;
    /// One node.
    fn node(&mut self, key: &NodeKey) -> Result<RawNode, String>;
    /// Invokes one advertised AT-SPI action by its zero-based index.
    fn do_action(&mut self, _key: &NodeKey, _index: i32) -> Result<bool, String> {
        Ok(false)
    }
    /// A node's name, place, and children, and nothing of its text.
    fn summary(&mut self, key: &NodeKey) -> Result<Summary, String> {
        self.node(key).map(|n| Summary {
            name: n.name,
            extents: n.extents,
            children: n.children,
        })
    }
    /// A node's states, to leave out what is not drawn before reading it.
    fn states(&mut self, key: &NodeKey) -> Result<AtspiStates, String> {
        self.node(key).map(|n| n.states)
    }
    /// Whether the connection to the bus still holds.
    fn alive(&self) -> bool {
        true
    }
}

/// A bus held in memory, as Lever's service tests give the bridge one: no
/// test on a person's machine reads their own accessibility bus.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Debug, Default)]
pub struct StaticBus {
    pub apps: Vec<(NodeKey, u32)>,
    pub nodes: HashMap<NodeKey, RawNode>,
}

#[cfg(any(test, feature = "test-support"))]
impl Bus for StaticBus {
    fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String> {
        Ok(self.apps.clone())
    }

    fn node(&mut self, key: &NodeKey) -> Result<RawNode, String> {
        self.nodes.get(key).cloned().ok_or_else(|| format!("no node {key:?}"))
    }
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
/// The most the bridge asks of the bus for one read of one window, and the
/// longest it takes: a window with tens of thousands of hidden controls, or
/// one that lists itself among its children, holds the bridge no longer.
const MAX_READS: usize = 3 * MAX_NODES;
const WALK_TIME: Duration = Duration::from_secs(3);
/// The most children of one node the bridge reads.
const MAX_CHILDREN: usize = 1000;
/// AT-SPI's role for a password field, whose text is never read.
pub(crate) const ROLE_PASSWORD_TEXT: u32 = 40;

mod acts;
pub(super) use acts::Prepared;

static NEXT_STAMP: AtomicU32 = AtomicU32::new(1);

#[derive(PartialEq)]
struct Binding {
    role: u32,
    actions: Vec<String>,
    long_name: Option<[u8; 32]>,
}

fn long_name(name: &str) -> Option<[u8; 32]> {
    (name.len() > NAME_BYTES).then(|| Sha256::digest(name.as_bytes()).into())
}

#[derive(Default)]
struct Walk {
    nodes: BTreeMap<u32, OutNode>,
    focus: u32,
    bindings: BTreeMap<u32, Binding>,
}

struct Watched {
    watch: Watch,
    frame: Option<NodeKey>,
    ids: HashMap<NodeKey, u32>,
    next_id: u32,
    sent: BTreeMap<u32, OutNode>,
    bindings: BTreeMap<u32, Binding>,
    stamp: u32,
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

fn effective_scale(watch: &Watch) -> u32 {
    if watch.scale_120 == 0 {
        SCALE_ONE
    } else {
        watch.scale_120
    }
}

fn scale_dim(v: i32, scale_120: u32) -> i32 {
    let s = i64::from(scale_120.max(1));
    let v = i64::from(v);
    let scaled = if v >= 0 {
        v.saturating_mul(s).saturating_add(60) / 120
    } else {
        v.saturating_mul(s).saturating_sub(60) / 120
    };
    scaled.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn unscale_coord(v: i32, scale_120: u32) -> i32 {
    let s = i64::from(scale_120.max(1));
    if s == i64::from(SCALE_ONE) {
        return v;
    }
    let v = i64::from(v);
    let half = s / 2;
    let unscaled = if v >= 0 {
        v.saturating_mul(120).saturating_add(half) / s
    } else {
        v.saturating_mul(120).saturating_sub(half) / s
    };
    unscaled.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

// Saturate arithmetic on untrusted app-supplied coordinates to prevent overflow.
fn near_within(a: (i32, i32), b: (i32, i32), slack: i32) -> bool {
    a.0.saturating_sub(b.0).saturating_abs() <= slack && a.1.saturating_sub(b.1).saturating_abs() <= slack
}

fn near(a: (i32, i32), b: (i32, i32)) -> bool {
    near_within(a, b, SIZE_SLACK)
}

fn scaled_box(watch: &Watch, scale: u32) -> ((i32, i32), (i32, i32), i32) {
    let slack = scale_dim(SIZE_SLACK, scale).max(SIZE_SLACK);
    let window = (scale_dim(watch.geometry.2, scale), scale_dim(watch.geometry.3, scale));
    let surface = (scale_dim(watch.surface.0, scale), scale_dim(watch.surface.1, scale));
    (window, surface, slack)
}

/// The scale (in 120ths) at which a frame of this size matches `watch`:
/// `120` for toolkits reporting logical coordinates (GTK 4, Qt 6, Chromium at
/// 1x), or `watch.scale_120` for toolkits reporting device pixels (GPUI /
/// AccessKit on a scaled display).
fn frame_scale(frame: (i32, i32), watch: &Watch) -> Option<u32> {
    let window = (watch.geometry.2, watch.geometry.3);
    let (dw, dh) = (window.0.saturating_sub(frame.0), window.1.saturating_sub(frame.1));
    if near(frame, window)
        || near(frame, watch.surface)
        || ((0..=DECORATION_SLACK).contains(&dw) && (dw / 2..=DECORATION_SLACK).contains(&dh))
    {
        return Some(SCALE_ONE);
    }
    let scale = effective_scale(watch);
    if scale != SCALE_ONE {
        let (scaled_window, scaled_surface, slack) = scaled_box(watch, scale);
        if near_within(frame, scaled_window, slack) || near_within(frame, scaled_surface, slack) {
            return Some(scale);
        }
    }
    None
}

/// Whether a frame of this size can be this window: the window's size, its
/// surface's (with a shadow), its content's inside a decoration the toolkit
/// draws itself, or its device-pixel size at `watch.scale_120`.
fn fits(frame: (i32, i32), watch: &Watch) -> bool {
    frame_scale(frame, watch).is_some()
}

/// Finds the frame on the bus that is this window: one of its process's,
/// with its title and its size, once as many of the process's frames have the
/// title as Fulcrum counts windows with it. When a frame of the process cannot be read, it cannot be ruled out,
/// so none is chosen.
pub fn match_frame<B: Bus>(bus: &mut B, watch: &Watch) -> Result<NodeKey, String> {
    let apps = bus.apps()?;
    let mine: Vec<NodeKey> = apps
        .into_iter()
        .filter(|(_, pid)| watch.pid != 0 && *pid == watch.pid)
        .map(|(root, _)| root)
        .collect();
    if mine.is_empty() {
        return Err("The window's app gives no tree: it is not on the accessibility bus. Use a capture.".into());
    }
    let unread = || {
        "Lever could not read every window of the app on the accessibility bus, so it cannot tell which tree is this window's. Use a capture.".to_string()
    };
    let mut frames = Vec::new();
    for root in mine {
        let app = bus.summary(&root).map_err(|_| unread())?;
        for key in app.children {
            if key.0 != root.0 {
                continue;
            }
            let frame = bus.summary(&key).map_err(|_| unread())?;
            frames.push((key, frame));
        }
    }
    let titled: Vec<_> = frames.into_iter().filter(|(_, f)| f.name == watch.title).collect();
    // Refuse to match until all alike-titled windows are on the bus so we do not pick a sibling.
    if titled.len() < watch.alike as usize {
        return Err(format!(
            "Not every window of the app titled {:?} is on the accessibility bus yet, so Lever cannot tell which tree is this window's. Use a capture, or read again.",
            watch.title
        ));
    }
    if titled.is_empty() {
        return Err(format!(
            "No window of the app on the accessibility bus is titled {:?}, so Lever cannot tell which tree is this window's. Use a capture.",
            watch.title
        ));
    }
    // Fail closed if any candidate frame lacks extents because it might match the target window.
    if titled.iter().any(|(_, f)| f.extents.is_none()) {
        return Err(unread());
    }
    let count = titled.len();
    let sized: Vec<_> = titled
        .into_iter()
        .filter(|(_, f)| f.extents.is_some_and(|(_, _, w, h)| fits((w, h), watch)))
        .collect();
    if sized.len() == 1
        && let Some((id, _)) = sized.first()
    {
        return Ok(id.clone());
    }
    let (count, which) = if sized.len() > 1 {
        (sized.len(), " of this size")
    } else {
        (count, " and none of this size")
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
    let (dw, dh) = (window.0.saturating_sub(fw), window.1.saturating_sub(fh));
    let (nx, ny) = (fx.saturating_neg(), fy.saturating_neg());
    if near((fw, fh), window) {
        (nx, ny)
    } else if near((fw, fh), watch.surface) && watch.surface != window {
        (nx.saturating_sub(watch.geometry.0), ny.saturating_sub(watch.geometry.1))
    } else if (0..=DECORATION_SLACK).contains(&dw) && (dw / 2..=DECORATION_SLACK).contains(&dh) {
        let border = dw / 2;
        (nx.saturating_add(border), ny.saturating_add(dh - border))
    } else {
        (nx, ny)
    }
}

/// Offset in the frame's own coordinate space and the scale (in 120ths) to
/// divide by to obtain the window's logical coordinates, or `None` if the
/// frame's size no longer matches `watch` (for example after a resize or scale
/// transition between matching and walking the tree).
pub fn frame_transform(frame: (i32, i32, i32, i32), watch: &Watch) -> Option<((i32, i32), u32)> {
    let scale = frame_scale((frame.2, frame.3), watch)?;
    if scale == SCALE_ONE {
        return Some((frame_offset(frame, watch), SCALE_ONE));
    }
    let (fx, fy, fw, fh) = frame;
    let (scaled_window, scaled_surface, slack) = scaled_box(watch, scale);
    let (nx, ny) = (fx.saturating_neg(), fy.saturating_neg());
    let offset = if near_within((fw, fh), scaled_window, slack) {
        (nx, ny)
    } else if near_within((fw, fh), scaled_surface, slack) && scaled_surface != scaled_window {
        (
            nx.saturating_sub(scale_dim(watch.geometry.0, scale)),
            ny.saturating_sub(scale_dim(watch.geometry.1, scale)),
        )
    } else {
        (nx, ny)
    };
    Some((offset, scale))
}
/// What a node's value is: the text of one that takes typing or has no name
/// of its own, or its number.
fn value_of(node: &RawNode) -> String {
    if node.role == ROLE_PASSWORD_TEXT {
        return String::new();
    }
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

fn describe(node: &RawNode, id: u32, parent: u32, index: u32, offset: (i32, i32), scale: u32) -> OutNode {
    let role = vocab::role(node.role, node.states);
    let takes_value = node.editable_text || node.value.is_some() && node.states.editable();
    let (x, y, w, h) = node.extents.unwrap_or_default();
    OutNode {
        id,
        parent,
        index,
        role: vocab::role_name(role),
        name: cap(&node.name, NAME_BYTES),
        value: value_of(node),
        states: vocab::states(node.states),
        actions: offered_actions(node, takes_value),
        x: unscale_coord(x.saturating_add(offset.0), scale),
        y: unscale_coord(y.saturating_add(offset.1), scale),
        width: unscale_coord(w.max(0), scale).max(0),
        height: unscale_coord(h.max(0), scale).max(0),
    }
}

fn offered_actions(node: &RawNode, takes_value: bool) -> u32 {
    let mut seen = vocab::actions(&[], node.states, takes_value);
    let mut ambiguous = 0;
    for name in &node.actions {
        let bit = vocab::actions(std::slice::from_ref(name), node.states, false);
        ambiguous |= bit & seen;
        seen |= bit;
    }
    seen & !ambiguous
}

impl<B: Bus> BridgeCore<B> {
    pub fn new(bus: B) -> Self {
        Self {
            bus,
            windows: BTreeMap::new(),
        }
    }

    /// The windows watched now.
    #[cfg(any(test, feature = "test-support"))]
    pub fn watched(&self) -> Vec<String> {
        self.windows.keys().cloned().collect()
    }

    /// Whether the bus it reads still holds.
    pub fn alive(&self) -> bool {
        self.bus.alive()
    }

    /// Fulcrum refused a change, or did not get all of one: forget what it
    /// was given, and give the whole tree again.
    pub fn resync(&mut self, window_id: &str) -> Vec<Output> {
        if !self.forget(window_id) {
            return Vec::new();
        }
        self.read(window_id).into_iter().collect()
    }

    /// Forgets what Fulcrum was given of a window, so its next read gives the
    /// whole tree. Gives whether the window is watched.
    pub fn forget(&mut self, window_id: &str) -> bool {
        let Some(window) = self.windows.get_mut(window_id) else {
            return false;
        };
        window.sent.clear();
        window.bindings.clear();
        window.stamp = 0;
        window.focus = 0;
        window.unavailable = None;
        true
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
            bindings: BTreeMap::new(),
            stamp: 0,
            focus: 0,
            unavailable: None,
        });
        if entry.watch != watch {
            entry.stamp = 0;
        }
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
        // Re-match on every read so newly opened same-title/size siblings trigger ambiguity checks.
        let frame = match match_frame(&mut self.bus, &watch) {
            Ok(key) => key,
            Err(message) => return self.unavailable(window_id, message),
        };
        let Walk { nodes, focus, bindings } = match self.walk(window_id, &frame, &watch) {
            Ok(tree) => tree,
            Err(message) => return self.unavailable(window_id, message),
        };
        let window = self.windows.get_mut(window_id)?;
        window.frame = Some(frame);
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
        let same_offers = window.stamp != 0 && window.bindings == bindings;
        window.bindings = bindings;
        window.sent = nodes;
        window.focus = focus;
        window.ids.retain(|_, id| window.sent.contains_key(id));
        if !first && same_offers && changed.is_empty() && removes.is_empty() && !focus_changed {
            return None;
        }
        window.stamp = NEXT_STAMP
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |stamp| {
                Some(stamp.wrapping_add(1).max(1))
            })
            .unwrap_or_default();
        Some(Output::Give {
            stamp: window.stamp,
            window_id: window_id.to_string(),
            nodes: changed,
            removes: if first { Vec::new() } else { removes },
            focus,
            replace: first,
        })
    }

    fn unavailable(&mut self, window_id: &str, message: String) -> Option<Output> {
        let window = self.windows.get_mut(window_id)?;
        window.frame = None;
        window.sent.clear();
        window.bindings.clear();
        window.stamp = 0;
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
    fn walk(&mut self, window_id: &str, frame: &NodeKey, watch: &Watch) -> Result<Walk, String> {
        let root = self
            .bus
            .node(frame)
            .map_err(|_| "The window's tree went from the bus.".to_string())?;
        let Some((offset, scale)) = root.extents.and_then(|ext| frame_transform(ext, watch)) else {
            return Err("The window's frame no longer matched its size while its tree was read.".into());
        };
        let deadline = Instant::now() + WALK_TIME;
        let mut reads = 1usize;
        let mut seen: HashSet<NodeKey> = HashSet::from([frame.clone()]);
        let mut walk = Walk::default();
        let mut bytes = 0usize;
        let mut queue: VecDeque<(NodeKey, Option<RawNode>, u32, u32, usize)> =
            VecDeque::from([(frame.clone(), Some(root), 0, 0, 0)]);
        while let Some((key, node, parent, index, depth)) = queue.pop_front() {
            if walk.nodes.len() >= MAX_NODES || reads >= MAX_READS || Instant::now() >= deadline {
                break;
            }
            let node = match node {
                Some(node) => node,
                None => {
                    reads += 2;
                    match self.bus.states(&key) {
                        Ok(states) if states.showing() => {}
                        _ => continue,
                    }
                    match self.bus.node(&key) {
                        Ok(node) => node,
                        Err(_) => continue,
                    }
                }
            };
            if parent != 0 && !node.states.showing() {
                continue;
            }
            let id = self.id_for(window_id, &key);
            let mut out_node = describe(&node, id, parent, index, offset, scale);
            let size = 64 + out_node.role.len() + out_node.name.len() + out_node.value.len();
            if bytes + size > MAX_BYTES {
                break;
            }
            bytes += size;
            if node.states.focused() {
                walk.focus = id;
            }
            if !node.name_unavailable && key.0 == frame.0 && (parent == 0 || walk.bindings.contains_key(&parent)) {
                walk.bindings.insert(
                    id,
                    Binding {
                        role: node.role,
                        actions: node.actions,
                        long_name: long_name(&node.name),
                    },
                );
            } else {
                out_node.actions &= !vocab::INVOKABLE;
            }
            walk.nodes.insert(id, out_node);
            if depth < MAX_DEPTH {
                for (i, child) in node.children.into_iter().take(MAX_CHILDREN).enumerate() {
                    if seen.insert(child.clone()) {
                        queue.push_back((child, None, id, i as u32, depth + 1));
                    }
                }
            }
        }
        Ok(walk)
    }

    fn id_for(&mut self, window_id: &str, key: &NodeKey) -> u32 {
        let Some(window) = self.windows.get_mut(window_id) else {
            return 0;
        };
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
        pub calls: std::sync::Arc<std::sync::Mutex<Vec<(NodeKey, i32)>>>,
    }

    impl Bus for FakeBus {
        fn do_action(&mut self, key: &NodeKey, index: i32) -> Result<bool, String> {
            self.calls.lock().unwrap().push((key.clone(), index));
            Ok(true)
        }

        fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String> {
            Ok(self.apps.clone())
        }

        fn node(&mut self, key: &NodeKey) -> Result<RawNode, String> {
            self.reads += 1;
            self.nodes.get(key).cloned().ok_or_else(|| format!("no node {key:?}"))
        }
    }

    #[test]
    fn a_name_and_a_value_are_cut_to_the_limits_fulcrum_takes() {
        let fulcrum: std::collections::BTreeMap<String, usize> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../compositor/tests/fixtures/tree-limits/limits.json"
        )))
        .unwrap();
        let cut_to = [("name", NAME_BYTES), ("value", VALUE_BYTES)]
            .map(|(text, bytes)| (text.to_string(), bytes))
            .into();
        assert_eq!(fulcrum, cut_to);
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
            alike: 1,
            geometry: (0, 0, size.0, size.1),
            surface: size,
            scale_120: SCALE_ONE,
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

    fn offered_button() -> (BridgeCore<FakeBus>, u32, u32) {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.7", 700, "/w", "Notes", (400, 300));
        bus.nodes.get_mut(&key(":1.7", "/w/button")).unwrap().actions = vec!["showMenu".into(), "press".into()];
        let mut core = BridgeCore::new(bus);
        let outputs = core.watch(watch("0x5", 700, "Notes", (400, 300)));
        let [Output::Give { stamp, nodes, .. }] = outputs.as_slice() else {
            panic!()
        };
        let id = nodes.iter().find(|n| n.role == "button").unwrap().id;
        (core, *stamp, id)
    }

    #[test]
    fn an_unreadable_name_leaves_the_control_visible_but_cannot_authorize_an_act() {
        for part in ["/w", "/w/button"] {
            let (mut core, _, node) = offered_button();
            let target = key(":1.7", part);
            if part == "/w/button" {
                core.bus.nodes.get_mut(&target).unwrap().name.clear();
                core.refresh(None);
            }
            let stamp = core.windows["0x5"].stamp;
            let ready = core.prepare("0x5", stamp, node, action::CLICK).unwrap();
            core.bus.nodes.get_mut(&target).unwrap().name_unavailable = true;
            assert_eq!(core.invoke(ready), 0);
            assert!(core.bus.calls.lock().unwrap().is_empty());
            core.refresh(None);
            let window = &core.windows["0x5"];
            assert_eq!(window.sent[&node].actions & vocab::INVOKABLE, 0);
            assert!(!window.bindings.contains_key(&node));
        }
    }

    #[test]
    fn a_capped_name_keeps_its_full_identity_until_the_act() {
        let (mut core, _, node) = offered_button();
        let button = key(":1.7", "/w/button");
        let prefix = "a".repeat(NAME_BYTES);
        core.bus.nodes.get_mut(&button).unwrap().name = format!("{prefix}A");
        let outputs = core.refresh(None);
        let [Output::Give { stamp, .. }] = outputs.as_slice() else {
            panic!()
        };
        let ready = core.prepare("0x5", *stamp, node, action::CLICK).unwrap();
        core.bus.nodes.get_mut(&button).unwrap().name = prefix.clone();
        assert_eq!(core.invoke(ready), 0);
        core.bus.nodes.get_mut(&button).unwrap().name = format!("{prefix}B");
        assert!(core.prepare("0x5", *stamp, node, action::CLICK).is_none());
        let updates = core.refresh(None);
        let [Output::Give { stamp: next, .. }] = updates.as_slice() else {
            panic!()
        };
        assert_ne!(stamp, next);
        assert!(core.prepare("0x5", *next, node, action::CLICK).is_some());
        assert!(core.bus.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_visible_control_on_a_frame_without_visibility_flags_keeps_its_offer() {
        let (mut core, _, node) = offered_button();
        core.bus.nodes.get_mut(&key(":1.7", "/w")).unwrap().states = AtspiStates::of(&[st::SENSITIVE]);
        core.refresh(None);
        let stamp = core.windows["0x5"].stamp;
        assert!(core.prepare("0x5", stamp, node, action::CLICK).is_some());
    }

    #[test]
    fn embedded_content_is_readable_but_cannot_offer_acts_across_a_connection_boundary() {
        let (mut core, _, _) = offered_button();
        let embedded = key(":1.8", "/content");
        let button = key(":1.7", "/w/button");
        let mut other = core.bus.nodes[&button].clone();
        other.name = "Embedded content".into();
        other.children.push(button);
        core.bus.nodes.insert(embedded.clone(), other);
        core.bus.nodes.get_mut(&key(":1.7", "/w")).unwrap().children[0] = embedded.clone();
        core.refresh(None);
        let sent = &core.windows["0x5"].sent;
        for label in ["Embedded content", "Press Notes"] {
            let node = sent.values().find(|node| node.name == label).unwrap();
            assert_eq!(node.actions & vocab::INVOKABLE, 0);
            assert!(!core.windows["0x5"].bindings.contains_key(&node.id));
        }
        core.bus
            .nodes
            .get_mut(&key(":1.7", "/root"))
            .unwrap()
            .children
            .push(embedded);
        core.refresh(None);
        assert!(
            core.windows["0x5"]
                .sent
                .values()
                .any(|node| node.name == "Embedded content")
        );
    }

    #[test]
    fn prepare_matches_the_live_window_owner_path_and_exact_toolkit_action_then_invokes_its_index() {
        let (mut core, stamp, node) = offered_button();
        assert!(core.prepare("0x6", stamp, node, action::CLICK).is_none());
        assert!(
            core.prepare("0x5", stamp.wrapping_add(1), node, action::CLICK)
                .is_none()
        );
        assert!(
            core.prepare("0x5", stamp, node, action::CLICK | action::SHOW_CONTEXT_MENU)
                .is_none()
        );
        let prepared = core.prepare("0x5", stamp, node, action::CLICK).unwrap();
        assert!(core.bus.calls.lock().unwrap().is_empty());
        assert_eq!(core.invoke(prepared), 1);
        assert_eq!(*core.bus.calls.lock().unwrap(), [(key(":1.7", "/w/button"), 1)]);
        let mut late = core.prepare("0x5", stamp, node, action::CLICK).unwrap();
        late.until = Instant::now();
        assert_eq!(core.invoke(late), 0);
        let stale = core.prepare("0x5", stamp, node, action::CLICK).unwrap();
        core.unwatch("0x5");
        core.watch(watch("0x5", 700, "Notes", (400, 300)));
        assert_eq!(core.invoke(stale), 0);
        assert_eq!(core.bus.calls.lock().unwrap().len(), 1);
    }

    #[test]
    fn only_the_focusable_page_button_has_a_default_click_and_navigation_invalidates_it() {
        let mut bus = FakeBus::default();
        let title = "Agent Page - Chromium";
        let size = (1050, 766);
        bus.gtk_window(":1.7", 700, "/frame", title, size);
        let frame = key(":1.7", "/frame");
        let document = key(":1.7", "/document");
        let heading = key(":1.7", "/heading");
        let button = key(":1.7", "/button");
        bus.nodes.get_mut(&frame).unwrap().children = vec![document.clone()];
        bus.nodes.insert(
            document.clone(),
            RawNode {
                role: 94,
                name: "Agent Page".into(),
                states: shown(&[]),
                extents: Some((0, 88, 1050, 678)),
                children: vec![heading.clone(), button.clone()],
                ..RawNode::default()
            },
        );
        for (key, role, name, states, rect) in [
            (heading, 83, "Agent Page heading", shown(&[]), (8, 96, 400, 40)),
            (
                button.clone(),
                43,
                "Agent Page button",
                shown(&[st::FOCUSABLE]),
                (8, 156, 141, 22),
            ),
        ] {
            bus.nodes.insert(
                key,
                RawNode {
                    role,
                    name: name.into(),
                    states,
                    extents: Some(rect),
                    actions: vec!["doDefault".into(), "showContextMenu".into()],
                    ..RawNode::default()
                },
            );
        }
        let mut core = BridgeCore::new(bus);
        let outputs = core.watch(watch("0x5", 700, title, size));
        let [Output::Give { stamp, nodes, .. }] = outputs.as_slice() else {
            panic!()
        };
        let heading = nodes.iter().find(|n| n.role == "heading").unwrap();
        let control = nodes.iter().find(|n| n.role == "button").unwrap();
        assert_eq!(heading.actions & action::CLICK, 0);
        assert!(core.prepare("0x5", *stamp, heading.id, action::CLICK).is_none());
        let ready = core.prepare("0x5", *stamp, control.id, action::CLICK).unwrap();
        assert_eq!(core.invoke(ready), 1);
        let stale = core.prepare("0x5", *stamp, control.id, action::CLICK).unwrap();
        core.bus.nodes.get_mut(&document).unwrap().name = "Another page".into();
        assert_eq!(core.invoke(stale), 0);
        assert_eq!(*core.bus.calls.lock().unwrap(), [(button, 0)]);
    }

    #[test]
    fn a_bus_cannot_redirect_an_advertised_act_by_changing_a_node_or_its_ancestry() {
        for change in [
            "owner",
            "process",
            "frame",
            "ambiguous",
            "reparent",
            "hidden",
            "disabled",
            "moved",
            "name",
            "role",
            "action",
            "index",
            "gone",
        ] {
            let (mut core, stamp, node) = offered_button();
            let ready = core.prepare("0x5", stamp, node, action::CLICK).unwrap();
            let bus = &mut core.bus;
            let button = key(":1.7", "/w/button");
            let frame = key(":1.7", "/w");
            let target = bus.nodes.get_mut(&button).unwrap();
            match change {
                "owner" => bus.nodes.get_mut(&frame).unwrap().children[0].0 = ":1.8".into(),
                "process" => bus.apps[0].1 += 1,
                "frame" => bus.nodes.get_mut(&frame).unwrap().name = "Other".into(),
                "ambiguous" => bus.gtk_window(":1.7", 700, "/other", "Notes", (400, 300)),
                "reparent" => bus.nodes.get_mut(&frame).unwrap().children.swap(0, 1),
                "hidden" => target.states = AtspiStates::of(&[st::SENSITIVE, st::FOCUSABLE]),
                "disabled" => target.states = AtspiStates::of(&[st::SHOWING, st::VISIBLE, st::FOCUSABLE]),
                "moved" => target.extents.as_mut().unwrap().0 += 1,
                "name" => target.name = "Discard".into(),
                "role" => target.role = 61,
                "action" => target.actions[1] = "toggle".into(),
                "index" => target.actions.reverse(),
                "gone" => {
                    bus.nodes.remove(&button);
                }
                _ => unreachable!(),
            }
            assert!(core.prepare("0x5", stamp, node, action::CLICK).is_none(), "{change}");
            assert_eq!(core.invoke(ready), 0, "{change} after ready");
            assert!(core.bus.calls.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_changed_toolkit_action_has_a_new_offer_even_when_its_tree_bit_is_unchanged() {
        let (mut core, stamp, node) = offered_button();
        let target = key(":1.7", "/w/button");
        core.bus.nodes.get_mut(&target).unwrap().actions[1] = "toggle".into();
        let updates = core.refresh(None);
        let [Output::Give { stamp: next, nodes, .. }] = updates.as_slice() else {
            panic!()
        };
        assert!(nodes.is_empty());
        assert_ne!(*next, stamp);
        assert!(core.prepare("0x5", stamp, node, action::CLICK).is_none());
        assert!(core.prepare("0x5", *next, node, action::CLICK).is_some());
        core.bus.nodes.get_mut(&target).unwrap().actions.push("click".into());
        let outputs = core.refresh(None);
        let [Output::Give { stamp, .. }] = outputs.as_slice() else {
            panic!()
        };
        assert_eq!(core.windows["0x5"].sent[&node].actions & action::CLICK, 0);
        assert_ne!(core.windows["0x5"].sent[&node].actions & action::SHOW_CONTEXT_MENU, 0);
        assert!(core.prepare("0x5", *stamp, node, action::CLICK).is_none());
    }

    #[test]
    fn a_windows_tree_is_given_in_accesskits_vocabulary_with_its_acts_and_places() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x9", 700, "Notes", (400, 300)));
        let (nodes, removes, focus) = given(&outputs);
        assert!(removes.is_empty());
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
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.7", 800, "/w", "page - Chromium", (1050, 940));
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(Watch {
            window_id: "0x4".into(),
            pid: 800,
            title: "page - Chromium".into(),
            alike: 1,
            geometry: (10, 10, 1030, 920),
            surface: (1050, 940),
            scale_120: SCALE_ONE,
        });
        let (nodes, _, _) = given(&outputs);
        let button = nodes.iter().find(|n| n.role == "button").unwrap();
        assert_eq!((button.x, button.y), (20, 69));
        assert_eq!(frame_offset((0, 0, 400, 300), &watch("0x1", 1, "", (400, 300))), (0, 0));
        assert_eq!(
            frame_offset((0, 0, 400, 300), &watch("0x1", 1, "", (406, 333))),
            (3, 30)
        );
        assert_eq!(frame_offset((0, 0, 100, 100), &watch("0x1", 1, "", (406, 333))), (0, 0));
    }

    #[test]
    fn a_window_is_matched_among_its_processs_by_title_then_size_and_never_guessed() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        bus.gtk_window(":1.5", 700, "/w2", "Other", (420, 320));
        bus.gtk_window(":1.5", 700, "/w3", "Notes", (300, 220));
        bus.gtk_window(":1.9", 900, "/w1", "Other", (420, 320));
        let mut bridge = BridgeCore::new(bus);

        let other = bridge.watch(watch("0x2", 700, "Other", (420, 320)));
        assert_eq!(given(&other).0[0].name, "Other");
        bridge.watch(watch("0x3", 700, "Notes", (300, 220)));
        assert_eq!(bridge.windows["0x3"].frame, Some(key(":1.5", "/w3")));
        bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        assert_eq!(bridge.windows["0x1"].frame, Some(key(":1.5", "/w1")));

        bridge.bus.gtk_window(":1.5", 700, "/w4", "Notes", (400, 300));
        let outputs = bridge.watch(watch("0x5", 700, "Notes", (400, 300)));
        let [Output::Unavailable { window_id, message }] = outputs.as_slice() else {
            panic!("{outputs:?}");
        };
        assert_eq!(window_id, "0x5");
        assert!(message.contains("2 windows titled \"Notes\" of this size"), "{message}");

        let outputs = bridge.watch(watch("0x6", 700, "Gone", (400, 300)));
        assert!(matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("titled \"Gone\"")));
        let outputs = bridge.watch(watch("0x7", 4242, "foot", (400, 300)));
        assert!(
            matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("not on the accessibility bus"))
        );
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
        assert!(bridge.refresh(Some(":1.5")).is_empty());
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
        assert!(
            nodes
                .iter()
                .filter(|n| n.parent != 0)
                .all(|n| n.name.len() <= NAME_BYTES && n.name.chars().all(|c| c == 'é'))
        );
    }

    #[test]
    fn a_window_whose_siblings_cannot_all_be_read_is_not_guessed() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        bus.gtk_window(":1.5", 700, "/w2", "Notes", (300, 220));
        bus.nodes.remove(&key(":1.5", "/w1"));
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        assert!(
            matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("could not read every window")),
            "{outputs:?}"
        );
    }

    #[test]
    fn with_several_windows_one_title_is_not_enough_without_the_size() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        bus.gtk_window(":1.5", 700, "/w2", "Other", (420, 320));
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x1", 700, "Notes", (900, 700)));
        assert!(matches!(&outputs[..], [Output::Unavailable { .. }]), "{outputs:?}");
        let mut one = FakeBus::default();
        one.gtk_window(":1.6", 701, "/w1", "Solo", (400, 300));
        let mut bridge = BridgeCore::new(one);
        assert!(matches!(
            &bridge.watch(watch("0x2", 701, "Solo", (900, 700)))[..],
            [Output::Unavailable { .. }]
        ));
        assert!(matches!(
            &bridge.watch(watch("0x3", 701, "Solo", (400, 300)))[..],
            [Output::Give { .. }]
        ));
        let mut qt = FakeBus::default();
        qt.gtk_window(":1.7", 702, "/w1", "Tree Qt", (400, 300));
        qt.gtk_window(":1.7", 702, "/w2", "Tree Qt", (200, 150));
        let mut bridge = BridgeCore::new(qt);
        bridge.watch(watch("0x3", 702, "Tree Qt", (406, 333)));
        assert_eq!(bridge.windows["0x3"].frame, Some(key(":1.7", "/w1")));
    }

    #[test]
    fn a_frame_that_takes_another_title_is_matched_again() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        bus.gtk_window(":1.5", 700, "/w2", "Draft", (400, 300));
        let mut bridge = BridgeCore::new(bus);
        bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        assert_eq!(bridge.windows["0x1"].frame, Some(key(":1.5", "/w1")));
        bridge.bus.nodes.get_mut(&key(":1.5", "/w1")).unwrap().name = "Draft".into();
        bridge.bus.nodes.get_mut(&key(":1.5", "/w2")).unwrap().name = "Notes".into();
        bridge.refresh(None);
        assert_eq!(bridge.windows["0x1"].frame, Some(key(":1.5", "/w2")));
    }

    #[test]
    fn a_walk_is_bounded_in_what_it_asks_and_reads_no_node_twice() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Big", (400, 300));
        let frame = key(":1.5", "/w1");
        let mut children = vec![frame.clone()];
        for i in 0..20_000 {
            let k = key(":1.5", &format!("/w1/hidden{i}"));
            children.push(k.clone());
            bus.nodes.insert(
                k,
                RawNode {
                    role: 32,
                    states: AtspiStates::of(&[st::SENSITIVE]),
                    ..RawNode::default()
                },
            );
        }
        bus.nodes.get_mut(&frame).unwrap().children = children;
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x1", 700, "Big", (400, 300)));
        assert!(
            matches!(&outputs[..], [Output::Give { nodes, .. }] if nodes.len() == 1),
            "{outputs:?}"
        );
        assert!(bridge.bus.reads <= MAX_READS + 16, "{} reads", bridge.bus.reads);
    }

    #[test]
    fn a_password_fields_text_is_never_given() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Login", (400, 300));
        let entry = key(":1.5", "/w1/entry");
        let node = bus.nodes.get_mut(&entry).unwrap();
        node.role = 40;
        node.text = Some("hunter2".into());
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x1", 700, "Login", (400, 300)));
        let (nodes, _, _) = given(&outputs);
        let field = nodes.iter().find(|n| n.role == "password_input").unwrap();
        assert_eq!(field.value, "");
    }

    #[test]
    fn a_resync_gives_the_whole_tree_to_replace_what_fulcrum_holds() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        let mut bridge = BridgeCore::new(bus);
        let first = bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        assert!(matches!(&first[..], [Output::Give { replace: true, .. }]));
        bridge.bus.nodes.get_mut(&key(":1.5", "/w1/button")).unwrap().name = "Saved".into();
        let change = bridge.refresh(None);
        assert!(matches!(&change[..], [Output::Give { replace: false, nodes, .. }] if nodes.len() == 1));
        let whole = bridge.resync("0x1");
        assert!(
            matches!(&whole[..], [Output::Give { replace: true, nodes, removes, .. }] if nodes.len() == 3 && removes.is_empty()),
            "{whole:?}"
        );
    }

    #[test]
    fn a_sibling_is_not_chosen_when_a_windows_place_cannot_be_read() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        bus.gtk_window(":1.5", 700, "/w2", "Notes", (402, 300));
        bus.nodes.get_mut(&key(":1.5", "/w1")).unwrap().extents = None;
        let mut bridge = BridgeCore::new(bus);
        let outputs = bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        assert!(
            matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("could not read every window")),
            "{outputs:?}"
        );
    }

    #[test]
    fn an_apps_extreme_places_do_not_overflow() {
        let w = Watch {
            window_id: "0x1".into(),
            pid: 1,
            title: String::new(),
            alike: 1,
            geometry: (i32::MAX, i32::MIN, i32::MAX, 300),
            surface: (i32::MIN, i32::MAX),
            scale_120: SCALE_ONE,
        };
        for frame in [
            (i32::MIN, i32::MIN, i32::MIN, i32::MIN),
            (i32::MAX, i32::MAX, i32::MAX, i32::MAX),
            (0, 0, i32::MIN, 300),
        ] {
            let _ = frame_offset(frame, &w);
            let _ = fits((frame.2, frame.3), &w);
        }
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Far", (400, 300));
        bus.nodes.get_mut(&key(":1.5", "/w1/button")).unwrap().extents = Some((i32::MAX, i32::MIN, 10, 10));
        bus.nodes.get_mut(&key(":1.5", "/w1")).unwrap().extents = Some((i32::MIN, i32::MAX, 400, 300));
        let mut bridge = BridgeCore::new(bus);
        assert!(matches!(
            &bridge.watch(watch("0x1", 700, "Far", (400, 300)))[..],
            [Output::Give { .. }]
        ));
    }

    #[test]
    fn a_refused_whole_tree_is_given_again_at_the_next_read_not_at_once() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        let mut bridge = BridgeCore::new(bus);
        bridge.watch(watch("0x1", 700, "Notes", (400, 300)));
        let reads = bridge.bus.reads;
        assert!(bridge.forget("0x1"));
        assert_eq!(bridge.bus.reads, reads);
        assert!(!bridge.forget("0x9"));
        let next = bridge.refresh(None);
        assert!(
            matches!(&next[..], [Output::Give { replace: true, nodes, .. }] if nodes.len() == 3),
            "{next:?}"
        );
    }

    #[test]
    fn no_tree_is_chosen_while_a_window_titled_alike_is_not_on_the_bus() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.5", 700, "/w2", "Notes", (400, 300));
        let mut bridge = BridgeCore::new(bus);
        let mut shared = watch("0x1", 700, "Notes", (400, 300));
        shared.alike = 2;
        let outputs = bridge.watch(shared);
        assert!(
            matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("Not every window")),
            "{outputs:?}"
        );
        bridge.bus.gtk_window(":1.5", 700, "/w1", "Notes", (400, 300));
        let outputs = bridge.refresh(None);
        assert!(
            matches!(&outputs[..], [Output::Unavailable { message, .. }] if message.contains("of this size")),
            "{outputs:?}"
        );
    }

    #[test]
    fn a_toolkit_reporting_device_pixels_on_a_scaled_display_is_matched_and_unscaled() {
        let mut bus = FakeBus::default();
        bus.gtk_window(":1.8", 850, "/w1", "Studio Settings", (1470, 1080));
        bus.nodes.get_mut(&key(":1.8", "/w1/button")).unwrap().extents = Some((30, 150, 216, 60));
        let mut bridge = BridgeCore::new(bus);
        let mut w = watch("0x2", 850, "Studio Settings", (980, 720));
        w.scale_120 = 180;
        let outputs = bridge.watch(w);
        let (nodes, _, _) = given(&outputs);
        let root = &nodes[0];
        assert_eq!((root.x, root.y, root.width, root.height), (0, 0, 980, 720));
        let button = nodes.iter().find(|n| n.role == "button").unwrap();
        assert_eq!((button.x, button.y, button.width, button.height), (20, 100, 144, 40));

        let mut bus2 = FakeBus::default();
        bus2.gtk_window(":1.9", 851, "/w1", "Studio Settings", (800, 600));
        bus2.nodes.get_mut(&key(":1.9", "/w1/button")).unwrap().extents = Some((60, 158, 740, 68));
        let mut bridge2 = BridgeCore::new(bus2);
        let mut w2 = watch("0x3", 851, "Studio Settings", (400, 300));
        w2.scale_120 = 240;
        let outputs2 = bridge2.watch(w2);
        let (nodes2, _, _) = given(&outputs2);
        let button2 = nodes2.iter().find(|n| n.role == "button").unwrap();
        assert_eq!((button2.x, button2.y, button2.width, button2.height), (30, 79, 370, 34));

        let mut bus_gtk = FakeBus::default();
        bus_gtk.gtk_window(":1.10", 852, "/w1", "Notes", (400, 300));
        let mut bridge_gtk = BridgeCore::new(bus_gtk);
        let mut w_gtk = watch("0x4", 852, "Notes", (400, 300));
        w_gtk.scale_120 = 240;
        let outputs_gtk = bridge_gtk.watch(w_gtk);
        let (nodes_gtk, _, _) = given(&outputs_gtk);
        let button_gtk = nodes_gtk.iter().find(|n| n.role == "button").unwrap();
        assert_eq!(
            (button_gtk.x, button_gtk.y, button_gtk.width, button_gtk.height),
            (30, 79, 370, 34)
        );

        let mut bus_1x = FakeBus::default();
        bus_1x.gtk_window(":1.11", 853, "/w1", "Notes", (800, 600));
        let mut bridge_1x = BridgeCore::new(bus_1x);
        let outputs_1x = bridge_1x.watch(watch("0x5", 853, "Notes", (400, 300)));
        assert!(matches!(&outputs_1x[..], [Output::Unavailable { .. }]));

        let shadow_watch = Watch {
            window_id: "0x6".into(),
            pid: 854,
            title: "Shadowed".into(),
            alike: 1,
            geometry: (20, 20, 400, 300),
            surface: (440, 340),
            scale_120: 180,
        };
        assert_eq!(
            frame_transform((0, 0, 660, 510), &shadow_watch),
            Some(((-30, -30), 180))
        );

        assert_eq!(frame_transform((0, 0, 1200, 900), &shadow_watch), None);

        struct ResizingBus {
            inner: FakeBus,
            frame: NodeKey,
            walk_extents: Option<(i32, i32, i32, i32)>,
        }
        impl Bus for ResizingBus {
            fn apps(&mut self) -> Result<Vec<(NodeKey, u32)>, String> {
                self.inner.apps()
            }
            fn summary(&mut self, key: &NodeKey) -> Result<Summary, String> {
                self.inner.summary(key)
            }
            fn node(&mut self, key: &NodeKey) -> Result<RawNode, String> {
                let mut n = self.inner.node(key)?;
                if *key == self.frame {
                    n.extents = self.walk_extents;
                }
                Ok(n)
            }
        }
        let mut inner = FakeBus::default();
        inner.gtk_window(":1.12", 855, "/w1", "Studio Settings", (1470, 1080));
        let mut bridge_resize = BridgeCore::new(ResizingBus {
            inner,
            frame: key(":1.12", "/w1"),
            walk_extents: Some((0, 0, 1960, 1440)),
        });
        let mut w_resize = watch("0x7", 855, "Studio Settings", (980, 720));
        w_resize.scale_120 = 180;
        let out_resize = bridge_resize.watch(w_resize);
        assert!(
            matches!(
                &out_resize[..],
                [Output::Unavailable { message, .. }] if message.contains("no longer matched its size")
            ),
            "{out_resize:?}"
        );
    }
}
