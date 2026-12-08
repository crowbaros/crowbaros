// SPDX-License-Identifier: MIT
use gpui::{layer_shell::Anchor, layer_shell::*, *};

use crate::{
    agent::{self, AgentEffect, AgentIntent, fullscreen_mark_overlay_output},
    compositor, drawer_place,
    model::{Model, agent_surface_moved, close_active_popover},
    ui::{AGENT_LAYER, MARK_LAYER, layer, with_margin},
};

/// Opens, moves, or removes the floating fullscreen mark overlay to match
/// whether a fullscreen window is covering the bar while the mark is active.
pub(crate) fn sync_mark_overlay(model: &Entity<Model>, cx: &mut App) -> bool {
    let (want_output, existing_output, mark) = {
        let m = model.read(cx);
        // A popped-out window does not cover a fullscreen window like the drawer, so keep showing the mark.
        let drawer_shows = m.agent_window.is_some() && !m.drawer_place.popped;
        let effective_mark = if m.agent.state().take_highlight && m.agent.state().mark == agent::Mark::Idle {
            agent::Mark::Looking
        } else {
            m.agent.state().mark
        };
        let want =
            fullscreen_mark_overlay_output(effective_mark, m.agent.state().root_sign(), &m.snapshot, drawer_shows);
        let existing = m.mark_overlay.as_ref().map(|(_, out)| out.clone());
        (want, existing, effective_mark)
    };
    let mut overlay_changed = false;
    if want_output != existing_output {
        if let Some((w, _)) = model.update(cx, |m, _| m.mark_overlay.take()) {
            log::info!("SHELL agent-mark overlay=false state={}", mark.label());
            let _ = w.update(cx, |_, w, _| w.remove_window());
            overlay_changed = true;
        }
        if let Some(target_output) = want_output {
            let overlay_model = model.clone();
            match cx.open_window(
                with_margin(
                    layer(
                        MARK_LAYER,
                        Layer::Overlay,
                        Anchor::TOP | Anchor::RIGHT,
                        super::MARK_OVERLAY_WIDTH,
                        28.,
                        Some(-1.),
                        KeyboardInteractivity::None,
                    ),
                    (px(8.), px(12.), px(0.), px(0.)),
                ),
                move |_, cx| cx.new(|_| super::MarkOverlay { model: overlay_model }),
            ) {
                Ok(w) => {
                    log::info!(
                        "SHELL agent-mark overlay=true output={} state={}",
                        target_output,
                        mark.label()
                    );
                    model.update(cx, |m, _| m.mark_overlay = Some((w.into(), target_output)));
                    overlay_changed = true;
                }
                Err(e) => log::error!("Opening the Agent mark overlay: {e}"),
            }
        }
    }
    super::sync_agent_view(model, cx);
    overlay_changed
}

/// The Agent's surface, while it is up.
pub(crate) fn agent_window(model: &Model) -> Option<WindowHandle<super::AgentSurface>> {
    model.agent_window.and_then(|window| window.downcast())
}

/// Reconciles an optional drawer window slot against a liveness probe and
/// delivers `AgentIntent::DrawerClosed` when the tracked window vanished
/// externally. Returns `None` when no external close occurred.
pub(super) fn reconcile_drawer_window_slot<W: Copy>(
    slot: &mut Option<W>,
    controller: &mut agent::AgentController,
    is_live: impl FnOnce(W) -> bool,
) -> Option<Vec<AgentEffect>> {
    let w = (*slot)?;
    if is_live(w) {
        return None;
    }
    *slot = None;
    Some(controller.handle_intent(AgentIntent::DrawerClosed))
}

/// Processes one Lever `AgentEvent` against the tracked drawer window slot and
/// `AgentController`: if the tracked drawer window vanished externally, closes
/// it first so the Lever event never runs `reconcile_ui` against a gone drawer.
pub(super) fn process_agent_event_slot<W: Copy>(
    slot: &mut Option<W>,
    controller: &mut agent::AgentController,
    is_live: impl FnOnce(W) -> bool,
    event: agent::AgentEvent,
) -> (bool, Vec<AgentEffect>) {
    let external_close = reconcile_drawer_window_slot(slot, controller, is_live);
    let closed_externally = external_close.is_some();
    let mut effects = external_close.unwrap_or_default();
    effects.extend(controller.handle_event(event));
    (closed_externally, effects)
}

