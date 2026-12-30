// SPDX-License-Identifier: MIT
use super::{menu::*, *};
use crate::{
    controller::tests::{LaunchCall, MockLauncher},
    fs_model::{SortField, test_support::permissions_apply},
    state::ViewMode,
};
use crowbar_ipc::frames::{FramedStream, VERSION_1};
use crowbar_protocol::quote::{self, QuoteReply, QuoteRequest};
use crowbar_ui::{UiPalette, assert_window_tree, crowbar_theme::typography::TextSize};
use gpui::{ClipboardItem, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px, size};
use std::{
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::PathBuf,
    time::Instant,
};

const FOLDER: [&str; 6] = [
    "New folder",
    "View",
    "Sort",
    "Show hidden files",
    "Open terminal here",
    "Ask Agent",
];

fn rows(win: &mut VisualTestContext, name: &str) -> Vec<String> {
    let card = menu(win, name);
    let scale = win.update(|w, _| w.scale_factor());
    assert_window_tree(win)
        .controls
        .iter()
        .filter(|c| !c.hidden && matches!(c.role, Role::Button | Role::Switch | Role::RadioButton))
        .filter(|c| c.center_logical(scale).is_some_and(|at| card.contains(&at)))
        .map(|c| c.name.clone())
        .collect()
}

fn assert_folder_menu(win: &mut VisualTestContext, name: &str, at: Point<Pixels>, case: &str) {
    let shown = menu(win, name);
    assert_opened_at(win, shown, at, case);
}

fn choose(win: &mut VisualTestContext, name: &str) {
    let found = find_bounds(win, |c| !c.hidden && c.name == name);
    assert_eq!(found.len(), 1, "one {name}");
    press(win, MouseButton::Left, found[0].center());
}

fn focused(win: &mut VisualTestContext) -> String {
    let tree = assert_window_tree(win);
    let control = tree.controls.iter().find(|c| c.focused);
    control.map_or_default(|c| c.name.clone())
}

fn keys(win: &mut VisualTestContext, keys: &'static str) {
    for key in keys.split(' ') {
        win.simulate_keystrokes(key);
        win.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse(key).unwrap(),
        });
        win.run_until_parked();
    }
}

fn step_to(win: &mut VisualTestContext, label: &str) {
    for _ in FOLDER {
        if focused(win) == label {
            return;
        }
        keys(win, "down");
    }
    panic!("the keyboard does not reach {label}");
}

fn open(app: &gpui::Entity<FilesApp>, win: &mut VisualTestContext, location: Location) {
    win.update(|w, cx| {
        app.update(cx, |app, cx| app.navigate_active(location, None, w, cx));
    });
    win.run_until_parked();
}

fn deselect(win: &mut VisualTestContext, name: &str, pane: usize) {
    let at = item(win, name, pane).center();
    win.simulate_mouse_down(at, MouseButton::Left, Modifiers::control());
    win.simulate_mouse_up(at, MouseButton::Left, Modifiers::control());
    win.run_until_parked();
}

fn two_folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let [left, right] = ["Letters", "Pictures"].map(|name| dir.path().join(name));
    for folder in [&left, &right] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("one.txt"), "Text").unwrap();
        fs::create_dir(folder.join("Inside")).unwrap();
    }
    (dir, left, right)
}

