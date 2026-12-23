// SPDX-License-Identifier: MIT
use super::*;
use crowbar_ui::{TreeControl, UiPalette, assert_window_tree, crowbar_theme::typography::TextSize};
use gpui::{
    Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext, VisualTestContext,
    point, px, size,
};

pub(super) const VIEWS: [&str; 3] = ["ctrl-1", "ctrl-2", "ctrl-3"];

pub(super) fn browser<'a>(
    cx: &'a mut TestAppContext,
    folder: &Path,
) -> (gpui::Entity<FilesApp>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        bootstrap_app(cx);
        cx.bind_keys(key_bindings(false));
    });
    let (app, win) =
        cx.add_window_view(|w, cx| FilesApp::new(folder.to_owned(), false, None, SavedState::default(), w, cx));
    win.simulate_resize(size(px(1600.), px(820.)));
    app.update(win, |app, cx| {
        app.controller.home = folder.to_owned();
        cx.notify();
    });
    win.run_until_parked();
    (app, win)
}

fn folder_of(names: impl IntoIterator<Item = String>) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for name in names {
        fs::write(dir.path().join(name), "Text").unwrap();
    }
    dir
}

pub(super) fn numbered(count: usize) -> tempfile::TempDir {
    folder_of((0..count).map(|n| format!("note {n:03}.txt")))
}

pub(super) fn all_bounds(win: &mut VisualTestContext, role: Role, name: &str) -> Vec<Bounds<Pixels>> {
    find_bounds(win, |c| c.role == role && c.name == name)
}

pub(super) fn find_bounds(win: &mut VisualTestContext, wanted: impl Fn(&TreeControl) -> bool) -> Vec<Bounds<Pixels>> {
    let tree = assert_window_tree(win);
    let scale = f64::from(win.update(|w, _| w.scale_factor()));
    tree.controls
        .iter()
        .filter(|c| wanted(c))
        .filter_map(|c| c.bounds)
        .map(|b| {
            let corner = |x: f64, y: f64| point(px((x / scale) as f32), px((y / scale) as f32));
            Bounds::from_corners(corner(b.x0, b.y0), corner(b.x1, b.y1))
        })
        .collect()
}

fn items(win: &mut VisualTestContext, name: &str, pane: usize) -> Vec<Bounds<Pixels>> {
    let right = find_bounds(win, |c| c.role == Role::Button && c.name.starts_with("Right pane"));
    let mut found = all_bounds(win, Role::ListBoxOption, name);
    if let Some(right) = right.first() {
        found.retain(|b| (b.left() >= right.left()) == (pane == 1));
    }
    found
}

pub(super) fn item(win: &mut VisualTestContext, name: &str, pane: usize) -> Bounds<Pixels> {
    let found = items(win, name, pane);
    assert_eq!(found.len(), 1, "one {name} in pane {pane}");
    found[0]
}

pub(super) fn menu(win: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
    let found = all_bounds(win, Role::Group, &format!("Actions for {name}"));
    *found.first().unwrap_or_else(|| panic!("no menu for {name}"))
}

pub(super) fn menu_is_open(win: &mut VisualTestContext) -> bool {
    assert_window_tree(win)
        .controls
        .iter()
        .any(|c| c.role == Role::Group && c.name.starts_with("Actions for "))
}

pub(super) fn press(win: &mut VisualTestContext, button: MouseButton, position: Point<Pixels>) {
    win.simulate_mouse_move(position, None, Modifiers::none());
    win.simulate_event(MouseDownEvent {
        button,
        position,
        click_count: 1,
        ..MouseDownEvent::default()
    });
    win.simulate_event(MouseUpEvent {
        button,
        position,
        click_count: 1,
        ..MouseUpEvent::default()
    });
    win.run_until_parked();
}

pub(super) fn assert_near(actual: Point<Pixels>, wanted: Point<Pixels>, case: &str) {
    assert!(
        (actual.x - wanted.x).abs() <= px(1.) && (actual.y - wanted.y).abs() <= px(1.),
        "{case}: {actual:?} is not at {wanted:?}"
    );
}

pub(super) fn assert_opened_at(win: &mut VisualTestContext, menu: Bounds<Pixels>, at: Point<Pixels>, case: &str) {
    let window = win.update(|w, _| w.viewport_size());
    let furthest =
        point(window.width, window.height) - point(menu.size.width, menu.size.height) - point(px(4.), px(4.));
    assert_near(menu.origin, at.min(&furthest), case);
}

