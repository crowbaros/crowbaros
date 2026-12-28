// SPDX-License-Identifier: MIT
//! The lock screen: when it shows and goes, and the parts it is made of.

mod look;
mod view;

pub(crate) use crowbar_ui::lock_screen::person_label;
pub(crate) use look::{follow_window, prepare};

use crate::{
    compositor,
    model::{
        Model, close_active_popover,
        lock::{CardVisibilityChanged, Session},
    },
    notification_cards, quick_settings,
    ui::{LOCK_LAYER, layer},
    unlock::Answer,
};
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    prelude::*,
    *,
};
use std::{collections::HashSet, time::Duration};
use view::LockScreen;

const TRY_AGAIN: Duration = Duration::from_secs(2);

/// Whether a snapshot puts the lock screen up or takes it down.
pub(crate) fn lock_screen_changes(snapshot: &compositor::Snapshot, showing: bool) -> bool {
    snapshot.connected && snapshot.locked != showing
}

/// Shows the lock screen on every display, or takes it down.
pub(crate) fn set_lock_screen(model: &Entity<Model>, locked: bool, cx: &mut App) {
    crate::screenshot::lock_pins(locked, cx);
    if !locked {
        if model.update(cx, |m, _| m.lock.take()).is_some() {
            log::info!("SHELL lock open=false");
        }
        follow_displays(model, cx);
        return;
    }
    if model.read(cx).lock.is_some() {
        return;
    }
    model.update(cx, |m, _| {
        m.pending_screenshot = None;
        m.last_region = None;
        m.screenshots.clear();
    });
    crate::screenshot::close_editor(model, cx);
    crate::screenshot::close_notice(model, cx);
    crate::global_quote::close_landing_pill(model, cx);
    close_active_popover(model, cx);
    quick_settings::close_osd(model, cx);
    notification_cards::close_all(model, cx);
    log::info!("SHELL lock open=true");
    let followed = model.clone();
    let displays = cx.observe_displays(move |_, cx| follow_displays(&followed, cx));
    let session = cx.new(|cx| Session::new(model.clone(), displays, cx));
    model.update(cx, |m, _| m.lock = Some(session));
    follow_displays(model, cx);
}

fn screens(cx: &App) -> Vec<(DisplayId, WindowHandle<LockScreen>)> {
    cx.windows()
        .into_iter()
        .filter_map(|window| {
            let screen = window.downcast::<LockScreen>()?;
            Some((screen.read(cx).ok()?.display(), screen))
        })
        .collect()
}

fn primary_display(model: &Entity<Model>, cx: &mut App) -> Option<DisplayId> {
    let bar = model.read(cx).bar;
    let under_bar = bar.and_then(|bar| bar.update(cx, |_, window, cx| window.display(cx)).ok().flatten());
    under_bar
        .filter(|display| cx.find_display(display.id()).is_some())
        .or_else(|| cx.displays().into_iter().min_by_key(|display| u64::from(display.id())))
        .map(|display| display.id())
}

fn sign_in_display(model: &Entity<Model>, cx: &mut App) -> Option<DisplayId> {
    let session = model.read(cx).lock.as_ref();
    session
        .and_then(|session| session.read(cx).display())
        .or_else(|| primary_display(model, cx))
}

fn follow_displays(model: &Entity<Model>, cx: &mut App) {
    cover_displays(model, cx);
    cover_the_rest_later(model, cx);
    leave_if_nothing_is_kept(model, cx);
}

fn cover_the_rest_later(model: &Entity<Model>, cx: &mut App) {
    let shown: HashSet<_> = screens(cx).into_iter().map(|(display, _)| display).collect();
    let covered = cx.displays().iter().all(|display| shown.contains(&display.id()));
    let Some(session) = model.read(cx).lock.as_ref().filter(|_| !covered) else {
        return;
    };
    if shown.is_empty() && session.read(cx).leaves() {
        model.update(cx, |m, _| m.lock = None);
        return;
    }
    let (model, session) = (model.clone(), session.clone());
    let locked = session.entity_id();
    let again = cx.spawn(async move |cx| {
        cx.background_executor().timer(TRY_AGAIN).await;
        cx.update(|cx| {
            if model.read(cx).lock.as_ref().map(Entity::entity_id) == Some(locked) {
                follow_displays(&model, cx);
            }
        });
    });
    session.update(cx, |session, _| session.tries_again(again));
}

fn leave_if_nothing_is_kept(model: &Entity<Model>, cx: &mut App) {
    let session = model.read(cx).lock.as_ref();
    if cx.displays().is_empty() && session.is_some_and(|session| session.read(cx).leaves_nothing_behind()) {
        model.update(cx, |m, _| m.lock = None);
    }
}

