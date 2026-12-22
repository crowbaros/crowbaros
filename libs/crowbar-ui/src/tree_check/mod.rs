// SPDX-License-Identifier: MIT
//! Shared window-tree audit helpers for CrowbarOS GPUI apps (#542).
//!
//! Every first-party GPUI app can call [`assert_window_tree`] in a `#[gpui::test]`
//! to ensure its window publishes an AccessKit tree and every control in that
//! tree has a non-empty name.
//!
//! Note: GPUI emits AccessKit nodes only for elements that declare an explicit
//! `.role(...)`. Shared `crowbar-ui` primitives (`button`, `action_chip`,
//! `TextInput`) set roles automatically; custom interactive elements must set
//! `.role(...)` themselves, and app tests should also assert that expected
//! controls appear in the returned [`TreeReport`].

#[cfg(test)]
mod tests;

use std::{collections::HashMap, fmt};

use gpui::{
    Pixels, Point, Role,
    accesskit::{Node, NodeId, Rect, Toggled, TreeUpdate},
    point, px,
};

/// A defect found when auditing a window's AccessKit tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeIssue {
    /// The window emitted no AccessKit tree update at all.
    NoTree,
    /// The tree contained only the root `Window` node and no controls.
    EmptyTree,
    /// A control node in the tree had a missing or blank name (`label()`).
    UnnamedControl { id: u64, role: Role },
}

impl fmt::Display for TreeIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoTree => write!(f, "window emitted no tree"),
            Self::EmptyTree => write!(f, "window tree contains no controls"),
            Self::UnnamedControl { id, role } => {
                write!(f, "control {id} ({role:?}) has no accessible name")
            }
        }
    }
}

/// One control read from a window's AccessKit tree.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeControl {
    pub id: NodeId,
    pub role: Role,
    pub name: String,
    pub value: Option<String>,
    pub disabled: bool,
    pub focused: bool,
    /// Hidden, or inside a hidden control, as one scrolled wholly out of its
    /// scroll view is. Assistive technology leaves it out unless it has
    /// focus, and GPUI gives it no bounds.
    pub hidden: bool,
    pub selected: Option<bool>,
    pub toggled: Option<Toggled>,
    pub expanded: Option<bool>,
    pub numeric_value: Option<f64>,
    pub bounds: Option<Rect>,
}

impl TreeControl {
    /// Logical window coordinates of the center of this control's AccessKit box,
    /// given the window's scale factor (`window.scale_factor()`).
    pub fn center_logical(&self, scale_factor: f32) -> Option<Point<Pixels>> {
        let rect = self.bounds?;
        if rect.x1 <= rect.x0 || rect.y1 <= rect.y0 || scale_factor <= 0.0 {
            return None;
        }
        let cx = f64::midpoint(rect.x0, rect.x1) as f32 / scale_factor;
        let cy = f64::midpoint(rect.y0, rect.y1) as f32 / scale_factor;
        Some(point(px(cx), px(cy)))
    }

    /// Clicks this control at its reported center, in the window's logical coordinates.
    #[track_caller]
    pub fn click(&self, cx: &mut gpui::VisualTestContext) {
        let (scale, size) = cx.update(|w, _| (w.scale_factor(), w.viewport_size()));
        let Some(at) = self.center_logical(scale) else {
            panic!("{:?} {:?} has no click target", self.role, self.name);
        };
        assert!(
            !self.hidden
                && !self.disabled
                && at.x >= px(0.)
                && at.x < size.width
                && at.y >= px(0.)
                && at.y < size.height,
            "{:?} {:?} is not clickable at {at:?}",
            self.role,
            self.name
        );
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    }
}

/// Audited snapshot of a window's AccessKit tree.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeReport {
    pub window_title: Option<String>,
    pub controls: Vec<TreeControl>,
}

impl TreeReport {
    /// Finds the first control matching both role and exact accessible name.
    pub fn find(&self, role: Role, name: &str) -> Option<&TreeControl> {
        self.controls.iter().find(|c| c.role == role && c.name == name)
    }

    /// Requires exactly one visible control with this role and name and a nonempty box.
    #[track_caller]
    pub fn assert_visible(&self, role: Role, name: &str) -> &TreeControl {
        let mut matches = self
            .controls
            .iter()
            .filter(|c| !c.hidden && c.role == role && c.name == name);
        let Some(control) = matches.next() else {
            panic!("missing visible {role:?} {name:?}");
        };
        assert!(
            matches.next().is_none(),
            "multiple visible {role:?} controls named {name:?}"
        );
        assert!(
            control
                .bounds
                .is_some_and(|r| r.width() > 0. && r.height() > 0. && r.width().is_finite() && r.height().is_finite()),
            "{role:?} {name:?} has no usable bounds"
        );
        control
    }

