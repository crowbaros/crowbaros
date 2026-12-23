// SPDX-License-Identifier: MIT
use super::{
    menu,
    named::{browser, press},
    *,
};
use crate::{
    app_icon::AppIcon,
    controller::OpenWithJob,
    launcher::ExternalLauncher,
    state::{MenuAnchor, Overlay},
};
use crowbar_actions::{
    apps::AppsStartArgs,
    open_with::{FileApp, FileApps},
    viewer::{Preview, PreviewArgs},
};
use crowbar_ui::{TreeReport, UiPalette, assert_window_tree, crowbar_theme::typography::TextSize};
use gpui::{Entity, MouseButton, TestAppContext, VisualTestContext, point, px, size};
use std::sync::{Arc, Mutex, atomic::AtomicBool};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Call {
    Find(Vec<String>),
    Open(String, Vec<String>),
    DefaultApps,
}

struct Launcher {
    apps: Mutex<Result<FileApps, String>>,
    start: Result<(), String>,
    calls: Mutex<Vec<Call>>,
}

impl Launcher {
    fn new(apps: Result<FileApps, String>, start: Result<(), String>) -> Arc<Self> {
        Arc::new(Self {
            apps: Mutex::new(apps),
            start,
            calls: Mutex::default(),
        })
    }

    fn calls(&self) -> Vec<Call> {
        std::mem::take(&mut self.calls.lock().unwrap())
    }
}

impl ExternalLauncher for Launcher {
    fn open_file(&self, _: &Path) -> Result<(), String> {
        unreachable!()
    }

    fn open_terminal(&self, _: &Path) -> Result<(), String> {
        unreachable!()
    }

    fn open_theme_studio(&self, _: &AppsStartArgs) -> Result<(), String> {
        unreachable!()
    }

    fn open_transfer(&self, _: &AppsStartArgs) -> Result<(), String> {
        unreachable!()
    }

    fn read_photo(&self, _: PreviewArgs, _: &AtomicBool) -> Result<Preview, String> {
        unreachable!()
    }

    fn apps_for(&self, files: &[String]) -> Result<FileApps, String> {
        self.calls.lock().unwrap().push(Call::Find(files.to_vec()));
        self.apps.lock().unwrap().clone()
    }

    fn open_with(&self, app: &str, files: &[String]) -> Result<(), String> {
        self.calls
            .lock()
            .unwrap()
            .push(Call::Open(app.to_owned(), files.to_vec()));
        self.start.clone()
    }

    fn open_default_apps(&self) -> Result<(), String> {
        self.calls.lock().unwrap().push(Call::DefaultApps);
        Ok(())
    }
}

fn app(name: &str) -> FileApp {
    FileApp {
        id: format!("{}.desktop", name.to_lowercase()),
        name: name.into(),
        icon: None,
    }
}

fn apps(default: Option<&str>, handlers: &[&str], others: &[&str]) -> FileApps {
    let all = |names: &[&str]| names.iter().map(|name| app(name)).collect();
    FileApps {
        default: default.map(app),
        handlers: all(handlers),
        others: all(others),
    }
}

fn folder(names: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for name in names {
        if name.contains('.') {
            fs::write(dir.path().join(name), "Text").unwrap();
        } else {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
    }
    dir
}

fn files<'a>(
    cx: &'a mut TestAppContext,
    dir: &Path,
    launcher: &Arc<Launcher>,
) -> (Entity<FilesApp>, &'a mut VisualTestContext) {
    let (app, win) = browser(cx, dir);
    app.update(win, |app, _| app.controller.set_launcher(launcher.clone()));
    (app, win)
}

fn show(win: &mut VisualTestContext) -> TreeReport {
    press(win, "alt-enter");
    assert_window_tree(win)
        .assert_visible(Role::Button, "Open With…")
        .click(win);
    assert_window_tree(win)
}

#[track_caller]
fn assert_focus(win: &mut VisualTestContext, name: &str) {
    let tree = assert_window_tree(win);
    assert!(tree.assert_visible(Role::Button, name).focused, "{name}");
}

fn buttons(tree: &TreeReport) -> Vec<&str> {
    tree.controls
        .iter()
        .filter(|control| control.role == Role::Button && !control.hidden)
        .map(|control| control.name.as_str())
        .collect()
}

