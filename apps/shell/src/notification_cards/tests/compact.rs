// SPDX-License-Identifier: MIT

use super::{BAR_HEIGHT, DOCK_HEIGHT, Layout, card, follow_agent, resize, show, window};
use crate::ui::{bar_strip, display_palette, text_sizes};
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
            for pixels in text_sizes::WALK {
                let p = display_palette(text_sizes::set(&model, pixels, cx), width as f32);
                cx.update(|cx| follow_agent(&model, cx));
                cx.run_until_parked();
                let place = model.read_with(cx, |m, _| m.notify_window.unwrap().1);
                let at = format!("{id} cards at {width}×{height} and {pixels} px");
                assert!(
                    place.top > bar_strip(p.text_size(), width as f32)
                        && place.top + place.height + DOCK_HEIGHT < height as f32,
                    "{at}: {place:?}"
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
                    assert!(
                        app.top() > bottom && app.size.height >= p.interface.px(16.) - px(1.),
                        "{at}: {app:?}"
                    );
                    bottom = app.bottom();
                }
                assert!(bottom < px(place.height), "{at}");
            }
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
            crowbar_ui::UiPalette::default().interface,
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

#[gpui::test]
fn three_cards_use_the_available_lines_at_fractional_scale(cx: &mut TestAppContext) {
    use gpui::{Bounds, DevicePixels, DisplayId, point};
    let model = test_model(LauncherClient::default(), cx);
    cx.simulate_display_geometry_change(
        DisplayId::new(1),
        Bounds::new(point(px(0.), px(0.)), size(px(320.), px(200.))),
        Some(size(DevicePixels(640), DevicePixels(400))),
    );
    for id in 1..=3 {
        show(&model, id, "Copy complete", "Three documents copied.", cx);
    }
    let handle = model.read_with(cx, |m, _| m.notify_window.unwrap().0);
    for (scale, width, has_body) in [
        (1.25, 320., true),
        (1.75, 320., false),
        (2., 296., false),
        (1.25, 320., true),
    ] {
        let mut view = window(&model, cx);
        view.simulate_scale_factor_change(scale);
        view.run_until_parked();
        let (now, place) = model.read_with(cx, |m, _| m.notify_window.unwrap());
        assert_eq!(place.width, width, "at {scale}");
        assert!(place.top + place.height + DOCK_HEIGHT < 400. / scale);
        assert_eq!(handle, now);
        super::configure(&mut view);
        view.update(|w, cx| {
            let cards = w.root::<super::super::CardsView>().unwrap().unwrap();
            let layout = &cards.read(cx).layout;
            assert_eq!(layout.rows.len(), 3);
            assert!(layout.rows.iter().all(|r| (r.body > 0) == has_body), "at {scale}");
            assert_eq!(w.viewport_size(), size(px(place.width), px(place.height)));
        });
        let wakes = cx.frame_wake_count(handle);
        cx.update(|cx| follow_agent(&model, cx));
        cx.run_until_parked();
        assert_eq!(cx.frame_wake_count(handle), wakes);
    }
}

#[gpui::test]
fn three_summaries_keep_their_own_lines_when_the_last_body_drops_out(cx: &mut TestAppContext) {
    cx.read(|cx| {
        for bodies in 0..8 {
            let cards = [1, 2, 4].map(|bit| {
                let body = if bodies & bit == 0 { "" } else { "Review sketches." };
                card("Meeting in ten minutes", body)
            });
            let layout = Layout::fit(
                &cards,
                size(px(365.), px(228.)),
                crowbar_ui::UiPalette::default().interface,
                cx,
            );
            assert!(!layout.inline, "bodies {bodies:03b}");
            assert!(layout.rows.iter().all(|row| row.summary == 1 && row.body == 0));
            let place = layout.place(None).unwrap();
            assert!(place.top + place.height + DOCK_HEIGHT < 228.);
        }
    });
}

#[gpui::test]
fn long_messages_keep_their_inset_on_a_short_desktop(cx: &mut TestAppContext) {
    cx.read(|cx| {
        let summary = "An important update ".repeat(5);
        let body = "More details here. ".repeat(20);
        let cards = [(); 3].map(|()| card(&summary, &body));
        let layout = Layout::fit(
            &cards,
            size(px(640.), px(480.)),
            crowbar_ui::UiPalette::default().interface,
            cx,
        );
        assert_eq!(layout.spacing.pad, 7.);
        for row in &layout.rows {
            assert_eq!((row.summary, row.body), (2, 3));
            assert!(row.more_body);
        }
        let place = layout.place(None).unwrap();
        assert!(place.top + place.height + DOCK_HEIGHT < 480.);
    });
}

