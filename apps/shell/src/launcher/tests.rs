// SPDX-License-Identifier: MIT

mod agent;
mod applications;
mod commands;
mod compact;
mod software;
mod windows;

use std::sync::{Arc, Mutex};

use gpui::{AppContext, Entity, WindowHandle};

use super::{Launcher, preload, toggle};
use crate::{
    agent::{AgentController, AgentViewSnapshot},
    catalog::AppEntry,
    compositor::CompositorClient,
    events,
    launcher_client::LauncherClient,
    model::{Model, ModelInit},
    unlock::UnlockClient,
};

fn test_model(apps: Vec<AppEntry>, cx: &mut gpui::TestAppContext) -> Entity<Model> {
    let (tx, _rx) = events::channel();
    let controller = AgentController::new(false);
    let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
        state: controller.state().clone(),
        ..Default::default()
    }));
    cx.new(|_| {
        let mut model = Model::new(ModelInit {
            agent: controller,
            agent_tx: None,
            agent_view,
            tx,
            compositor: CompositorClient::disconnected(),
            launcher_client: LauncherClient::default(),
            unlock_client: UnlockClient::default(),
            notify_link: None,
            agent_surface_moved: |_, _| {},
            person: "crowbar".into(),
        });
        model.apps = apps;
        model
    })
}

pub(super) fn app_entry(id: &str, name: &str) -> AppEntry {
    AppEntry {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        keywords: String::new(),
        path: Default::default(),
        wm_class: String::new(),
        icon_name: String::new(),
        actions: Vec::new(),
    }
}

fn kept_handle(model: &Entity<Model>, cx: &mut gpui::TestAppContext) -> WindowHandle<Launcher> {
    model
        .read_with(cx, |m, _| m.launcher_window.and_then(|w| w.downcast::<Launcher>()))
        .expect("kept launcher window")
}

#[gpui::test]
fn wheel_ignores_open_menus_and_a_stale_results_list(cx: &mut gpui::TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, VisualTestContext, point, px};

    let apps = (0..10)
        .map(|i| app_entry(&format!("{i}.desktop"), &format!("App {i}")))
        .collect();
    let model = test_model(apps, cx);
    cx.update(|cx| toggle(model.clone(), cx));
    let handle = kept_handle(&model, cx);
    let mut window = VisualTestContext::from_window(*handle, cx);
    window.simulate_resize(gpui::size(px(800.), px(600.)));
    window.run_until_parked();
    window.simulate_input("App");
    window.run_until_parked();
    let position = point(px(400.), px(130.));
    let wheel = ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., -3.)),
        ..Default::default()
    };
    window.update(|w, cx| {
        let view = w.root::<Launcher>().unwrap().unwrap();
        view.update(cx, |view, cx| view.show_menu(w, cx));
        w.dispatch_event(gpui::PlatformInput::Scroll(wheel.clone()), cx);
        view.update(cx, |view, cx| {
            assert_eq!((view.offset(), view.selected), (0, 0));
            view.close_menu(w, cx);
            view.set_apps(Vec::new(), cx);
        });
        w.dispatch_event(gpui::PlatformInput::Scroll(wheel), cx);
        assert_eq!(view.read(cx).offset(), 0);
    });
}

#[gpui::test]
fn launcher_ignores_old_rows_until_redraw_and_pages_to_the_last_app(cx: &mut gpui::TestAppContext) {
    use gpui::{MouseMoveEvent, PlatformInput, ScrollDelta, ScrollEvent, VisualTestContext, point, px};

    let apps = (0..9)
        .map(|i| app_entry(&format!("{i}.desktop"), &format!("Fixture {i}")))
        .collect();
    let model = test_model(apps, cx);
    cx.update(|cx| toggle(model.clone(), cx));
    let handle = kept_handle(&model, cx);
    let mut window = VisualTestContext::from_window(*handle, cx);
    window.simulate_resize(gpui::size(px(800.), px(600.)));
    window.run_until_parked();
    window.simulate_input("Fixture");
    window.run_until_parked();
    let position = point(px(400.), px(130.));
    window.simulate_mouse_move(position, None, Default::default());
    window.update(|w, cx| {
        w.dispatch_event(
            PlatformInput::Scroll(ScrollEvent {
                position,
                delta: ScrollDelta::Lines(point(0., -3.)),
                ..Default::default()
            }),
            cx,
        );
        w.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position: point(px(401.), px(130.)),
                ..Default::default()
            }),
            cx,
        );
    });
    cx.update(|cx| {
        handle
            .update(cx, |view, _, cx| {
                assert_eq!((view.offset(), view.selected), (1, 1));
                view.page(false, cx);
                assert_eq!((view.offset(), view.selected), (0, 0));
                view.page(true, cx);
                assert_eq!((view.offset(), view.selected), (1, 8));
            })
            .unwrap();
    });
}