fn cover_displays(model: &Entity<Model>, cx: &mut App) {
    let session = model.read(cx).lock.clone();
    let mut bare: HashSet<_> = cx.displays().into_iter().map(|display| display.id()).collect();
    let sign_in = sign_in_display(model, cx)
        .filter(|display| bare.contains(display))
        .or_else(|| primary_display(model, cx));
    for (display, screen) in screens(cx) {
        if session.is_none() || !bare.remove(&display) {
            let _ = screen.update(cx, |_, window, _| window.remove_window());
        }
    }
    let Some(session) = session else { return };
    prepare(model, cx);
    let mut bare: Vec<_> = bare.into_iter().collect();
    bare.sort_by_key(|display| Some(*display) != sign_in);
    for display in bare {
        if let Err(error) = open_screen(model, &session, display, sign_in == Some(display), cx) {
            log::error!("Opening the lock screen on {display:?}: {error}");
        }
    }
    let shown: Vec<_> = screens(cx).into_iter().map(|(display, _)| display).collect();
    let sign_in = sign_in.filter(|display| shown.contains(display));
    show_sign_in(model, sign_in.or_else(|| shown.first().copied()), cx);
}

fn keyboard(signs_in: bool) -> KeyboardInteractivity {
    if signs_in {
        KeyboardInteractivity::Exclusive
    } else {
        KeyboardInteractivity::None
    }
}

fn open_screen(
    model: &Entity<Model>,
    session: &Entity<Session>,
    display: DisplayId,
    signs_in: bool,
    cx: &mut App,
) -> Result<()> {
    let options = WindowOptions {
        display_id: Some(display),
        focus: signs_in,
        ..layer(
            LOCK_LAYER,
            Layer::Overlay,
            Anchor::all(),
            0.,
            0.,
            Some(-1.),
            keyboard(signs_in),
        )
    };
    let (model, session) = (model.clone(), session.clone());
    cx.open_window(options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        if signs_in {
            let caps_lock = window.capslock().on;
            session.update(cx, |session, cx| session.caps_lock_is(caps_lock, cx));
        }
        let target = session.downgrade();
        window.on_modifier_press(cx, move |cx| {
            let _ = target.update(cx, Session::modifier_pressed);
        });
        window.set_cursor_hidden(session.read(cx).hidden());
        window
            .subscribe(&session, cx, |session, _: &CardVisibilityChanged, window, cx| {
                let hidden = session.read(cx).hidden();
                if !hidden {
                    window.reset_key_composition();
                }
                window.set_cursor_hidden(hidden);
            })
            .detach();
        cx.new(|cx| LockScreen::new(model, session, display, signs_in, focus, cx))
    })?;
    Ok(())
}

fn show_sign_in(model: &Entity<Model>, on: Option<DisplayId>, cx: &mut App) {
    let Some(session) = model.read(cx).lock.clone() else {
        return;
    };
    session.update(cx, |session, cx| session.show_on(on, cx));
    let mut screens = screens(cx);
    screens.sort_by_key(|(display, _)| Some(*display) != on);
    for (display, screen) in screens {
        let signs_in = Some(display) == on;
        let _ = screen.update(cx, |screen, window, cx| {
            window.set_layer_keyboard_interactivity(keyboard(signs_in));
            screen.show_sign_in(signs_in, cx);
        });
    }
}

fn clicked(model: &Entity<Model>, display: DisplayId, cx: &mut App) {
    let elsewhere = sign_in_display(model, cx) != Some(display);
    if elsewhere && screens(cx).iter().any(|(shown, _)| *shown == display) {
        show_sign_in(model, Some(display), cx);
    }
}

pub(crate) fn answered(model: &Entity<Model>, answer: Answer, cx: &mut App) {
    let session = model.read(cx).lock.clone();
    if let Some(session) = session.filter(|session| session.entity_id() == answer.asked_by) {
        session.update(cx, |session, cx| session.answered(answer.result, cx));
        leave_if_nothing_is_kept(model, cx);
    }
}

pub(crate) fn once_nothing_is_lost(model: &Entity<Model>, then: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    let Some(session) = model.read(cx).lock.clone() else {
        then(cx);
        return;
    };
    cx.observe_release(&session, |_, cx| then(cx)).detach();
    session.update(cx, |session, _| session.leave());
    leave_if_nothing_is_kept(model, cx);
}

#[cfg(test)]
pub(crate) fn sign_in_screen(model: &Entity<Model>, cx: &mut App) -> Option<WindowHandle<LockScreen>> {
    let on = model.read(cx).lock.as_ref()?.read(cx).display()?;
    let shown = screens(cx).into_iter().find(|(display, _)| *display == on);
    shown.map(|(_, screen)| screen)
}

#[cfg(test)]
mod displays_tests;

#[cfg(test)]
mod layout_tests;

#[cfg(test)]
mod look_tests;

#[cfg(test)]
mod tests {
    use super::lock_screen_changes;
    use crate::compositor;

    #[test]
    fn a_snapshot_that_did_not_reach_the_compositor_leaves_the_lock_screen_alone() {
        let failed = compositor::Snapshot::default();
        assert!(!lock_screen_changes(&failed, true));
        assert!(!lock_screen_changes(&failed, false));

        let unlocked = compositor::Snapshot {
            connected: true,
            ..Default::default()
        };
        assert!(lock_screen_changes(&unlocked, true));
        let locked = compositor::Snapshot {
            connected: true,
            locked: true,
            ..Default::default()
        };
        assert!(lock_screen_changes(&locked, false));
        assert!(!lock_screen_changes(&locked, true));
    }
}