#[gpui::test]
fn a_right_click_on_empty_space_opens_the_menu_of_the_folder_in_that_pane(cx: &mut TestAppContext) {
    let (dir, left, right) = two_folders();
    let empty = dir.path().join("Empty");
    fs::create_dir(&empty).unwrap();
    let (app, win) = browser(cx, dir.path());
    open(&app, win, Location::Directory(left.clone()));
    for view in VIEWS {
        win.simulate_keystrokes(view);
        win.run_until_parked();
        for at in [px(500.), px(790.)].map(|y| point(px(1500.), y)) {
            press(win, MouseButton::Right, at);
            let case = format!("{view} at {at:?}");
            assert_folder_menu(win, "Letters", at, &case);
            keys(win, "escape");
        }
        for folder in [&left, &empty] {
            open(&app, win, Location::Directory(folder.clone()));
            let at = point(px(500.), px(400.));
            press(win, MouseButton::Right, at);
            let name = folder.file_name().unwrap().to_str().unwrap();
            assert_folder_menu(win, name, at, view);
            assert_eq!(rows(win, name), FOLDER, "{view}");
            keys(win, "escape");
            if folder == &empty && view != "ctrl-1" {
                let message = all_bounds(win, Role::Status, "This folder is empty.")[0].center();
                press(win, MouseButton::Right, message);
                assert_folder_menu(win, name, message, view);
                keys(win, "escape");
            }
            assert!(!menu_is_open(win), "{view}");
        }
        open(&app, win, Location::Directory(left.clone()));
    }
    win.simulate_keystrokes("ctrl-2 ctrl-alt-n");
    win.run_until_parked();
    open(&app, win, Location::Directory(right));
    for view in ["ctrl-2", "ctrl-3"] {
        win.simulate_keystrokes(view);
        win.run_until_parked();
        for (pane, x, name) in [(0, 500., "Letters"), (1, 1200., "Pictures"), (0, 500., "Letters")] {
            let at = point(px(x), px(400.));
            press(win, MouseButton::Right, at);
            assert_folder_menu(win, name, at, view);
            assert_eq!(app.read_with(win, |app, _| app.controller.active_pane), pane, "{view}");
            keys(win, "escape");
        }
    }
}

#[gpui::test]
fn in_columns_the_menu_belongs_to_the_folder_on_screen_and_other_columns_have_none(cx: &mut TestAppContext) {
    let (dir, left, _) = two_folders();
    let (app, win) = browser(cx, dir.path());
    win.simulate_keystrokes("ctrl-1");
    open(&app, win, Location::Directory(left));
    let inside = item(win, "Inside", 0);
    let below = px(600.);
    let next = inside.left() + px(240. + 40.);
    let strip = inside.left() + px(240. + 230. + 40.);
    let parent = inside.left() - px(60.);
    for (x, opens) in [
        (inside.left() + px(4.), true),
        (parent, false),
        (next, false),
        (strip, true),
    ] {
        for menu_open in [false, true] {
            if menu_open {
                press(win, MouseButton::Right, inside.origin + point(px(4.), px(4.)));
                assert!(menu_is_open(win));
            }
            let at = point(x, below);
            press(win, MouseButton::Right, at);
            let case = format!("{x:?}, menu open {menu_open}");
            assert_eq!(menu_is_open(win), opens, "{case}");
            if opens {
                assert_folder_menu(win, "Letters", at, &case);
                keys(win, "escape");
            }
        }
    }
    press(win, MouseButton::Right, point(parent, inside.center().y));
    assert!(!menu_is_open(win), "a parent column's item");
    keys(win, "end");
    press(win, MouseButton::Right, point(next, below));
    assert_folder_menu(win, "Letters", point(next, below), "a file has no next column");
}

#[gpui::test]
fn the_line_between_two_rows_belongs_to_an_item(cx: &mut TestAppContext) {
    let dir = numbered(3);
    let (_, win) = browser(cx, dir.path());
    for view in ["ctrl-1", "ctrl-2"] {
        win.simulate_keystrokes(view);
        win.run_until_parked();
        let [above, below] = ["note 000.txt", "note 001.txt"].map(|name| item(win, name, 0));
        assert_eq!(below.top() - above.bottom(), px(1.), "{view}");
        for (step, name) in [(0.25, "note 000.txt"), (0.75, "note 001.txt")] {
            let at = point(above.left() + px(20.), above.bottom() + px(step));
            press(win, MouseButton::Right, at);
            assert_folder_menu(win, name, at, view);
            keys(win, "escape");
        }
    }
}