#[gpui::test]
fn wheel_scrolls_the_results_and_stops_at_both_ends(cx: &mut gpui::TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, VisualTestContext, point, px};

    let apps = (0..14)
        .map(|i| app_entry(&format!("{i}.desktop"), &format!("Fixture {i}")))
        .collect();
    let model = test_model(apps, cx);
    cx.update(|cx| toggle(model.clone(), cx));
    let handle = kept_handle(&model, cx);
    let mut window = VisualTestContext::from_window(*handle, cx);
    window.simulate_resize(gpui::size(px(800.), px(600.)));
    window.run_until_parked();
    window.simulate_input("Fixture");
    window.run_until_parked();
    let position = window.update(|w, _| point(w.viewport_size().width / 2., px(130.)));
    window.simulate_mouse_move(position, None, Default::default());
    let state = || handle.read_with(cx, |view, _| (view.offset(), view.selected)).unwrap();
    window.dispatch_action(crate::ui::Previous);
    assert_eq!(state(), (6, 13));
    window.dispatch_action(crate::ui::Next);
    assert_eq!(state(), (0, 0));
    let mut scroll = |delta| {
        window.simulate_event(ScrollEvent {
            position,
            delta,
            ..Default::default()
        });
        state()
    };
    let lines = |y| ScrollDelta::Lines(point(0., y));
    let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
    assert_eq!(scroll(lines(-1.)), (1, 1));
    assert_eq!(scroll(lines(-100.)), (6, 6));
    assert_eq!(scroll(lines(100.)), (0, 0));
    assert_eq!(scroll(pixels(-15.)), (0, 0));
    assert_eq!(scroll(pixels(-15.)), (1, 1));
    assert_eq!(scroll(lines(-2.)), (3, 3));
    window.dispatch_action(crate::ui::Previous);
    assert_eq!(state(), (2, 2));
    window.dispatch_action(crate::ui::Next);
    assert_eq!(state(), (2, 3));
    cx.update(|cx| {
        handle
            .update(cx, |view, _, cx| {
                view.input.update(cx, |input, cx| input.set_text("Fixture 1", cx));
            })
            .unwrap();
    });
    assert_eq!(
        handle.read_with(cx, |view, _| (view.offset(), view.selected)).unwrap(),
        (0, 0)
    );
}

#[gpui::test]
fn preload_creates_an_unmapped_kept_launcher_window(cx: &mut gpui::TestAppContext) {
    let model = test_model(vec![app_entry("foot.desktop", "Foot")], cx);

    cx.update(|cx| preload(model.clone(), cx));

    let handle = kept_handle(&model, cx);
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
    let mapped = cx.update(|cx| handle.update(cx, |_, w, _| w.is_layer_mapped()).unwrap());
    assert!(!mapped);
}

#[gpui::test]
fn toggle_reuses_the_kept_window_resets_state_and_unmaps_on_close(cx: &mut gpui::TestAppContext) {
    let model = test_model(
        vec![app_entry("foot.desktop", "Foot"), app_entry("editor.desktop", "Editor")],
        cx,
    );
    cx.update(|cx| preload(model.clone(), cx));
    let first_handle = kept_handle(&model, cx);

    cx.update(|cx| toggle(model.clone(), cx));
    assert_eq!(model.read_with(cx, |m, _| m.popover::<Launcher>()), Some(first_handle));
    let mapped_after_open = cx.update(|cx| {
        first_handle
            .update(cx, |view, w, cx| {
                view.input.update(cx, |input, cx| input.set_text("ed", cx));
                view.selected = 1;
                view.show_menu(w, cx);
                assert!(view.menu.is_some());
                view.busy = true;
                view.error = Some("launch failed".into());
                w.is_layer_mapped()
            })
            .unwrap()
    });
    assert!(mapped_after_open);

    cx.update(|cx| toggle(model.clone(), cx));
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
    assert_eq!(kept_handle(&model, cx), first_handle);
    let (mapped_after_close, busy, error, menu_open) = cx.update(|cx| {
        first_handle
            .update(cx, |view, w, _| {
                (w.is_layer_mapped(), view.busy, view.error.clone(), view.menu.is_some())
            })
            .unwrap()
    });
    assert!(!mapped_after_close);
    assert!(!busy);
    assert_eq!(error, None);
    assert!(!menu_open);

    model.update(cx, |m, _| {
        m.apps.push(app_entry("files.desktop", "Files"));
    });
    cx.update(|cx| toggle(model.clone(), cx));
    assert_eq!(kept_handle(&model, cx), first_handle);
    assert_eq!(model.read_with(cx, |m, _| m.popover::<Launcher>()), Some(first_handle));
    let (mapped_again, query, input_text, selected, app_count) = cx.update(|cx| {
        first_handle
            .update(cx, |view, w, cx| {
                (
                    w.is_layer_mapped(),
                    view.query.clone(),
                    view.input.read(cx).text().to_string(),
                    view.selected,
                    view.items.iter().filter(|item| item.app().is_some()).count(),
                )
            })
            .unwrap()
    });
    assert!(mapped_again);
    assert_eq!(query, "");
    assert_eq!(input_text, "");
    assert_eq!(selected, 0);
    assert_eq!(app_count, 3);
}

