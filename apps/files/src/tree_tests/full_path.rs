// SPDX-License-Identifier: MIT
use super::{
    named::{browser, press},
    *,
};
use crate::state::ClipboardOp;
use crowbar_ui::{TreeReport, UiPalette, assert_window_tree, crowbar_theme::typography::TextSize};
use gpui::{ClipboardItem, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

const ACTION: &str = "Copy full path";

fn pointer(win: &mut VisualTestContext, name: &str, button: MouseButton, modifiers: Modifiers) {
    let item = assert_window_tree(win);
    let scale = win.update(|w, _| w.scale_factor());
    let at = item
        .assert_visible(Role::ListBoxOption, name)
        .center_logical(scale)
        .unwrap();
    win.simulate_mouse_down(at, button, modifiers);
    win.simulate_mouse_up(at, button, modifiers);
    win.run_until_parked();
}

fn right_click(win: &mut VisualTestContext, name: &str) -> TreeReport {
    pointer(win, name, MouseButton::Right, Modifiers::none());
    assert_window_tree(win)
}

fn copied(win: &mut VisualTestContext) -> Option<ClipboardItem> {
    win.update(|_, cx| cx.read_from_clipboard())
}

fn text(text: impl Into<String>) -> Option<ClipboardItem> {
    Some(ClipboardItem::new_string(text.into()))
}

fn put(win: &mut VisualTestContext, text: &str) {
    win.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
}

fn description(win: &mut VisualTestContext, name: &str) -> Option<String> {
    let update = crowbar_ui::capture_window_tree(win).unwrap();
    let id = assert_window_tree(win).assert_visible(Role::ListBoxOption, name).id;
    let (_, node) = update.nodes.iter().find(|(node, _)| *node == id).unwrap();
    node.description().map(str::to_owned)
}

#[gpui::test]
fn a_file_or_folder_is_copied_exactly_from_its_menu_in_each_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let folder = "Field notes $HOME";
    let file = "it's a  \"draft\" & 50% é\\n.md";
    fs::create_dir(dir.path().join(folder)).unwrap();
    fs::write(dir.path().join(file), "Text").unwrap();
    fs::write(dir.path().join("other.txt"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    for view in ["ctrl-1", "ctrl-2", "ctrl-3"] {
        win.simulate_keystrokes(view);
        win.run_until_parked();
        for name in [folder, file] {
            put(win, "before");
            right_click(win, name).assert_visible(Role::Button, ACTION).click(win);
            let path = format!("{}/{name}", dir.path().to_str().unwrap());
            assert_eq!(copied(win), text(path), "{view}");
            let after = assert_window_tree(win);
            after.assert_visible(Role::Status, &format!("Copied the full path of “{name}”"));
            assert!(after.find(Role::Button, ACTION).is_none(), "{view}");
        }
    }
    win.simulate_keystrokes("escape");
    assert!(assert_window_tree(win).find(Role::Button, "Dismiss notice").is_none());
}

#[gpui::test]
fn several_paths_take_a_line_each_in_the_order_shown(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a one.txt", "b.txt", "c.txt", "d.txt"] {
        fs::write(dir.path().join(name), "Text").unwrap();
    }
    let (_, win) = browser(cx, dir.path());
    let root = dir.path().to_str().unwrap().to_owned();
    for (order, expected) in [
        ("Ascending", format!("{root}/a one.txt\n{root}/b.txt\n{root}/d.txt")),
        ("Descending", format!("{root}/d.txt\n{root}/b.txt\n{root}/a one.txt")),
    ] {
        if order == "Descending" {
            click_control(win, Role::Button, "Sort");
            click_control(win, Role::RadioButton, "Name");
        }
        for view in ["ctrl-1", "ctrl-2", "ctrl-3"] {
            win.simulate_keystrokes(view);
            pointer(win, "d.txt", MouseButton::Left, Modifiers::none());
            for name in ["a one.txt", "b.txt"] {
                pointer(win, name, MouseButton::Left, Modifiers::control());
            }
            put(win, "before");
            win.simulate_keystrokes("ctrl-alt-c");
            assert_eq!(copied(win), text(expected.clone()), "{order} {view}");
            assert_window_tree(win).assert_visible(Role::Status, "Copied 3 full paths");
            put(win, "before");
            right_click(win, "b.txt")
                .assert_visible(Role::Button, ACTION)
                .click(win);
            assert_eq!(copied(win), text(expected.clone()), "{order} {view}");
        }
    }
    right_click(win, "c.txt")
        .assert_visible(Role::Button, ACTION)
        .click(win);
    assert_eq!(copied(win), text(format!("{root}/c.txt")));
}

#[gpui::test]
fn the_menu_action_is_reached_by_keyboard_and_its_shortcut_is_listed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (app, win) = browser(cx, dir.path());
    win.simulate_resize(size(px(600.), px(260.)));
    app.update(win, |app, cx| {
        app.set_palette(UiPalette::default().with_text_size(TextSize::new(20).unwrap()), cx);
    });
    win.simulate_keystrokes("alt-enter");
    let scale = win.update(|w, _| w.scale_factor());
    while !assert_window_tree(win).find(Role::Button, "Copy").unwrap().focused {
        win.simulate_keystrokes("down");
    }
    win.simulate_keystrokes("down");
    let menu = assert_window_tree(win);
    let action = menu.assert_visible(Role::Button, ACTION);
    assert!(action.focused);
    let at = action.center_logical(scale).unwrap();
    assert!(at.y > px(0.) && at.y < px(260.), "{at:?}");
    press(win, "enter");
    let path = dir.path().join("notes.txt").to_str().unwrap().to_owned();
    assert_eq!(copied(win), text(path));
    win.simulate_keystrokes("?");
    let help = assert_window_tree(win);
    assert!(
        help.find(Role::Label, &format!("Ctrl+Alt+C · {ACTION}")).is_some(),
        "the shortcuts sheet lists the action"
    );
}

