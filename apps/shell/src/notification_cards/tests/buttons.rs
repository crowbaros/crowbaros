// SPDX-License-Identifier: MIT

use super::{DOCK_HEIGHT, cards_window, resize, sync, window};
use crate::{
    channel::channel, launcher_client::LauncherClient, model::Model, notification_cards::receive, notifications::start,
    tests::test_model, ui::text_sizes,
};
use crowbar_ipc::frames::{FramedStream, VERSION_1};
use crowbar_protocol::notifications::{CardAction, CloseReason, MAX_FRAME, ToService, ToShell, Urgency};
use gpui::{Bounds, Entity, Pixels, TestAppContext, VisualTestContext, point, px};
use std::time::{Duration, Instant};

const OFFERED: [&str; 2] = ["Switch", "Keep"];
const LONGEST: [&str; 2] = ["WWWWWWWWWWWWWWWWWWWWWWWW", "MMMMMMMMMMMMMMMMMMMMMMMM"];

fn actions(labels: [&str; 2]) -> Vec<CardAction> {
    [("switch", labels[0]), ("keep", labels[1])]
        .map(|(key, label)| CardAction {
            key: key.into(),
            label: label.into(),
        })
        .to_vec()
}

fn show(model: &Entity<Model>, id: u32, labels: [&str; 2], cx: &mut TestAppContext) {
    model.update(cx, |m, _| {
        let shown = m
            .notifications
            .show(
                id,
                "Date & Time",
                "Switch to Paris time?",
                "It is 3:05 PM in Paris, where this network seems to be, and 9:05 AM in New York.",
                Urgency::Critical,
                None,
            )
            .unwrap();
        m.notifications.add_buttons(shown.seq, &actions(labels));
    });
    cx.update(|cx| sync(model, cx));
    cx.run_until_parked();
}

fn service(model: &Entity<Model>, label: &str, cx: &mut TestAppContext) -> FramedStream {
    let path = std::env::temp_dir().join(format!("crowbar-card-buttons-{label}-{}.sock", std::process::id()));
    let (tx, rx) = channel();
    let link = start(&path, None, tx).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut service = FramedStream::connect_before(&path, MAX_FRAME, deadline).unwrap();
    service.handshake_before(VERSION_1, deadline).unwrap();
    let _ = std::fs::remove_file(&path);
    service
        .write_frame(&ToShell::Show {
            id: 7,
            app: "Date & Time".into(),
            summary: "Switch to Paris time?".into(),
            body: String::new(),
            urgency: Urgency::Critical,
            timeout_ms: None,
            actions: actions(OFFERED),
        })
        .unwrap();
    let (number, message) = loop {
        match rx.try_recv() {
            Ok(crate::notifications::Event::Notification(number, message)) => break (number, message),
            _ if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            other => panic!("no card: {other:?}"),
        }
    };
    model.update(cx, |m, _| {
        m.notify_link = Some(link);
        m.snapshot.connected = true;
        m.snapshot.locked = false;
    });
    cx.update(|cx| receive(model, number, message, cx));
    cx.run_until_parked();
    service
}

#[gpui::test]
fn a_pressed_button_tells_the_app_its_key_and_takes_the_card_down(cx: &mut TestAppContext) {
    for (at, key) in ["switch", "keep"].into_iter().enumerate() {
        let model = test_model(LauncherClient::default(), cx);
        let mut service = service(&model, key, cx);
        let mut win = window(&model, cx);
        let button = win
            .debug_bounds(&*format!("notification-button-7-{at}").leak())
            .unwrap();
        win.simulate_mouse_move(button.center(), None, Default::default());
        win.simulate_click(button.center(), Default::default());
        assert!(model.read_with(cx, |m, _| m.notifications.shown().is_empty()));
        let heard: [ToService; 2] = [service.read_frame().unwrap(), service.read_frame().unwrap()];
        assert_eq!(
            heard,
            [
                ToService::Pressed { id: 7, key: key.into() },
                ToService::Closed {
                    id: 7,
                    reason: CloseReason::Dismissed
                }
            ]
        );
    }
}