#[gpui::test]
fn the_apps_that_open_a_file_are_listed_with_its_default_first_and_open_it_this_time(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let launcher = Launcher::new(Ok(apps(Some("Writer"), &["Editor", "Vim"], &["Clock"])), Ok(()));
    let (app, win) = files(cx, dir.path(), &launcher);
    let path = dir.path().join("notes.txt").to_str().unwrap().to_owned();
    press(win, "alt-enter");
    let menu = assert_window_tree(win);
    assert_eq!(buttons(&menu)[..3], ["Open", "Open With…", "Quick preview"]);
    press(win, "escape");

    let list = show(win);
    list.assert_visible(Role::Dialog, "Open “notes.txt” with");
    assert_eq!(
        buttons(&list),
        ["Back", "Writer", "Editor", "Vim", "Other apps…", "Change default apps…"]
    );
    let update = crowbar_ui::capture_window_tree(win).unwrap();
    for (name, description) in [("Writer", Some("Default")), ("Editor", None)] {
        let id = list.assert_visible(Role::Button, name).id;
        let (_, node) = update.nodes.iter().find(|(node, _)| *node == id).unwrap();
        assert_eq!(node.description(), description, "{name}");
    }
    assert_focus(win, "Writer");
    list.assert_visible(Role::Button, "Vim").click(win);
    assert_eq!(
        launcher.calls(),
        [
            Call::Find(vec![path.clone()]),
            Call::Open("vim.desktop".into(), vec![path])
        ]
    );
    app.read_with(win, |app, _| {
        assert!(app.controller.overlay.is_none());
        assert_eq!(app.controller.status.as_deref(), Some("Opened “notes.txt” in Vim"));
        assert_eq!(app.controller.error, None);
    });
}

#[gpui::test]
fn every_step_works_from_the_keyboard_and_escape_goes_back_one(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let launcher = Launcher::new(Ok(apps(Some("Writer"), &["Vim"], &["Clock", "Paint"])), Ok(()));
    let (_, win) = files(cx, dir.path(), &launcher);
    for key in ["alt-enter", "down", "enter"] {
        press(win, key);
    }
    assert_focus(win, "Writer");
    press(win, "up");
    assert_focus(win, "Back");
    press(win, "shift-tab");
    assert_focus(win, "Change default apps…");
    press(win, "up");
    press(win, "space");
    let others = assert_window_tree(win);
    others.assert_visible(Role::Dialog, "Other apps");
    assert_eq!(buttons(&others), ["Back", "Clock", "Paint"]);
    assert_focus(win, "Clock");
    press(win, "escape");
    assert_focus(win, "Other apps…");
    press(win, "escape");
    assert_window_tree(win).assert_visible(Role::Group, "Actions for notes.txt");
    assert_focus(win, "Open With…");
    press(win, "escape");
    assert_window_tree(win).assert_visible(Role::ListBoxOption, "notes.txt");
    launcher.calls();

    for key in ["alt-enter", "down", "enter", "tab", "tab", "enter", "down", "enter"] {
        press(win, key);
    }
    let path = dir.path().join("notes.txt").to_str().unwrap().to_owned();
    assert_eq!(
        launcher.calls(),
        [
            Call::Find(vec![path.clone()]),
            Call::Open("paint.desktop".into(), vec![path])
        ]
    );
}

#[gpui::test]
fn back_and_a_click_outside_leave_the_list(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let launcher = Launcher::new(Ok(apps(None, &["Vim"], &["Clock"])), Ok(()));
    let (app, win) = files(cx, dir.path(), &launcher);
    show(win).assert_visible(Role::Button, "Other apps…").click(win);
    for expected in [Role::Dialog, Role::Group] {
        assert_window_tree(win).assert_visible(Role::Button, "Back").click(win);
        let name = if expected == Role::Dialog {
            "Open “notes.txt” with"
        } else {
            "Actions for notes.txt"
        };
        assert_window_tree(win).assert_visible(expected, name);
    }
    press(win, "escape");
    show(win);
    win.simulate_click(point(px(5.), px(5.)), gpui::Modifiers::none());
    win.run_until_parked();
    app.read_with(win, |app, _| assert!(app.controller.overlay.is_none()));
}

#[gpui::test]
fn the_list_opens_where_the_items_menu_was_and_a_right_click_moves_to_another_item(cx: &mut TestAppContext) {
    let dir = folder(&["a.txt", "b.txt"]);
    let launcher = Launcher::new(Ok(apps(Some("Writer"), &["Vim"], &["Clock"])), Ok(()));
    let (_, win) = files(cx, dir.path(), &launcher);
    let first = menu::item(win, "a.txt", 0);
    let at = first.origin + point(px(60.), px(8.));
    menu::press(win, MouseButton::Right, at);
    assert_window_tree(win)
        .assert_visible(Role::Button, "Open With…")
        .click(win);
    let list = menu::all_bounds(win, Role::Dialog, "Open “a.txt” with")[0];
    menu::assert_near(list.origin, at, "the list");
    menu::assert_marked_and_undimmed(win, first, list, "the list");
    press(win, "escape");
    menu::assert_near(menu::menu(win, "a.txt").origin, at, "the menu again");
    press(win, "enter");
    assert_window_tree(win).assert_visible(Role::Dialog, "Open “a.txt” with");
    let other = menu::item(win, "b.txt", 0).origin + point(px(20.), px(8.));
    menu::press(win, MouseButton::Right, other);
    menu::assert_near(menu::menu(win, "b.txt").origin, other, "the other item");
}