pub(super) fn assert_inside(inner: Bounds<Pixels>, width: f32, height: f32, case: &str) {
    assert!(
        inner.left() >= px(0.) && inner.top() >= px(0.) && inner.right() <= px(width) && inner.bottom() <= px(height),
        "{case}: {inner:?} leaves {width} × {height}"
    );
}

pub(super) fn assert_marked_and_undimmed(
    win: &mut VisualTestContext,
    row: Bounds<Pixels>,
    menu: Bounds<Pixels>,
    case: &str,
) {
    let (quads, scale, window) = win.update(|w, _| (w.painted_quads(), w.scale_factor(), w.viewport_size()));
    let bounds = |quad: &gpui::Quad| {
        let b = quad.bounds;
        Bounds::new(
            point(px(b.origin.x.0 / scale), px(b.origin.y.0 / scale)),
            size(px(b.size.width.0 / scale), px(b.size.height.0 / scale)),
        )
    };
    let marked = quads.iter().any(|quad| {
        let at = bounds(quad);
        at.size.width <= px(4.)
            && at.size.height >= px(14.)
            && row.contains(&at.center())
            && !menu.contains(&at.center())
            && quad.background.as_solid().is_some_and(|ink| ink.is_opaque())
    });
    assert!(marked, "{case}: the item has no mark");
    let veiled = quads.iter().any(|quad| {
        bounds(quad).size == window
            && quad
                .background
                .as_solid()
                .is_some_and(|ink| ink.a > 0. && !ink.is_opaque())
    });
    assert!(!veiled, "{case}: the window is dimmed");
}

pub(super) fn selected_name(app: &gpui::Entity<FilesApp>, win: &mut VisualTestContext) -> (usize, String) {
    app.read_with(win, |app, _| {
        let ctrl = &app.controller;
        (ctrl.active_pane, ctrl.pane().selected_entry().unwrap().name.clone())
    })
}

#[gpui::test]
fn a_right_click_opens_the_menu_at_the_pointer_in_each_view_and_pane(cx: &mut TestAppContext) {
    let dir = numbered(6);
    let (app, win) = browser(cx, dir.path());
    for panes in [1, 2] {
        if panes == 2 {
            win.simulate_keystrokes("ctrl-alt-n");
            win.run_until_parked();
        }
        for view in VIEWS {
            win.simulate_keystrokes(view);
            win.run_until_parked();
            for pane in 0..panes {
                for name in ["note 001.txt", "note 002.txt"] {
                    let case = format!("{view}, {name} in pane {pane} of {panes}");
                    let row = item(win, name, pane);
                    let at = row.origin + point(px(20.), px(9.));
                    press(win, MouseButton::Right, at);
                    let shown = menu(win, name);
                    assert_near(shown.origin, at, &case);
                    assert_marked_and_undimmed(win, row, shown, &case);
                    assert_eq!(selected_name(&app, win), (pane, name.to_owned()), "{case}");
                    win.simulate_keystrokes("escape");
                    win.run_until_parked();
                    assert!(!menu_is_open(win), "{case}");
                }
            }
        }
    }
}

#[gpui::test]
fn the_whole_menu_stays_in_the_window_and_scrolls_when_it_is_too_short(cx: &mut TestAppContext) {
    let dir = numbered(60);
    let (app, win) = browser(cx, dir.path());
    for (width, height, scale) in [(1600_f32, 820_f32, 1.), (900., 500., 1.5), (560., 240., 2.)] {
        win.simulate_scale_factor_change(scale);
        win.simulate_resize(size(px(width), px(height)));
        for text in [11, 13, 20] {
            let palette = UiPalette::default().with_text_size(TextSize::new(text).unwrap());
            app.update(win, |app, cx| app.set_palette(palette, cx));
            for view in VIEWS {
                win.simulate_keystrokes(view);
                win.simulate_keystrokes("home");
                win.run_until_parked();
                for low in [false, true] {
                    let case = format!("{view} at {width}x{height}, {text}px, low {low}");
                    let rows: Vec<_> = (0..60)
                        .flat_map(|n| {
                            let name = format!("note {n:03}.txt");
                            let found = all_bounds(win, Role::ListBoxOption, &name);
                            found.into_iter().map(move |b| (name.clone(), b))
                        })
                        .filter(|(_, b)| b.top() > px(60.) && b.bottom() < px(height) && b.center().x < px(width - 2.))
                        .collect();
                    let pick = if low { rows.last() } else { rows.first() };
                    let (name, row) = pick.unwrap_or_else(|| panic!("{case}: no row"));
                    let at = point((row.right() - px(3.)).min(px(width - 3.)), row.center().y);
                    press(win, MouseButton::Right, at);
                    let shown = menu(win, name);
                    assert_inside(shown, width, height, &case);
                    for (key, action) in [("up", "Move to Trash"), ("down", "Open")] {
                        win.simulate_keystrokes(key);
                        win.run_until_parked();
                        let button = all_bounds(win, Role::Button, action)[0];
                        assert!(
                            shown.contains(&button.center())
                                && button.top() >= shown.top()
                                && button.bottom() <= shown.bottom(),
                            "{case}: {action} {button:?} outside {shown:?}"
                        );
                        assert!(assert_window_tree(win).assert_visible(Role::Button, action).focused);
                    }
                    win.simulate_keystrokes("escape");
                    win.run_until_parked();
                }
            }
        }
    }
}

