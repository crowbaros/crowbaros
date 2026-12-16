// SPDX-License-Identifier: MIT

use crate::{FilesApp, SavedState, bootstrap_app, key_bindings, state::Location};
use crowbar_protocol::picker::Picker;
use gpui::Role;
use std::{fs, path::Path};

pub(super) fn save_picker<'a>(
    cx: &'a mut gpui::TestAppContext,
    folder: &Path,
    name: &str,
) -> (gpui::Entity<FilesApp>, &'a mut gpui::VisualTestContext) {
    let spec = Picker {
        title: "Save File".into(),
        accept: "Save".into(),
        directory: false,
        multiple: false,
        folder: None,
        wayland_parent: None,
        save_name: Some(name.into()),
    };
    cx.update(|cx| {
        bootstrap_app(cx);
        crowbar_ui::bind_text_input_keys(cx);
        cx.bind_keys(key_bindings(true));
    });
    let (app, cx) =
        cx.add_window_view(|w, cx| FilesApp::new(folder.to_owned(), false, Some(spec), SavedState::default(), w, cx));
    cx.run_until_parked();
    (app, cx)
}

fn click_control(cx: &mut gpui::VisualTestContext, role: Role, name: &str) {
    let tree = crowbar_ui::assert_window_tree(cx);
    let control = tree.find(role, name).unwrap_or_else(|| panic!("missing {name}"));
    let scale = cx.update(|w, _| w.scale_factor());
    cx.simulate_click(control.center_logical(scale).unwrap(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn icon_controls_report_view_sort_and_inspector_state(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_app, cx) = save_picker(cx, dir.path(), "notes.txt");
    let tree = crowbar_ui::assert_window_tree(cx);
    for name in ["View mode", "Sort", "Inspector"] {
        assert_eq!(tree.find(Role::Button, name).unwrap().expanded, Some(false));
    }
    assert!(tree.find(Role::Button, "New folder").is_none());
    click_control(cx, Role::Button, "View mode");
    let tree = crowbar_ui::assert_window_tree(cx);
    assert_eq!(tree.find(Role::Button, "View mode").unwrap().expanded, Some(true));
    for name in ["List", "Columns", "Grid"] {
        assert_eq!(
            tree.find(Role::RadioButton, name).unwrap().toggled,
            Some((name == "List").into())
        );
    }
    click_control(cx, Role::RadioButton, "Grid");
    let tree = crowbar_ui::assert_window_tree(cx);
    let view = tree.find(Role::Button, "View mode").unwrap();
    assert_eq!(view.expanded, Some(false));
    assert_eq!(view.value.as_deref(), Some("Grid"));
    click_control(cx, Role::Button, "Sort");
    let tree = crowbar_ui::assert_window_tree(cx);
    assert_eq!(tree.find(Role::Button, "Sort").unwrap().expanded, Some(true));
    assert_eq!(
        tree.find(Role::Switch, "Show hidden").unwrap().toggled,
        Some(false.into())
    );
    click_control(cx, Role::RadioButton, "Name");
    click_control(cx, Role::Button, "Inspector");
    let tree = crowbar_ui::assert_window_tree(cx);
    let sort = tree.find(Role::Button, "Sort").unwrap();
    assert_eq!(sort.expanded, Some(false));
    assert_eq!(sort.value.as_deref(), Some("Name, Descending"));
    assert_eq!(tree.find(Role::Button, "Inspector").unwrap().expanded, Some(true));
}

#[gpui::test]
fn icon_controls_keep_disabled_navigation_out_of_the_path_prompt(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child");
    fs::create_dir(&child).unwrap();
    let (app, cx) = save_picker(cx, dir.path(), "notes.txt");
    cx.update(|w, cx| {
        app.update(cx, |app, cx| {
            app.navigate_active(Location::Directory(child.clone()), None, w, cx);
        });
    });
    cx.run_until_parked();
    for (enabled, disabled, path) in [("Back", "Forward", child.as_path()), ("Forward", "Back", dir.path())] {
        let tree = crowbar_ui::assert_window_tree(cx);
        assert!(!tree.find(Role::Button, enabled).unwrap().disabled);
        assert!(tree.find(Role::Button, disabled).unwrap().disabled);
        click_control(cx, Role::Button, disabled);
        cx.update(|_, cx| {
            let ctrl = &app.read(cx).controller;
            assert!(ctrl.prompt.is_none());
            assert_eq!(ctrl.pane().location.directory(), Some(path));
        });
        click_control(cx, Role::Button, enabled);
    }
    cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).controller.pane().location.directory(),
            Some(child.as_path())
        );
    });
}

#[gpui::test]
fn icon_controls_name_sidebar_actions_and_dismissals(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    cx.update(|cx| {
        bootstrap_app(cx);
        cx.bind_keys(key_bindings(false));
    });
    let (app, cx) =
        cx.add_window_view(|w, cx| FilesApp::new(dir.path().to_owned(), false, None, SavedState::default(), w, cx));
    cx.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(cx);
    assert!(tree.find(Role::Button, "New folder").is_some());
    click_control(cx, Role::Button, "View mode");
    let tree = crowbar_ui::assert_window_tree(cx);
    assert_eq!(
        tree.find(Role::Switch, "Split pane").unwrap().toggled,
        Some(false.into())
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    click_control(cx, Role::Button, "Keyboard shortcuts");
    click_control(cx, Role::Button, "Close keyboard shortcuts");
    cx.simulate_keystrokes("space");
    cx.run_until_parked();
    click_control(cx, Role::Button, "Close quick preview");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(app.controller.overlay.is_none());
            app.controller.status = Some("Copied".into());
            cx.notify();
        });
    });
    click_control(cx, Role::Button, "Dismiss notice");
    cx.update(|_, cx| assert!(app.read(cx).controller.status.is_none()));
}