#[gpui::test]
fn several_files_of_different_types_open_together(cx: &mut TestAppContext) {
    let dir = folder(&["a.txt", "b.png", "c.rs"]);
    let launcher = Launcher::new(Ok(apps(None, &["Studio"], &["Clock"])), Ok(()));
    let (app, win) = files(cx, dir.path(), &launcher);
    let paths: Vec<_> = ["a.txt", "b.png", "c.rs"]
        .iter()
        .map(|name| dir.path().join(name).to_str().unwrap().to_owned())
        .collect();
    win.simulate_keystrokes("home shift-end shift-down shift-down");
    win.run_until_parked();
    let list = show(win);
    list.assert_visible(Role::Dialog, "Open 3 files with");
    list.assert_visible(Role::Button, "Studio").click(win);
    assert_eq!(
        launcher.calls(),
        [Call::Find(paths.clone()), Call::Open("studio.desktop".into(), paths)]
    );
    app.read_with(win, |app, _| {
        assert_eq!(app.controller.status.as_deref(), Some("Opened 3 files in Studio"));
    });
    *launcher.apps.lock().unwrap() = Ok(apps(None, &[], &["Clock"]));
    show(win).assert_visible(
        Role::Status,
        "No installed app opens all of these files. Choose from the other apps, or open fewer files at once.",
    );
}

#[gpui::test]
fn a_file_no_app_opens_says_what_to_do_next(cx: &mut TestAppContext) {
    let dir = folder(&["data.odd"]);
    let launcher = Launcher::new(Ok(apps(None, &[], &["Clock"])), Ok(()));
    let (_, win) = files(cx, dir.path(), &launcher);
    show(win).assert_visible(
        Role::Status,
        "No installed app opens this type of file. Choose from the other apps, or find one in Packages.",
    );
    assert_focus(win, "Other apps…");
    press(win, "enter");
    assert_focus(win, "Clock");
}

#[gpui::test]
fn an_app_that_does_not_start_is_named_with_the_reason(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let refusal = "The application failed to launch.";
    let launcher = Launcher::new(Ok(apps(None, &["Vim"], &[])), Err(refusal.into()));
    let (_, win) = files(cx, dir.path(), &launcher);
    show(win).assert_visible(Role::Button, "Vim").click(win);
    assert_window_tree(win).assert_visible(
        Role::Alert,
        "Could not open “notes.txt” in Vim. The application failed to launch.",
    );
}

#[gpui::test]
fn an_answer_for_a_list_that_was_left_changes_nothing(cx: &mut TestAppContext) {
    let dir = folder(&["a.txt", "b.txt"]);
    let launcher = Launcher::new(Ok(apps(None, &["Vim"], &[])), Ok(()));
    let (app, win) = files(cx, dir.path(), &launcher);
    let start = |win: &mut VisualTestContext| -> OpenWithJob {
        press(win, "alt-enter");
        app.update(win, |app, cx| {
            let entry = app.controller.pane().selected_entry().unwrap().clone();
            cx.notify();
            app.controller.show_open_with(false, &entry).unwrap()
        })
    };
    let first = start(win);
    let finding = assert_window_tree(win);
    finding.assert_visible(Role::Status, "Finding apps…");
    assert_focus(win, "Back");
    press(win, "escape");
    press(win, "escape");
    press(win, "down");
    let second = start(win);
    app.update(win, |app, _| {
        let old = first.lookup;
        assert!(app.controller.apply_apps(old, first.run()).is_none());
        assert!(matches!(
            &app.controller.overlay,
            Some(Overlay::OpenWith(shown)) if shown.lookup == second.lookup && shown.subject == "“b.txt”"
        ));
        let new = second.lookup;
        assert!(app.controller.apply_apps(new, second.run()).is_some());
        app.controller.dismiss_overlay();
        assert!(app.controller.apply_apps(new, Err("Late".into())).is_none());
        assert!(app.controller.error.is_none());
    });
}

