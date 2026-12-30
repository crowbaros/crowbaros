// SPDX-License-Identifier: MIT

mod clipboard;
mod folder_menu;
mod full_path;
mod menu;
mod named;
mod open_with;
mod photos;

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
    picker_window(cx, folder, spec)
}

fn picker_window<'a>(
    cx: &'a mut gpui::TestAppContext,
    folder: &Path,
    spec: Picker,
) -> (gpui::Entity<FilesApp>, &'a mut gpui::VisualTestContext) {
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
fn the_save_picker_keeps_the_name_and_actions_in_view_on_small_displays(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Designs")).unwrap();
    fs::write(dir.path().join("headland"), b"keep").unwrap();
    let (_app, cx) = save_picker(cx, dir.path(), "headland");
    let scale = cx.update(|w, _| f64::from(w.scale_factor()));
    for (width, height) in [(213., 133.), (320., 200.), (540., 320.), (780., 520.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        let visible = |cx: &mut gpui::VisualTestContext, role, name: &str| {
            let tree = crowbar_ui::assert_window_tree(cx);
            let b = tree
                .find(role, name)
                .and_then(|c| c.bounds)
                .unwrap_or_else(|| panic!("{name} at {width}"));
            assert!(
                b.x0 >= 0. && b.y0 >= 0. && b.x1 <= f64::from(width) * scale && b.y1 <= f64::from(height) * scale,
                "{name} at {width} × {height}: {b:?}"
            );
            b
        };
        let field = visible(cx, Role::TextInput, "File name");
        assert!(field.x1 - field.x0 >= 76. * scale, "{field:?}");
        visible(cx, Role::Button, "Cancel");
        visible(cx, Role::Button, "Save");
        visible(cx, Role::ListBox, "Folder contents");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        visible(cx, Role::Button, "Replace");
        visible(cx, Role::Button, "Go back");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(fs::read(dir.path().join("headland")).unwrap(), b"keep");
    }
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
        tree.find(Role::Switch, "Show hidden files").unwrap().toggled,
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

fn assert_entry_cues(cx: &mut gpui::VisualTestContext, keyboard: bool) {
    let update = crowbar_ui::capture_window_tree(cx).unwrap();
    let tree = crowbar_ui::audit_tree(Some(&update)).unwrap();
    let quads = cx.update(|w, _| w.painted_quads());
    let scale = cx.update(|w, _| w.scale_factor());
    for (name, selected, focused) in [
        ("Artwork", true, false),
        ("Drafts", true, keyboard),
        ("Notes", false, false),
    ] {
        let item = tree
            .find(Role::ListBoxOption, name)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(item.selected, Some(selected), "{name}");
        assert_eq!(item.id == update.focus, focused, "announced keyboard focus for {name}");
        let rect = item.bounds.unwrap();
        let inside = quads.iter().filter(|quad| {
            let center = quad.bounds.center();
            (rect.x0..rect.x1).contains(&f64::from(center.x.0)) && (rect.y0..rect.y1).contains(&f64::from(center.y.0))
        });
        let mark = inside.clone().any(|q| {
            (2.5..=4.).contains(&(q.bounds.size.width.0 / scale))
                && q.bounds.size.height.0 / scale >= 14.
                && q.background.as_solid().is_some_and(|ink| ink.is_opaque())
        });
        let ring = inside
            .clone()
            .any(|q| q.border_style == gpui::BorderStyle::Dashed && q.border_color.is_opaque());
        assert_eq!(mark, selected, "selection marker for {name}");
        assert_eq!(ring, focused, "keyboard focus for {name}");
    }
}

#[gpui::test]
fn selection_marks_remain_when_the_keyboard_leaves_a_range_in_each_view(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["Artwork", "Drafts", "Notes"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    let spec = Picker {
        title: "Choose folders".into(),
        accept: "Open".into(),
        directory: true,
        multiple: true,
        folder: None,
        wayland_parent: None,
        save_name: None,
    };
    let (_app, cx) = picker_window(cx, dir.path(), spec);
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(720.)));
    cx.run_until_parked();
    cx.simulate_keystrokes("home shift-down");
    cx.run_until_parked();
    for key in ["ctrl-2", "ctrl-3", "ctrl-1"] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        assert_entry_cues(cx, true);
        cx.simulate_keystrokes("ctrl-l");
        cx.run_until_parked();
        assert_entry_cues(cx, false);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
    }
}

#[gpui::test]
fn cut_items_stay_identifiable_when_selection_moves_in_each_view(cx: &mut gpui::TestAppContext) {
    use crate::state::ViewMode;
    let dir = tempfile::tempdir().unwrap();
    for name in ["Drafts", "Notes"] {
        fs::create_dir(dir.path().join(name)).unwrap();
    }
    cx.update(|cx| {
        bootstrap_app(cx);
        cx.bind_keys(key_bindings(false));
    });
    let (app, cx) =
        cx.add_window_view(|w, cx| FilesApp::new(dir.path().to_owned(), false, None, SavedState::default(), w, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("home ctrl-x down");
    cx.run_until_parked();
    for mode in [ViewMode::List, ViewMode::Grid, ViewMode::Columns] {
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.controller.set_view_mode(mode);
                cx.notify();
            });
        });
        let update = crowbar_ui::capture_window_tree(cx).unwrap();
        let tree = crowbar_ui::audit_tree(Some(&update)).unwrap();
        for (name, cut) in [("Drafts", true), ("Notes", false)] {
            let item = tree.find(Role::ListBoxOption, name).unwrap();
            let (_, node) = update.nodes.iter().find(|(id, _)| *id == item.id).unwrap();
            assert_eq!(node.description(), cut.then_some("Cut"), "{mode:?} {name}");
            assert_eq!(item.selected, Some(!cut));
        }
    }
}