#[gpui::test]
fn a_click_beside_the_buttons_only_dismisses_the_card(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    let mut service = service(&model, "beside", cx);
    let mut win = window(&model, cx);
    let keep = win.debug_bounds("notification-button-7-1").unwrap();
    let beside = point(keep.right() + px(20.), keep.center().y);
    win.simulate_mouse_move(beside, None, Default::default());
    win.simulate_click(beside, Default::default());
    assert!(model.read_with(cx, |m, _| m.notifications.shown().is_empty()));
    assert_eq!(
        service.read_frame::<ToService>().unwrap(),
        ToService::Closed {
            id: 7,
            reason: CloseReason::Dismissed
        }
    );
}

fn inline(model: &Entity<Model>, cx: &mut TestAppContext) -> bool {
    cx.update(|cx| {
        let window = cards_window(model.read(cx)).unwrap();
        window.read(cx).unwrap().layout.inline
    })
}

fn bounds(win: &mut VisualTestContext, name: String) -> Option<Bounds<Pixels>> {
    win.debug_bounds(name.leak())
}

fn assert_buttons_fit(model: &Entity<Model>, cards: u32, at: &str, cx: &mut TestAppContext) {
    let place = model.read_with(cx, |m, _| m.notify_window.unwrap().1);
    let inline = inline(model, cx);
    let mut win = window(model, cx);
    let mut above = px(0.);
    for card in (1..=cards).rev() {
        let source = bounds(&mut win, format!("notification-source-{card}")).unwrap();
        assert!(source.top() >= above, "{at}: card {card} starts over the one above");
        above = source.bottom();
        let buttons = [0, 1].map(|n| bounds(&mut win, format!("notification-button-{card}-{n}")));
        if inline {
            assert_eq!(buttons, [None, None], "{at}");
            continue;
        }
        let message = ["summary", "body"]
            .into_iter()
            .filter_map(|part| bounds(&mut win, format!("notification-{part}-{card}")))
            .map(|part| part.bottom())
            .fold(source.bottom(), Pixels::max);
        assert!(message > source.bottom(), "{at}: card {card} has no message");
        let [Some(first), Some(second)] = buttons else {
            panic!("{at}: card {card} has the buttons {buttons:?}");
        };
        assert!(first.right() <= second.left(), "{at}: {first:?} over {second:?}");
        for button in [first, second] {
            assert!(
                button.top() >= message,
                "{at}: {button:?} over a message to {message:?}"
            );
            assert!(
                button.size.height >= px(24.) && button.size.width >= px(40.),
                "{at}: {button:?}"
            );
            assert!(
                button.left() >= px(1.) && button.right() < px(place.width) && button.bottom() < px(place.height),
                "{at}: {button:?} in {place:?}"
            );
        }
        above = first.bottom().max(second.bottom());
    }
}

#[gpui::test]
fn both_buttons_stay_clear_of_the_message_and_each_other_inside_every_card(cx: &mut TestAppContext) {
    let model = test_model(LauncherClient::default(), cx);
    for labels in [OFFERED, LONGEST] {
        for cards in 1..=3 {
            model.update(cx, |m, _| m.notifications.clear());
            for id in 1..=cards {
                show(&model, id, labels, cx);
            }
            for (width, height) in [(1280, 800), (640, 480), (640, 400), (320, 800), (320, 480), (320, 240)] {
                resize(width, height, cx);
                for pixels in text_sizes::WALK {
                    text_sizes::set(&model, pixels, cx);
                    cx.update(|cx| sync(&model, cx));
                    cx.run_until_parked();
                    let place = model.read_with(cx, |m, _| m.notify_window.unwrap().1);
                    let at = format!("{cards} cards of {labels:?} at {width}×{height} and {pixels} px");
                    assert!(
                        place.top + place.height + DOCK_HEIGHT < height as f32,
                        "{at}: {place:?}"
                    );
                    if height >= 480 || cards == 1 {
                        assert!(!inline(&model, cx), "{at}: a regular card lost its buttons");
                    }
                    assert_buttons_fit(&model, cards, &at, cx);
                }
            }
        }
    }
}