fn assert_beside(row: Bounds<Pixels>, menu: Bounds<Pixels>, case: &str) {
    assert!(
        menu.top() < row.bottom() && menu.bottom() > row.top(),
        "{case}: {menu:?} is not level with {row:?}"
    );
    let reach = px(260.);
    let after = menu.left() > row.left() + px(100.) && menu.left() <= row.left() + reach;
    let before = menu.right() <= row.left() && menu.right() >= row.left() - px(8.);
    assert!(after || before, "{case}: {menu:?} is not beside {row:?}");
}

#[gpui::test]
fn alt_enter_opens_the_menu_beside_the_selected_item(cx: &mut TestAppContext) {
    let dir = numbered(120);
    let (app, win) = browser(cx, dir.path());
    for panes in [1, 2] {
        if panes == 2 {
            win.simulate_keystrokes("ctrl-alt-n");
            win.run_until_parked();
        }
        for view in VIEWS {
            win.simulate_keystrokes(view);
            for pane in 0..panes {
                let active = app.read_with(win, |app, _| app.controller.active_pane);
                if active != pane {
                    win.simulate_keystrokes("tab");
                }
                for keys in ["home", "home down down", "end"] {
                    for scrolled_away in [false, true] {
                        let case = format!("{view}, {keys} in pane {pane} of {panes}, away {scrolled_away}");
                        win.simulate_keystrokes(keys);
                        win.run_until_parked();
                        let (_, name) = selected_name(&app, win);
                        if scrolled_away {
                            let up = if keys == "end" { 1. } else { -1. };
                            let row = item(win, &name, pane);
                            win.simulate_event(gpui::ScrollEvent {
                                position: row.center(),
                                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(up * 4000.))),
                                ..Default::default()
                            });
                            win.run_until_parked();
                            assert!(items(win, &name, pane).is_empty(), "{case}");
                        }
                        win.simulate_keystrokes("alt-enter");
                        win.run_until_parked();
                        let shown = menu(win, &name);
                        assert_inside(shown, 1600., 820., &case);
                        win.simulate_keystrokes("escape");
                        win.run_until_parked();
                        let row = item(win, &name, pane);
                        assert_inside(row, 1600., 820., &case);
                        assert_beside(row, shown, &case);
                    }
                }
            }
        }
    }
}

#[gpui::test]
fn alt_enter_leaves_the_start_of_the_item_clear_in_a_narrow_window(cx: &mut TestAppContext) {
    let dir = numbered(6);
    let (app, win) = browser(cx, dir.path());
    app.update(win, |app, _| app.controller.saved.show_inspector = false);
    for text in [13, 16, 20] {
        let palette = UiPalette::default().with_text_size(TextSize::new(text).unwrap());
        app.update(win, |app, cx| app.set_palette(palette, cx));
        for width in [780., 800., 860., 940.] {
            win.simulate_resize(size(px(width), px(520.)));
            for view in VIEWS {
                let case = format!("{view} at {width}, {text}px");
                win.simulate_keystrokes(view);
                win.simulate_keystrokes("home");
                win.run_until_parked();
                let row = item(win, "note 000.txt", 0);
                win.simulate_keystrokes("alt-enter");
                win.run_until_parked();
                let shown = menu(win, "note 000.txt");
                assert_inside(shown, width, 520., &case);
                assert!(
                    shown.left() >= row.left() + palette.grow(80.) || shown.right() <= row.left(),
                    "{case}: {shown:?} covers the start of {row:?}"
                );
                assert_marked_and_undimmed(win, row, shown, &case);
                win.simulate_keystrokes("escape");
                win.run_until_parked();
            }
        }
    }
}