#[gpui::test]
fn toggle_recreates_the_kept_window_if_the_compositor_closed_it(cx: &mut gpui::TestAppContext) {
    let model = test_model(vec![app_entry("foot.desktop", "Foot")], cx);
    cx.update(|cx| preload(model.clone(), cx));
    let first_handle = kept_handle(&model, cx);

    cx.update(|cx| {
        first_handle.update(cx, |_, w, _| w.remove_window()).unwrap();
    });

    cx.update(|cx| toggle(model.clone(), cx));
    let second_handle = kept_handle(&model, cx);
    assert_ne!(second_handle, first_handle);
    assert_eq!(model.read_with(cx, |m, _| m.popover::<Launcher>()), Some(second_handle));
    let mapped = cx.update(|cx| second_handle.update(cx, |_, w, _| w.is_layer_mapped()).unwrap());
    assert!(mapped);
}

fn opened(cx: &mut gpui::TestAppContext) -> (Entity<Model>, WindowHandle<Launcher>, gpui::VisualTestContext) {
    cx.update(|cx| {
        crowbar_ui::bind_text_input_keys(cx);
        crate::ui::bind_keys(cx);
    });
    let apps = (0..12)
        .map(|i| app_entry(&format!("{i}.desktop"), &format!("App {i:02}")))
        .collect();
    let model = test_model(apps, cx);
    cx.update(|cx| toggle(model.clone(), cx));
    let handle = kept_handle(&model, cx);
    let win = gpui::VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(gpui::size(gpui::px(800.), gpui::px(600.)));
    win.run_until_parked();
    (model, handle, win)
}

fn context_menu(win: &mut gpui::VisualTestContext) {
    let at = gpui::point(gpui::px(400.), gpui::px(130.));
    win.simulate_mouse_move(at, None, Default::default());
    win.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
    win.simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
    win.run_until_parked();
}

