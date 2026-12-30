// SPDX-License-Identifier: MIT
use super::new_thread_before_inventory;
use crate::{
    agent::{self, AgentIntent},
    compositor,
    drawer::{self, AgentSurface},
    model::Model,
};
use gpui::{Bounds, DisplayId, Entity, TestAppContext, VisualTestContext, point, px, size};

fn geometry(cx: &TestAppContext, display: DisplayId, width: f32, height: f32) {
    cx.simulate_display_geometry_change(
        display,
        Bounds::new(point(px(0.), px(0.)), size(px(width), px(height))),
        None,
    );
}

fn open(cx: &mut TestAppContext, popped: bool, fraction: Option<f64>) -> (Entity<Model>, VisualTestContext) {
    cx.update(crate::ui::bind_keys);
    cx.update(crate::composer::bind);
    cx.update(crowbar_ui::bind_text_input_keys);
    let model = new_thread_before_inventory(cx);
    let display = cx.update(|cx| cx.primary_display().unwrap().id());
    geometry(cx, display, 1280., 960.);
    model.update(cx, |m, _| {
        m.drawer_place.popped = popped;
        m.drawer_place.fraction = fraction;
        m.agent.handle_intent(AgentIntent::DraftChanged("Chapter notes".into()));
        m.agent.handle_intent(AgentIntent::DrawerClosed);
    });
    cx.update(|cx| drawer::open_to_target(&model, None, "Virtual-1".into(), 1280., None, cx));
    let handle = model.read_with(cx, |m, _| m.agent_window.unwrap());
    let win = VisualTestContext::from_window(handle, cx);
    let width = if popped {
        980.
    } else {
        crate::drawer_place::drawer_width(1280., fraction)
    };
    win.simulate_resize(size(px(width), px(if popped { 768. } else { 960. })));
    win.run_until_parked();
    (model, win)
}

#[gpui::test]
fn a_saved_width_before_the_first_configure_waits_for_the_drawers_height(cx: &mut TestAppContext) {
    let model = new_thread_before_inventory(cx);
    let second = DisplayId::new(2);
    cx.simulate_display_added(second, None);
    cx.update(|cx| drawer::open_to_target(&model, None, "Virtual-2".into(), 1280., Some(second), cx));
    let surface = model.read_with(cx, |m, _| drawer::agent_window(m).unwrap());
    cx.simulate_display_removed(second);
    cx.simulate_display_added(DisplayId::new(3), None);
    let mut win = VisualTestContext::from_window(surface.into(), cx);
    win.update(|w, cx| {
        assert_eq!(cx.displays().len(), 2);
        assert!(w.display(cx).is_none());
        assert_eq!(w.viewport_size(), size(px(427.), px(0.)));
    });
    for fraction in [0.6, 0.5] {
        model.update(cx, |m, _| m.drawer_place.fraction = Some(fraction));
        surface.update(cx, AgentSurface::apply_drawer_place).unwrap();
        win.run_until_parked();
        assert_eq!(win.update(|w, _| w.bounds().size), size(px(427.), px(0.)));
    }
    win.simulate_resize(size(px(427.), px(960.)));
    win.run_until_parked();
    assert_eq!(win.update(|w, _| w.bounds().size), size(px(640.), px(960.)));
    surface.read_with(cx, |v, _| assert_eq!(v.left, 640.)).unwrap();
}

#[gpui::test]
fn holding_the_window_shortcut_cannot_move_the_drawer_back(cx: &mut TestAppContext) {
    let (model, mut win) = open(cx, false, None);
    let drawer = model.read_with(cx, |m, _| m.agent_window.unwrap());
    win.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse("ctrl-o").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    win.run_until_parked();
    win.executor().advance_clock(std::time::Duration::from_millis(60));
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent_window, Some(drawer));
        assert!(!m.drawer_place.popped);
        assert_eq!(m.agent.current_draft(), "Chapter notes");
    });
}