#[gpui::test]
fn the_menu_offers_send_for_every_selection_and_create_theme_for_one_picture(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["A.png", "B.tiff", "C.txt"] {
        fs::write(dir.path().join(name), []).unwrap();
    }
    cx.update(|cx| {
        bootstrap_app(cx);
        cx.bind_keys(key_bindings(false));
    });
    let (_, cx) =
        cx.add_window_view(|w, cx| FilesApp::new(dir.path().to_owned(), false, None, SavedState::default(), w, cx));
    cx.simulate_resize(gpui::size(gpui::px(1080.), gpui::px(700.)));
    cx.run_until_parked();
    for (keys, expected) in [
        ("home", true),
        ("down", true),
        ("end", false),
        ("home shift-down", false),
    ] {
        cx.simulate_keystrokes(keys);
        cx.simulate_keystrokes("alt-enter");
        cx.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(cx);
        assert_eq!(tree.find(Role::Button, "Create theme…").is_some(), expected, "{keys}");
        assert!(tree.find(Role::Button, "Send to device…").is_some(), "{keys}");
        cx.simulate_keystrokes("escape");
    }
}

#[gpui::test]
fn snapped_lists_keep_the_filename_visible_beside_the_inspector(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("Glow.png"), []).unwrap();
    cx.update(|cx| {
        bootstrap_app(cx);
        cx.bind_keys(key_bindings(false));
    });
    let state = SavedState {
        show_inspector: true,
        ..SavedState::default()
    };
    let (_, cx) = cx.add_window_view(|w, cx| FilesApp::new(dir.path().to_owned(), false, None, state, w, cx));
    for (width, minimum, has_size, has_date) in [
        (640., 78., false, false),
        (810., 128., true, false),
        (1024., 260., true, true),
        (640., 78., false, false),
    ] {
        cx.simulate_resize(size(px(width), px(640.)));
        cx.run_until_parked();
        let label = cx.debug_bounds("List filename").unwrap();
        assert!(label.size.width >= px(minimum), "{width} {label:?}");
        assert_eq!(cx.debug_bounds("List size").is_some(), has_size);
        assert_eq!(cx.debug_bounds("List modified").is_some(), has_date);
    }
    cx.simulate_keystrokes("ctrl-i");
    cx.run_until_parked();
    assert!(cx.debug_bounds("List filename").unwrap().size.width >= px(180.));
    assert!(cx.debug_bounds("List size").is_some() && cx.debug_bounds("List modified").is_some());
}