#[gpui::test]
fn enter_on_the_dock_menu_pins_without_launching(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    context_menu(&mut win);
    assert!(handle.read_with(cx, |v, _| v.menu.is_some()).unwrap());
    win.simulate_keystrokes("up up enter");
    assert!(model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
    assert!(
        handle
            .read_with(cx, |v, _| v.menu.is_none() && !v.busy && v.selected == 0)
            .unwrap()
    );
    win.simulate_keystrokes("shift-f10 ctrl-p ctrl-p");
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    assert_eq!(
        tree.focus,
        report.find(gpui::Role::MenuItem, "Remove App 00 from Dock").unwrap().id
    );
    win.simulate_keystrokes("space");
    assert!(!model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
    win.simulate_input("App 02");
    assert_eq!(handle.read_with(cx, |v, _| v.query.clone()).unwrap(), "App 02");
}

#[gpui::test]
fn space_extends_an_action_filter_and_enter_applies_the_choice(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    for (keys, pinned) in [("tab k e e p space", true), ("tab r e m o v e space", false)] {
        win.simulate_keystrokes(keys);
        handle
            .read_with(cx, |v, _| {
                let menu = v.menu.as_ref().unwrap();
                assert!(menu.filter.ends_with(' '));
                assert_eq!(menu.matches.len(), 1);
            })
            .unwrap();
        assert_ne!(model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")), pinned);
        win.simulate_keystrokes("enter");
        assert_eq!(model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")), pinned);
    }
}

#[gpui::test]
fn a_menu_takes_input_and_an_outside_click_only_dismisses_it(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    context_menu(&mut win);
    win.simulate_keystrokes("a p p down tab");
    assert!(
        handle
            .read_with(cx, |v, _| v.query.is_empty() && v.selected == 0 && v.menu.is_some())
            .unwrap()
    );
    win.simulate_click(gpui::point(gpui::px(60.), gpui::px(180.)), Default::default());
    win.run_until_parked();
    assert!(
        handle
            .read_with(cx, |v, _| v.menu.is_none() && !v.busy && v.selected == 0)
            .unwrap()
    );
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
    win.simulate_keystrokes("shift-f10 escape");
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
    win.simulate_keystrokes("escape");
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn selection_follows_the_app_when_the_catalog_refreshes(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    win.simulate_keystrokes("down down");
    let mut apps = model.read_with(cx, |m, _| m.apps.clone());
    apps.insert(0, app_entry("new.desktop", "A new app"));
    handle.update(cx, |v, _, cx| v.set_apps(apps, cx)).unwrap();
    let selected = handle
        .read_with(cx, |v, _| v.selected_app().unwrap().id.clone())
        .unwrap();
    assert_eq!(selected, "2.desktop");
    win.simulate_keystrokes("shift-f10 up");
    handle
        .update(cx, |v, _, cx| {
            v.set_apps(vec![app_entry("alt.desktop", "Different")], cx);
        })
        .unwrap();
    win.run_until_parked();
    win.simulate_keystrokes("enter");
    assert!(!model.read_with(cx, |m, _| m.dock.is_pinned("2.desktop")
        || m.dock.is_pinned("alt.desktop")));
    assert!(!handle.read_with(cx, |v, _| v.busy).unwrap());
}

#[gpui::test]
fn paging_and_resizing_keep_the_keyboard_choice_visible(cx: &mut gpui::TestAppContext) {
    let (_, handle, mut win) = opened(cx);
    win.simulate_input("App");
    let (last, name) = handle
        .read_with(cx, |v, _| {
            let last = v.matches.len() - 1;
            (last, v.items[v.matches[last].index].title.clone())
        })
        .unwrap();
    assert!(last > 8);
    for page in 1..=last.div_ceil(8) {
        win.simulate_keystrokes("pagedown");
        let selected = handle.read_with(cx, |v, _| v.selected).unwrap();
        assert_eq!(selected, (page * 8).min(last));
    }
    win.simulate_resize(gpui::size(gpui::px(384.), gpui::px(244.)));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    let selected = tree.find(gpui::Role::ListBoxOption, &name).unwrap();
    assert_eq!(selected.selected, Some(true));
    assert!(!selected.hidden && selected.bounds.is_some());
    win.simulate_keystrokes("pageup");
    assert!(
        handle
            .read_with(cx, |v, _| v.selected < last && v.selected > 6)
            .unwrap()
    );
}

fn control_center(win: &mut gpui::VisualTestContext, role: gpui::Role, label: &str) -> gpui::Point<gpui::Pixels> {
    let scale = win.update(|w, _| w.scale_factor());
    let at = crowbar_ui::assert_window_tree(win)
        .find(role, label)
        .unwrap()
        .center_logical(scale)
        .unwrap();
    win.simulate_mouse_move(at, None, Default::default());
    win.run_until_parked();
    at
}

fn second_click(win: &mut gpui::VisualTestContext, position: gpui::Point<gpui::Pixels>) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    win.simulate_event(MouseDownEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
        first_mouse: false,
    });
    win.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Default::default(),
        click_count: 2,
    });
    win.run_until_parked();
}

#[gpui::test]
fn repeating_the_dock_menu_click_neither_pins_nor_opens_an_app(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    let more = control_center(&mut win, gpui::Role::Button, "Actions for App 00");
    win.simulate_click(more, Default::default());
    win.run_until_parked();
    assert!(handle.read_with(cx, |v, _| v.menu.is_some()).unwrap());
    second_click(&mut win, more);
    assert!(!model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
    assert!(!handle.read_with(cx, |v, _| v.busy).unwrap());
}

#[gpui::test]
fn repeating_a_pin_click_does_not_launch_the_result_under_it(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    win.simulate_keystrokes("shift-f10");
    let pin = control_center(&mut win, gpui::Role::MenuItem, "Keep App 00 in Dock");
    win.simulate_click(pin, Default::default());
    win.run_until_parked();
    assert!(model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
    second_click(&mut win, pin);
    assert!(handle.read_with(cx, |v, _| !v.busy && v.menu.is_none()).unwrap());
}

#[gpui::test]
fn pin_state_changes_do_not_reverse_an_open_action(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    win.simulate_keystrokes("shift-f10 up up");
    model.update(cx, |m, _| assert!(m.dock.pin("0.desktop")));
    win.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.dock.is_pinned("0.desktop")));
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(gpui::Role::MenuItem, "Keep App 00 in Dock").unwrap().disabled);
    win.simulate_keystrokes("escape");
    assert!(handle.read_with(cx, |v, _| !v.busy && v.menu.is_none()).unwrap());
}

