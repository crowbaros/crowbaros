// SPDX-License-Identifier: MIT
use gpui::{layer_shell::Anchor, layer_shell::*, *};

use super::effects::{agent_window, apply_effects_from_app};
use crate::{
    agent::{self, AgentEffect, AgentIntent},
    compositor, drawer_place,
    model::{Model, close_active_popover},
    ui::{AGENT_LAYER, layer},
};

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
    apply_effects_from_app(model, effects, cx)
}

fn on_surface(
    model: &Entity<Model>,
    cx: &mut App,
    update: impl FnOnce(&mut super::AgentSurface, &mut Window, &mut Context<super::AgentSurface>),
) {
    if let Some(window) = agent_window(model.read(cx)) {
        let _ = window.update(cx, update);
    }
}

pub(crate) fn recheck_workspace_previews(model: &Entity<Model>, cx: &mut App) {
    on_surface(model, cx, super::AgentSurface::recheck_workspace_previews);
}

pub(crate) fn project_actions_changed(model: &Entity<Model>, cx: &mut App) {
    model.update(cx, |m, _| m.tidy_action_runs());
    on_surface(model, cx, |_, _, cx| cx.notify());
}

/// Reconciles external drawer closure (if any) and processes one Lever
/// `AgentEvent`, applying its emitted effects. Returns `true` when windows
/// should be refreshed.
pub(crate) fn handle_agent_event(model: &Entity<Model>, agent_event: agent::AgentEvent, cx: &mut App) -> bool {
    let reconnect = matches!(agent_event, agent::AgentEvent::Connected { .. });
    let agent_event = match agent_event {
        agent::AgentEvent::ActivityReport { request, report } => {
            on_surface(model, cx, |surface, window, cx| {
                surface.receive_machine_activity(request, report, window, cx);
            });
            return false;
        }
        agent::AgentEvent::Attachment { id, data_base64, .. } => {
            on_surface(model, cx, |surface, window, cx| {
                surface.deliver_lightbox_attachment(&id, data_base64, window, cx);
            });
            return false;
        }
        agent::AgentEvent::ProjectScript(run) => {
            let changed = model.update(cx, |m, _| m.scripts.observe(*run));
            project_actions_changed(model, cx);
            return changed;
        }
        agent::AgentEvent::ViewedImage(reply) => {
            on_surface(model, cx, |surface, window, cx| {
                surface.deliver_viewed_image(reply, window, cx);
            });
            return false;
        }
        agent::AgentEvent::ViewedImageLaunch { started, status, .. } => {
            on_surface(model, cx, |surface, _, cx| {
                surface.deliver_viewed_launch(started, status, cx);
            });
            return false;
        }
        event => event,
    };
    match &agent_event {
        agent::AgentEvent::Error { message, .. } => {
            on_surface(model, cx, |surface, window, cx| {
                surface.fail_lightbox_attachment(message, window, cx);
            });
        }
        agent::AgentEvent::Disconnected => {
            on_surface(model, cx, |surface, window, cx| {
                surface.remember_place(Some(window), cx);
                surface.disconnect_machine_activity(cx);
                surface.clear_workspace_previews(Some(window), cx);
                surface.fail_lightbox_attachment("The Agent is not reachable right now.", window, cx);
            });
        }
        _ => {}
    }
    let assignment_changed = matches!(
        &agent_event,
        agent::AgentEvent::Task { .. }
            | agent::AgentEvent::TaskParent { .. }
            | agent::AgentEvent::Threads { .. }
            | agent::AgentEvent::ThreadChanges { .. }
            | agent::AgentEvent::ThreadUpdated { .. }
            | agent::AgentEvent::ThreadFinished { .. }
            | agent::AgentEvent::Lifecycle { .. }
            | agent::AgentEvent::Connected { .. }
            | agent::AgentEvent::Recovered(_)
            | agent::AgentEvent::Resumed(_)
    );
    let live = agent_window(model.read(cx)).is_some_and(|w| w.update(cx, |_, _, _| ()).is_ok());
    let (closed_externally, effects) = model.update(cx, |m, _| {
        process_agent_event_slot(&mut m.agent_window, &mut m.agent, |_| live, agent_event)
    });
    if closed_externally {
        log::info!("SHELL agent-surface up=false reason=external-close");
    } else if assignment_changed {
        recheck_workspace_previews(model, cx);
    }
    let refresh = apply_effects_from_app(model, effects, cx);
    if reconnect {
        on_surface(model, cx, |surface, _, cx| surface.refresh_machine_activity(cx));
    }
    refresh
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

fn open_drawer(
    model: &Entity<Model>,
    summon: &compositor::Summon,
    display: Option<DisplayId>,
    mapped: bool,
    cx: &mut App,
) -> anyhow::Result<WindowHandle<super::AgentSurface>> {
    let width = drawer_place::drawer_width(summon.width, model.read(cx).drawer_place.fraction);
    if mapped {
        log::info!("SHELL agent-surface up=true output={} width={width}", summon.output);
    }
    let build = |window: &mut Window, cx: &mut Context<super::AgentSurface>| {
        let left = (summon.width - width).max(0.);
        let observers = [
            cx.observe_window_display(window, super::AgentSurface::refit_drawer),
            cx.observe_window_bounds(window, super::AgentSurface::refit_drawer),
        ];
        cx.on_release(move |_, _| drop(observers)).detach();
        super::AgentSurface::follow_activation(window, cx);
        super::AgentSurface::new(model.clone(), summon.output.clone(), left, summon.width, false, cx)
    };
    if mapped
        && let Some((output, kept)) = model.update(cx, |m, _| m.hidden_drawer.take())
        && let Some(handle) = kept.downcast::<super::AgentSurface>()
        && kept
            .update(cx, |_, window, cx| {
                if output != summon.output || display.is_some_and(|id| window.display(cx).is_none_or(|d| d.id() != id))
                {
                    window.remove_window();
                    return false;
                }
                let view = window.replace_root(cx, build);
                window.set_layer_mapped(true);
                view.update(cx, |view, cx| view.resize_drawer(width, window, cx));
                true
            })
            .unwrap_or(false)
    {
        return Ok(handle);
    }
    let mut options = layer(
        AGENT_LAYER,
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::RIGHT,
        width,
        0.,
        Some(-1.),
        KeyboardInteractivity::OnDemand,
    );
    options.display_id = display;
    cx.open_window(options, |window, cx| {
        if !mapped {
            window.set_layer_mapped(false);
        }
        cx.new(|cx| build(window, cx))
    })
}

pub(super) fn keep_layer(model: &Entity<Model>, output: String, window: &mut Window, cx: &mut App) {
    window.set_layer_mapped(false);
    window.blur(cx);
    window.replace_root(cx, |_, _| EmptyView);
    model.update(cx, |m, _| m.hidden_drawer = Some((output, window.window_handle())));
}

pub(crate) fn preload_drawer(model: &Entity<Model>, cx: &mut App) {
    let m = model.read(cx);
    if m.drawer_place.popped || m.agent_window.is_some() || m.hidden_drawer.is_some() || m.agent.drawer_up() {
        return;
    }
    let [output] = m.displays.as_slice() else {
        return;
    };
    let displays = cx.displays();
    let [display] = displays.as_slice() else {
        return;
    };
    let summon = compositor::Summon {
        output: output.clone(),
        width: f32::from(display.bounds().size.width).round(),
        keyboard: false,
    };
    if let Err(e) = open_drawer(model, &summon, Some(display.id()), false, cx)
        .and_then(|w| w.update(cx, |_, window, cx| keep_layer(model, summon.output, window, cx)))
    {
        log::warn!("Preloading the Agent drawer: {e}");
    }
}

/// Brings the Agent's surface up, and asks the compositor to give it the
/// keyboard: the drawer on the display the gesture named, at the width the
/// person last gave it or a third of the display, or the window if the
/// person popped the surface out.
pub(super) fn show_agent_surface(
    model: &Entity<Model>,
    summon: &compositor::Summon,
    display: Option<DisplayId>,
    cx: &mut App,
) {
    let place = model.read(cx).drawer_place;
    let surface = model.clone();
    let output = summon.output.clone();
    let display_width = summon.width;
    let result = if place.popped {
        log::info!("SHELL agent-surface up=true window=true");
        cx.open_window(agent_window_options(), move |window, cx| {
            let entity = cx.new(|cx| {
                super::AgentSurface::follow_activation(window, cx);
                super::AgentSurface::new(surface, output, 0., display_width, true, cx)
            });
            let weak = entity.downgrade();
            let closed = std::cell::Cell::new(false);
            window.on_window_should_close(cx, move |window, cx| {
                if !closed.replace(true) {
                    let _ = weak.update(cx, |this, cx| {
                        if this.model.read(cx).agent_window == Some(window.window_handle()) {
                            this.prepare_put_away(window, cx);
                        }
                    });
                    cx.refresh_windows();
                }
                true
            });
            entity
        })
    } else {
        open_drawer(model, summon, display, true, cx)
    };
    match result {
        Ok(w) => {
            let effects = model.update(cx, |m, _| {
                m.agent_window = Some(w.into());
                m.agent.handle_intent(AgentIntent::DrawerOpened)
            });
            if apply_effects_from_app(model, effects, cx) {
                cx.refresh_windows();
            }
        }
        Err(e) => log::error!("Summoning the Agent's surface: {e}"),
    }
    spawn_sync_external_drawer_place(model, cx);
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
        let Some((latest, columns)) = latest else {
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
            if is_saving || current_gen != start_gen {
                return;
            }
            let columns_changed = model.read(cx).drawer_columns != columns;
            if latest == current && !columns_changed {
                return;
            }
            if window.is_some_and(|handle| {
                handle
                    .read_with(cx, |surface, _| surface.resize_grab.is_some())
                    .unwrap_or(false)
            }) {
                return;
            }
            if columns_changed {
                model.update(cx, |m, _| m.drawer_columns = columns);
                cx.refresh_windows();
            }
            if latest == current {
                return;
            }
            if let Some(handle) = window {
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
                        let _ = handle.update(cx, super::AgentSurface::apply_drawer_place);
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

/// Puts the Agent's surface away whether it is docked or popped out as a window.
pub(crate) fn put_agent_surface_away(model: &Entity<Model>, cx: &mut App) {
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let Some(w) = agent_window(model.read(cx)) else {
        return;
    };
    log::info!("SHELL agent-surface put-away source=shelf-close");
    let _ = w.update(cx, super::AgentSurface::put_away);
}

/// The part of a display that the open drawer leaves clear, which is all to the left of it.
pub(crate) struct RoomBeside {
    pub(crate) output: String,
    /// Where the drawer begins, from the left of its display.
    pub(crate) left: Pixels,
}

/// What the drawer leaves clear of its display, while it is up and not a window of its own.
pub(crate) fn room_beside(model: &Entity<Model>, cx: &App) -> Option<RoomBeside> {
    agent_window(model.read(cx))?.read(cx).ok()?.room_beside()
}

/// Whether the popped-out Agent window is currently minimized in Fulcrum's snapshot.
pub(super) fn agent_window_minimized(clients: &[compositor::Client]) -> bool {
    clients
        .iter()
        .any(|client| client.class == agent::WINDOW_APP_ID && client.minimized)
}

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

/// The summon gesture: closes any active exclusive shell popover (so it cannot
/// retain keyboard focus over the Agent's surface), reconciles any external
/// compositor close of the drawer window, then brings the surface up, takes the
/// keyboard back, or puts it away.
pub(crate) fn summoned(model: &Entity<Model>, summon: compositor::Summon, cx: &mut App) {
    close_active_popover(model, cx);
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let agent = agent_window(model.read(cx));
    let up = agent.is_some();
    match super::gesture_does(up, summon.keyboard) {
        super::Gesture::Show => show_agent_surface(model, &summon, None, cx),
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
            if apply_effects_from_app(model, effects, cx) {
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

/// Opens or toggles the Agent drawer from the top-bar robot icon. When staged
/// quotes are waiting while the drawer is closed, jumps straight to the thread
/// or draft holding those quotes.
pub(crate) fn toggle_from_bar(model: &Entity<Model>, bar_width: f32, display: Option<DisplayId>, cx: &mut App) {
    close_active_popover(model, cx);
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let (agent, target, output, minimized) = {
        let m = model.read(cx);
        let output = m.displays.first().cloned().unwrap_or_default();
        let minimized = agent_window_minimized(&m.snapshot.clients);
        (agent_window(m), m.agent.primary_quoted_target(), output, minimized)
    };
    if let Some(w) = agent {
        if minimized {
            log::info!("SHELL agent-surface restore source=bar");
            let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::TakeKeyboard));
            if apply_effects_from_app(model, effects, cx) {
                cx.refresh_windows();
            }
            return;
        }
        let _ = w.update(cx, super::AgentSurface::put_away);
        return;
    }
    let width = if bar_width > 0. { bar_width } else { 1280. };
    open_to_target(model, target, output, width, display, cx);
}

fn launcher_display(m: &Model, launcher: &Window, cx: &App) -> (String, f32, Option<DisplayId>) {
    let output = crate::quick_settings::target_output(&m.quick_status, None, launcher, cx)
        .map(|o| o.name.clone())
        .or_else(|| m.displays.first().cloned())
        .unwrap_or_default();
    let width = launcher.viewport_size().width.into();
    let display = launcher.display(cx).map(|d| d.id());
    (output, width, display)
}

pub(crate) fn open_activity_from_launcher(
    model: &Entity<Model>,
    revision: u64,
    launcher: &Window,
    cx: &mut App,
) -> bool {
    let m = model.read(cx);
    let mark = m.agent.state().mark();
    if !matches!(mark, agent::Mark::Working | agent::Mark::Waiting)
        || revision != m.agent.mark_revision()
        || !m.agent.can_open_from_launcher()
    {
        return false;
    }
    let (output, width, display) = launcher_display(m, launcher, cx);
    let Some(visit) = super::mark_visit(model, mark, cx) else {
        return false;
    };
    open_on_display(model, output, width, display, cx, visit)
}

pub(crate) fn open_from_launcher(
    model: &Entity<Model>,
    action: agent::ThreadAction,
    launcher: &Window,
    cx: &mut App,
) -> bool {
    let (output, width, display) = launcher_display(model.read(cx), launcher, cx);
    if let agent::ThreadAction::Open(key) = action {
        return open_target_on_display(model, Some(key), output, width, display, cx);
    }
    open_on_display(model, output, width, display, cx, |surface, window, cx| {
        surface.action(action, window, cx);
    })
}

pub(crate) fn open_from_app(model: &Entity<Model>, action: agent::ThreadAction, cx: &mut App) -> bool {
    let m = model.read(cx);
    let active = Some(&m.snapshot.active.output).filter(|output| !output.is_empty());
    let output = active.or_else(|| m.displays.first()).cloned().unwrap_or_default();
    let width = match cx.displays().as_slice() {
        [only] => f32::from(only.bounds().size.width).round(),
        _ => 0.,
    };
    close_active_popover(model, cx);
    if let agent::ThreadAction::Open(key) = action {
        return open_target_on_display(model, Some(key), output, width, None, cx);
    }
    open_on_display(model, output, width, None, cx, |surface, window, cx| {
        surface.action(action, window, cx);
    })
}

/// Opens (or focuses) the Agent drawer directly onto `target_key` (thread ID or
/// `draft:...` ID), focusing the composer ready to review or send.
pub(crate) fn open_to_target(
    model: &Entity<Model>,
    target_key: Option<String>,
    output: String,
    display_width: f32,
    display: Option<DisplayId>,
    cx: &mut App,
) {
    close_active_popover(model, cx);
    let agent = &model.read(cx).agent;
    if let Some(thread) = target_key.as_deref()
        && let Some(project) = agent.staged_conversation(thread)
        && agent.can_open_desktop_target()
        && (agent.state().list_view() || agent.state().thread() != Some(thread))
    {
        let action = agent::ThreadAction::OpenConversation {
            project: project.into(),
            thread: thread.into(),
        };
        open_on_display(model, output, display_width, display, cx, |surface, window, cx| {
            surface.action(action, window, cx);
        });
        return;
    }
    open_target_on_display(model, target_key, output, display_width, display, cx);
}

fn open_target_on_display(
    model: &Entity<Model>,
    target_key: Option<String>,
    output: String,
    display_width: f32,
    display: Option<DisplayId>,
    cx: &mut App,
) -> bool {
    if target_key.is_some() && !model.read(cx).agent.can_open_desktop_target() {
        return false;
    }
    open_on_display(model, output, display_width, display, cx, |surface, window, cx| {
        let Some(key) = target_key else {
            return;
        };
        let agent = &model.read(cx).agent;
        let state = agent.state();
        let action = if key.starts_with("draft:") {
            Some(agent::ThreadAction::OpenDraft(key))
        } else if state.list_view() || state.thread() != Some(key.as_str()) {
            Some(agent::ThreadAction::Open(key))
        } else if agent.project_form_open() {
            Some(agent::ThreadAction::CancelMakeProject)
        } else {
            None
        };
        if let Some(action) = action {
            surface.action(action, window, cx);
        }
        if model.read(cx).agent.has_staged_quotes() {
            surface.focus_composer(window, cx);
        }
    })
}

pub(super) fn open_at(
    model: &Entity<Model>,
    output: String,
    display_width: f32,
    display: Option<DisplayId>,
    cx: &mut App,
    visit: impl FnOnce(&mut super::AgentSurface, &mut Window, &mut Context<super::AgentSurface>),
) {
    close_active_popover(model, cx);
    open_on_display(model, output, display_width, display, cx, visit);
}

fn open_on_display(
    model: &Entity<Model>,
    output: String,
    display_width: f32,
    display: Option<DisplayId>,
    cx: &mut App,
    visit: impl FnOnce(&mut super::AgentSurface, &mut Window, &mut Context<super::AgentSurface>),
) -> bool {
    if reconcile_drawer_window(model, cx) {
        cx.refresh_windows();
    }
    let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::ThreadCovered(true)));
    apply_effects_from_app(model, effects, cx);
    let already_up = agent_window(model.read(cx)).is_some();
    if !already_up {
        let summon = compositor::Summon {
            output,
            width: if display_width > 0. { display_width } else { 1280. },
            keyboard: false,
        };
        show_agent_surface(model, &summon, display, cx);
    } else {
        let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::TakeKeyboard));
        let _ = apply_effects_from_app(model, effects, cx);
    }
    let choosing = agent_window(model.read(cx)).and_then(|w| {
        w.update(cx, |surface, window, cx| {
            visit(surface, window, cx);
            surface.navigation().choosing_request()
        })
        .ok()
    });
    let effects = model.update(cx, |m, _| {
        m.agent
            .handle_intent(AgentIntent::ThreadCovered(choosing.unwrap_or(false)))
    });
    apply_effects_from_app(model, effects, cx);
    cx.refresh_windows();
    choosing.is_some()
}

/// Routes `Super+Q` pressed while the Agent's surface has focus into the
/// in-drawer Quote popover for the current thread selection.
pub(crate) fn trigger_in_drawer_quote(model: &Entity<Model>, cx: &mut App) {
    if let Some(w) = agent_window(model.read(cx)) {
        let _ = w.update(cx, |surface, window, cx| {
            if surface.has_non_empty_selection() && !surface.has_quote_popover() {
                surface.close_thread_menu(cx);
                surface.open_quote_popover_from_selection(window, cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::show_agent_surface;
    use crate::{
        agent::{AgentController, AgentViewSnapshot},
        compositor::{CompositorClient, Summon},
        drawer_place, events,
        launcher_client::LauncherClient,
        model::{Model, ModelInit},
        unlock::UnlockClient,
    };
    use gpui::AppContext;
    use std::io::ErrorKind;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    };

    struct TempSocketDir(PathBuf);

    impl TempSocketDir {
        fn new(prefix: &str) -> (Self, PathBuf) {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = PathBuf::from("/tmp").join(format!(
                "crowbaros-shell-{prefix}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let socket = dir.join("launcher.sock");
            (Self(dir), socket)
        }
    }

    impl Drop for TempSocketDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[gpui::test]
    fn show_agent_surface_does_no_synchronous_launcher_io(cx: &mut gpui::TestAppContext) {
        let (_dir, socket) = TempSocketDir::new("show-agent");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let (tx, _rx) = events::channel();
        let controller = AgentController::new(false);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        let launcher = LauncherClient::with_socket(socket);
        let model = cx.new(|_| {
            Model::new(ModelInit {
                agent: controller,
                agent_tx: None,
                agent_view,
                tx,
                compositor: CompositorClient::disconnected(),
                launcher_client: launcher,
                unlock_client: UnlockClient::default(),
                notify_link: None,
                agent_surface_moved: |_, _| {},
                person: "crowbar".into(),
            })
        });
        model.update(cx, |m, _| {
            m.drawer_place_keeper = drawer_place::Keeper::for_shell(&m.launcher_client);
        });

        let summon = Summon {
            output: "Virtual-1".into(),
            width: 1280.,
            keyboard: false,
        };
        cx.update(|cx| show_agent_surface(&model, &summon, None, cx));

        assert!(model.read_with(cx, |m, _| m.agent_window.is_some()));
        assert!(matches!(listener.accept(), Err(err) if err.kind() == ErrorKind::WouldBlock));
        assert!(model.read_with(cx, |m, _| m.drawer_place_polling.load(Ordering::Acquire)));
    }

    #[gpui::test]
    fn popped_out_agent_window_closes_cleanly_on_compositor_close_request(cx: &mut gpui::TestAppContext) {
        let (tx, _rx) = events::channel();
        let controller = AgentController::new(false);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        let model = cx.new(|_| {
            Model::new(ModelInit {
                agent: controller,
                agent_tx: None,
                agent_view,
                tx,
                compositor: CompositorClient::disconnected(),
                launcher_client: LauncherClient::default(),
                unlock_client: UnlockClient::default(),
                notify_link: None,
                agent_surface_moved: |_, _| {},
                person: "crowbar".into(),
            })
        });
        model.update(cx, |m, _| m.drawer_place.popped = true);

        let summon = Summon {
            output: "Virtual-1".into(),
            width: 1280.,
            keyboard: false,
        };
        cx.update(|cx| show_agent_surface(&model, &summon, None, cx));
        let handle = model
            .read_with(cx, |m, _| m.agent_window)
            .expect("popped-out Agent window should be open");

        assert!(cx.update_window(handle, |_, _, _| ()).is_ok());
        let mut visual_cx = gpui::VisualTestContext::from_window(handle, cx);
        assert!(visual_cx.simulate_close());
        assert!(model.read_with(&visual_cx, |m, _| m.agent_window.is_none()));
        assert!(visual_cx.simulate_close());
        assert!(model.read_with(&visual_cx, |m, _| m.agent_window.is_none()));
    }
}