#[gpui::test]
fn actions_apply_to_the_clicked_panes_folder_and_not_to_the_selected_item(cx: &mut TestAppContext) {
    let (dir, left, right) = two_folders();
    let (app, win) = browser(cx, dir.path());
    let launcher = MockLauncher::ok();
    app.update(win, |app, _| {
        app.controller.set_launcher(launcher.clone());
    });
    open(&app, win, Location::Directory(left.clone()));
    win.simulate_keystrokes("ctrl-alt-n");
    win.run_until_parked();
    open(&app, win, Location::Directory(right.clone()));
    let at = [500., 1200.].map(|x| point(px(x), px(400.)));
    let act = |win: &mut VisualTestContext, at: Point<Pixels>, action: &str| {
        press(win, MouseButton::Right, at);
        choose(win, action);
        assert!(!menu_is_open(win), "{action}");
    };
    for (pane, folder) in [(0, &left), (1, &right)] {
        let other = item(win, "Inside", 1 - pane).center();
        press(win, MouseButton::Left, other);
        act(win, at[pane], "Open terminal here");
        assert_eq!(launcher.calls().last(), Some(&LaunchCall::Terminal(folder.clone())));
        assert_eq!(selected_name(&app, win), (pane, "Inside".to_owned()));
        act(win, at[pane], "New folder");
        let prompt = assert_window_tree(win);
        assert!(prompt.assert_visible(Role::TextInput, "New folder name").focused);
        choose(win, "Apply");
        assert!(folder.join("New folder").is_dir());
        assert!(!folder.join("Inside/New folder").exists());
        assert_eq!(selected_name(&app, win), (pane, "New folder".to_owned()));
    }
    app.read_with(win, |app, _| {
        assert_eq!(app.controller.pane().location, Location::Directory(right));
    });
}

#[gpui::test]
fn ask_agent_sends_the_folder_and_not_the_selected_item(cx: &mut TestAppContext) {
    const CHILD: &str = "CROWBAR_TEST_FOLDER_QUOTE";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tree_tests::folder_menu::ask_agent_sends_the_folder_and_not_the_selected_item",
            ])
            .env(CHILD, "1")
            .env(quote::SOCKET_ENV, dir.path().join("socket"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}");
        return;
    }
    let listener = UnixListener::bind(quote::socket_path()).unwrap();
    let (send, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let deadline = Instant::now() + quote::DEFAULT_TIMEOUT;
            let mut stream = FramedStream::from_stream(stream.unwrap(), quote::MAX_FRAME);
            stream.handshake_before(VERSION_1, deadline).unwrap();
            send.send(stream.read_frame_before::<QuoteRequest>(deadline).unwrap())
                .unwrap();
            stream.write_frame_before(&QuoteReply::Ok, deadline).unwrap();
        }
    });
    let (dir, left, _) = two_folders();
    let (app, win) = browser(cx, dir.path());
    open(&app, win, Location::Directory(left.clone()));
    let inside = item(win, "Inside", 0).center();
    press(win, MouseButton::Left, inside);
    assert_eq!(selected_name(&app, win), (0, "Inside".to_owned()));
    press(win, MouseButton::Right, point(px(500.), px(400.)));
    choose(win, "Ask Agent");
    assert!(!menu_is_open(win));
    let QuoteRequest::Submit { text, metadata, .. } = asked.recv_timeout(quote::DEFAULT_TIMEOUT).unwrap();
    assert_eq!(text.as_deref(), left.to_str());
    assert_eq!(metadata.file_path, text);
    app.read_with(win, |app, _| assert_eq!(app.controller.error, None));
}

