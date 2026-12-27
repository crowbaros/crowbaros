// SPDX-License-Identifier: MIT
//! The lock screen: when it shows and goes, and the parts it is made of.

mod look;
mod person;
mod session;
mod view;

pub(crate) use look::{follow_artwork, prepare};
pub(crate) use person::person_label;

use crate::{
    compositor,
    model::{Model, close_active_popover},
    notification_cards, quick_settings,
    ui::{LOCK_LAYER, layer},
};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use session::Session;
use view::LockScreen;

/// Whether a snapshot puts the lock screen up or takes it down.
pub(crate) fn lock_screen_changes(snapshot: &compositor::Snapshot, showing: bool) -> bool {
    snapshot.connected && snapshot.locked != showing
}

/// Shows the lock screen over every display, or takes it down.
pub(crate) fn set_lock_screen(model: &Entity<Model>, locked: bool, cx: &mut App) {
    crate::screenshot::lock_pins(locked, cx);
    if !locked {
        if let Some(w) = model.update(cx, |m, _| m.lock.take()) {
            log::info!("SHELL lock open=false");
            let _ = w.update(cx, |_, w, _| w.remove_window());
        }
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
    let screen = model.clone();
    let result = cx.open_window(
        layer(
            LOCK_LAYER,
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            let session = cx.new(|_| Session::new(screen.clone()));
            cx.new(|cx| LockScreen::new(screen, session, focus, cx))
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| m.lock = Some(w.into()));
            prepare(model, cx);
        }
        Err(e) => log::error!("Opening the lock screen: {e}"),
    }
}

/// Tells the lock screen what the unlock helper said to the password.
pub(crate) fn answered(model: &Entity<Model>, result: Result<(), String>, cx: &mut App) {
    if let Some(w) = model.read(cx).lock.and_then(|w| w.downcast::<LockScreen>()) {
        let _ = w.update(cx, |screen, _, cx| screen.answered(result, cx));
    }
}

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
