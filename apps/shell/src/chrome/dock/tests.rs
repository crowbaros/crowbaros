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
