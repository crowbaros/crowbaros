// SPDX-License-Identifier: MIT
use super::*;
use crate::fs_model::SidebarEntry;
use crowbar_ui::assert_window_tree;
use gpui::{TestAppContext, VisualTestContext, px, size};

pub(super) fn press(win: &mut VisualTestContext, key: &'static str) {
    win.simulate_keystrokes(key);
    win.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
    });
    win.run_until_parked();
}

pub(super) fn browser<'a>(
    cx: &'a mut TestAppContext,
    folder: &Path,
) -> (gpui::Entity<FilesApp>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        bootstrap_app(cx);
        crowbar_ui::bind_text_input_keys(cx);
        cx.bind_keys(key_bindings(false));
    });
    let (app, win) =
        cx.add_window_view(|w, cx| FilesApp::new(folder.to_owned(), false, None, SavedState::default(), w, cx));
    win.simulate_resize(size(px(1280.), px(820.)));
    win.run_until_parked();
    win.update(|_, cx| {
        app.update(cx, |app, cx| {
            let ctrl = &mut app.controller;
            ctrl.home = folder.to_owned();
            ctrl.saved.pinned = vec![folder.join("Library")];
            ctrl.home_dirs = vec![SidebarEntry {
                label: "Documents".into(),
                path: folder.join("Documents"),
            }];
            ctrl.drives = vec![SidebarEntry {
                label: "Example".into(),
                path: folder.join("Drive"),
            }];
            cx.notify();
        });
    });
    (app, win)
}

#[gpui::test]
fn inspector_clicks_return_to_the_list_and_keyboard_activation_stays_on_the_button(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["first.txt", "second.txt"] {
        fs::write(dir.path().join(name), "Text").unwrap();
    }
    let (_, win) = browser(cx, dir.path());
    let start = assert_window_tree(win);
    assert_eq!(
        start.assert_visible(Role::ListBoxOption, "first.txt").selected,
        Some(true)
    );
    start.assert_visible(Role::Button, "Inspector").click(win);
    press(win, "down");
    let next = assert_window_tree(win);
    assert_eq!(
        next.assert_visible(Role::ListBoxOption, "second.txt").selected,
        Some(true)
    );
    win.simulate_keystrokes("f6 tab tab");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Inspector")
            .focused
    );
    press(win, "enter");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Inspector")
            .focused
    );
}

#[gpui::test]
fn closing_sort_returns_to_the_name_prompt(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, win) = browser(cx, dir.path());
    press(win, "ctrl-shift-n");
    win.simulate_input("Field");
    assert_window_tree(win).assert_visible(Role::Button, "Sort").click(win);
    assert_window_tree(win).assert_visible(Role::RadioButton, "Name");
    press(win, "escape");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::TextInput, "New folder name")
            .focused
    );
    win.simulate_input(" notes");
    let tree = assert_window_tree(win);
    assert_eq!(
        tree.assert_visible(Role::TextInput, "New folder name").value.as_deref(),
        Some("Field notes")
    );
}

#[gpui::test]
fn a_blank_home_entry_has_a_name_and_an_exact_target(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("   ");
    fs::create_dir(&path).unwrap();
    let (app, win) = browser(cx, dir.path());
    win.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.controller.home_dirs = vec![SidebarEntry {
                label: "   ".into(),
                path: path.clone(),
            }];
            cx.notify();
        });
    });
    assert_window_tree(win)
        .assert_visible(Role::Button, "Folder with a blank name")
        .click(win);
    win.read(|cx| assert_eq!(app.read(cx).controller.pane().location, Location::Directory(path)));
}

#[gpui::test]
fn new_folder_is_only_available_in_a_folder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, win) = browser(cx, dir.path());
    for name in ["Recents", "Trash"] {
        assert_window_tree(win).assert_visible(Role::Button, name).click(win);
        let tree = assert_window_tree(win);
        assert_eq!(tree.assert_visible(Role::Button, name).selected, Some(true));
        assert!(
            tree.find(Role::Button, "New folder")
                .is_none_or(|button| button.disabled)
        );
    }
    assert_window_tree(win).assert_visible(Role::Button, "Home").click(win);
    assert!(
        !assert_window_tree(win)
            .assert_visible(Role::Button, "New folder")
            .disabled
    );
}

