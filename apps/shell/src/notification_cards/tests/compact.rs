// SPDX-License-Identifier: MIT

use super::{BAR_HEIGHT, DOCK_HEIGHT, Layout, card, follow_agent, resize, show, window};
use crate::{launcher_client::LauncherClient, tests::test_model};
use crowbar_protocol::notifications::Urgency;
use gpui::{FontWeight, TestAppContext, TestDispatcher, TextRun, font, px, size};

#[gpui::test]
fn even_three_persistent_cards_leave_the_dock_clear_at_high_scale(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    for id in 1..=3 {
        show(&model, id, "Copy complete", "Three documents copied.", cx);
        for scale in (120..=360).rev().step_by(30) {
            let (width, height) = (640 * 120 / scale, 400 * 120 / scale);
            resize(width, height, cx);
            cx.update(|cx| follow_agent(&model, cx));
            cx.run_until_parked();
            let place = model.read_with(cx, |m, _| m.notify_window.unwrap().1);
            assert!(
                place.top > BAR_HEIGHT && place.top + place.height + DOCK_HEIGHT < height as f32,
                "{id} cards at {width}×{height}: {place:?}"
            );
            let mut view = window(&model, cx);
            let mut bottom = px(0.);
            let selectors = [
                "notification-source-1",
                "notification-source-2",
                "notification-source-3",
            ];
            for &selector in selectors[..id as usize].iter().rev() {
                let app = view.debug_bounds(selector).unwrap();
                assert!(app.top() > bottom && app.size.height >= px(15.), "{app:?}");
                bottom = app.bottom();
            }
            assert!(bottom < px(place.height));
        }
    }
}

#[test]
fn an_inline_card_keeps_both_the_sender_and_a_short_message_in_the_desktop_font() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), &mut cx);
    resize(213, 133, &mut cx);
    for id in 1..=3 {
        show(&model, id, "Copy complete", "Three documents copied.", &mut cx);
    }
    let mut win = window(&model, &mut cx);
    for (selector, label, weight) in [
        ("notification-source-1", "Calendar", FontWeight::SEMIBOLD),
        ("notification-text-1", "Copy complete", FontWeight::NORMAL),
    ] {
        let text = win.debug_bounds(selector).unwrap();
        let needed = win.update(|w, _| {
            let mut face = font(crowbar_ui::FONT_UI);
            face.weight = weight;
            let run = TextRun {
                font: face,
                len: label.len(),
                ..Default::default()
            };
            w.text_system().shape_line(label.into(), px(12.), &[run], None).width()
        });
        assert!(text.size.width >= needed, "{label} needs {needed:?}, got {text:?}");
    }
}

#[gpui::test]
fn a_lone_notification_uses_the_space_for_its_summary(cx: &mut TestAppContext) {
    cx.read(|cx| {
        let layout = Layout::fit(
            &[card("Copy complete", "Three documents copied.")],
            size(px(213.), px(133.)),
            cx,
        );
        assert!(!layout.inline);
        assert_eq!(layout.rows[0].summary, 1);
        assert_eq!(layout.rows[0].body, 1);
    });
}

#[gpui::test]
fn a_compact_dismissal_mark_belongs_only_to_a_persistent_card(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    resize(213, 133, cx);
    model.update(cx, |m, _| {
        m.notifications
            .show(1, "Editor", "Ready", "", Urgency::Normal, None)
            .unwrap();
    });
    show(&model, 2, "Meeting soon", "", cx);
    let mut win = window(&model, cx);
    assert!(win.debug_bounds("notification-dismiss-1").is_none());
    let mark = win.debug_bounds("notification-dismiss-2").unwrap();
    let text = win.debug_bounds("notification-text-2").unwrap();
    assert!(mark.left() > text.right() && mark.size.width >= px(12.) && mark.size.width <= px(16.));
    win.simulate_mouse_move(mark.center(), None, Default::default());
    win.simulate_click(mark.center(), Default::default());
    cx.run_until_parked();
    model.read_with(cx, |m, _| {
        let ids: Vec<_> = m.notifications.shown().iter().map(|c| c.id).collect();
        assert_eq!(ids, [1]);
    });
}