#[gpui::test]
fn empty_search_and_math_errors_can_be_edited_and_only_a_result_copies(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    win.simulate_input(">missing");
    win.simulate_keystrokes("enter pagedown shift-f10");
    let empty = crowbar_ui::assert_window_tree(&mut win);
    assert!(empty.find(gpui::Role::Status, "No results found").is_some());
    assert!(empty.controls.iter().all(|c| c.role != gpui::Role::ListBoxOption));
    let clear = control_center(&mut win, gpui::Role::Button, "Clear search");
    win.simulate_click(clear, Default::default());
    win.run_until_parked();
    assert!(
        handle
            .read_with(cx, |v, _| v.query.is_empty() && v.selected == 0)
            .unwrap()
    );
    win.simulate_input("7+");
    win.simulate_keystrokes("enter");
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
    assert!(cx.read_from_clipboard().is_none());
    win.simulate_input("17");
    let copy = control_center(&mut win, gpui::Role::Button, "Copy 24");
    win.simulate_click(copy, Default::default());
    win.run_until_parked();
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()).as_deref(),
        Some("24")
    );
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn wheel_bursts_move_the_list_until_its_results_change(cx: &mut gpui::TestAppContext) {
    use gpui::{PlatformInput, ScrollDelta, ScrollEvent, point, px};
    let (_, handle, mut win) = opened(cx);
    win.simulate_input("App");
    win.run_until_parked();
    let position = point(px(400.), px(130.));
    win.simulate_mouse_move(position, None, Default::default());
    let wheel = || {
        PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., -1.)),
            ..Default::default()
        })
    };
    win.update(|w, cx| {
        let view = w.root::<Launcher>().unwrap().unwrap();
        w.dispatch_event(wheel(), cx);
        w.dispatch_event(wheel(), cx);
        assert_eq!((view.read(cx).offset(), view.read(cx).selected), (2, 2));
        view.update(cx, |v, cx| {
            let mut apps = v.model.read(cx).apps.clone();
            apps[0].description = "New description".into();
            v.set_apps(apps, cx);
        });
        w.dispatch_event(wheel(), cx);
    });
    assert_eq!(handle.read_with(cx, |v, _| (v.offset(), v.selected)).unwrap(), (2, 2));
}

#[gpui::test]
fn a_second_click_on_back_to_search_leaves_the_menu_closed(cx: &mut gpui::TestAppContext) {
    let (_, handle, mut win) = opened(cx);
    win.simulate_keystrokes("shift-f10");
    let back = control_center(&mut win, gpui::Role::Button, "Back to search");
    win.simulate_click(back, Default::default());
    win.run_until_parked();
    assert!(handle.read_with(cx, |v, _| v.menu.is_none()).unwrap());
    second_click(&mut win, back);
    assert!(handle.read_with(cx, |v, _| v.menu.is_none() && !v.busy).unwrap());
}

#[gpui::test]
fn a_right_click_elsewhere_leaves_the_search_open_and_the_menu_closed(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    for at in [
        gpui::point(gpui::px(365.), gpui::px(180.)),
        gpui::point(gpui::px(60.), gpui::px(200.)),
    ] {
        context_menu(&mut win);
        assert!(handle.read_with(cx, |v, _| v.menu.is_some()).unwrap());
        win.simulate_mouse_move(at, None, Default::default());
        win.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
        win.simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
        win.run_until_parked();
        assert!(handle.read_with(cx, |v, _| v.menu.is_none() && !v.busy).unwrap());
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
    }
}

#[gpui::test]
fn a_short_launcher_leaves_the_bar_and_dock_visible(cx: &mut gpui::TestAppContext) {
    use crate::ui::{BAR_HEIGHT, DOCK_HEIGHT};
    use gpui::{px, size};
    let (_, handle, mut win) = opened(cx);
    win.simulate_input("App");
    for (height, rows) in [(480., 6), (440., 5), (400., 4), (244., 1)] {
        win.simulate_resize(size(px(640.), px(height)));
        win.run_until_parked();
        let scale = f64::from(win.update(|w, _| w.scale_factor()));
        let report = crowbar_ui::assert_window_tree(&mut win);
        let options: Vec<_> = report
            .controls
            .iter()
            .filter(|c| c.role == gpui::Role::ListBoxOption)
            .collect();
        assert_eq!(options.len(), rows);
        let first = options[0].bounds.unwrap().y0 / scale;
        let last = options[rows - 1].bounds.unwrap().y1 / scale;
        assert!(first >= f64::from(BAR_HEIGHT + 52.));
        assert!(last <= f64::from(height - DOCK_HEIGHT - 38.));
        assert_eq!(handle.read_with(cx, |v, _| v.layout.rows).unwrap(), rows);
    }
}

#[gpui::test]
fn a_marked_search_cannot_open_a_menu_or_copy_an_unconfirmed_calculation(cx: &mut gpui::TestAppContext) {
    use gpui::EntityInputHandler;
    let (model, handle, mut win) = opened(cx);
    let mark = |text: &str, cx: &mut gpui::TestAppContext| {
        handle
            .update(cx, |v, w, cx| {
                v.input.update(cx, |input, cx| {
                    input.replace_and_mark_text_in_range(None, text, Some(0..text.len()), w, cx);
                });
            })
            .unwrap();
        cx.run_until_parked();
    };
    mark("App", cx);
    win.simulate_keystrokes("down pagedown shift-f10");
    assert!(
        handle
            .read_with(cx, |v, _| v.selected == 0 && v.menu.is_none())
            .unwrap()
    );
    mark("7+17", cx);
    win.simulate_keystrokes("enter");
    assert!(cx.read_from_clipboard().is_none());
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
    handle
        .update(cx, |v, w, cx| {
            v.input.update(cx, |input, cx| {
                assert!(input.is_composing());
                input.unmark_text(w, cx);
            });
        })
        .unwrap();
    win.simulate_keystrokes("enter");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()).as_deref(),
        Some("24")
    );
}