    /// Pairs of visible controls drawn across each other: their boxes share
    /// more than a pixel each way and neither holds the other.
    pub fn crossings(&self) -> Vec<(&TreeControl, &TreeControl)> {
        let placed: Vec<_> = self
            .controls
            .iter()
            .filter(|c| !c.hidden)
            .filter_map(|c| Some((c, c.bounds?)))
            .collect();
        let holds = |a: Rect, b: Rect| a.x0 <= b.x0 + 1. && a.y0 <= b.y0 + 1. && a.x1 >= b.x1 - 1. && a.y1 >= b.y1 - 1.;
        let mut crossings = Vec::new();
        for (index, (first, a)) in placed.iter().enumerate() {
            for (second, b) in &placed[index + 1..] {
                let shared = a.intersect(*b);
                if shared.width() > 1. && shared.height() > 1. && !holds(*a, *b) && !holds(*b, *a) {
                    crossings.push((*first, *second));
                }
            }
        }
        crossings
    }
}

/// Audits a captured AccessKit [`TreeUpdate`]: fails if no tree was emitted,
/// if the tree contains no controls besides the root window, or if any control
/// lacks a non-empty name.
pub fn audit_tree(update: Option<&TreeUpdate>) -> Result<TreeReport, Vec<TreeIssue>> {
    let Some(update) = update else {
        return Err(vec![TreeIssue::NoTree]);
    };
    let root_id = update.tree.as_ref().map_or(NodeId(0), |t| t.root);
    let mut window_title = None;
    let mut controls = Vec::new();
    let mut issues = Vec::new();
    let parents: HashMap<NodeId, NodeId> = update
        .nodes
        .iter()
        .flat_map(|(id, node)| node.children().iter().map(move |child| (*child, *id)))
        .collect();
    let nodes: HashMap<NodeId, &Node> = update.nodes.iter().map(|(id, node)| (*id, node)).collect();
    // Inherit hidden from ancestors (AccessKit semantics); bound steps by nodes.len() in case of cycles.
    let hidden = |mut id: NodeId| {
        for _ in 0..=nodes.len() {
            if nodes.get(&id).is_some_and(|node| node.is_hidden()) {
                return true;
            }
            match parents.get(&id) {
                Some(parent) => id = *parent,
                None => return false,
            }
        }
        false
    };

    for (id, node) in &update.nodes {
        if *id == root_id && node.role() == Role::Window {
            window_title = node.label().map(str::to_string);
            continue;
        }
        // TextRun leaves carry text in value() rather than a control label(), so skip the unnamed check.
        if node.role() == Role::TextRun {
            continue;
        }
        let name = node.label().unwrap_or_default().trim().to_string();
        if name.is_empty() {
            issues.push(TreeIssue::UnnamedControl {
                id: id.0,
                role: node.role(),
            });
        }
        controls.push(TreeControl {
            id: *id,
            role: node.role(),
            name,
            value: node.value().map(str::to_string),
            disabled: node.is_disabled(),
            focused: *id == update.focus,
            hidden: hidden(*id),
            selected: node.is_selected(),
            toggled: node.toggled(),
            expanded: node.is_expanded(),
            numeric_value: node.numeric_value(),
            bounds: node.bounds(),
        });
    }

    if controls.is_empty() {
        issues.push(TreeIssue::EmptyTree);
    }

    if issues.is_empty() {
        Ok(TreeReport { window_title, controls })
    } else {
        Err(issues)
    }
}

/// Activates accessibility on `cx`'s test window (if not already active),
/// refreshes a frame, and returns the resulting [`TreeUpdate`].
#[cfg(any(test, feature = "test-support"))]
pub fn capture_window_tree(cx: &mut gpui::VisualTestContext) -> Option<TreeUpdate> {
    if cx.last_a11y_tree_update().is_none() {
        cx.activate_a11y()
    } else {
        cx.run_until_parked();
        let _ = cx.refresh();
        cx.run_until_parked();
        cx.last_a11y_tree_update()
    }
}

/// Checks every raw node, including text runs and hidden nodes, for a sensitive substring.
#[track_caller]
pub fn assert_window_omits(cx: &mut gpui::VisualTestContext, sensitive: &str) {
    assert!(!sensitive.is_empty());
    let Some(tree) = capture_window_tree(cx) else {
        panic!("missing window tree")
    };
    for (_, node) in tree.nodes {
        for text in [
            node.label(),
            node.description(),
            node.value(),
            node.placeholder(),
            node.tooltip(),
            node.url(),
        ]
        .into_iter()
        .flatten()
        {
            assert!(!text.contains(sensitive), "sensitive text exposed by {:?}", node.role());
        }
    }
}

/// Captures and audits `cx`'s test window tree.
#[cfg(any(test, feature = "test-support"))]
pub fn check_window_tree(cx: &mut gpui::VisualTestContext) -> Result<TreeReport, Vec<TreeIssue>> {
    let update = capture_window_tree(cx);
    audit_tree(update.as_ref())
}

/// Asserts that `cx`'s test window publishes a tree with at
/// least one control and that every control has a non-empty name.
#[cfg(any(test, feature = "test-support"))]
pub fn assert_window_tree(cx: &mut gpui::VisualTestContext) -> TreeReport {
    match check_window_tree(cx) {
        Ok(report) => report,
        Err(issues) => {
            let lines: Vec<String> = issues.iter().map(ToString::to_string).collect();
            panic!(
                "window tree audit failed ({} issue(s)):\n  - {}",
                lines.len(),
                lines.join("\n  - ")
            );
        }
    }
}