#[test]
fn a_visible_notification_reflows_when_the_text_size_changes() {
    use crowbar_theme::typography::{FontEdits, TextSize, Weight};

    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), &mut cx);
    resize(1280, 800, &mut cx);
    let apply = |size, weight, cx: &mut TestAppContext| {
        let mut update = crate::theme_catalog::fallback(false, None);
        update.saved.catalog.active.text_size = TextSize::new(size).unwrap();
        FontEdits {
            interface_weight: Some(weight),
            ..Default::default()
        }
        .apply(&mut update.saved.catalog.active.typography);
        cx.update(|cx| assert!(crate::apply_appearance(&model, update, cx)));
        cx.run_until_parked();
    };
    apply(11, Weight::Regular, &mut cx);
    show(
        &model,
        1,
        "Copy complete",
        "The selected files are ready in your project folder.",
        &mut cx,
    );
    let lines = |cx: &TestAppContext| {
        model.read_with(cx, |m, cx| {
            super::super::cards_window(m).unwrap().read(cx).unwrap().layout.rows[0].body
        })
    };
    let (handle, small) = model.read_with(&cx, |m, _| m.notify_window.unwrap());
    assert_eq!(lines(&cx), 1);
    apply(13, Weight::Bold, &mut cx);
    let (current, medium) = model.read_with(&cx, |m, _| m.notify_window.unwrap());
    assert_eq!(current, handle);
    assert_eq!(lines(&cx), 2);
    assert!(medium.height > small.height + 12., "{small:?} to {medium:?}");
    apply(20, Weight::Bold, &mut cx);
    let large = model.read_with(&cx, |m, _| m.notify_window.unwrap().1);
    assert!(lines(&cx) >= 2);
    assert!(large.height > medium.height + 12., "{medium:?} to {large:?}");
    let strip = |pixels| crate::ui::bar_strip(TextSize::new(pixels).unwrap(), 1280.);
    assert_eq!(large.top - small.top, strip(20) - strip(11));
    assert!(strip(20) > BAR_HEIGHT && strip(11) == BAR_HEIGHT);
    apply(11, Weight::Regular, &mut cx);
    assert_eq!(model.read_with(&cx, |m, _| m.notify_window.unwrap().1), small);
}

#[test]
fn three_cards_hold_their_lines_between_the_bar_and_dock_at_every_text_size() {
    let platform = gpui_platform::current_platform(true);
    let mut cx = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, platform.text_system());
    cx.update(crowbar_ui::load_fonts);
    let model = test_model(LauncherClient::default(), &mut cx);
    for (width, height) in [(1280, 800), (640, 400)] {
        resize(width, height, &mut cx);
        for id in 1..=3 {
            show(
                &model,
                id,
                "Copy complete",
                "The selected files are ready in your project folder.",
                &mut cx,
            );
        }
        let mut heights = Vec::new();
        for pixels in text_sizes::WALK {
            let p = text_sizes::set(&model, pixels, &mut cx);
            cx.update(|cx| follow_agent(&model, cx));
            cx.run_until_parked();
            let place = model.read_with(&cx, |m, _| m.notify_window.unwrap().1);
            assert!(
                place.top > bar_strip(p.text_size(), width as f32)
                    && place.top + place.height + DOCK_HEIGHT < height as f32,
                "{pixels} at {width}×{height}: {place:?}"
            );
            let (rows, pad) = model.read_with(&cx, |m, cx| {
                let layout = &super::super::cards_window(m).unwrap().read(cx).unwrap().layout;
                let rows = layout
                    .rows
                    .iter()
                    .map(|row| row.height(layout.spacing, p.interface))
                    .collect::<Vec<_>>();
                (rows, layout.spacing.pad)
            });
            let mut view = window(&model, &mut cx);
            let mut bottom = px(0.);
            for (id, row) in [1, 2, 3].into_iter().zip(rows).rev() {
                let app = view.debug_bounds(&*format!("notification-source-{id}").leak()).unwrap();
                assert!(app.top() > bottom, "{pixels}: {app:?} under {bottom:?}");
                assert_eq!(app.size.height, p.interface.px(16.), "{pixels}");
                bottom = app.top() - px(pad + 1.) + px(row);
                assert!(
                    bottom <= px(place.height) + px(0.5),
                    "{pixels}: {bottom:?} in {place:?}"
                );
            }
            heights.push(place.height);
        }
        assert!(heights[2] > heights[1] && heights[1] > heights[0], "{heights:?}");
    }
}