#[gpui::test]
fn alt_enter_brings_the_items_column_into_a_narrow_pane(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("Library/Drafts");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("notes.txt"), "Text").unwrap();
    let (app, win) = browser(cx, dir.path());
    win.simulate_resize(size(px(700.), px(600.)));
    win.simulate_keystrokes("ctrl-1");
    win.update(|w, cx| {
        app.update(cx, |app, cx| {
            app.navigate_active(Location::Directory(inner), None, w, cx);
        });
    });
    win.run_until_parked();
    let hidden = item(win, "notes.txt", 0);
    assert!(hidden.size.width < px(100.), "the pane cuts the item off: {hidden:?}");
    win.simulate_keystrokes("alt-enter");
    win.run_until_parked();
    let shown = menu(win, "notes.txt");
    let row = item(win, "notes.txt", 0);
    assert_inside(row, 700., 600., "the item");
    assert_inside(shown, 700., 600., "the menu");
    assert!(
        row.left() >= px(204.) && shown.right() <= row.left(),
        "{shown:?} covers {row:?}"
    );
    assert_marked_and_undimmed(win, row, shown, "notes.txt");
}

#[gpui::test]
fn a_press_outside_the_menu_closes_it_or_opens_the_menu_of_what_is_there(cx: &mut TestAppContext) {
    let dir = numbered(3);
    let (app, win) = browser(cx, dir.path());
    win.simulate_keystrokes("ctrl-alt-n");
    win.run_until_parked();
    for view in VIEWS {
        win.simulate_keystrokes(view);
        win.run_until_parked();
        let first = item(win, "note 000.txt", 0);
        let other = item(win, "note 002.txt", 1);
        let empty = point(other.left() + px(8.), px(780.));
        let outside = point(px(40.), px(780.));
        for (button, at, opens) in [
            (
                MouseButton::Right,
                other.origin + point(px(30.), px(8.)),
                Some("note 002.txt"),
            ),
            (
                MouseButton::Right,
                first.origin + point(px(3.), px(3.)),
                Some("note 000.txt"),
            ),
            (MouseButton::Right, empty, Some("Home")),
            (MouseButton::Right, outside, None),
            (MouseButton::Left, other.center(), None),
            (MouseButton::Left, empty, None),
        ] {
            let case = format!("{view}, {button:?} at {at:?}");
            press(win, MouseButton::Right, first.origin + point(px(12.), px(8.)));
            win.simulate_keystrokes("down down");
            assert!(menu(win, "note 000.txt").left() < other.left(), "{case}");
            press(win, button, at);
            if let Some(name) = opens {
                let shown = menu(win, name);
                assert_opened_at(win, shown, at, &case);
                let start = if name == "Home" { "New folder" } else { "Open" };
                assert!(
                    assert_window_tree(win).assert_visible(Role::Button, start).focused,
                    "{case}"
                );
                win.simulate_keystrokes("escape");
                win.run_until_parked();
            }
            let selected = match opens {
                Some("note 002.txt") => (1, "note 002.txt".to_owned()),
                Some("Home") => (1, selected_name(&app, win).1),
                _ => (0, "note 000.txt".to_owned()),
            };
            assert_eq!(selected_name(&app, win), selected, "{case}");
            assert!(!menu_is_open(win), "{case}");
            let (pane, before) = selected_name(&app, win);
            win.simulate_keystrokes(if before == "note 002.txt" { "home" } else { "end" });
            win.run_until_parked();
            assert_ne!(
                selected_name(&app, win),
                (pane, before),
                "{case}: the list has the keyboard"
            );
        }
    }
}