#[gpui::test]
fn the_icons_of_the_listed_apps_are_kept_only_while_the_list_shows(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let icon = |name: &str| format!("org.example.{name}");
    let drawn = |name: &str| FileApp {
        icon: Some(icon(name)),
        ..app(name)
    };
    let found = FileApps {
        default: Some(drawn("Writer")),
        handlers: vec![drawn("Vim")],
        others: vec![
            drawn("Clock"),
            FileApp {
                id: "com.crowbaros.Editor.desktop".into(),
                ..drawn("Editor")
            },
        ],
    };
    let launcher = Launcher::new(Ok(found), Ok(()));
    let (files, win) = files(cx, dir.path(), &launcher);
    let released = |win: &mut VisualTestContext| {
        files.update(win, |app, _| {
            let mut icons: Vec<_> = app.controller.plan_app_icon_release();
            icons.sort();
            icons
        })
    };
    show(win);
    assert!(released(win).is_empty());
    files.update(win, |app, _| app.controller.show_other_apps().is_some());
    assert_eq!(released(win), [icon("Vim"), icon("Writer")]);
    files.update(win, |app, _| app.controller.dismiss_overlay());
    assert_eq!(released(win), [icon("Clock")]);
}

#[gpui::test]
fn an_icon_that_could_not_be_drawn_is_not_drawn_again(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let missing = String::from("org.example.missing-icon");
    let found = FileApps {
        handlers: vec![FileApp {
            icon: Some(missing.clone()),
            ..app("Vim")
        }],
        ..FileApps::default()
    };
    let launcher = Launcher::new(Ok(found), Ok(()));
    let (_, win) = files(cx, dir.path(), &launcher);
    show(win);
    for _ in 0..2 {
        press(win, "escape");
    }
    let known = win.update(|window, cx| window.get_asset::<AppIcon>(&missing, cx));
    assert!(matches!(known, Some(Err(_))));
}

#[gpui::test]
fn an_icon_still_being_drawn_when_the_list_closes_is_let_go_of_later(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let missing = String::from("org.example.missing-icon");
    let found = FileApps {
        handlers: vec![FileApp {
            icon: Some(missing.clone()),
            ..app("Vim")
        }],
        ..FileApps::default()
    };
    let launcher = Launcher::new(Ok(found), Ok(()));
    let (files, win) = files(cx, dir.path(), &launcher);
    press(win, "alt-enter");
    files.update(win, |app, cx| {
        let entry = app.controller.pane().selected_entry().unwrap().clone();
        let job = app.controller.show_open_with(false, &entry).unwrap();
        app.controller.apply_apps(job.lookup, job.run());
        cx.notify();
    });
    files.update(win, |app, cx| {
        app.controller.dismiss_overlay();
        cx.notify();
    });
    let held = files.update(win, |app, _| app.controller.plan_app_icon_release());
    assert_eq!(held, [missing]);
}

#[gpui::test]
fn focus_starts_on_the_way_on_when_no_app_is_listed(cx: &mut TestAppContext) {
    let dir = folder(&["data.odd"]);
    let launcher = Launcher::new(Ok(FileApps::default()), Ok(()));
    let (_, win) = files(cx, dir.path(), &launcher);
    show(win).assert_visible(
        Role::Status,
        "No installed app opens this type of file. Find one in Packages.",
    );
    assert_focus(win, "Change default apps…");
}

