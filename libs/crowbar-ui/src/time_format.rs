// SPDX-License-Identifier: MIT
//! The time format an app's windows show times in. Apps supply the subscription.

use crowbar_protocol::launcher::TimeFormat;
use gpui::{App, Global, Subscription};

struct Shown {
    format: TimeFormat,
    _following: gpui::Task<()>,
}

impl Global for Shown {}

/// The person's choice, or 12-hour before an app has read it.
pub fn current(cx: &App) -> TimeFormat {
    cx.try_global::<Shown>()
        .map_or_else(TimeFormat::default, |shown| shown.format)
}

/// Run `changed` each time the person's choice changes.
pub fn observe(cx: &mut App, changed: impl FnMut(&mut App) + 'static) -> Subscription {
    cx.observe_global::<Shown>(changed)
}

/// Show times in `format` at once, for an app that has just saved it. The subscription confirms it.
pub fn show(format: TimeFormat, cx: &mut App) {
    if cx.has_global::<Shown>() && current(cx) != format {
        cx.global_mut::<Shown>().format = format;
        cx.refresh_windows();
    }
}

/// Take a choice from `updates` for as long as the app runs, and draw every window again when it
/// changes. Hold `watch` until then. The last choice stays through an outage.
pub fn install<W: 'static>(watch: W, updates: async_channel::Receiver<TimeFormat>, cx: &mut App) {
    let format = updates.try_recv().unwrap_or_else(|_| current(cx));
    let following = cx.spawn(async move |cx| {
        let _watch = watch;
        while let Ok(next) = updates.recv().await {
            cx.update(|cx| show(next, cx));
        }
    });
    cx.set_global(Shown {
        format,
        _following: following,
    });
}

/// [`install`] a local subscription, opened at once so the first frame is right, or retried on a
/// worker. `start` hands each choice it reads to the sender.
pub fn follow<W: Send + 'static>(
    cx: &mut App,
    mut start: impl FnMut(async_channel::Sender<TimeFormat>) -> Option<W> + Send + 'static,
) {
    let (sender, updates) = async_channel::bounded(1);
    if let Some(watch) = start(sender.clone()) {
        install(watch, updates, cx);
    } else {
        let watch = crate::spelling::subscribe(cx, move || start(sender.clone()));
        install(watch, updates, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn every_change_reaches_the_app_once_and_an_outage_keeps_the_last_choice(cx: &mut gpui::TestAppContext) {
        let (seen, changes) = async_channel::unbounded();
        let (keep, senders) = async_channel::unbounded();
        cx.update(|cx| {
            assert_eq!(current(cx), TimeFormat::TwelveHour);
            follow(cx, move |sender| {
                sender.force_send(TimeFormat::TwentyFourHour).unwrap();
                keep.try_send(sender).unwrap();
                Some(())
            });
            assert_eq!(current(cx), TimeFormat::TwentyFourHour);
            observe(cx, move |cx| seen.try_send(current(cx)).unwrap()).detach();
        });
        let sender = senders.try_recv().unwrap();
        for (next, changed) in [
            (TimeFormat::TwentyFourHour, false),
            (TimeFormat::TwelveHour, true),
            (TimeFormat::TwelveHour, false),
            (TimeFormat::TwentyFourHour, true),
        ] {
            sender.force_send(next).unwrap();
            cx.run_until_parked();
            assert_eq!(changes.try_recv().ok(), changed.then_some(next));
        }
        drop((sender, senders));
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| current(cx)), TimeFormat::TwentyFourHour);
    }

    #[gpui::test]
    fn a_subscription_that_cannot_open_is_tried_again(cx: &mut gpui::TestAppContext) {
        let mut attempts = 0;
        cx.update(|cx| {
            follow(cx, move |sender| {
                attempts += 1;
                (attempts == 3).then(|| sender.force_send(TimeFormat::TwentyFourHour).unwrap())
            });
            assert_eq!(current(cx), TimeFormat::TwelveHour);
        });
        cx.run_until_parked();
        cx.executor().advance_clock(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| current(cx)), TimeFormat::TwentyFourHour);
    }
}