#[gpui::test]
fn docking_uses_the_popped_windows_current_display_and_keeps_the_draft(cx: &mut TestAppContext) {
    let (model, mut win) = open(cx, true, None);
    let display = crate::tests::change_primary_display(&mut win);
    geometry(&win, display, 1024., 768.);
    model.update(cx, |m, _| {
        m.snapshot.clients = vec![compositor::Client {
            class: agent::WINDOW_APP_ID.into(),
            output: "Virtual-2".into(),
            ..Default::default()
        }];
    });
    win.simulate_keystrokes("ctrl-o");
    win.run_until_parked();
    win.executor().advance_clock(std::time::Duration::from_millis(60));
    win.run_until_parked();
    let handle = model.read_with(cx, |m, _| {
        assert!(!m.drawer_place.popped);
        assert_eq!(m.agent.current_draft(), "Chapter notes");
        m.agent_window.unwrap()
    });
    handle
        .downcast::<AgentSurface>()
        .unwrap()
        .update(cx, |v, w, cx| {
            assert_eq!(w.display(cx).unwrap().id(), display);
            assert_eq!(v.output, "Virtual-2");
            assert_eq!(v.display_width, 1024.);
            assert_eq!(v.left, 683.);
        })
        .unwrap();
}

#[gpui::test]
fn a_display_change_refits_the_docked_drawer_without_rewriting_the_preference(cx: &mut TestAppContext) {
    let fraction = 0.675;
    let (model, mut win) = open(cx, false, Some(fraction));
    let display = win.update(|w, cx| w.display(cx).unwrap().id());
    let surface = model.read_with(cx, |m, _| drawer::agent_window(m).unwrap());
    for (width, height, wanted) in [
        (1024., 768., 691.),
        (1024., 700., 691.),
        (853., 640., 576.),
        (1280., 960., 864.),
    ] {
        geometry(&win, display, width, height);
        win.run_until_parked();
        surface
            .update(cx, |v, w, _| {
                assert_eq!(v.display_width, width);
                assert_eq!(w.bounds().size, size(px(wanted), px(height)));
                assert_eq!(v.left, width - wanted);
            })
            .unwrap();
        win.simulate_resize(size(px(wanted), px(height)));
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.drawer_place.fraction, Some(fraction));
            assert_eq!(m.agent.current_draft(), "Chapter notes");
            let snapshot = m.agent_view.lock().unwrap();
            let edge = snapshot.controls.iter().find(|c| c.id == "resize").unwrap();
            let send = snapshot.controls.iter().find(|c| c.id == "send").unwrap();
            assert_eq!(edge.x, width - wanted + 1.);
            assert_eq!(edge.h, height);
            assert!(send.y + send.h <= height && send.y + send.h > height - 48.);
            assert!(send.x + send.w <= width && send.x + send.w > width - 48.);
        });
    }
}

#[gpui::test]
fn scaling_during_a_draft_fits_both_axes_even_with_fractional_display_bounds(cx: &mut TestAppContext) {
    let (model, mut win) = open(cx, false, Some(0.675));
    let display = win.update(|w, cx| w.display(cx).unwrap().id());
    cx.simulate_display_geometry_change(
        display,
        Bounds::new(point(px(0.), px(0.)), size(px(640.), px(480.))),
        Some(size(gpui::DevicePixels(1280), gpui::DevicePixels(960))),
    );
    for (scale, width, height) in [
        (1.25, 691., 768.),
        (1.5, 576., 640.),
        (1.75, 493., 549.),
        (2., 432., 480.),
    ] {
        win.simulate_scale_factor_change(scale);
        win.run_until_parked();
        let next = size(px(width), px(height));
        assert_eq!(win.update(|w, _| w.bounds().size), next, "at {scale}");
        win.simulate_resize(next);
        win.run_until_parked();
        model.read_with(cx, |m, _| {
            assert_eq!(m.drawer_place.fraction, Some(0.675));
            assert_eq!(m.agent.current_draft(), "Chapter notes");
        });
    }
}

#[gpui::test]
fn a_double_click_discards_a_clamped_preference_even_at_the_default_width(cx: &mut TestAppContext) {
    let (model, mut win) = open(cx, false, Some(0.2));
    let display = win.update(|w, cx| w.display(cx).unwrap().id());
    geometry(&win, display, 1024., 768.);
    win.simulate_resize(size(px(341.), px(768.)));
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.drawer_place.fraction), Some(0.2));
    let edge = point(px(3.), px(250.));
    win.simulate_event(gpui::MouseDownEvent {
        position: edge,
        button: gpui::MouseButton::Left,
        click_count: 2,
        first_mouse: false,
        modifiers: Default::default(),
    });
    win.simulate_mouse_up(edge, gpui::MouseButton::Left, Default::default());
    win.run_until_parked();
    assert_eq!(model.read_with(cx, |m, _| m.drawer_place.fraction), None);
    geometry(&win, display, 1280., 960.);
    win.run_until_parked();
    assert_eq!(win.update(|w, _| w.bounds().size.width), px(427.));
}