#[gpui::test]
fn overlays_hide_the_browser_until_dismissed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    for trigger in [
        "View mode",
        "Sort",
        "Keyboard shortcuts",
        "alt-enter",
        "ctrl-shift-c",
        "shift-delete",
        "space",
    ] {
        let tree = assert_window_tree(win);
        tree.assert_visible(Role::Button, "Documents");
        tree.assert_visible(Role::ListBoxOption, "notes.txt");
        if let Some(button) = tree.find(Role::Button, trigger) {
            button.click(win);
        } else {
            press(win, trigger);
        }
        let modal = assert_window_tree(win);
        for (role, name) in [(Role::Button, "Documents"), (Role::ListBoxOption, "notes.txt")] {
            assert!(
                modal.find(role, name).is_none_or(|item| item.hidden),
                "{trigger}: {name}"
            );
        }
        assert!(
            modal.controls.iter().any(|item| item.focused && !item.hidden),
            "{trigger}"
        );
        press(win, "escape");
        assert_window_tree(win).assert_visible(Role::Button, "Documents");
    }
}

#[gpui::test]
fn preview_and_help_start_inside_the_dialog_and_close_from_the_keyboard(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Field notes").unwrap();
    let (_, win) = browser(cx, dir.path());
    press(win, "space");
    let preview = assert_window_tree(win);
    assert!(preview.assert_visible(Role::Button, "Close quick preview").focused);
    assert_eq!(
        preview.assert_visible(Role::Document, "Text preview").value.as_deref(),
        Some("Field notes")
    );
    press(win, "enter");
    assert_window_tree(win)
        .assert_visible(Role::Button, "Keyboard shortcuts")
        .click(win);
    press(win, "tab");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Close keyboard shortcuts")
            .focused
    );
    press(win, "enter");
    assert_window_tree(win).assert_visible(Role::ListBoxOption, "notes.txt");
}

#[gpui::test]
fn a_preview_reports_its_progress_and_only_a_whole_text_prefix(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let prefix = "é".repeat(1023);
    fs::write(dir.path().join("notes.txt"), format!("{prefix}🌊beyond the preview")).unwrap();
    let (app, win) = browser(cx, dir.path());
    let (job, subtitle) = win.update(|_, cx| {
        app.update(cx, |app, cx| {
            let subtitle = app.controller.pane().selected_entry().unwrap().subtitle();
            let job = app.controller.toggle_quick_preview().unwrap();
            cx.notify();
            (job, subtitle)
        })
    });
    let loading = assert_window_tree(win);
    loading.assert_visible(Role::Status, "Loading preview…");
    loading.assert_visible(Role::Status, &subtitle);
    assert!(loading.find(Role::Document, "Text preview").is_none());
    let result = job.run();
    win.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(app.controller.apply_quick_preview_result(result));
            cx.notify();
        });
    });
    let ready = assert_window_tree(win);
    assert!(ready.find(Role::Status, "Loading preview…").is_none());
    assert_eq!(
        ready.assert_visible(Role::Document, "Text preview").value.as_deref(),
        Some(prefix.as_str())
    );
    crowbar_ui::assert_window_omits(win, "beyond the preview");
    press(win, "escape");
    crowbar_ui::assert_window_omits(win, &prefix);
}

#[gpui::test]
fn locations_follow_sidebar_breadcrumb_keyboard_and_split_pane_navigation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for folder in ["Documents", "Library", "Drive"] {
        fs::create_dir(dir.path().join(folder)).unwrap();
    }
    let (_, win) = browser(cx, dir.path());
    let start = assert_window_tree(win);
    for name in [
        "Home",
        "Pinned · Library",
        "Documents",
        "Recents",
        "Trash",
        "Drive · Example",
    ] {
        assert_eq!(start.assert_visible(Role::Button, name).selected, Some(name == "Home"));
    }
    start.assert_visible(Role::Button, "Documents").click(win);
    let folder = assert_window_tree(win);
    folder.assert_visible(Role::Status, "This folder is empty.");
    assert_eq!(folder.assert_visible(Role::Button, "Documents").selected, Some(true));
    assert_eq!(
        folder.assert_visible(Role::Button, "Location · Documents").selected,
        Some(true)
    );
    folder.assert_visible(Role::Button, "Location · ~").click(win);
    win.simulate_keystrokes("ctrl-l");
    let path = assert_window_tree(win);
    let field = path.assert_visible(Role::TextInput, "Type a path");
    assert!(field.focused);
    assert_eq!(field.value.as_deref(), Some("~"));
    win.simulate_keystrokes("escape ctrl-alt-n");
    let split = assert_window_tree(win);
    assert_eq!(
        split.assert_visible(Role::Button, "Right pane · ~").selected,
        Some(true)
    );
    split.assert_visible(Role::Button, "Left pane · ~").click(win);
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Left pane · ~")
            .selected,
        Some(true)
    );
    win.simulate_keystrokes("tab");
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Right pane · ~")
            .selected,
        Some(true)
    );
}