#[gpui::test]
fn a_folder_that_refuses_changes_says_so_after_new_folder_and_paste(cx: &mut TestAppContext) {
    if !permissions_apply() {
        return;
    }
    let (dir, left, right) = two_folders();
    fs::write(left.join("two.txt"), "Text").unwrap();
    let (app, win) = browser(cx, dir.path());
    open(&app, win, Location::Directory(left.clone()));
    let source = item(win, "two.txt", 0).center();
    press(win, MouseButton::Left, source);
    win.simulate_keystrokes("ctrl-c");
    open(&app, win, Location::Directory(right.clone()));
    let mode = |bits| fs::set_permissions(&right, fs::Permissions::from_mode(bits)).unwrap();
    let alerts = |win: &mut VisualTestContext| -> Vec<String> {
        let tree = assert_window_tree(win);
        let shown = tree.controls.iter().filter(|c| c.role == Role::Alert && !c.hidden);
        shown.map(|c| c.name.clone()).collect()
    };
    mode(0o555);
    press(win, MouseButton::Right, point(px(500.), px(400.)));
    let offered = rows(win, "Pictures");
    choose(win, "New folder");
    choose(win, "Apply");
    let folder_refused = alerts(win);
    app.update(win, |app, cx| {
        app.controller.error = None;
        app.paste_into_active(cx);
    });
    win.run_until_parked();
    let paste_refused = alerts(win);
    mode(0o755);
    assert!(offered.contains(&"New folder".to_owned()) && offered.contains(&"Paste".to_owned()));
    for (said, action) in [(folder_refused, "New folder"), (paste_refused, "Paste")] {
        assert!(
            said.len() == 1 && said[0].contains("Permission denied"),
            "{action}: {said:?}"
        );
    }
    let mut names: Vec<_> = fs::read_dir(&right).unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["Inside", "one.txt"]);
}

#[gpui::test]
fn paste_is_offered_only_while_the_clipboard_holds_files(cx: &mut TestAppContext) {
    let dir = numbered(2);
    let (app, win) = browser(cx, dir.path());
    let at = point(px(400.), px(500.));
    let offered = |win: &mut VisualTestContext| {
        press(win, MouseButton::Right, at);
        let found = rows(win, "Home").contains(&"Paste".to_owned());
        keys(win, "escape");
        found
    };
    assert!(!offered(win), "nothing");
    win.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("/home/ada/notes.txt".into())));
    assert!(!offered(win), "text");
    for take in ["ctrl-c", "ctrl-x"] {
        win.simulate_keystrokes(take);
        assert!(offered(win), "{take}");
        press(win, MouseButton::Right, at);
        choose(win, "Paste");
        assert!(!menu_is_open(win), "{take}");
        win.run_until_parked();
        assert_eq!(
            app.read_with(win, |app, _| app.controller.error.clone()),
            None,
            "{take}"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3, "{take}");
        assert_eq!(offered(win), take == "ctrl-c");
        win.simulate_keystrokes("ctrl-alt-c");
        assert!(!offered(win), "a path as text");
    }
    let row = item(win, "note 000.txt", 0);
    win.simulate_keystrokes("ctrl-c");
    press(win, MouseButton::Right, row.center());
    let tree = assert_window_tree(win);
    for name in ["Paste", "Paste here"] {
        assert!(tree.find(Role::Button, name).is_none(), "{name} in an item's menu");
    }
}

#[gpui::test]
fn view_and_sort_open_the_toolbars_choices_and_escape_goes_back_a_step(cx: &mut TestAppContext) {
    let dir = numbered(4);
    let (app, win) = browser(cx, dir.path());
    let at = point(px(400.), px(500.));
    let modes = ["Columns", "List", "Grid", "Split pane"];
    let fields = SortField::ALL.map(SortField::label);
    for (label, choices, button) in [
        ("View", modes.as_slice(), "View mode"),
        ("Sort", fields.as_slice(), "Sort"),
    ] {
        click_control(win, Role::Button, button);
        let toolbar = assert_window_tree(win);
        for name in choices {
            assert!(
                toolbar.controls.iter().any(|c| c.name == *name),
                "{name} in the toolbar's menu"
            );
        }
        keys(win, "escape");
        press(win, MouseButton::Right, at);
        step_to(win, label);
        keys(win, "enter");
        let card = all_bounds(win, Role::Group, label)[0];
        assert_near(card.origin, at, label);
        let tree = assert_window_tree(win);
        for name in choices {
            let shown = tree.controls.iter().filter(|c| c.name == *name).count();
            assert_eq!(shown, 1, "{name}");
        }
        assert!(tree.find(Role::Switch, "Show hidden files").is_none());
        assert_eq!(focused(win), choices[0]);
        assert_eq!(
            tree.controls
                .iter()
                .find(|c| c.name == button && c.expanded.is_some())
                .and_then(|c| c.expanded),
            Some(false),
            "the toolbar's {button} is not the one open"
        );
        keys(win, "escape");
        assert_folder_menu(win, "Home", at, label);
        assert_eq!(focused(win), label);
        keys(win, "escape");
        assert!(!menu_is_open(win));
        let (_, before) = selected_name(&app, win);
        keys(win, "down");
        assert_ne!(selected_name(&app, win).1, before, "the list has the keyboard");
    }
    press(win, MouseButton::Right, at);
    choose(win, "View");
    press(win, MouseButton::Left, point(px(1200.), px(300.)));
    assert!(
        all_bounds(win, Role::Group, "View").is_empty(),
        "a click outside closes both"
    );
    assert!(!menu_is_open(win));
    press(win, MouseButton::Right, at);
    choose(win, "View");
    click_control(win, Role::RadioButton, "Grid");
    assert!(!menu_is_open(win));
    press(win, MouseButton::Right, at);
    choose(win, "Sort");
    click_control(win, Role::RadioButton, "Size");
    assert!(!menu_is_open(win) && all_bounds(win, Role::Group, "Sort").is_empty());
    app.read_with(win, |app, _| {
        assert_eq!(app.controller.saved.view_mode, ViewMode::Grid);
        assert_eq!(app.controller.sort_field, SortField::Size);
    });
}

