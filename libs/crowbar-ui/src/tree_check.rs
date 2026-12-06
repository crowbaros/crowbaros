// SPDX-License-Identifier: MIT
//! Shared window-tree audit helpers for CrowbarOS GPUI apps (ADR 0047, #542).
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

use std::fmt;

use gpui::{
    Pixels, Point, Role,
    accesskit::{NodeId, Rect, Toggled, TreeUpdate},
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
        let cx = ((rect.x0 + rect.x1) * 0.5) as f32 / scale_factor;
        let cy = ((rect.y0 + rect.y1) * 0.5) as f32 / scale_factor;
        Some(point(px(cx), px(cy)))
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
}

/// Audits a captured AccessKit [`TreeUpdate`]: fails if no tree was emitted,
/// if the tree contains no controls besides the root window, or if any control
/// lacks a non-empty name.
pub fn audit_tree(update: Option<&TreeUpdate>) -> Result<TreeReport, Vec<TreeIssue>> {
    let Some(update) = update else {
        return Err(vec![TreeIssue::NoTree]);
    };
    let root_id = update.tree.as_ref().map(|t| t.root).unwrap_or(NodeId(0));
    let mut window_title = None;
    let mut controls = Vec::new();
    let mut issues = Vec::new();

    for (id, node) in &update.nodes {
        if *id == root_id && node.role() == Role::Window {
            window_title = node.label().map(str::to_string);
            continue;
        }
        // Synthetic TextRun leaves belong to a parent TextInput/Document and
        // carry text content in `value()` rather than a control name.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ButtonVariant, TextInput, UiPalette, action_button, action_chip};
    use gpui::{
        Context, Entity, FocusHandle, Modifiers, Render, TestAppContext, VisualTestContext, Window, div, prelude::*,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    struct EmptyView;
    impl Render for EmptyView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child("Nothing accessible here")
        }
    }

    struct UnnamedButtonView;
    impl Render for UnnamedButtonView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().id("unnamed").role(Role::Button).child("Click")
        }
    }

    struct BlankLabelButtonView;
    impl Render for BlankLabelButtonView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().id("blank").role(Role::Button).aria_label("   ").child("Click")
        }
    }

    struct NamedControlsView {
        btn_focus: FocusHandle,
        disabled_focus: FocusHandle,
        clicks: Rc<Cell<usize>>,
        text_input: Entity<TextInput>,
        password_input: Entity<TextInput>,
    }

    impl Render for NamedControlsView {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let p = UiPalette::default();
            let clicks = self.clicks.clone();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_4()
                .child(action_button(
                    "save-btn",
                    &self.btn_focus,
                    "Save",
                    p,
                    window,
                    ButtonVariant::Primary,
                    true,
                    move |_, _| clicks.set(clicks.get() + 1),
                ))
                .child(action_button(
                    "undo-btn",
                    &self.disabled_focus,
                    "Undo",
                    p,
                    window,
                    ButtonVariant::Secondary,
                    false,
                    |_, _| {},
                ))
                .child(action_chip("filter-chip", "Dark", p, true).aria_selected(true))
                .child(self.text_input.clone())
                .child(self.password_input.clone())
        }
    }

    #[gpui::test]
    fn fails_for_a_window_with_accessibility_disabled(cx: &mut TestAppContext) {
        cx.disable_accessibility();
        let (_, cx): (Entity<EmptyView>, &mut VisualTestContext) = cx.add_window_view(|_, _| EmptyView);
        assert_eq!(check_window_tree(cx), Err(vec![TreeIssue::NoTree]));
    }

    #[gpui::test]
    fn fails_for_a_window_with_no_controls_in_its_tree(cx: &mut TestAppContext) {
        let (_, cx): (Entity<EmptyView>, &mut VisualTestContext) = cx.add_window_view(|_, _| EmptyView);
        assert_eq!(check_window_tree(cx), Err(vec![TreeIssue::EmptyTree]));
    }

    #[gpui::test]
    fn fails_for_a_control_with_no_name_or_blank_name(cx: &mut TestAppContext) {
        let (_, cx): (Entity<UnnamedButtonView>, &mut VisualTestContext) = cx.add_window_view(|_, _| UnnamedButtonView);
        let err = check_window_tree(cx).unwrap_err();
        assert!(
            matches!(err.as_slice(), [TreeIssue::UnnamedControl { role: Role::Button, .. }]),
            "{err:?}"
        );
    }

    #[gpui::test]
    fn fails_for_a_control_with_whitespace_only_name(cx: &mut TestAppContext) {
        let (_, cx): (Entity<BlankLabelButtonView>, &mut VisualTestContext) =
            cx.add_window_view(|_, _| BlankLabelButtonView);
        let err = check_window_tree(cx).unwrap_err();
        assert!(
            matches!(err.as_slice(), [TreeIssue::UnnamedControl { role: Role::Button, .. }]),
            "{err:?}"
        );
    }

    struct UnnamedTextInputView {
        input: Entity<TextInput>,
    }
    impl Render for UnnamedTextInputView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(self.input.clone())
        }
    }

    #[gpui::test]
    fn fails_for_an_unnamed_text_input(cx: &mut TestAppContext) {
        let (_, cx): (Entity<UnnamedTextInputView>, &mut VisualTestContext) = cx.add_window_view(|_, cx| {
            let input = cx.new(|cx| TextInput::new("", 32, cx));
            UnnamedTextInputView { input }
        });
        let err = check_window_tree(cx).unwrap_err();
        assert!(
            matches!(
                err.as_slice(),
                [TreeIssue::UnnamedControl {
                    role: Role::TextInput,
                    ..
                }]
            ),
            "{err:?}"
        );
    }

    #[gpui::test]
    fn fails_for_an_unnamed_password_input(cx: &mut TestAppContext) {
        let (_, cx): (Entity<UnnamedTextInputView>, &mut VisualTestContext) = cx.add_window_view(|_, cx| {
            let input = cx.new(|cx| TextInput::new_masked("", 32, cx));
            UnnamedTextInputView { input }
        });
        let err = check_window_tree(cx).unwrap_err();
        assert!(
            matches!(
                err.as_slice(),
                [TreeIssue::UnnamedControl {
                    role: Role::PasswordInput,
                    ..
                }]
            ),
            "{err:?}"
        );
    }

    #[gpui::test]
    fn passes_for_named_controls_reports_states_protects_passwords_and_clicks_land(cx: &mut TestAppContext) {
        let clicks = Rc::new(Cell::new(0));
        let clicks_ref = clicks.clone();
        let (view, cx): (Entity<NamedControlsView>, &mut VisualTestContext) = cx.add_window_view(|window, cx| {
            window.set_window_title("Tree Test");
            let text_input = cx.new(|cx| {
                let mut input = TextInput::new("Snapshot name", 48, cx).with_aria_label("Snapshot name");
                input.set_text("before-upgrade", cx);
                input
            });
            let password_input = cx.new(|cx| {
                let mut input = TextInput::new_masked("Type passphrase…", 64, cx).with_aria_label("Wi-Fi passphrase");
                input.set_text("hunter2-secret", cx);
                input
            });
            NamedControlsView {
                btn_focus: cx.focus_handle().tab_stop(true),
                disabled_focus: cx.focus_handle().tab_stop(true),
                clicks: clicks_ref,
                text_input,
                password_input,
            }
        });

        let report = assert_window_tree(cx);
        assert_eq!(report.window_title.as_deref(), Some("Tree Test"));

        let save = report.find(Role::Button, "Save").expect("Save button in tree");
        assert!(!save.disabled);
        let undo = report.find(Role::Button, "Undo").expect("Undo button in tree");
        assert!(undo.disabled, "disabled button reports disabled state");
        let chip = report.find(Role::Button, "Dark").expect("Dark chip in tree");
        assert_eq!(chip.selected, Some(true));

        let text = report
            .find(Role::TextInput, "Snapshot name")
            .expect("TextInput in tree");
        assert_eq!(text.value.as_deref(), Some("before-upgrade"));

        let pass = report
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .expect("PasswordInput in tree");
        assert_eq!(pass.value, None, "password input must never expose secret value");

        // Visually revealing a sensitive input ("Show passphrase") must keep it
        // as PasswordInput and never publish the secret in aria_value or TextRun.
        cx.update(|_, cx| {
            let pw = view.read(cx).password_input.clone();
            pw.update(cx, |input, cx| input.set_masked(false, cx));
        });
        let raw_after_reveal = capture_window_tree(cx).expect("tree update after unmask");
        let revealed = audit_tree(Some(&raw_after_reveal)).expect("valid tree after unmask");
        let pass_revealed = revealed
            .find(Role::PasswordInput, "Wi-Fi passphrase")
            .expect("unmasked sensitive input stays PasswordInput");
        assert_eq!(
            pass_revealed.value, None,
            "unmasked sensitive input must never expose secret value"
        );
        assert!(
            raw_after_reveal
                .nodes
                .iter()
                .all(|(_, node)| node.value() != Some("hunter2-secret")),
            "secret must not appear on any AccessKit node (including TextRun) after unmask"
        );

        // Clicking at tree bounds works at both 1x and HiDPI (2x) scale factors.
        let scale = cx.update(|window, _| window.scale_factor());
        let center = save.center_logical(scale).expect("Save button has non-empty bounds");
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(clicks.get(), 1, "clicking at the tree's bounds activates the control");

        cx.simulate_scale_factor_change(2.0);
        cx.run_until_parked();
        let hidpi_report = assert_window_tree(cx);
        let hidpi_save = hidpi_report.find(Role::Button, "Save").expect("Save button in 2x tree");
        let hidpi_scale = cx.update(|window, _| window.scale_factor());
        assert_eq!(hidpi_scale, 2.0);
        let hidpi_center = hidpi_save
            .center_logical(hidpi_scale)
            .expect("Save button has non-empty bounds at 2x");
        cx.simulate_click(hidpi_center, Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            clicks.get(),
            2,
            "clicking at unscaled 2x tree bounds activates the control"
        );
    }
}
