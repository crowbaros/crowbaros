use super::{named::browser, *};
use crowbar_ui::assert_window_tree;
use gpui::{ClipboardItem, Entity, TestAppContext, VisualTestContext};

fn folder(app: &Entity<FilesApp>, win: &mut VisualTestContext, dir: &Path) {
    win.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.navigate_active(Location::Directory(dir.to_owned()), None, window, cx);
        });
    });
    win.run_until_parked();
}

fn take(
    app: &Entity<FilesApp>,
    win: &mut VisualTestContext,
    name: &str,
    key: &'static str,
) -> impl Fn() + 'static + use<> {
    app.update(win, |app, cx| {
        let row = app
            .controller
            .pane()
            .entries
            .iter()
            .position(|item| item.name == name)
            .unwrap_or_else(|| panic!("missing fixture {name}"));
        app.controller.select_entry(0, row, false, false);
        cx.notify();
    });
    win.simulate_keystrokes(key);
    win.run_until_parked();
    win.clipboard_restore()
}

#[gpui::test]
fn each_offered_cut_moves_its_own_files_in_either_order(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (app, win) = browser(cx, dir.path());
    for order in [[0, 1], [1, 0]] {
        let from = dir.path().join(format!("from-{}", order[0]));
        let dest = dir.path().join(format!("dest-{}", order[0]));
        fs::create_dir(&from).unwrap();
        fs::create_dir(&dest).unwrap();
        let names = ["one", "two"];
        for name in names {
            fs::write(from.join(name), name).unwrap();
        }
        folder(&app, win, &from);
        let restore = names.map(|name| take(&app, win, name, "ctrl-x"));
        folder(&app, win, &dest);
        for (step, index) in order.into_iter().enumerate() {
            restore[index]();
            win.simulate_keystrokes("ctrl-v");
            win.run_until_parked();
            let name = names[index];
            assert!(dest.join(name).exists(), "paste {step} of {order:?} should move {name}");
            assert_eq!(fs::read(dest.join(name)).unwrap(), name.as_bytes());
            assert!(!from.join(name).exists());
            if step == 0 {
                assert!(from.join(names[1 - index]).exists());
            }
        }
    }
}

#[gpui::test]
fn an_owned_cut_larger_than_the_stream_limit_moves_only_its_own_files(cx: &mut TestAppContext) {
    use crate::transfer::{ClipboardOffer, FILES_CUT};

    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join(format!("{}/", "#".repeat(200)).repeat(14));
    let dest = dir.path().join("dest");
    fs::create_dir_all(&from).unwrap();
    fs::create_dir(&dest).unwrap();
    let count = 1024;
    for index in 0..count {
        fs::write(from.join(index.to_string()), index.to_string()).unwrap();
    }
    fs::write(dir.path().join("other"), "other").unwrap();
    let (app, win) = browser(cx, &from);
    app.update(win, |app, _| {
        app.controller.select_entry(0, 0, false, false);
        app.controller.select_entry(0, count - 1, false, true);
    });
    win.simulate_keystrokes("ctrl-x");
    win.run_until_parked();
    let large = win.clipboard_restore();
    let (owned, data) = win.update(|_, cx| cx.open_clipboard_mime(FILES_CUT).unwrap());
    assert!(owned);
    let stream = ClipboardOffer {
        mime: FILES_CUT,
        data,
        kde_marker: None,
    };
    assert_eq!(
        stream.read().err().as_deref(),
        Some("The file selection is too large to paste.")
    );
    folder(&app, win, dir.path());
    let other = take(&app, win, "other", "ctrl-x");
    folder(&app, win, &dest);
    large();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert_eq!(app.read_with(win, |app, _| app.controller.error.clone()), None);
    assert_eq!(fs::read_dir(&from).unwrap().count(), 0);
    for index in 0..count {
        assert_eq!(
            fs::read_to_string(dest.join(index.to_string())).unwrap(),
            index.to_string()
        );
    }
    assert!(dir.path().join("other").exists());
    other();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert_eq!(fs::read(dest.join("other")).unwrap(), b"other");
}

#[gpui::test]
fn a_copy_cannot_replace_an_older_cut_or_its_identity(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("dest");
    fs::create_dir(&dest).unwrap();
    for name in ["first", "second", "third"] {
        fs::write(dir.path().join(name), name).unwrap();
    }
    let (app, win) = browser(cx, dir.path());
    let first = take(&app, win, "first", "ctrl-x");
    let second = take(&app, win, "second", "ctrl-x");
    let copy = take(&app, win, "third", "ctrl-c");
    fs::rename(dir.path().join("first"), dir.path().join("saved")).unwrap();
    fs::write(dir.path().join("first"), "replacement").unwrap();
    folder(&app, win, &dest);
    first();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
    assert_eq!(fs::read(dir.path().join("first")).unwrap(), b"replacement");
    assert!(app.read_with(win, |app, _| {
        app.controller.error.as_deref().unwrap().contains("not what was cut")
    }));
    second();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert_eq!(fs::read(dest.join("second")).unwrap(), b"second");
    assert!(!dir.path().join("second").exists());
    copy();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert_eq!(fs::read(dest.join("third")).unwrap(), b"third");
    assert!(dir.path().join("third").exists());
}

