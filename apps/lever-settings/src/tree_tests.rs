// SPDX-License-Identifier: MIT
use crate::gallery::{GalleryBackend, state_for_scene};
use crate::view::LeverSettingsView;
use crowbar_ui::assert_window_tree;
use gpui::{Entity, Role, TestAppContext, VisualTestContext, px, size};
use std::sync::Arc;

fn open<'a>(scene: &str, cx: &'a mut TestAppContext) -> (Entity<LeverSettingsView>, &'a mut VisualTestContext) {
    let state = state_for_scene(scene).unwrap();
    let (view, window) =
        cx.add_window_view(|w, cx| LeverSettingsView::new(state, Arc::new(GalleryBackend), None, w, cx));
    window.simulate_resize(size(px(800.), px(640.)));
    window.run_until_parked();
    (view, window)
}

#[gpui::test]
fn setup_actions_are_available_at_the_minimum_size(cx: &mut TestAppContext) {
    for (scene, action) in [
        ("add-step-1", "Continue"),
        ("add-step-2", "Continue"),
        ("add-step-3", "Add harness"),
    ] {
        let (_view, window) = open(scene, cx);
        let tree = assert_window_tree(window);
        let scale = f64::from(window.update(|window, _| window.scale_factor()));
        for name in ["Cancel", action] {
            let button = tree.find(Role::Button, name).unwrap();
            assert!(!button.hidden && !button.disabled, "{scene} {name}");
            let b = button.bounds.unwrap();
            assert!(
                b.x0 >= 0. && b.x1 <= 800. * scale && b.y0 >= 0. && b.y1 <= 640. * scale && b.y1 - b.y0 >= 26. * scale,
                "{scene} {name} {b:?}"
            );
        }
        window.update(|w, _| w.remove_window());
    }
}

#[gpui::test]
fn offline_settings_announce_unavailable_actions_and_keep_navigation(cx: &mut TestAppContext) {
    let (view, window) = open("stopped", cx);
    let tree = assert_window_tree(window);
    let add = tree.find(Role::Button, "Add harness").unwrap();
    assert!(add.disabled);
    let scale = window.update(|window, _| window.scale_factor());
    window.simulate_click(add.center_logical(scale).unwrap(), gpui::Modifiers::none());
    window.run_until_parked();
    view.read_with(window, |view, _| assert!(view.state.add_wizard.is_none()));
    let general = tree.find(Role::Tab, "General").unwrap();
    assert!(!general.disabled);
    window.simulate_click(general.center_logical(scale).unwrap(), gpui::Modifiers::none());
    window.run_until_parked();
    let tree = assert_window_tree(window);
    assert_eq!(tree.find(Role::Tab, "General").unwrap().selected, Some(true));
}

#[gpui::test]
fn cancelling_setup_with_the_keyboard_discards_the_masked_field(cx: &mut TestAppContext) {
    for action in ["add-wizard-cancel", "add-wizard-close"] {
        let (view, window) = open("add-step-3", cx);
        window.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.wiz_new_env_sensitive = true;
                v.wiz_new_env_secret_input
                    .update(cx, |i, cx| i.set_text("example value", cx));
                w.focus(&v.focus_for(action, cx), cx);
                cx.notify();
            })
        });
        window.run_until_parked();
        let tree = assert_window_tree(window);
        assert!(
            tree.controls.iter().all(|c| !c.name.contains("example value")
                && !c.value.as_deref().is_some_and(|x| x.contains("example value")))
        );
        window.simulate_keystrokes("enter");
        window.run_until_parked();
        view.read_with(window, |v, cx| {
            assert!(v.state.add_wizard.is_none());
            assert!(v.wiz_new_env_secret_input.read(cx).text().is_empty());
            assert!(!v.wiz_new_env_sensitive);
        });
        window.update(|w, _| w.remove_window());
    }
}