#[gpui::test]
fn a_picker_selects_all_visible_files_of_the_requested_kind_and_keeps_the_dialog_open(cx: &mut gpui::TestAppContext) {
    let d = tempfile::tempdir().unwrap();
    for name in ["A", "B"] {
        fs::create_dir(d.path().join(name)).unwrap();
    }
    for name in ["One.txt", "Two.txt", ".draft"] {
        fs::write(d.path().join(name), "a").unwrap();
    }
    for (directory, multiple) in [(false, true), (true, true), (false, false)] {
        let spec = Picker {
            title: "Choose".into(),
            accept: "Attach".into(),
            directory,
            multiple,
            folder: None,
            wayland_parent: None,
            save_name: None,
        };
        let (app, win) = picker_window(cx, d.path(), spec);
        let selection = |win: &mut gpui::VisualTestContext| {
            app.read_with(win, |app, _| {
                app.controller
                    .pane()
                    .selected_entries()
                    .iter()
                    .map(|e| e.path.file_name().unwrap().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
        };
        win.simulate_keystrokes("home");
        win.run_until_parked();
        let first = selection(win);
        for mode in ["ctrl-2", "ctrl-3", "ctrl-1"] {
            win.simulate_keystrokes(mode);
            win.simulate_keystrokes("ctrl-a ctrl-a");
            win.run_until_parked();
            if !multiple {
                assert_eq!(selection(win), first);
            } else {
                assert_eq!(
                    selection(win),
                    if directory { ["A", "B"] } else { ["One.txt", "Two.txt"] }
                );
                let tree = crowbar_ui::assert_window_tree(win);
                assert!(tree.find(Role::Button, "Attach").is_some());
            }
            win.simulate_keystrokes("home ctrl-l ctrl-a");
            win.run_until_parked();
            assert_eq!(selection(win), first);
            win.simulate_keystrokes("escape");
            win.run_until_parked();
        }
    }
}

#[gpui::test]
fn a_file_picker_keeps_the_whole_insert_path_label_on_a_short_display(cx: &mut gpui::TestAppContext) {
    use gpui::{px, size};
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("Lighting plan for gallery 1.txt"), "a").unwrap();
    let spec = Picker {
        title: "Insert file paths".into(),
        accept: "Insert path".into(),
        directory: false,
        multiple: true,
        folder: None,
        wayland_parent: None,
        save_name: None,
    };
    let (_app, win) = picker_window(cx, d.path(), spec);
    win.simulate_keystrokes("home");
    let mut normal_width = None;
    for width in [780., 425., 379., 320., 213.] {
        win.simulate_resize(size(px(width), px(200.)));
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(win);
        let accept = tree.find(Role::Button, "Insert path").unwrap().bounds.unwrap();
        let cancel = tree.find(Role::Button, "Cancel").unwrap().bounds.unwrap();
        let (scale, em) = win.update(|w, _| (f64::from(w.scale_factor()), f64::from(f32::from(w.rem_size()))));
        let padding = em * if width < 380. { 0.5 } else { 1.5 };
        let content = (accept.x1 - accept.x0) / scale - padding;
        let needed = *normal_width.get_or_insert(content);
        assert!(content + 1. >= needed, "{width}: {content} of {needed}");
        assert!(cancel.x1 <= accept.x0 && accept.x1 <= f64::from(width) * scale);
        let summary = tree
            .find(Role::Status, "Lighting plan for gallery 1.txt")
            .unwrap()
            .bounds
            .unwrap();
        assert!(summary.x0 >= 0. && summary.x1 <= cancel.x0 && summary.x1 - summary.x0 >= 36. * scale);
    }
}

#[gpui::test]
fn an_attachment_picker_leaves_the_selection_and_both_actions_reachable_on_small_displays(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{px, size};
    let d = tempfile::tempdir().unwrap();
    for name in ["North plan.txt", "South plan.txt"] {
        fs::write(d.path().join(name), "a").unwrap();
    }
    let spec = Picker {
        title: "Attach files".into(),
        accept: "Attach".into(),
        directory: false,
        multiple: true,
        folder: None,
        wayland_parent: None,
        save_name: None,
    };
    let (_app, win) = picker_window(cx, d.path(), spec);
    let scale = win.update(|w, _| f64::from(w.scale_factor()));
    for (width, height) in [
        (213., 133.),
        (320., 200.),
        (425., 284.),
        (539., 320.),
        (780., 520.),
        (880., 560.),
    ] {
        win.simulate_resize(size(px(width), px(height)));
        for key in ["home", "home shift-down"] {
            win.simulate_keystrokes(key);
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(win);
            let visible = |role, name: &str| {
                let b = tree
                    .find(role, name)
                    .and_then(|n| n.bounds)
                    .unwrap_or_else(|| panic!("Missing {name} at {width}"));
                assert!(
                    b.x0 >= 0.
                        && b.y0 >= 0.
                        && b.x1 <= f64::from(width) * scale
                        && b.y1 <= f64::from(height) * scale
                        && b.y1 - b.y0 >= 24. * scale
                        && b.x1 - b.x0 >= 24. * scale,
                    "{name} {width}x{height} {b:?}"
                );
                b
            };
            let folder = visible(Role::ListBox, "Folder contents");
            let cancel = visible(Role::Button, "Cancel");
            let attach = visible(Role::Button, "Attach");
            assert!(cancel.x1 <= attach.x0 && folder.y1 <= cancel.y0);
            if width < 540. {
                visible(Role::Button, "Parent folder");
            }
        }
    }
}

#[gpui::test]
fn every_view_draws_its_text_at_the_persons_size_and_keeps_its_controls_apart(cx: &mut gpui::TestAppContext) {
    use crowbar_ui::{TEXT_BODY, UiPalette, crowbar_theme::typography::TextSize};
    use gpui::{px, size};
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Designs")).unwrap();
    fs::write(dir.path().join("A long file name that has to be cut short.png"), []).unwrap();
    cx.update(|cx| {
        bootstrap_app(cx);
        cx.bind_keys(key_bindings(false));
    });
    let state = SavedState {
        show_inspector: true,
        ..SavedState::default()
    };
    let (app, cx) = cx.add_window_view(|w, cx| FilesApp::new(dir.path().to_owned(), false, None, state, w, cx));
    let scale = f64::from(cx.update(|w, _| w.scale_factor()));
    for (width, height) in [(800_f32, 480_f32), (1024., 640.)] {
        cx.simulate_resize(size(px(width), px(height)));
        for view in ["ctrl-1", "ctrl-2", "ctrl-3"] {
            cx.simulate_keystrokes(view);
            for text in [11, 13, 20] {
                let text_size = TextSize::new(text).unwrap();
                app.update(cx, |app, cx| {
                    app.set_palette(UiPalette::default().with_text_size(text_size), cx);
                });
                cx.run_until_parked();
                let at = format!("{view} at {width}x{height} and {text}px");
                let tree = crowbar_ui::assert_window_tree(cx);
                let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
                assert!(crossings.is_empty(), "{at}: {crossings:?}");
                for control in tree.controls.iter().filter(|c| !c.hidden) {
                    if let Some(b) = control.bounds {
                        assert!(
                            b.x0 >= 0.
                                && b.y0 >= 0.
                                && b.x1 <= f64::from(width) * scale
                                && b.y1 <= f64::from(height) * scale,
                            "{at}: {} {b:?}",
                            control.name
                        );
                    }
                }
                let row = tree.find(Role::ListBoxOption, "Designs").and_then(|c| c.bounds);
                let high = if view == "ctrl-2" { text_size.grow(30.) } else { 106. };
                if view != "ctrl-1" {
                    let row = row.unwrap_or_else(|| panic!("{at}: no row"));
                    assert_eq!(row.height() / scale, f64::from(high), "{at}");
                }
                if view == "ctrl-2" {
                    let line = px(text_size.scale(TEXT_BODY)) * std::f32::consts::GOLDEN_RATIO;
                    let name = cx.debug_bounds("List filename").unwrap();
                    assert!((name.size.height - line).abs() <= px(0.5), "{at}: {name:?}");
                    assert!(px(high) >= name.size.height, "{at}: a row holds a line of its text");
                    if let Some(size) = cx.debug_bounds("List size") {
                        assert!(name.right() <= size.left(), "{at}: {name:?} beside {size:?}");
                    }
                }
            }
        }
    }
}