#[gpui::test]
fn the_text_replaces_files_copied_or_cut_before(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("Archive")).unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (app, win) = browser(cx, dir.path());
    let path = dir.path().join("notes.txt").to_str().unwrap().to_owned();
    for (take, offer) in [("ctrl-c", "Copied"), ("ctrl-x", "Cut")] {
        win.simulate_keystrokes("end");
        win.simulate_keystrokes(take);
        let offer = format!("{offer} “notes.txt” · Ctrl+V to paste");
        assert_window_tree(win).assert_visible(Role::Status, &offer);
        win.simulate_keystrokes("ctrl-alt-c");
        assert_eq!(copied(win), text(path.clone()));
        let after = assert_window_tree(win);
        assert!(after.find(Role::Status, &offer).is_none());
        after.assert_visible(Role::Status, "Copied the full path of “notes.txt”");
        assert_eq!(description(win, "notes.txt"), None);
        app.update(win, |app, _| {
            assert!(app.controller.clipboard.is_empty());
            assert!(app.controller.start_paste(0).is_none());
        });
        win.simulate_keystrokes("home enter");
        win.run_until_parked();
        win.simulate_keystrokes("ctrl-v");
        win.run_until_parked();
        assert_window_tree(win).assert_visible(Role::Alert, "The clipboard contains no files.");
        assert_eq!(fs::read_dir(dir.path().join("Archive")).unwrap().count(), 0);
        assert!(dir.path().join("notes.txt").exists());
        win.simulate_keystrokes("escape backspace");
        win.run_until_parked();
    }
}

#[gpui::test]
fn the_confirmation_is_shown_beside_a_running_operation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (app, win) = browser(cx, dir.path());
    let offer = "Copied “notes.txt” · Ctrl+V to paste";
    win.simulate_keystrokes("home ctrl-c");
    assert_window_tree(win).assert_visible(Role::Status, offer);
    app.update(win, |app, cx| {
        app.controller.active_operation = Some("Moving…");
        cx.notify();
    });
    let running = assert_window_tree(win);
    running.assert_visible(Role::Status, "Moving…");
    assert!(running.find(Role::Status, offer).is_none());
    assert!(running.find(Role::Button, "Dismiss notice").is_none());
    win.simulate_keystrokes("ctrl-alt-c");
    assert_eq!(copied(win), text(dir.path().join("notes.txt").to_str().unwrap()));
    let confirmed = assert_window_tree(win);
    confirmed.assert_visible(Role::Status, "Moving…");
    confirmed.assert_visible(Role::Status, "Copied the full path of “notes.txt”");
    for take in ["ctrl-c", "ctrl-x"] {
        win.simulate_keystrokes("ctrl-alt-c");
        win.simulate_keystrokes(take);
        let replaced = assert_window_tree(win);
        replaced.assert_visible(Role::Status, "Moving…");
        assert!(replaced.find(Role::Button, "Dismiss notice").is_none(), "{take}");
    }
    win.simulate_keystrokes("ctrl-alt-c");
    assert_window_tree(win).assert_visible(Role::Status, "Copied the full path of “notes.txt”");
    win.simulate_keystrokes("escape");
    let dismissed = assert_window_tree(win);
    dismissed.assert_visible(Role::Status, "Moving…");
    assert!(dismissed.find(Role::Button, "Dismiss notice").is_none());
}