/// Checks whether the tracked drawer window is still live in GPUI. If the
/// compositor closed it externally (for example, when removing its display),
/// clears the stale handle and runs `AgentIntent::DrawerClosed` so subsequent
/// Lever events never treat a vanished drawer as open. Returns `true` when
/// windows should be refreshed.
pub(crate) fn reconcile_drawer_window(model: &Entity<Model>, cx: &mut App) -> bool {
    let Some(w) = agent_window(model.read(cx)) else {
        return false;
    };
    let live = w.update(cx, |_, _, _| ()).is_ok();
    let Some(effects) = model.update(cx, |m, _| {
        reconcile_drawer_window_slot(&mut m.agent_window, &mut m.agent, |_| live)
    }) else {
        return false;
    };
    log::info!("SHELL agent-surface up=false reason=external-close");
    super::apply_effects_from_app(model, effects, cx)
}

/// Reconciles external drawer closure (if any) and processes one Lever
/// `AgentEvent`, applying its emitted effects. Returns `true` when windows
/// should be refreshed.
pub(crate) fn handle_agent_event(model: &Entity<Model>, agent_event: agent::AgentEvent, cx: &mut App) -> bool {
    let live = agent_window(model.read(cx)).is_some_and(|w| w.update(cx, |_, _, _| ()).is_ok());
    let (closed_externally, effects) = model.update(cx, |m, _| {
        process_agent_event_slot(&mut m.agent_window, &mut m.agent, |_| live, agent_event)
    });
    if closed_externally {
        log::info!("SHELL agent-surface up=false reason=external-close");
    }
    super::apply_effects_from_app(model, effects, cx)
}

/// The Agent's surface as a window of its own: an ordinary window the
/// compositor lays out with the person's others.
fn agent_window_options() -> WindowOptions {
    let (width, height) = drawer_place::WINDOW_SIZE;
    let (min_width, min_height) = drawer_place::WINDOW_MIN;
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some("Agent".into()),
            ..Default::default()
        }),
        app_id: Some(agent::WINDOW_APP_ID.into()),
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(width), px(height)),
        ))),
        window_min_size: Some(size(px(min_width), px(min_height))),
        // Override GPUI's 30fps default for unfocused/low-power windows.
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        thermal_frame_interval: None,
        ..Default::default()
    }
}

/// Brings the Agent's surface up, and asks the compositor to give it the
/// keyboard: the drawer on the display the gesture named, at the width the
/// person last gave it or a third of the display, or the window if the
/// person popped the surface out.
pub(super) fn show_agent_surface(model: &Entity<Model>, summon: &compositor::Summon, cx: &mut App) {
    let place = {
        let keeper = model.read(cx).drawer_place_keeper.clone();
        if !keeper.is_saving()
            && let Some(latest) = keeper.try_read()
        {
            model.update(cx, |m, _| m.drawer_place = latest);
        }
        model.read(cx).drawer_place
    };
    let surface = model.clone();
    let output = summon.output.clone();
    let display_width = summon.width;
    let result = if place.popped {
        log::info!("SHELL agent-surface up=true window=true");
        cx.open_window(agent_window_options(), move |_, cx| {
            cx.new(|cx| super::AgentSurface::new(surface, output, 0., display_width, true, cx))
        })
    } else {
        let width = drawer_place::drawer_width(display_width, place.fraction);
        log::info!("SHELL agent-surface up=true output={} width={width}", summon.output);
        let left = (display_width - width).max(0.);
        cx.open_window(
            layer(
                AGENT_LAYER,
                Layer::Overlay,
                Anchor::TOP | Anchor::BOTTOM | Anchor::RIGHT,
                width,
                0.,
                Some(-1.),
                KeyboardInteractivity::OnDemand,
            ),
            move |_, cx| cx.new(|cx| super::AgentSurface::new(surface, output, left, display_width, false, cx)),
        )
    };
    match result {
        Ok(w) => {
            let effects = model.update(cx, |m, _| {
                m.agent_window = Some(w.into());
                m.agent.handle_intent(AgentIntent::DrawerOpened)
            });
            if super::apply_effects_from_app(model, effects, cx) {
                cx.refresh_windows();
            }
        }
        Err(e) => log::error!("Summoning the Agent's surface: {e}"),
    }
}

