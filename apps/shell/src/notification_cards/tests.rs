// SPDX-License-Identifier: MIT
mod buttons;
mod compact;

use super::{Beside, Card, EDGE, Layout, WIDTH, body_text, cards_window, follow_agent, sync, word_for_lever};
use crate::{
    agent::types::AgentCommand,
    launcher_client::LauncherClient,
    model::Model,
    tests::test_model,
    ui::{BAR_HEIGHT, DOCK_HEIGHT},
};
use crowbar_protocol::notifications::Urgency;
use gpui::{
    Bounds, DevicePixels, DisplayId, Entity, MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext,
    VisualTestContext, point, px, size,
};

fn card(summary: &str, body: &str) -> Card {
    Card {
        id: 1,
        app: "app".into(),
        summary: summary.into(),
        body: body.into(),
        urgency: Urgency::Normal,
        timeout: None,
        actions: Vec::new(),
        seq: 1,
    }
}

#[gpui::test]
fn text_takes_lines_up_to_its_bound(cx: &mut TestAppContext) {
    cx.read(|cx| {
        let count = |s: &str| {
            Layout::fit(
                &[card("", s)],
                size(px(1280.), px(800.)),
                crowbar_ui::UiPalette::default().interface,
                crowbar_theme::style::SurfaceStyle::default(),
                cx,
            )
            .rows[0]
                .body
        };
        assert_eq!(count(""), 0);
        assert_eq!(count("short"), 1);
        assert_eq!(count("a\nb\n\nc"), 4);
        assert_eq!(count(&"x".repeat(10_000)), 4);
    });
    assert_eq!(body_text("a\nb", 1), "a…");
    assert_eq!(body_text("a\nb", 2), "a\nb");
}

#[gpui::test]
fn a_card_is_as_tall_as_its_text_and_no_taller_than_its_bound(cx: &mut TestAppContext) {
    cx.read(|cx| {
        let height = |card| {
            Layout::fit(
                &[card],
                size(px(1280.), px(800.)),
                crowbar_ui::UiPalette::default().interface,
                crowbar_theme::style::SurfaceStyle::default(),
                cx,
            )
            .place(None)
            .unwrap()
            .height
        };
        let only_app = height(card("", ""));
        let summary = height(card("Build done", ""));
        let both = height(card("Build done", "All tests passed"));
        let longest = height(card(&"s".repeat(500), &"b".repeat(5000)));
        assert!(only_app < summary && summary < both && both < longest);
        assert_eq!(longest, height(card(&"s".repeat(90), &"b\n".repeat(50))));
        assert!(longest < 160.);
    });
}

#[gpui::test]
fn cards_sit_under_the_bar_and_left_of_the_agents_surface(cx: &mut TestAppContext) {
    cx.read(|cx| {
        let display = size(px(1280.), px(800.));
        assert_eq!(
            Layout::fit(
                &[],
                display,
                crowbar_ui::UiPalette::default().interface,
                crowbar_theme::style::SurfaceStyle::default(),
                cx
            )
            .place(None),
            None
        );
        let cards = [card("a", ""), card("b", "c")];
        let layout = Layout::fit(
            &cards,
            display,
            crowbar_ui::UiPalette::default().interface,
            crowbar_theme::style::SurfaceStyle::default(),
            cx,
        );
        let alone = layout.place(None).unwrap();
        assert_eq!(alone.right, EDGE);
        let single = |i| {
            Layout::fit(
                &cards[i..=i],
                display,
                crowbar_ui::UiPalette::default().interface,
                crowbar_theme::style::SurfaceStyle::default(),
                cx,
            )
            .place(None)
            .unwrap()
            .height
        };
        assert_eq!(alone.height, single(0) + single(1) + layout.spacing.gap);
        let beside = |drawer: f32| layout.place(Some(Beside { drawer, display: 1280. })).unwrap().right;
        assert_eq!(beside(400.), EDGE + 400.);
        assert_eq!(beside(1280. - WIDTH - 2. * EDGE), EDGE + 1280. - WIDTH - 2. * EDGE);
        assert_eq!(beside(1280. - WIDTH - 2. * EDGE + 1.), EDGE);
        assert_eq!(beside(1160.), EDGE);
    });
}