#[gpui::test]
fn the_menu_moves_to_another_item_of_a_scrolled_folder(cx: &mut TestAppContext) {
    let dir = numbered(120);
    let (app, win) = browser(cx, dir.path());
    for view in VIEWS {
        win.simulate_keystrokes(view);
        win.simulate_keystrokes("end");
        win.run_until_parked();
        assert!(items(win, "note 000.txt", 0).is_empty(), "{view} is scrolled");
        let last = item(win, "note 119.txt", 0);
        press(win, MouseButton::Right, last.origin + point(px(12.), px(8.)));
        let shown = menu(win, "note 119.txt");
        let (name, at) = (60..119)
            .find_map(|n| {
                let name = format!("note {n:03}.txt");
                let row = *items(win, &name, 0).first()?;
                let at = row.origin + point(px(12.), px(8.));
                (row.top() > px(100.) && !shown.contains(&at)).then_some((name, at))
            })
            .unwrap();
        press(win, MouseButton::Right, at);
        assert_near(menu(win, &name).origin, at, view);
        assert_eq!(selected_name(&app, win), (0, name), "{view}");
        win.simulate_keystrokes("escape");
        win.run_until_parked();
    }
}

#[gpui::test]
fn the_menu_moves_to_the_item_in_sight_where_a_column_runs_under_the_other_pane(cx: &mut TestAppContext) {
    let dir = numbered(6);
    let inner = dir.path().join("Library/Drafts");
    fs::create_dir_all(&inner).unwrap();
    for n in 0..6 {
        fs::write(inner.join(format!("draft {n}.txt")), "Text").unwrap();
    }
    let (app, win) = browser(cx, dir.path());
    win.simulate_resize(size(px(1300.), px(820.)));
    win.simulate_keystrokes("ctrl-1");
    let open = |win: &mut VisualTestContext, folder: &Path| {
        win.update(|w, cx| {
            app.update(cx, |app, cx| {
                app.navigate_active(Location::Directory(folder.to_owned()), None, w, cx);
            });
        });
        win.run_until_parked();
    };
    open(win, &inner);
    win.simulate_keystrokes("ctrl-alt-n");
    win.run_until_parked();
    open(win, dir.path());
    let at = item(win, "note 002.txt", 1).origin + point(px(12.), px(8.));
    app.read_with(win, |app, _| {
        let hidden = &app.pane_scrolls[0].items;
        assert!((0..hidden.children_count()).any(|ix| hidden.bounds_for_item(ix).unwrap().contains(&at)));
    });
    let below = item(win, "note 005.txt", 1);
    press(win, MouseButton::Right, below.origin + point(px(12.), px(8.)));
    let shown = menu(win, "note 005.txt");
    assert!(!shown.contains(&at), "{shown:?} covers {at:?}");
    press(win, MouseButton::Right, at);
    assert_near(menu(win, "note 002.txt").origin, at, "the other pane");
    assert_eq!(selected_name(&app, win), (1, "note 002.txt".to_owned()));
}

#[gpui::test]
fn a_press_inside_the_menu_leaves_it_open_until_an_action_is_chosen(cx: &mut TestAppContext) {
    let dir = numbered(4);
    let (_, win) = browser(cx, dir.path());
    let at = item(win, "note 001.txt", 0).origin + point(px(30.), px(8.));
    press(win, MouseButton::Right, at);
    let shown = menu(win, "note 001.txt");
    for button in [MouseButton::Left, MouseButton::Right] {
        press(win, button, shown.origin + point(px(20.), px(12.)));
        assert_eq!(menu(win, "note 001.txt"), shown, "{button:?}");
    }
    let copy = all_bounds(win, Role::Button, "Copy")[0];
    press(win, MouseButton::Left, copy.center());
    assert!(!menu_is_open(win));
    assert_window_tree(win).assert_visible(Role::Button, "Dismiss notice");
}

#[gpui::test]
fn a_reload_leaves_an_open_menu_where_it_is(cx: &mut TestAppContext) {
    let dir = numbered(4);
    let (app, win) = browser(cx, dir.path());
    for keys in ["alt-enter", ""] {
        if keys.is_empty() {
            let at = item(win, "note 000.txt", 0).origin + point(px(30.), px(8.));
            press(win, MouseButton::Right, at);
        } else {
            win.simulate_keystrokes(keys);
            win.run_until_parked();
        }
        let before = menu(win, "note 000.txt");
        fs::write(dir.path().join(format!("earlier {}.txt", keys.len())), "Text").unwrap();
        app.update(win, |app, cx| app.reload_all(None, cx));
        win.run_until_parked();
        assert_eq!(menu(win, "note 000.txt"), before);
        assert_eq!(selected_name(&app, win).1, "note 000.txt");
        win.simulate_keystrokes("escape");
        win.run_until_parked();
    }
}
