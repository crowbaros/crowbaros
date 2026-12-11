// SPDX-License-Identifier: MIT
//! What is done with the apps in the dock: keeping it up to date, pinning
//! and moving an app, and starting, focusing, or quitting one.

use gpui::{App, Entity};

use super::Model;
use crate::dock;

/// How long an app started from the dock pulses while no window comes.
pub(crate) const LAUNCH_PULSE: std::time::Duration = std::time::Duration::from_secs(12);

/// Brings the dock up to date with the apps installed and the windows open,
/// and ends the pulse of each app whose window came.
pub(crate) fn reconcile_dock(m: &mut Model) -> bool {
    let changed = m.dock.reconcile(&m.apps, &m.snapshot.clients);
    let (pins, apps, snapshot) = (&m.dock.pins, &m.apps, &m.snapshot);
    let before = m.dock_launching.len();
    m.dock_launching.retain(|id, (at, count)| {
        at.elapsed() < LAUNCH_PULSE && dock::windows_of(pins, apps, id, snapshot).len() <= *count
    });
    changed || before != m.dock_launching.len()
}

fn change_dock(model: &Entity<Model>, cx: &mut App, change: impl FnOnce(&mut dock::Dock) -> bool) {
    let changed = model.update(cx, |m, _| {
        if !change(&mut m.dock) {
            return false;
        }
        reconcile_dock(m);
        m.dock_keeper.keep(&m.dock.pins);
        log::info!("SHELL dock pins={}", m.dock.pins.join(","));
        true
    });
    if changed {
        cx.refresh_windows();
    }
}

/// Keeps an app in the dock, after its last pin.
pub(crate) fn pin_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    change_dock(model, cx, |dock| dock.pin(id));
}

/// No longer keeps an app in the dock.
pub(crate) fn unpin_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    change_dock(model, cx, |dock| dock.unpin(id));
}

/// Moves an app to another slot and pins it there.
pub(crate) fn move_app(model: &Entity<Model>, id: &str, to: usize, cx: &mut App) {
    change_dock(model, cx, |dock| dock.move_to(id, to));
}

/// Starts a new window of an app, and has it pulse in the dock until the
/// window comes.
pub(crate) fn launch_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    model.update(cx, |m, _| {
        let Some(app) = m.apps.iter().find(|a| a.id == id) else {
            return;
        };
        let count = dock::windows_of(&m.dock.pins, &m.apps, id, &m.snapshot).len();
        log::info!("SHELL dock launch app={id}");
        m.launcher_client
            .launch(app.path.clone(), m.compositor.clone(), m.tx.carrying());
        m.dock_launching
            .insert(id.to_string(), (std::time::Instant::now(), count));
    });
    cx.refresh_windows();
}

/// A click on an app: brings one of its windows forward, the next one each
/// click, or starts it when it has none.
pub(crate) fn activate_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    let m = model.read(cx);
    match dock::window_to_focus(&m.dock.pins, &m.apps, id, &m.snapshot) {
        Some(address) => m.compositor.focus_window(address),
        None => launch_app(model, id, cx),
    }
}

/// Asks each of an app's windows to close.
pub(crate) fn quit_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    let m = model.read(cx);
    let windows: Vec<String> = dock::windows_of(&m.dock.pins, &m.apps, id, &m.snapshot)
        .into_iter()
        .map(|client| client.address.clone())
        .collect();
    log::info!("SHELL dock quit app={id} windows={}", windows.len());
    m.compositor.close_windows(windows);
}

/// Focuses (and restores if minimized) a single window by address.
pub(crate) fn focus_window(model: &Entity<Model>, address: &str, cx: &mut App) {
    log::info!("SHELL dock focus window={address}");
    model.read(cx).compositor.focus_window(address.to_string());
}

/// Minimizes a single window by address.
pub(crate) fn minimize_window(model: &Entity<Model>, address: &str, cx: &mut App) {
    log::info!("SHELL dock minimize window={address}");
    model.read(cx).compositor.minimize_window(address.to_string());
}

/// Asks a single window to close by address.
pub(crate) fn close_window(model: &Entity<Model>, address: &str, cx: &mut App) {
    log::info!("SHELL dock close window={address}");
    model.read(cx).compositor.close_windows(vec![address.to_string()]);
}