#[gpui::test]
fn the_view_and_sort_rows_say_what_the_toolbars_buttons_say(cx: &mut TestAppContext) {
    let dir = numbered(2);
    let (app, win) = browser(cx, dir.path());
    let mut spoken = Vec::new();
    for field in [SortField::Name, SortField::Name, SortField::Size] {
        app.update(win, |app, cx| app.set_sort(field, cx));
        press(win, MouseButton::Right, point(px(400.), px(500.)));
        let tree = assert_window_tree(win);
        for (row, button) in [("View", "View mode"), ("Sort", "Sort")] {
            let values = |name: &str| {
                let named = tree
                    .controls
                    .iter()
                    .filter(|c| c.role == Role::Button && c.name == name);
                named.map(|c| c.value.clone().unwrap()).collect::<Vec<_>>()
            };
            let mut both = values(row);
            if row != button {
                both.extend(values(button));
            }
            assert_eq!(both.len(), 2, "{row}");
            assert_eq!(both[0], both[1], "{row}");
            spoken.extend(both.pop().filter(|_| row == "Sort"));
        }
        keys(win, "escape");
    }
    assert_eq!(spoken, ["Name, Descending", "Name, Ascending", "Size, Descending"]);
}

#[gpui::test]
fn the_hidden_files_switch_shows_and_changes_its_state(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(".draft"), "Text").unwrap();
    let (_, win) = browser(cx, dir.path());
    for on in [false, true] {
        assert_eq!(items_named(win, ".draft"), usize::from(on));
        press(win, MouseButton::Right, point(px(400.), px(500.)));
        let tree = assert_window_tree(win);
        let switch = tree.assert_visible(Role::Switch, "Show hidden files");
        assert_eq!(switch.toggled, Some(on.into()));
        assert_eq!(shortcut_of(win, "Show hidden files"), "Control+H");
        click_control(win, Role::Switch, "Show hidden files");
        assert!(!menu_is_open(win));
    }
    assert_eq!(items_named(win, ".draft"), 0);
    click_control(win, Role::Button, "Sort");
    assert_eq!(shortcut_of(win, "Show hidden files"), "Control+H", "the toolbar's menu");
}

fn shortcut_of(win: &mut VisualTestContext, name: &str) -> String {
    let id = assert_window_tree(win).assert_visible(Role::Switch, name).id;
    let update = crowbar_ui::capture_window_tree(win).unwrap();
    let (_, node) = update.nodes.iter().find(|(node, _)| *node == id).unwrap();
    node.keyboard_shortcut().unwrap_or_default().to_owned()
}

fn items_named(win: &mut VisualTestContext, name: &str) -> usize {
    all_bounds(win, Role::ListBoxOption, name).len()
}