/// Polls `~/.config/crowbaros/drawer.json` (via the launcher service) on a
/// background thread so changes saved from Lever Settings apply to the Agent's
/// surface without blocking the shell's UI thread or restarting the shell.
/// Skips polling while a local save or an earlier poll is already in flight.
pub(crate) fn spawn_sync_external_drawer_place(model: &Entity<Model>, cx: &mut App) {
    use std::sync::atomic::Ordering;

    let (keeper, polling) = {
        let m = model.read(cx);
        (m.drawer_place_keeper.clone(), m.drawer_place_polling.clone())
    };
    if matches!(keeper, drawer_place::Keeper::Nowhere) || keeper.is_saving() {
        return;
    }
    if polling
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let start_gen = keeper.save_generation();
    let model = model.clone();
    cx.spawn(async move |cx| {
        let latest = cx.background_executor().spawn(async move { keeper.try_read() }).await;
        polling.store(false, Ordering::Release);
        let Some(latest) = latest else {
            return;
        };
        cx.update(|cx| {
            let (is_saving, current_gen, current, window, project_form_open) = {
                let m = model.read(cx);
                (
                    m.drawer_place_keeper.is_saving(),
                    m.drawer_place_keeper.save_generation(),
                    m.drawer_place,
                    agent_window(m),
                    m.agent.project_form_open(),
                )
            };
            if is_saving || current_gen != start_gen || latest == current {
                return;
            }
            if let Some(handle) = window {
                let dragging = handle
                    .read_with(cx, |surface, _| surface.resize_grab.is_some())
                    .unwrap_or(false);
                if dragging {
                    return;
                }
                if latest.popped != current.popped {
                    // Leave drawer_place unchanged while project form is open so a later poll applies the pop/dock transition.
                    if project_form_open {
                        return;
                    }
                    model.update(cx, |m, _| m.drawer_place = latest);
                    let _ = handle.update(cx, |surface, w, cx| {
                        surface.move_to_with_persist(latest.popped, false, w, cx);
                    });
                } else {
                    model.update(cx, |m, _| m.drawer_place = latest);
                    if !latest.popped {
                        let _ = handle.update(cx, |surface, w, cx| {
                            let width = drawer_place::drawer_width(surface.display_width, latest.fraction);
                            let viewport = w.viewport_size();
                            if (width - f32::from(viewport.width)).abs() >= 0.5 {
                                w.resize(size(px(width), viewport.height));
                            }
                            surface.left = (surface.display_width - width).max(0.);
                            cx.notify();
                        });
                        agent_surface_moved(&model, cx);
                        cx.refresh_windows();
                    }
                }
            } else {
                model.update(cx, |m, _| m.drawer_place = latest);
            }
        });
    })
    .detach();
}

/// The summon gesture: closes any active exclusive shell popover (so it cannot
/// retain keyboard focus over the Agent's surface), reconciles any external
/// compositor close of the drawer window, then brings the surface up, takes the
/// keyboard back, or puts it away.
/// Puts the drawer away, as Fulcrum asks when a window opens too wide for
/// the room beside it. A surface popped out into a window covers nothing,
/// and stays.
pub(crate) fn put_drawer_away(model: &Entity<Model>, cx: &mut App) {
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let m = model.read(cx);
    let Some(w) = agent_window(m).filter(|_| !m.drawer_place.popped) else {
        return;
    };
    log::info!("SHELL agent-surface put-away source=compositor");
    let _ = w.update(cx, super::AgentSurface::put_away);
}

pub(crate) fn summoned(model: &Entity<Model>, summon: compositor::Summon, cx: &mut App) {
    close_active_popover(model, cx);
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let agent = agent_window(model.read(cx));
    let up = agent.is_some();
    match super::gesture_does(up, summon.keyboard) {
        super::Gesture::Show => show_agent_surface(model, &summon, cx),
        super::Gesture::TakeKeyboard => {
            log::info!("SHELL agent-surface keyboard=true");
            if let Some(w) = agent {
                let _ = w.update(cx, |view, _, _| {
                    if view.output == summon.output {
                        view.display_width = summon.width;
                    }
                });
            }
            let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::TakeKeyboard));
            if super::apply_effects_from_app(model, effects, cx) {
                cx.refresh_windows();
            }
        }
        super::Gesture::PutAway => {
            if let Some(w) = agent {
                let _ = w.update(cx, super::AgentSurface::put_away);
            }
        }
    }
}