#[gpui::test]
fn the_columns_next_to_the_selection_expose_their_own_targets(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Library")).unwrap();
    fs::write(dir.path().join("Library/notes.txt"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_keystrokes("ctrl-1");
    let columns = assert_window_tree(win);
    columns
        .assert_visible(Role::Button, "Select notes.txt in Library")
        .click(win);
    let next = assert_window_tree(win);
    assert_eq!(
        next.assert_visible(Role::ListBoxOption, "notes.txt").selected,
        Some(true)
    );
    assert_eq!(
        next.assert_visible(Role::Button, "Parent column · Library").selected,
        Some(true)
    );
    win.simulate_keystrokes("backspace");
    assert_window_tree(win).assert_visible(Role::ListBoxOption, "Library");
}

#[gpui::test]
fn file_actions_prompts_and_their_errors_have_named_targets(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_keystrokes("alt-enter");
    let menu = assert_window_tree(win);
    menu.assert_visible(Role::Group, "Actions for notes.txt");
    for name in [
        "Open",
        "Open With…",
        "Quick preview",
        "Ask Agent",
        "Send to device…",
        "Rename",
        "Copy",
        "Cut",
        "Duplicate",
        "Compress…",
        "Open terminal here",
        "Move to Trash",
    ] {
        assert!(!menu.assert_visible(Role::Button, name).disabled);
    }
    assert!(menu.assert_visible(Role::Button, "Open").focused);
    win.simulate_keystrokes("down down");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Quick preview")
            .focused
    );
    press(win, "enter");
    assert_window_tree(win).assert_visible(Role::Button, "Close quick preview");
    win.simulate_keystrokes("escape alt-enter");
    assert_window_tree(win)
        .assert_visible(Role::Button, "Rename")
        .click(win);
    let rename = assert_window_tree(win);
    rename.assert_visible(Role::Dialog, "Rename");
    let field = rename.assert_visible(Role::TextInput, "New name");
    assert!(field.focused);
    assert_eq!(field.value.as_deref(), Some("notes.txt"));
    rename.assert_visible(Role::Button, "Cancel").click(win);
    win.simulate_keystrokes("ctrl-shift-n");
    let create = assert_window_tree(win);
    create.assert_visible(Role::Dialog, "New folder");
    assert!(create.assert_visible(Role::TextInput, "New folder name").focused);
    create.assert_visible(Role::Button, "Cancel").click(win);
    assert!(assert_window_tree(win).find(Role::Dialog, "New folder").is_none());
    win.simulate_keystrokes("ctrl-shift-n");
    win.simulate_input("one/two");
    assert_window_tree(win).assert_visible(Role::Button, "Apply").click(win);
    let failed = assert_window_tree(win);
    failed.assert_visible(Role::Alert, "Name cannot contain slashes.");
    failed.assert_visible(Role::Button, "Dismiss notice").click(win);
    win.simulate_keystrokes("ctrl-shift-c");
    let formats = assert_window_tree(win);
    formats.assert_visible(Role::Dialog, "Compress 1 item");
    for name in ["ZIP (.zip)", "Zstandard tar (.tar.zst)"] {
        formats.assert_visible(Role::Button, name);
    }
    win.simulate_keystrokes("escape space");
    let preview = assert_window_tree(win);
    preview.assert_visible(Role::Dialog, "Quick preview · notes.txt");
    preview.assert_visible(Role::Button, "Close quick preview").click(win);
    win.simulate_keystrokes("ctrl-i");
    let inspector = assert_window_tree(win);
    inspector.assert_visible(Role::Button, "Open notes.txt");
    inspector.assert_visible(Role::Label, "Size · 4 B");
}

#[gpui::test]
fn the_delete_question_starts_on_cancel_and_keeps_the_target_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    fs::write(&path, "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_keystrokes("shift-delete");
    let question = assert_window_tree(win);
    question.assert_visible(
        Role::AlertDialog,
        "Delete permanently? “notes.txt” will be permanently removed and cannot be undone.",
    );
    assert!(question.assert_visible(Role::Button, "Cancel").focused);
    win.simulate_keystrokes("tab");
    let next = assert_window_tree(win);
    assert!(next.assert_visible(Role::Button, "Delete permanently").focused);
    win.simulate_keystrokes("shift-tab");
    assert!(assert_window_tree(win).assert_visible(Role::Button, "Cancel").focused);
    press(win, "enter");
    assert!(
        assert_window_tree(win)
            .find(Role::Button, "Delete permanently")
            .is_none()
    );
    win.simulate_keystrokes("shift-delete");
    assert_window_tree(win)
        .assert_visible(Role::Button, "Cancel")
        .click(win);
    assert!(
        assert_window_tree(win)
            .find(Role::Button, "Delete permanently")
            .is_none()
    );
    assert_eq!(fs::read_to_string(path).unwrap(), "Text");
}

#[gpui::test]
fn a_save_picker_reports_an_unavailable_destination_and_prevents_saving(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (app, win) = save_picker(cx, dir.path(), "report.txt");
    win.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.controller.pane_mut().error = Some("Folder unavailable.".into());
            cx.notify();
        });
    });
    let failed = assert_window_tree(win);
    failed.assert_visible(Role::Alert, "Folder unavailable.");
    assert_eq!(
        failed.assert_visible(Role::TextInput, "File name").value.as_deref(),
        Some("report.txt")
    );
    assert!(failed.assert_visible(Role::Button, "Save").disabled);
    assert!(!failed.assert_visible(Role::Button, "Cancel").disabled);
}