#[gpui::test]
fn more_files_than_one_start_takes_are_refused_before_the_list(cx: &mut TestAppContext) {
    let names: Vec<_> = (0..65).map(|n| format!("{n:02}.txt")).collect();
    let dir = folder(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let launcher = Launcher::new(Ok(apps(None, &["Vim"], &[])), Ok(()));
    let (_, win) = files(cx, dir.path(), &launcher);
    win.simulate_keystrokes("home");
    for _ in 0..64 {
        win.simulate_keystrokes("shift-down");
    }
    show(win).assert_visible(Role::Alert, "Select up to 64 files to open together.");
    assert!(launcher.calls().is_empty());
}

#[gpui::test]
fn a_type_that_cannot_be_read_can_be_tried_again(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let launcher = Launcher::new(Err("Could not read it.".into()), Ok(()));
    let (_, win) = files(cx, dir.path(), &launcher);
    show(win).assert_visible(Role::Alert, "Could not read it.");
    assert_focus(win, "Try again");
    *launcher.apps.lock().unwrap() = Ok(apps(None, &["Vim"], &[]));
    press(win, "enter");
    assert_focus(win, "Vim");
}

#[gpui::test]
fn the_default_is_changed_in_studio_settings(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let launcher = Launcher::new(Ok(apps(Some("Vim"), &[], &["Clock"])), Ok(()));
    let (app, win) = files(cx, dir.path(), &launcher);
    show(win)
        .assert_visible(Role::Button, "Change default apps…")
        .click(win);
    assert_eq!(launcher.calls()[1..], [Call::DefaultApps]);
    app.read_with(win, |app, _| {
        assert_eq!(
            app.controller.status.as_deref(),
            Some("Opened Default Apps in Studio Settings")
        );
    });
}

#[gpui::test]
fn it_is_offered_for_files_alone_outside_trash_and_the_picker(cx: &mut TestAppContext) {
    let dir = folder(&["Designs", "notes.txt", "plan.txt"]);
    let launcher = Launcher::new(Ok(FileApps::default()), Ok(()));
    let (app, win) = files(cx, dir.path(), &launcher);
    for (keys, offered) in [
        ("home", false),
        ("end", true),
        ("end shift-up", true),
        ("home shift-down", false),
    ] {
        win.simulate_keystrokes(keys);
        press(win, "alt-enter");
        let tree = assert_window_tree(win);
        assert_eq!(tree.find(Role::Button, "Open With…").is_some(), offered, "{keys}");
        press(win, "escape");
    }
    win.simulate_keystrokes("end");
    app.update(win, |app, _| app.controller.pane_mut().location = Location::Trash);
    press(win, "alt-enter");
    let trash = assert_window_tree(win);
    trash.assert_visible(Role::Button, "Restore");
    assert!(trash.find(Role::Button, "Open With…").is_none());
}

#[gpui::test]
fn the_picker_does_not_offer_it(cx: &mut TestAppContext) {
    let dir = folder(&["notes.txt"]);
    let (app, win) = save_picker(cx, dir.path(), "notes.txt");
    app.update(win, |app, cx| {
        app.controller.pane_mut().select_first();
        let entry = app.controller.pane().selected_entry().unwrap().clone();
        app.controller
            .show_context_menu(entry, MenuAnchor::Pointer(point(px(40.), px(40.))));
        cx.notify();
    });
    win.run_until_parked();
    let menu = assert_window_tree(win);
    menu.assert_visible(Role::Button, "Open");
    assert!(menu.find(Role::Button, "Open With…").is_none());
}

#[gpui::test]
fn a_long_list_stays_in_the_window_at_every_text_size_with_the_focused_app_in_view(cx: &mut TestAppContext) {
    let dir = folder(&["A long file name that has to be cut short to fit above the list.txt"]);
    let long = "A player with a very long name (org.example.a_very_long_identifier.Player.desktop)";
    let names: Vec<_> = (0..40).map(|n| format!("App {n:02}")).collect();
    let mut others: Vec<_> = names.iter().map(String::as_str).collect();
    others.push(long);
    let launcher = Launcher::new(Ok(apps(Some("Writer"), &["Vim", long], &others)), Ok(()));
    let (app, win) = files(cx, dir.path(), &launcher);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    for (width, height) in [(780_f32, 520_f32), (320., 240.)] {
        win.simulate_resize(size(px(width), px(height)));
        for text in [11, 13, 20] {
            app.update(win, |app, cx| {
                app.set_palette(UiPalette::default().with_text_size(TextSize::new(text).unwrap()), cx);
            });
            let at = format!("{width}x{height} at {text}px");
            let inside = |win: &mut VisualTestContext, name: &str| {
                let tree = assert_window_tree(win);
                let crossings: Vec<_> = tree.crossings().iter().map(|(a, b)| (&a.name, &b.name)).collect();
                assert!(crossings.is_empty(), "{at}: {crossings:?}");
                let control = tree.assert_visible(Role::Button, name);
                assert!(control.focused, "{at}: {name}");
                for bounds in [
                    control.bounds.unwrap(),
                    tree.controls
                        .iter()
                        .find(|c| c.role == Role::Dialog)
                        .unwrap()
                        .bounds
                        .unwrap(),
                ] {
                    assert!(
                        bounds.x0 >= 0.
                            && bounds.y0 >= 0.
                            && bounds.x1 <= f64::from(width) * scale
                            && bounds.y1 <= f64::from(height) * scale,
                        "{at}: {name} {bounds:?}"
                    );
                }
            };
            press(win, "alt-enter");
            press(win, "down");
            press(win, "enter");
            inside(win, "Writer");
            for _ in 0..3 {
                press(win, "down");
            }
            inside(win, "Other apps…");
            press(win, "enter");
            inside(win, "App 00");
            press(win, "up");
            press(win, "up");
            inside(win, long);
            for _ in 0..3 {
                press(win, "escape");
            }
        }
    }
}