#[gpui::test]
fn spelling_skips_launcher_search_and_calculations(cx: &mut gpui::TestAppContext) {
    let _updates = cx.update(|cx| {
        crowbar_ui::spelling::install_for_tests(
            || panic!("launcher requested a dictionary"),
            |_| panic!("unexpected save"),
            cx,
        )
    });
    let (_, handle, mut win) = opened(cx);
    for query in ["instalation", "sqrt(144)"] {
        win.simulate_keystrokes("ctrl-a");
        win.simulate_input(query);
        handle
            .read_with(cx, |launcher, cx| {
                assert_eq!(launcher.query, query);
                assert!(!launcher.input.read(cx).has_edit_menu());
            })
            .unwrap();
    }
}

#[gpui::test]
fn project_search_uses_all_folders_and_opens_the_chosen_project_without_retargeting_a_draft(
    cx: &mut gpui::TestAppContext,
) {
    use crate::agent::{AgentEvent, AgentIntent, ThreadAction, controller::ProjectPanel};
    use crowbar_protocol::lever::ProjectSummary;

    let (model, handle, mut win) = opened(cx);
    let books = |id: &str, primary: &str, folders| ProjectSummary {
        archive: None,
        pinned: false,
        icon: if id == "one" { "pencil" } else { "unknown" }.into(),
        id: id.into(),
        name: "Books".into(),
        primary: primary.into(),
        folders,
        folder_identities: Default::default(),
        start: Default::default(),
    };
    model.update(cx, |m, _| {
        m.agent = crate::agent::connected_controller();
        m.agent.handle_event(AgentEvent::Projects(
            vec![],
            vec![
                books("one", "/work/Books", vec!["/docs/Notes".into()]),
                books("two", "/other/Books", vec![]),
            ],
            None,
        ));
        m.agent
            .handle_intent(AgentIntent::Action(ThreadAction::NewInProject("two".into())));
        m.agent
            .handle_intent(AgentIntent::DraftChanged("A separate draft".into()));
    });
    cx.update(|cx| super::refresh_entries(&model, cx));
    let display = crate::tests::change_primary_display(&mut win);
    win.simulate_input("project notes");
    win.run_until_parked();
    let tree = crowbar_ui::capture_window_tree(&mut win).unwrap();
    let (_, row) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == gpui::Role::ListBoxOption && node.label() == Some("work/Books"))
        .unwrap();
    assert_eq!(row.description(), Some("Project · /docs/Notes"));
    win.simulate_keystrokes("shift-f10");
    handle
        .read_with(cx, |view, _| {
            assert!(view.menu.is_some());
            assert_eq!(view.matches.len(), 1);
            assert_eq!(view.selected_item().unwrap().title, "work/Books");
            assert_eq!(view.selected_item().unwrap().kind.icon(), crowbar_ui::Icon::Pencil);
        })
        .unwrap();
    win.simulate_keystrokes("d e t a i l s enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.popover::<Launcher>().is_none());
        assert!(m.agent_window.is_some());
        assert_eq!(m.agent.project().panel, ProjectPanel::Inspect("one".into()));
        assert_eq!(m.agent.state().draft_project().unwrap().id, "two");
        assert_eq!(m.agent.current_draft(), "A separate draft");
    });
    let surface = model.read_with(cx, |m, _| m.agent_window.unwrap());
    surface
        .update(cx, |_, w, cx| assert_eq!(w.display(cx).unwrap().id(), display))
        .unwrap();
    cx.update(|cx| toggle(model.clone(), cx));
    win.simulate_input("Books");
    win.run_until_parked();
    assert_eq!(
        crate::catalog::project_icon(&"unknown".into()),
        crowbar_ui::Icon::Folder
    );
    let at = control_center(&mut win, gpui::Role::ListBoxOption, "other/Books");
    win.simulate_click(at, Default::default());
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.project().panel, ProjectPanel::Closed);
        assert_eq!(m.agent.state().draft_project().unwrap().id, "two");
        assert!(m.agent.current_draft().is_empty());
        assert!(!m.agent.state().sending());
        let snapshot = m.agent.render_snapshot();
        assert!(snapshot.conversation_draft);
        assert!(snapshot.unsent_threads.iter().any(|draft| {
            !draft.conversation
                && draft.text == "A separate draft"
                && draft.project.as_ref().is_some_and(|p| p.id == "two")
        }));
    });

    cx.update(|cx| toggle(model.clone(), cx));
    win.simulate_input("@notes");
    win.simulate_keystrokes("tab");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(gpui::Role::MenuItem, "New thread in work/Books").is_some());
    win.simulate_keystrokes("down enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.popover::<Launcher>().is_none());
        assert!(m.agent_window.is_some());
        assert_eq!(m.agent.state().draft_project().unwrap().id, "one");
        assert!(!m.agent.render_snapshot().conversation_draft);
        assert_eq!(m.agent.current_draft(), "");
        assert!(!m.agent.state().sending());
    });
}

