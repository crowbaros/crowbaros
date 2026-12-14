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