#[gpui::test]
fn the_keyboard_reaches_sort_choices_and_sidebar_locations_without_switching_panes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Library")).unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_keystrokes("f6 tab");
    assert!(assert_window_tree(win).assert_visible(Role::Button, "Sort").focused);
    press(win, "enter");
    let sort = assert_window_tree(win);
    for field in ["Name", "Modified", "Size", "Type"] {
        let option = sort.assert_visible(Role::RadioButton, field);
        assert_eq!(option.toggled, Some((field == "Name").into()));
    }
    win.simulate_keystrokes("down");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::RadioButton, "Modified")
            .focused
    );
    press(win, "space");
    let tree = assert_window_tree(win);
    assert_eq!(
        tree.assert_visible(Role::Button, "Sort").value.as_deref(),
        Some("Modified, Descending")
    );
    win.simulate_keystrokes("f6 tab tab tab");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Pinned · Library")
            .focused
    );
    press(win, "enter");
    assert_eq!(
        assert_window_tree(win)
            .assert_visible(Role::Button, "Pinned · Library")
            .selected,
        Some(true)
    );
    win.simulate_keystrokes("f6 escape ctrl-l");
    assert!(
        assert_window_tree(win)
            .assert_visible(Role::TextInput, "Type a path")
            .focused
    );
}

#[gpui::test]
fn archive_progress_keeps_cancel_in_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    use crate::fs_model::archive::{Action, Format};
    let path = dir.path().join("draft.txt");
    fs::write(&path, "Example").unwrap();
    let (app, win) = browser(cx, dir.path());
    win.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(
                app.controller
                    .start_archive(Action::Compress(Format::Zip), vec![path])
                    .is_some()
            );
            cx.notify();
        });
    });
    let progress = assert_window_tree(win);
    progress.assert_visible(Role::Status, "Compressing…");
    progress.assert_visible(Role::Status, "0 B");
    assert!(!progress.assert_visible(Role::Button, "Cancel archive").disabled);
}

#[gpui::test]
fn a_short_menu_scrolls_with_keyboard_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_resize(size(px(600.), px(260.)));
    win.simulate_keystrokes("alt-enter");
    let scale = win.update(|w, _| w.scale_factor());
    for (keys, name) in [("up", "Move to Trash"), ("down", "Open")] {
        win.simulate_keystrokes(keys);
        let tree = assert_window_tree(win);
        let item = tree.assert_visible(Role::Button, name);
        assert!(item.focused);
        let at = item.center_logical(scale).unwrap();
        assert!(at.y > px(0.) && at.y < px(260.), "{name} at {at:?}");
    }
}

#[gpui::test]
fn search_and_help_report_their_visible_text_and_restore_the_browser(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_keystrokes("/");
    let fields = assert_window_tree(win);
    assert!(fields.assert_visible(Role::TextInput, "Search here and below").focused);
    win.simulate_input("absent");
    win.simulate_keystrokes("enter");
    let empty = assert_window_tree(win);
    empty.assert_visible(Role::Status, "No matching files found.");
    empty.assert_visible(Role::Button, "Clear search").click(win);
    assert_window_tree(win)
        .assert_visible(Role::Button, "Keyboard shortcuts")
        .click(win);
    let help = assert_window_tree(win);
    help.assert_visible(Role::Dialog, "Keyboard shortcuts");
    help.assert_visible(Role::Label, "F6 · Toolbar and sidebar");
    win.simulate_keystrokes("escape");
    assert_window_tree(win).assert_visible(Role::Status, "This folder is empty.");
}

#[gpui::test]
fn the_close_targets_on_short_windows_stay_on_screen(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_resize(size(px(580.), px(320.)));
    win.simulate_keystrokes("space");
    assert_window_tree(win)
        .assert_visible(Role::Button, "Close quick preview")
        .click(win);
    assert_window_tree(win)
        .assert_visible(Role::Button, "Keyboard shortcuts")
        .click(win);
    assert_window_tree(win)
        .assert_visible(Role::Button, "Close keyboard shortcuts")
        .click(win);
    assert!(
        assert_window_tree(win)
            .find(Role::Dialog, "Keyboard shortcuts")
            .is_none()
    );
}