#[test]
fn lever_hears_which_app_sent_a_notification_and_nothing_more() {
    assert_eq!(
        word_for_lever("  Firefox\u{202e} "),
        Some(AgentCommand::Notified { app: "Firefox".into() })
    );
    let long = "a".repeat(200);
    match word_for_lever(&long) {
        Some(AgentCommand::Notified { app }) => assert!(app.chars().count() <= 64, "{app}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(word_for_lever(" \u{7} "), None);
}

fn show(model: &Entity<Model>, id: u32, summary: &str, body: &str, cx: &mut TestAppContext) {
    model.update(cx, |m, _| {
        m.notifications
            .show(id, "Calendar", summary, body, Urgency::Critical, None)
            .unwrap();
    });
    cx.update(|cx| sync(model, cx));
    cx.run_until_parked();
}

fn window(model: &Entity<Model>, cx: &mut TestAppContext) -> VisualTestContext {
    let handle = model.read_with(cx, |m, _| cards_window(m).unwrap());
    let mut view = VisualTestContext::from_window(*handle, cx);
    configure(&mut view);
    view
}

fn configure(view: &mut VisualTestContext) {
    let (frame, viewport) = view.update(|w, _| (w.bounds().size, w.viewport_size()));
    if viewport != frame {
        view.simulate_resize(frame);
        view.run_until_parked();
    }
}

#[gpui::test]
fn a_press_on_an_earlier_showing_cannot_dismiss_its_replacement(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    show(&model, 7, "Meeting moved", "Check your calendar.", cx);
    let mut win = window(&model, cx);
    let at = point(px(110.), px(23.));
    win.simulate_mouse_move(at, None, Default::default());
    win.simulate_mouse_down(at, MouseButton::Left, Default::default());
    show(&model, 7, "Meeting cancelled", "Check your calendar.", cx);
    win.simulate_mouse_up(at, MouseButton::Left, Default::default());
    model.read_with(cx, |m, _| {
        assert_eq!(m.notifications.shown().len(), 1);
        assert_eq!(m.notifications.shown()[0].summary, "Meeting cancelled");
    });
    win.simulate_click(at, Default::default());
    assert!(model.read_with(cx, |m, _| m.notifications.shown().is_empty()
        && m.notify_window.is_none()));
}

#[gpui::test]
fn the_second_click_cannot_dismiss_the_card_underneath(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    show(&model, 1, "First", "", cx);
    show(&model, 2, "Second", "", cx);
    let mut win = window(&model, cx);
    let position = point(px(110.), px(23.));
    win.simulate_mouse_move(position, None, Default::default());
    win.simulate_click(position, Default::default());
    assert_eq!(model.read_with(cx, |m, _| m.notifications.shown().len()), 1);
    let mut win = window(&model, cx);
    win.simulate_mouse_move(position, None, Default::default());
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
    assert_eq!(model.read_with(cx, |m, _| m.notifications.shown().len()), 1);
}

fn resize(width: i32, height: i32, cx: &mut TestAppContext) {
    cx.simulate_display_geometry_change(
        DisplayId::new(1),
        Bounds::new(point(px(0.), px(0.)), size(px(width as f32), px(height as f32))),
        Some(size(DevicePixels(width), DevicePixels(height))),
    );
}

#[gpui::test]
fn three_long_cards_fit_after_a_display_shrinks_and_expand_on_return(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    resize(1280, 800, cx);
    for id in 1..=3 {
        show(
            &model,
            id,
            &"An important update ".repeat(5),
            &"More details here. ".repeat(20),
            cx,
        );
    }
    let height = |cx: &TestAppContext| model.read_with(cx, |m, _| m.notify_window.unwrap().1.height);
    let full = height(cx);
    assert!(full > 400.);
    for (width, height_limit) in [(640, 480), (320, 240), (320, 196)] {
        resize(width, height_limit, cx);
        cx.update(|cx| follow_agent(&model, cx));
        cx.run_until_parked();
        let mut view = window(&model, cx);
        let bounds = view.update(|w, _| w.viewport_size());
        assert!(
            height(cx) + BAR_HEIGHT + DOCK_HEIGHT + 2. * EDGE <= height_limit as f32,
            "{bounds:?}"
        );
        assert!(f32::from(bounds.width) + 2. * EDGE <= width as f32);
        assert_eq!(model.read_with(cx, |m, _| m.notifications.shown().len()), 3);
    }
    resize(1280, 800, cx);
    cx.update(|cx| follow_agent(&model, cx));
    assert_eq!(height(cx), full);
}

#[test]
fn the_card_reserves_only_the_lines_shaped_by_the_bundled_font() {
    let platform = gpui_platform::current_platform(true);
    let cx = TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    cx.read(|cx| {
        let body = concat!(
            "There is not enough room for the remaining photos. Make room or choose another ",
            "destination and try again. The files you already copied are safe."
        );
        let layout = Layout::fit(
            &[card("Copy paused", body)],
            size(px(1280.), px(800.)),
            crowbar_ui::UiPalette::default().interface,
            crowbar_theme::style::SurfaceStyle::default(),
            cx,
        );
        let system = gpui::WindowTextSystem::new(cx.text_system().clone());
        let run = gpui::TextRun {
            font: gpui::font(crowbar_ui::FONT_UI),
            len: body.len(),
            ..Default::default()
        };
        let shaped = system
            .shape_text(
                body.into(),
                px(super::BODY_SIZE),
                &[run],
                Some(px(WIDTH - 2. * (super::PAD_X + 1.))),
                None,
            )
            .unwrap();
        let expected = shaped[0].wrap_boundaries().len() + 1;
        assert_eq!(layout.rows[0].body, expected);
    });
}

#[gpui::test]
fn an_idle_stack_does_not_wake_or_replace_its_window(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    show(&model, 9, "Reminder", "Bring your notes.", cx);
    let handle = model.read_with(cx, |m, _| m.notify_window.unwrap().0);
    let wakes = cx.frame_wake_count(handle);
    for _ in 0..5 {
        cx.update(|cx| follow_agent(&model, cx));
        cx.run_until_parked();
    }
    assert_eq!(
        Some(handle),
        model.read_with(cx, |m, _| m.notify_window.map(|(w, _)| w))
    );
    assert_eq!(cx.frame_wake_count(handle), wakes);
}

#[gpui::test]
fn a_position_from_another_window_does_not_highlight_a_card(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    show(&model, 1, "Copy paused", "", cx);
    let mut win = window(&model, cx);
    win.simulate_mouse_move(point(px(65.), px(22.)), None, Default::default());
    win.run_until_parked();
    win.update(|w, cx| {
        assert!(!w.is_window_hovered());
        let p = model.read(cx).palette();
        let quads = w.painted_quads();
        let painted = |color| {
            quads
                .iter()
                .any(|q| q.background.as_solid() == Some(gpui::rgb(color).into()))
        };
        assert!(painted(p.canvas));
        assert!(!painted(p.surface));
    });
}

#[gpui::test]
fn a_click_near_the_bottom_of_a_short_stack_dismisses_only_the_oldest_card(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    resize(320, 196, cx);
    for id in 1..=3 {
        show(&model, id, "Copy finished", "All files are ready.", cx);
    }
    let mut win = window(&model, cx);
    let at = win.update(|w, _| point(px(84.), w.viewport_size().height - px(9.)));
    win.simulate_mouse_move(at, None, Default::default());
    win.simulate_click(at, Default::default());
    model.read_with(cx, |m, _| {
        let shown: Vec<_> = m.notifications.shown().iter().map(|card| card.id).collect();
        assert_eq!(shown, [3, 2]);
    });
}

#[gpui::test]
fn a_long_app_name_leaves_room_for_the_message_on_a_single_line(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    resize(320, 196, cx);
    model.update(cx, |m, _| {
        for id in 1..=3 {
            m.notifications
                .show(id, &"W".repeat(64), "Ready", "", Urgency::Critical, None)
                .unwrap();
        }
    });
    cx.update(|cx| sync(&model, cx));
    cx.run_until_parked();
    let mut view = window(&model, cx);
    let app = view.debug_bounds("notification-source-1").unwrap();
    assert!(app.size.width > px(24.) && app.size.width <= px(74.), "{app:?}");
    let message = view.debug_bounds("notification-text-1").unwrap();
    assert!(app.right() < message.left());
    assert!(message.size.width >= px(70.), "{message:?}");
}