#[gpui::test]
fn alt_enter_opens_the_folder_menu_when_nothing_is_selected(cx: &mut TestAppContext) {
    let (dir, left, _) = two_folders();
    let empty = left.join("Inside");
    let (app, win) = browser(cx, dir.path());
    open(&app, win, Location::Directory(left.clone()));
    win.simulate_keystrokes("ctrl-alt-n");
    win.run_until_parked();
    for view in VIEWS {
        win.simulate_keystrokes(view);
        win.run_until_parked();
        for pane in [0, 1] {
            keys(win, "tab");
            let pane_left = px(if pane == 0 { 204. } else { 902. });
            for (folder, name) in [(&left, "Letters"), (&empty, "Inside")] {
                let case = format!("{view}, {name} in pane {pane}");
                open(&app, win, Location::Directory(folder.clone()));
                if folder == &left {
                    keys(win, "home");
                    deselect(win, "Inside", pane);
                    win.update(|_, cx| assert!(app.read(cx).controller.pane().selected_entry().is_none()));
                }
                keys(win, "alt-enter");
                assert_eq!(app.read_with(win, |app, _| app.controller.active_pane), pane, "{case}");
                let shown = menu(win, name);
                assert_inside(shown, 1600., 820., &case);
                let reach = if view == "ctrl-1" { 660. } else { 20. };
                assert!(
                    shown.left() > pane_left && shown.left() < pane_left + px(reach) && shown.top() < px(120.),
                    "{case}: {shown:?}"
                );
                assert_eq!(rows(win, name), FOLDER, "{case}");
                assert_eq!(focused(win), "New folder", "{case}");
                for (key, row) in [("up", "Ask Agent"), ("down", "New folder"), ("tab", "View")] {
                    keys(win, key);
                    assert_eq!(focused(win), row, "{case}");
                }
                keys(win, "escape");
                assert!(!menu_is_open(win), "{case}");
                if folder == &left {
                    keys(win, "home");
                    assert_eq!(selected_name(&app, win), (pane, "Inside".to_owned()), "{case}");
                }
            }
        }
    }
}

#[gpui::test]
fn alt_enter_brings_an_empty_folders_column_into_a_narrow_pane(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("Library/Drafts");
    fs::create_dir_all(&inner).unwrap();
    let (app, win) = browser(cx, dir.path());
    win.simulate_resize(size(px(700.), px(600.)));
    win.simulate_keystrokes("ctrl-1");
    open(&app, win, Location::Directory(inner));
    let column = |win: &mut VisualTestContext| all_bounds(win, Role::ListBox, "Folder contents")[0];
    assert!(column(win).right() < px(700.) || column(win).size.width < px(240.));
    keys(win, "alt-enter");
    let shown = menu(win, "Drafts");
    let column = column(win);
    assert_eq!(column.size.width, px(240.));
    assert_inside(column, 700., 600., "the column");
    assert_opened_at(win, shown, column.origin + point(px(12.), px(12.)), "the menu");
}

#[gpui::test]
fn a_folder_that_is_not_open_and_a_list_that_is_no_folder_offer_only_what_works(cx: &mut TestAppContext) {
    let dir = numbered(2);
    let (app, win) = browser(cx, dir.path());
    win.simulate_keystrokes("ctrl-c");
    let missing = Location::Directory(dir.path().join("Missing"));
    let search = Location::Search {
        root: dir.path().to_owned(),
        query: "zzz".into(),
    };
    let shown = ["View", "Sort", "Show hidden files"];
    for view in VIEWS {
        win.simulate_keystrokes(view);
        for (location, loading, name, wanted) in [
            (missing.clone(), false, "Missing", &shown[..]),
            (missing.clone(), true, "Missing", &shown[..]),
            (Location::Recents, true, "Recents", &shown[..1]),
            (Location::Recents, false, "Recents", &shown[..1]),
            (Location::Trash, true, "Trash", &shown[..1]),
            (Location::Trash, false, "Trash", &shown[..1]),
            (search.clone(), false, "Search: zzz", &["View", "Show hidden files"][..]),
        ] {
            app.update(win, |app, cx| {
                let pane = app.controller.pane_mut();
                pane.navigate(location.clone(), None);
                if !loading {
                    let generation = pane.load_generation;
                    let result = match location {
                        Location::Directory(_) => Err("Could not open the folder.".into()),
                        _ => Ok(Vec::new()),
                    };
                    assert!(pane.apply_load(generation, result));
                }
                cx.notify();
            });
            win.run_until_parked();
            let at = point(px(500.), px(300.));
            press(win, MouseButton::Right, at);
            assert_folder_menu(win, name, at, name);
            assert_eq!(rows(win, name), wanted, "{view} {name}, loading {loading}");
            keys(win, "escape");
            keys(win, "alt-enter");
            assert_eq!(rows(win, name), wanted, "{view} {name}, loading {loading}");
            keys(win, "escape");
        }
    }
}