#[gpui::test]
fn choosing_a_project_in_the_launcher_cannot_cancel_a_running_clone(cx: &mut gpui::TestAppContext) {
    use crate::agent::wire::parse_agent_event;
    use serde_json::json;

    cx.update(crowbar_ui::bind_text_input_keys);
    cx.update(crate::ui::bind_keys);
    let model = test_model(Vec::new(), cx);
    model.update(cx, |m, _| {
        m.agent = crate::agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&json!({"event":"projects","projects":[
                {"id":"notes","name":"Notes","primary":"/work/Notes"}
            ]}))
            .unwrap(),
        );
    });
    let job = crate::tests::start_clone(&model, cx);
    cx.update(|cx| toggle(model.clone(), cx));
    let mut win = gpui::VisualTestContext::from_window(*kept_handle(&model, cx), cx);
    win.simulate_resize(gpui::size(gpui::px(800.), gpui::px(600.)));
    win.run_until_parked();
    win.simulate_input("Notes");
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    assert!(!job.cancelled());
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
    assert!(
        crowbar_ui::assert_window_tree(&mut win)
            .find(
                gpui::Role::Alert,
                "Projects are unavailable. Check the Agent’s surface."
            )
            .is_some()
    );
}

#[gpui::test]
fn home_puts_each_waiting_thread_before_recent_apps_and_opens_the_chosen_thread(cx: &mut gpui::TestAppContext) {
    use crate::agent::{AgentEvent, AgentIntent, wire::parse_agent_event};
    use gpui::Role;
    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.agent = crate::agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"a","title":"Choose a destination"},
                {"thread":"b","title":"Review the changes"}
            ]}))
            .unwrap(),
        );
        m.agent.handle_intent(AgentIntent::AsksWaiting(vec!["a".into()]));
        m.agent.handle_event(AgentEvent::Activity {
            working: vec![],
            waiting: vec!["a".into(), "b".into()],
        });
        m.dock.pins = vec!["10.desktop".into(), "11.desktop".into()];
    });
    cx.update(|cx| super::refresh_entries(&model, cx));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    for section in ["Waiting for you", "Recent"] {
        assert!(tree.find(Role::Group, section).is_some());
        assert!(tree.find(Role::Heading, section).is_none());
    }
    handle
        .read_with(cx, |view, _| {
            let ids = view
                .matches
                .iter()
                .map(|hit| view.items[hit.index].id.as_str())
                .collect::<Vec<_>>();
            assert_eq!(ids.len(), 9);
            assert_eq!(ids[8], "crowbaros:applications");
            assert_eq!(
                &ids[..4],
                ["crowbaros:thread/a", "crowbaros:thread/b", "10.desktop", "11.desktop"]
            );
        })
        .unwrap();
    let display = crate::tests::change_primary_display(&mut win);
    win.simulate_input("@");
    win.simulate_keystrokes("ctrl-n ctrl-p ctrl-n");
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(Role::Group, "Recent").is_none());
    assert!(tree.find(Role::ListBoxOption, "App 10").is_none());
    assert_eq!(
        tree.find(Role::ListBoxOption, "Review the changes").unwrap().selected,
        Some(true)
    );
    win.simulate_input("review");
    win.run_until_parked();
    let before = model.update(cx, |m, _| {
        m.launcher_history.usage.record("10.desktop", Some("app"), 1).unwrap();
        m.launcher_history.usage.clone()
    });
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.popover::<Launcher>().is_none());
        assert!(m.agent_window.is_some());
        assert_eq!(m.agent.state().thread(), Some("b"));
        assert_eq!(m.launcher_history.usage, before);
    });
    let surface = model.read_with(cx, |m, _| m.agent_window.unwrap());
    surface
        .update(cx, |_, w, cx| assert_eq!(w.display(cx).unwrap().id(), display))
        .unwrap();
}

