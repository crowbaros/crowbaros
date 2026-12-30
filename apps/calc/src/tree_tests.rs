// SPDX-License-Identifier: MIT
use super::*;
use crowbar_ui::assert_window_tree;
use gpui::{Role, TestAppContext, VisualTestContext};

fn window(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(init);
    let (_, win) = cx.add_window_view(|w, cx| {
        let calc = cx.new(|cx| Calc::new(w, cx));
        Root::new(calc, w, cx)
    });
    win.simulate_resize(size(px(900.), px(760.)));
    win.run_until_parked();
    win
}

#[gpui::test]
fn a_digit_at_its_reported_position_and_a_typed_digit_share_the_expression(cx: &mut TestAppContext) {
    let win = window(cx);
    let initial = assert_window_tree(win);
    assert!(initial.assert_visible(Role::Button, "Copy result").disabled);
    initial.assert_visible(Role::Button, "7").click(win);
    for digits in ["7", "72"] {
        if digits == "72" {
            win.simulate_keystrokes("2");
        }
        let tree = assert_window_tree(win);
        assert_eq!(
            tree.assert_visible(Role::TextInput, "Expression").value.as_deref(),
            Some(digits)
        );
        tree.assert_visible(Role::Status, &format!("Result {digits}"));
        assert!(!tree.assert_visible(Role::Button, "Copy result").disabled);
    }
}

#[gpui::test]
fn the_scientific_command_and_the_advertised_seven_reach_calculator(cx: &mut TestAppContext) {
    use gpui::{
        WindowTreeAction,
        accesskit::{Action, ActionRequest, TreeId},
    };

    let win = window(cx);
    let initial = assert_window_tree(win);
    assert_eq!(initial.assert_visible(Role::Button, "Standard").selected, Some(true));
    assert!(win.last_a11y_commands().contains(&"calc::Scientific"));
    let command = WindowTreeAction::Command("calc::Scientific".into());
    assert!(win.update(|w, cx| w.dispatch_tree_action(|| Some(command), cx)));
    let scientific = assert_window_tree(win);
    assert_eq!(
        scientific.assert_visible(Role::Button, "Scientific").selected,
        Some(true)
    );
    scientific.assert_visible(Role::Button, "sin(");
    let seven = scientific.assert_visible(Role::Button, "7");
    let at = seven.center_logical(win.update(|w, _| w.scale_factor())).unwrap();
    win.simulate_mouse_move(at, None, gpui::Modifiers::none());
    win.run_until_parked();
    let click = WindowTreeAction::Control(ActionRequest {
        action: Action::Click,
        target_node: seven.id,
        target_tree: TreeId::ROOT,
        data: None,
    });
    assert!(win.update(|w, cx| w.dispatch_tree_action(|| Some(click), cx)));
    let done = assert_window_tree(win);
    assert_eq!(
        done.assert_visible(Role::TextInput, "Expression").value.as_deref(),
        Some("7")
    );
    done.assert_visible(Role::Status, "Result 7");
}

#[gpui::test]
fn every_mode_names_its_keys_and_marks_only_the_current_choices(cx: &mut TestAppContext) {
    let win = window(cx);
    for (shortcut, current, extra) in [
        ("alt-1", "Standard", "."),
        (
            "alt-2",
            "Scientific",
            ". sin( cos( tan( ln( log( sqrt( asin( acos( atan( exp( pi e",
        ),
        ("alt-3", "Programmer", "A B C D E F AND OR XOR NOT << >> 0x 0o 0b"),
    ] {
        win.simulate_keystrokes(shortcut);
        let tree = assert_window_tree(win);
        assert_eq!(tree.window_title.as_deref(), Some("Calculator"));
        assert!(tree.assert_visible(Role::TextInput, "Expression").focused);
        tree.assert_visible(Role::Status, "Result 0");
        for mode in ["Standard", "Scientific", "Programmer"] {
            let choice = tree.assert_visible(Role::Button, mode);
            assert!(!choice.disabled);
            assert_eq!(choice.selected, Some(mode == current));
        }
        for name in "0 1 2 3 4 5 6 7 8 9 ( ) % ^ / * - +"
            .split_whitespace()
            .chain(extra.split_whitespace())
            .chain(["Clear expression"])
        {
            assert!(!tree.assert_visible(Role::Button, name).disabled, "{name}");
        }
        for name in ["=", "Copy result", "Clear history"] {
            assert!(tree.assert_visible(Role::Button, name).disabled, "{name}");
        }
        if current == "Programmer" {
            for width in ["8-bit", "16-bit", "32-bit", "64-bit"] {
                let choice = tree.assert_visible(Role::Button, width);
                assert!(!choice.disabled);
                assert_eq!(choice.selected, Some(width == "64-bit"));
            }
        }
    }
}

#[gpui::test]
fn the_tree_follows_edits_errors_and_reusing_a_programmer_result(cx: &mut TestAppContext) {
    let win = window(cx);
    win.simulate_scale_factor_change(2.);
    win.simulate_input("1/0");
    let failed = assert_window_tree(win);
    failed.assert_visible(Role::Alert, "Cannot divide by zero.");
    assert!(failed.assert_visible(Role::Button, "=").disabled);
    assert!(failed.assert_visible(Role::Button, "Copy result").disabled);

    win.simulate_keystrokes("escape alt-3");
    for key in ["8-bit", "NOT", "0"] {
        assert_window_tree(win).assert_visible(Role::Button, key).click(win);
    }
    let ready = assert_window_tree(win);
    assert_eq!(
        ready.assert_visible(Role::TextInput, "Expression").value.as_deref(),
        Some("NOT 0")
    );
    assert_eq!(ready.assert_visible(Role::Button, "8-bit").selected, Some(true));
    for text in ["Result 255", "HEX 0xFF", "DEC 255", "OCT 0o377", "BIN 0b11111111"] {
        ready.assert_visible(Role::Status, text);
    }
    assert!(!ready.assert_visible(Role::Button, "Copy result").disabled);
    ready.assert_visible(Role::Button, "=").click(win);
    assert_window_tree(win).assert_visible(Role::Status, "Added to history");
    win.simulate_keystrokes("alt-1 escape");
    let entry = "NOT 0 = 255 · Programmer · 8-bit";
    assert_window_tree(win).assert_visible(Role::Button, entry).click(win);
    let restored = assert_window_tree(win);
    assert_eq!(restored.assert_visible(Role::Button, "Programmer").selected, Some(true));
    restored.assert_visible(Role::Status, "Result 255");
    restored.assert_visible(Role::Button, "Clear history").click(win);
    let empty = assert_window_tree(win);
    assert!(empty.find(Role::Button, entry).is_none());
    assert!(empty.assert_visible(Role::Button, "Clear history").disabled);
    empty.assert_visible(Role::Status, "History cleared");
}

#[gpui::test]
fn tab_and_space_press_the_key_that_has_focus(cx: &mut TestAppContext) {
    let win = window(cx);
    win.simulate_keystrokes("tab");
    assert!(assert_window_tree(win).assert_visible(Role::Button, "(").focused);
    win.simulate_keystrokes("space");
    let tree = assert_window_tree(win);
    let field = tree.assert_visible(Role::TextInput, "Expression");
    assert!(field.focused);
    assert_eq!(field.value.as_deref(), Some("("));
    tree.assert_visible(Role::Alert, "Check the expression and parentheses.");
}