#[gpui::test]
fn a_folder_on_screen_keeps_its_whole_menu_while_it_reloads(cx: &mut TestAppContext) {
    let dir = numbered(2);
    let (app, win) = browser(cx, dir.path());
    for view in VIEWS {
        win.simulate_keystrokes(view);
        app.update(win, |app, cx| {
            app.controller.pane_mut().begin_reload(None);
            cx.notify();
        });
        win.run_until_parked();
        press(win, MouseButton::Right, point(px(500.), px(400.)));
        assert!(app.read_with(win, |app, _| app.controller.pane().loading), "{view}");
        assert_eq!(rows(win, "Home"), FOLDER, "{view}");
        keys(win, "escape");
    }
}

#[gpui::test]
fn the_menu_and_its_choices_stay_in_a_small_window(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (app, win) = browser(cx, dir.path());
    for (width, height, scale) in [(900., 500., 1.5), (560., 240., 2.)] {
        win.simulate_scale_factor_change(scale);
        win.simulate_resize(size(px(width), px(height)));
        for text in [11, 13, 20] {
            let palette = UiPalette::default().with_text_size(TextSize::new(text).unwrap());
            app.update(win, |app, cx| app.set_palette(palette, cx));
            win.run_until_parked();
            let case = format!("{width}x{height}, {text}px");
            press(win, MouseButton::Right, point(px(width - 4.), px(height - 4.)));
            assert_inside(menu(win, "Home"), width, height, &case);
            for row in FOLDER.iter().skip(1).chain(&FOLDER[..1]) {
                keys(win, "down");
                assert_eq!(focused(win), *row, "{case}");
                assert_shown(win, row, "Actions for Home", &case);
            }
            for (label, last) in [("View", "Split pane"), ("Sort", "Type")] {
                step_to(win, label);
                keys(win, "enter");
                assert_inside(all_bounds(win, Role::Group, label)[0], width, height, &case);
                keys(win, "up");
                assert_eq!(focused(win), last, "{case}");
                assert_shown(win, last, label, &case);
                keys(win, "escape");
                assert_eq!(focused(win), label, "{case}");
                assert_shown(win, label, "Actions for Home", &case);
            }
            keys(win, "escape");
        }
    }
}

fn assert_shown(win: &mut VisualTestContext, name: &str, card: &str, case: &str) {
    let card = all_bounds(win, Role::Group, card)[0];
    let row = find_bounds(win, |c| c.name == name && c.focused)[0];
    assert!(
        card.contains(&row.origin) && row.bottom() <= card.bottom() && row.right() <= card.right(),
        "{case}: {name} {row:?} outside {card:?}"
    );
}

#[gpui::test]
fn the_picker_has_no_folder_menu(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (app, win) = save_picker(cx, dir.path(), "notes.txt");
    app.update_in(win, |app, w, cx| app.focus_browser(w, cx));
    win.simulate_resize(size(px(900.), px(600.)));
    win.run_until_parked();
    press(win, MouseButton::Right, point(px(500.), px(300.)));
    assert!(!menu_is_open(win));
    keys(win, "alt-enter");
    assert!(!menu_is_open(win));
}