#[gpui::test]
fn dismissing_one_cut_leaves_an_identical_cut_available(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("dest");
    fs::create_dir(&dest).unwrap();
    fs::write(dir.path().join("item"), b"item").unwrap();
    let (app, win) = browser(cx, dir.path());
    let dismissed = take(&app, win, "item", "ctrl-x");
    let active = take(&app, win, "item", "ctrl-x");
    dismissed();
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    folder(&app, win, &dest);
    dismissed();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert!(!dest.join("item").exists());
    active();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert!(dest.join("item").exists());
}

#[gpui::test]
fn a_completed_move_clears_with_its_original_input_and_respects_a_new_offer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("dest");
    fs::create_dir(&dest).unwrap();
    for name in ["first", "second"] {
        fs::write(dir.path().join(name), name).unwrap();
    }
    let (app, win) = browser(cx, dir.path());
    for (name, changed) in [("first", false), ("second", true)] {
        folder(&app, win, dir.path());
        let spent = take(&app, win, name, "ctrl-x");
        folder(&app, win, &dest);
        let expected = if changed {
            ClipboardItem::new_string("new".into())
        } else {
            ClipboardItem { entries: Vec::new() }
        };
        app.update(win, |app, cx| {
            app.paste_into_active(cx);
            if changed {
                cx.write_to_clipboard(expected.clone());
            }
        });
        win.set_clipboard_input(false);
        win.run_until_parked();
        win.set_clipboard_input(true);
        assert!(dest.join(name).exists());
        assert_eq!(win.read_from_clipboard(), Some(expected));
        fs::rename(dest.join(name), dir.path().join(name)).unwrap();
        spent();
        win.simulate_keystrokes("ctrl-v");
        win.run_until_parked();
        assert!(!dest.join(name).exists());
        assert_window_tree(win).assert_visible(
            Role::Alert,
            "These files are no longer cut. Cut them again to move them.",
        );
    }
}

#[gpui::test]
fn only_the_offered_cut_has_scissors_a_notice_and_a_paste_action(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    for name in ["one", "two"] {
        fs::write(dir.path().join(name), name).unwrap();
    }
    let (app, win) = browser(cx, dir.path());
    let first = take(&app, win, "one", "ctrl-x");
    let second = take(&app, win, "two", "ctrl-x");
    first();
    win.run_until_parked();
    let tree = assert_window_tree(win);
    tree.assert_visible(Role::Status, "Cut “one” · Ctrl+V to paste");
    let update = crowbar_ui::capture_window_tree(win).unwrap();
    for (name, expected) in [("one", Some("Cut")), ("two", None)] {
        let id = tree.assert_visible(Role::ListBoxOption, name).id;
        let (_, node) = update.nodes.iter().find(|(node, _)| *node == id).unwrap();
        assert_eq!(node.description(), expected);
    }
    win.simulate_keystrokes("escape");
    win.run_until_parked();
    for (restore, can_paste) in [(&first, false), (&second, true)] {
        restore();
        super::menu::press(
            win,
            gpui::MouseButton::Right,
            gpui::point(gpui::px(400.), gpui::px(500.)),
        );
        let tree = assert_window_tree(win);
        tree.assert_visible(Role::Button, "New folder");
        assert_eq!(tree.find(Role::Button, "Paste").is_some(), can_paste);
        if can_paste {
            first();
        } else {
            second();
        }
        win.run_until_parked();
        let refreshed = assert_window_tree(win);
        assert_eq!(refreshed.find(Role::Button, "Paste").is_some(), !can_paste);
        win.simulate_keystrokes("escape");
        win.run_until_parked();
    }
}

#[gpui::test]
fn a_replacement_at_a_cut_path_does_not_get_scissors(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let item = dir.path().join("note");
    fs::write(&item, "one").unwrap();
    let (app, win) = browser(cx, dir.path());
    let _restore = take(&app, win, "note", "ctrl-x");
    fs::rename(&item, dir.path().join("old")).unwrap();
    fs::write(&item, "two").unwrap();
    app.update(win, |app, cx| app.reload_all(None, cx));
    win.run_until_parked();
    let tree = assert_window_tree(win);
    let id = tree.assert_visible(Role::ListBoxOption, "note").id;
    let update = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, node) = update.nodes.iter().find(|(node, _)| *node == id).unwrap();
    assert_eq!(node.description(), None);
}

#[gpui::test]
fn completing_an_inactive_cut_leaves_an_identical_new_offer_alone(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let original = dir.path().join("item");
    let moved = dest.join("item");
    fs::write(&original, b"item").unwrap();
    let (app, win) = browser(cx, dir.path());
    let first = take(&app, win, "item", "ctrl-x");
    let second = take(&app, win, "item", "ctrl-x");
    let bytes = win.read_from_clipboard();
    folder(&app, win, &dest);
    first();
    app.update(win, |app, cx| {
        app.paste_into_active(cx);
        second();
        app.paste_into_active(cx);
        assert!(app.controller.error.is_some());
    });
    win.run_until_parked();
    assert!(moved.exists());
    assert_eq!(win.read_from_clipboard(), bytes);
    assert_window_tree(win).assert_visible(Role::Status, "Cut “item” · Ctrl+V to paste");
    fs::rename(&moved, &original).unwrap();
    first();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert!(original.exists());
    second();
    win.simulate_keystrokes("ctrl-v");
    win.run_until_parked();
    assert_eq!(fs::read(&moved).unwrap(), b"item");
    assert!(!original.exists());
}