#[gpui::test]
fn a_name_that_is_not_utf_8_is_refused_and_leaves_the_clipboard_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let odd = dir.path().join(OsStr::from_bytes(b"caf\xe9"));
    fs::create_dir(&odd).unwrap();
    fs::write(odd.join("inside.txt"), "Text").unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (app, win) = browser(cx, dir.path());
    let reason = "Could not copy the path: a name isn't valid UTF-8. Rename “caf\u{fffd}” first.";
    win.simulate_keystrokes("end ctrl-x");
    let before = copied(win);
    assert!(before.is_some());
    let refused = |win: &mut VisualTestContext| {
        assert_window_tree(win).assert_visible(Role::Alert, reason);
        assert_eq!(copied(win), before);
        app.read_with(win, |app, _| {
            let [cut] = app.controller.clipboard.as_slice() else {
                panic!("the cut file is kept");
            };
            assert!(cut.op == ClipboardOp::Cut && cut.path.ends_with("notes.txt"));
        });
    };
    right_click(win, "caf\u{fffd}")
        .assert_visible(Role::Button, ACTION)
        .click(win);
    refused(win);
    win.simulate_keystrokes("home shift-down ctrl-alt-c");
    refused(win);
    assert_eq!(description(win, "notes.txt").as_deref(), Some("Cut"));
    win.simulate_keystrokes("home enter");
    win.run_until_parked();
    win.simulate_keystrokes("home ctrl-alt-c");
    refused(win);
    win.simulate_keystrokes("ctrl-c");
    let taken = assert_window_tree(win);
    assert!(taken.find(Role::Alert, reason).is_none());
    taken.assert_visible(Role::Status, "Copied “inside.txt” · Ctrl+V to paste");
}

#[gpui::test]
fn a_menu_acts_on_its_own_item_when_the_selection_has_moved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["one.txt", "two.txt"] {
        fs::write(dir.path().join(name), "Text").unwrap();
    }
    let (app, win) = browser(cx, dir.path());
    right_click(win, "one.txt");
    app.update(win, |app, cx| {
        app.controller.pane_mut().select_last();
        cx.notify();
    });
    click_control(win, Role::Button, ACTION);
    assert_eq!(copied(win), text(dir.path().join("one.txt").to_str().unwrap()));
}

#[gpui::test]
fn a_search_result_gives_its_absolute_path(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("book/chapters")).unwrap();
    fs::write(dir.path().join("book/chapters/one.md"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    win.simulate_keystrokes("/");
    win.simulate_input("one.md");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    win.simulate_keystrokes("home ctrl-alt-c");
    let path = dir.path().join("book/chapters/one.md");
    assert_eq!(copied(win), text(path.to_str().unwrap()));
}

#[gpui::test]
fn trash_and_pickers_do_not_offer_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.txt"), "Text").unwrap();
    let (app, win) = browser(cx, dir.path());
    app.update(win, |app, cx| {
        app.controller.pane_mut().location = Location::Trash;
        cx.notify();
    });
    put(win, "before");
    win.simulate_keystrokes("home ctrl-alt-c");
    assert_eq!(copied(win), text("before"));
    let menu = right_click(win, "notes.txt");
    menu.assert_visible(Role::Button, "Restore");
    assert!(menu.find(Role::Button, ACTION).is_none());

    let (app, win) = save_picker(cx, dir.path(), "notes.txt");
    app.update_in(win, |app, w, cx| app.focus_browser(w, cx));
    put(win, "before");
    win.simulate_keystrokes("home ctrl-alt-c");
    assert_eq!(copied(win), text("before"));
    assert!(right_click(win, "notes.txt").find(Role::Button, ACTION).is_none());
}
