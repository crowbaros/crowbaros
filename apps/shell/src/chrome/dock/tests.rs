// SPDX-License-Identifier: MIT
use super::{DOCK_WIDTH, Dock, compositor, dock_fit, shelf_slot_offset};
use crate::{launcher_client::LauncherClient, tests::test_model};
use gpui::{TestAppContext, point, px};

fn minimized(address: &str) -> compositor::Client {
    compositor::Client {
        address: address.into(),
        title: "Studio Settings".into(),
        workspace: compositor::Workspace { id: 1 },
        minimized: true,
        ..Default::default()
    }
}

#[gpui::test]
fn a_restored_window_loses_its_dock_label_without_another_mouse_event(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    model.update(cx, |m, _| m.snapshot.clients.push(minimized("studio")));
    let (dock, win) = cx.add_window_view(|_, _| Dock {
        model: model.clone(),
        hovered: None,
        width: DOCK_WIDTH,
        drawn: true,
        pulse_redraw: None,
    });
    win.run_until_parked();
    let center = win.update(|w, _| {
        let size = w.viewport_size();
        point(
            size.width / 2. + px(shelf_slot_offset(0, 1, 0, dock_fit(0, None))),
            size.height - px(24.),
        )
    });
    win.simulate_mouse_move(center, None, Default::default());
    win.run_until_parked();
    win.update(|_, cx| {
        assert!(dock.read(cx).hovered.is_some());
        model.update(cx, |m, _| m.snapshot.clients[0].minimized = false);
        cx.refresh_windows();
    });
    win.run_until_parked();
    win.update(|_, cx| assert!(dock.read(cx).hovered.is_none()));
}

#[gpui::test]
fn labels_follow_window_identity_and_position_even_when_titles_match(cx: &mut TestAppContext) {
    use super::{Hover, Target};
    let model = test_model(LauncherClient::default(), cx);
    let fit = dock_fit(0, None);
    let hover = Hover {
        target: Target::Window("second".into()),
        offset: shelf_slot_offset(0, 2, 1, fit),
    };
    model.update(cx, |m, _| {
        m.snapshot.clients = vec![minimized("first"), minimized("second")];
        let shelf = |m: &crate::model::Model| crate::dock::minimized_shelf_entries(&[], &[], &[], &m.snapshot);
        assert_eq!(hover.label(m, &shelf(m), fit).unwrap(), "Studio Settings · Workspace 1");
        m.snapshot.clients[1].title = "Project".into();
        assert_eq!(hover.label(m, &shelf(m), fit).unwrap(), "Project · Workspace 1");
        m.snapshot.clients.swap(0, 1);
        assert!(hover.label(m, &shelf(m), fit).is_none());
        m.snapshot.clients[1].title = "Project".into();
        m.snapshot.clients[0].address = "third".into();
        assert!(hover.label(m, &shelf(m), fit).is_none());
    });
}

#[gpui::test]
fn the_overflow_label_counts_only_windows_still_in_the_overflow(cx: &mut TestAppContext) {
    use super::{Hover, Target};
    let model = test_model(LauncherClient::default(), cx);
    let fit = dock_fit(0, None);
    let hover = Hover {
        target: Target::Overflow,
        offset: shelf_slot_offset(0, 6, 5, fit),
    };
    model.update(cx, |m, _| {
        m.snapshot.clients = (0..7).map(|i| minimized(&i.to_string())).collect();
        let mut entries = crate::dock::minimized_shelf_entries(&[], &[], &[], &m.snapshot);
        assert_eq!(hover.label(m, &entries, fit).unwrap(), "2 more minimized");
        entries.pop();
        assert_eq!(hover.label(m, &entries, fit).unwrap(), "1 more minimized");
        entries.pop();
        assert!(hover.label(m, &entries, fit).is_none());
    });
}

fn shelf_menu(cx: &mut TestAppContext) -> (gpui::Entity<crate::model::Model>, gpui::VisualTestContext) {
    let model = test_model(LauncherClient::default(), cx);
    let entry = model.update(cx, |m, _| {
        m.snapshot.clients.push(minimized("studio"));
        crate::dock::minimized_shelf_entries(&[], &[], &[], &m.snapshot).remove(0)
    });
    cx.update(|cx| {
        crate::ui::bind_keys(cx);
        super::toggle_shelf_menu(model.clone(), entry.address, 0., cx);
    });
    cx.run_until_parked();
    let handle = model.read_with(cx, |m, _| m.popover::<super::menu::DockMenu>().unwrap());
    let win = gpui::VisualTestContext::from_window(*handle, cx);
    win.simulate_resize(gpui::size(px(800.), px(640.)));
    win.run_until_parked();
    (model, win)
}

fn assert_focused(win: &mut gpui::VisualTestContext, label: &str) {
    let tree = crowbar_ui::capture_window_tree(win).unwrap();
    let report = crowbar_ui::audit_tree(Some(&tree)).unwrap();
    let item = report
        .find(gpui::Role::Button, label)
        .unwrap_or_else(|| panic!("{label} was missing: {report:?}"));
    assert!(!item.hidden && item.bounds.is_some(), "{label}: {report:?}");
    assert_eq!(tree.focus, item.id, "{label}");
}

#[gpui::test]
fn a_minimized_window_offers_restore_first_and_escape_leaves_it_minimized(cx: &mut TestAppContext) {
    let (model, mut win) = shelf_menu(cx);
    assert_focused(&mut win, "Restore");
    win.simulate_keystrokes("down");
    assert_focused(&mut win, "Close");
    win.simulate_keystrokes("tab");
    assert_focused(&mut win, "Restore");
    win.simulate_keystrokes("shift-tab");
    assert_focused(&mut win, "Close");
    win.simulate_keystrokes("escape");
    cx.run_until_parked();
    model.read_with(cx, |m, _| {
        assert!(m.active_popover.is_none());
        assert!(m.snapshot.clients[0].minimized);
    });
}

#[gpui::test]
fn a_shelf_menu_closes_when_its_window_is_restored_elsewhere(cx: &mut TestAppContext) {
    let (model, mut win) = shelf_menu(cx);
    win.update(|_, cx| {
        model.update(cx, |m, _| m.snapshot.clients[0].minimized = false);
        cx.refresh_windows();
    });
    win.run_until_parked();
    model.read_with(cx, |m, _| assert!(m.active_popover.is_none()));
}