#[gpui::test]
fn home_remembers_the_command_offline_and_does_not_store_calculations(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    win.simulate_input("> SNIP");
    win.simulate_keystrokes("enter");
    cx.update(|cx| toggle(model.clone(), cx));
    handle
        .read_with(cx, |v, _| {
            assert_eq!(v.selected_item().unwrap().title, "Screenshot");
            assert_eq!(v.matches.len(), 7);
        })
        .unwrap();
    win.simulate_input("7+17");
    win.simulate_keystrokes("enter");
    model.read_with(cx, |m, _| {
        let entries = m.launcher_history.usage.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].query.as_deref(), Some("snip"));
        assert_eq!(entries[0].id, "crowbaros:screenshot");
    });
}

#[gpui::test]
fn a_late_home_update_selects_the_best_result_until_the_person_moves(cx: &mut gpui::TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    let select = |id: &str, cx: &mut gpui::TestAppContext| {
        model.update(cx, |m, _| {
            m.launcher_history.usage.record(id, None, super::usage::now()).unwrap();
        });
        handle.update(cx, |v, _, cx| v.history_loaded(cx)).unwrap();
        handle
            .read_with(cx, |v, _| v.selected_item().unwrap().id.clone())
            .unwrap()
    };
    assert_eq!(select("4.desktop", cx), "4.desktop");
    win.simulate_keystrokes("down up");
    assert_eq!(select("5.desktop", cx), "4.desktop");
    assert_eq!(handle.read_with(cx, |v, _| v.selected).unwrap(), 1);
    win.simulate_input("App");
    win.simulate_keystrokes("ctrl-a backspace");
    assert_eq!(select("2.desktop", cx), "2.desktop");
}

#[gpui::test]
fn settings_deep_link_launches_canonical_uri_even_when_settings_window_is_already_open(cx: &mut gpui::TestAppContext) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let sock_dir = tempfile::tempdir().unwrap();
    let sock = sock_dir.path().join("launcher.sock");
    let listener = UnixListener::bind(&sock).unwrap();

    let (req_tx, req_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        let req: serde_json::Value = serde_json::from_str(&line).unwrap();
        let _ = req_tx.send(req);
        let _ = (&stream).write_all(b"{\"ok\":true}\n");
    });

    let (model, handle, mut win) = opened(cx);
    model.update(cx, |m, _| {
        m.launcher_client = LauncherClient::with_socket(sock.clone());
        m.snapshot.clients.push(crate::compositor::Client {
            address: "0x77".into(),
            class: "com.crowbaros.StudioSettings".into(),
            title: "Studio Settings".into(),
            workspace: crate::compositor::Workspace { id: 1 },
            ..Default::default()
        });
    });

    win.simulate_input("refresh rate");
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    let displays = tree.find(gpui::Role::ListBoxOption, "Displays").unwrap();
    assert_eq!(displays.selected, Some(true));
    handle
        .read_with(cx, |view, _| {
            let item = view.selected_item().unwrap();
            assert_eq!(item.title, "Displays");
            assert!(item.subtitle.starts_with("Studio Settings › Displays · "));
            assert_eq!(item.kind.label(), "Setting");
        })
        .unwrap();

    win.simulate_keystrokes("enter");
    win.run_until_parked();

    let received = req_rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap();
    assert_eq!(received["op"], "launch");
    assert_eq!(received["desktop"], crowbar_protocol::launcher::STUDIO_SETTINGS_DESKTOP);
    assert_eq!(
        received["args"],
        serde_json::json!(["crowbar-studio-settings://displays"])
    );

    server.join().unwrap();
}

#[gpui::test]
fn actions_filter_separately_and_return_to_the_same_search_result(cx: &mut gpui::TestAppContext) {
    let (_, handle, mut win) = opened(cx);
    win.simulate_input("App");
    win.simulate_keystrokes("ctrl-n shift-tab");
    for trigger in ["tab", "shift-f10", "menu"] {
        win.simulate_keystrokes(trigger);
        win.simulate_keystrokes("z");
        assert!(
            handle
                .read_with(cx, |v, _| v.menu.as_ref().unwrap().matches.is_empty())
                .unwrap()
        );
        win.simulate_keystrokes("backspace k e e p");
        handle
            .read_with(cx, |v, _| {
                let sheet = v.menu.as_ref().unwrap();
                assert_eq!(sheet.filter, "keep");
                assert_eq!(sheet.matches.len(), 1);
                assert_eq!(sheet.action(0).unwrap().label(), "Keep in Dock");
            })
            .unwrap();
        win.simulate_keystrokes("escape");
        win.simulate_keystrokes("tab backspace");
        handle
            .read_with(cx, |v, _| {
                assert_eq!(v.query, "App");
                assert_eq!(v.selected_item().unwrap().title, "App 01");
                assert!(v.menu.is_none());
            })
            .unwrap();
    }
    win.simulate_input(" 03");
    assert_eq!(handle.read_with(cx, |v, _| v.query.clone()).unwrap(), "App 03");
}
