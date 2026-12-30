// SPDX-License-Identifier: MIT
//! CrowbarOS desktop shell bootstrap: CLI flags, IPC wiring, keybindings,
//! persistent layer windows, and the shell event loop.

mod agent;
mod agent_intake;
mod agent_workspaces;
mod appearance;
mod calendar;
mod capture;
mod capture_ui;
mod catalog;
mod channel;
mod chrome;
mod clipboard_picker;
mod composer;
mod composer_attachments;
mod compositor;
mod control_server;
mod dock;
mod drawer;
mod drawer_place;
mod events;
#[cfg(feature = "gallery")]
mod gallery;
mod global_quote;
mod icons;
mod launcher;
mod launcher_client;
mod lock;
mod markdown;
mod model;
mod notification_cards;
mod notifications;
mod picker;
mod picker_history;
mod quick_settings;
mod quick_status;
mod quick_timer;
mod quote_card;
mod quote_intake;
mod record;
mod recorder;
mod result_card;
mod screenshot;
mod symbols;
mod theme;
mod theme_catalog;
mod tokens;
mod ui;
mod unlock;
mod wallpaper;
mod yolo;

use gpui::{layer_shell::Anchor, layer_shell::*, *};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent::{AgentIntent, AgentViewSnapshot};
use compositor::CompositorClient;
use events::Event;
use launcher_client::LauncherClient;
use model::{Model, ModelInit, close_active_popover};
use ui::{Assets, BAR_HEIGHT, ClockDisplay, DOCK_HEIGHT, DOCK_LAYER_HEIGHT, layer};
use unlock::UnlockClient;

fn sync_drawer_palette(model: &Entity<Model>, cx: &mut App) {
    if let Some(w) = drawer::agent_window(model.read(cx)) {
        let _ = w.update(cx, |view, _, cx| view.sync_palette(cx));
    }
}

fn sync_appearance_lock(model: &Entity<Model>, locked: bool, cx: &mut App) {
    if let Some(locks) = cx.try_global::<theme_catalog::LockReporter>() {
        locks.set(locked);
    }
    if locked {
        chrome::finish_transition(model, cx);
        if let Some(drawer) = drawer::agent_window(model.read(cx)) {
            let _ = drawer.update(cx, |view, window, cx| view.clear_workspace_previews(Some(window), cx));
        }
    }
}

/// Handles the shell's events. True if the windows must be drawn again: a
/// snapshot that is the same as the last draws nothing.
fn handle_events(model: &Entity<Model>, incoming: Vec<Event>, cx: &mut App) -> bool {
    let mut refresh = false;
    for e in incoming {
        match e {
            Event::ClipboardChanged => {
                if let Some(w) = model.read(cx).popover::<clipboard_picker::Picker>() {
                    let _ = w.update(cx, |view, w, cx| view.load(false, w, cx));
                }
            }
            Event::Picker(kind) => clipboard_picker::toggle(model.clone(), kind, cx),
            Event::Screenshot => screenshot::start(model, cx),
            Event::EditLastScreenshot => screenshot::edit_last(model, cx),
            Event::RecordScreen => record::toggle(model, cx),
            Event::RecordingMenu => record::toggle_menu(model, cx),
            Event::Recorder(event) => record::heard(model, event, cx),
            Event::WindowBounds(bounds) => record::window_moved(model, bounds, cx),
            Event::DevicesChanged => launcher::refresh_entries(model, cx),
            Event::UpdatesReady(ready) => {
                model.update(cx, |m, _| m.updates_ready = ready);
                launcher::refresh_entries(model, cx);
                refresh = true;
            }
            Event::FontsChanged => crowbar_ui::FontBook::look_again(cx),
            Event::AppearanceSaved => lock::prepare(model, cx),
            Event::YoloSwitch(on) => {
                let m = model.read(cx);
                if m.agent.state().yolo_mode() == on
                    && m.active_popover.is_none()
                    && m.lock.is_none()
                    && !m.snapshot.locked
                {
                    yolo::press_switch(model.clone(), chrome::Bar::shield_center, cx);
                }
            }
            Event::ThemeSwitcher => appearance::toggle_theme_switcher(model.clone(), cx),
            Event::BackgroundSwitcher => appearance::switcher::open_backgrounds(model.clone(), cx),
            Event::AppearanceSettings => {
                close_active_popover(model, cx);
                let (launcher, compositor, tx) = {
                    let m = model.read(cx);
                    (m.launcher_client.clone(), m.compositor.clone(), m.tx.carrying())
                };
                launcher.launch_studio_settings(
                    Some(crowbar_protocol::settings::StudioSettingsPage::Appearance),
                    compositor,
                    tx,
                );
            }
            Event::ResetAppearance => {
                close_active_popover(model, cx);
                let current = model.read(cx);
                let safe = theme_catalog::reset(&current.preferences, current.themes.as_ref());
                let recovery = cx.try_global::<theme_catalog::Recovery>().cloned().unwrap_or_default();
                recovery.request(
                    safe.saved.catalog.active.clone(),
                    current.launcher_client.clone(),
                    cx.try_global::<theme_catalog::LockReporter>().cloned(),
                );
                refresh |= apply_appearance(model, safe, cx);
            }
            Event::Toggle => launcher::toggle(model.clone(), cx),
            opened @ (Event::Terminal | Event::Browser) => {
                close_active_popover(model, cx);
                let (launcher, compositor, tx) = {
                    let m = model.read(cx);
                    (m.launcher_client.clone(), m.compositor.clone(), m.tx.carrying())
                };
                if matches!(opened, Event::Terminal) {
                    launcher.open_terminal(compositor, tx);
                } else {
                    launcher.open_browser(compositor, tx);
                }
            }
            Event::Summon(summon) => {
                drawer::summoned(model, summon, cx);
            }
            Event::Quote(gesture) => {
                global_quote::handle_quote_gesture(model, gesture, cx);
            }
            Event::QuoteIntake(intake) => {
                global_quote::handle_quote_intake(model, intake, cx);
            }
            Event::AgentIntake(intake) => {
                agent_intake::handle(model, &intake, cx);
            }
            Event::MediaKey(key) => quick_settings::handle_media_key(model, key, cx),
            Event::Osd { kind, percent, muted } => quick_settings::show_osd(model, kind, percent, muted, cx),
            Event::Quit => cx.quit(),
            Event::WorkspacePreviewVisibility(number, visible) => {
                if let Some(drawer) = drawer::agent_window(model.read(cx)) {
                    let _ = drawer.update(cx, |view, window, cx| {
                        view.workspace_preview_visibility(number, visible, window, cx);
                    });
                }
            }
            Event::WorkspacePreviewEnded(number) => {
                if let Some(drawer) = drawer::agent_window(model.read(cx)) {
                    let _ = drawer.update(cx, |view, window, cx| {
                        view.end_workspace_preview(number, Some(window), cx);
                    });
                }
            }
            Event::Snapshot(s) => {
                sync_appearance_lock(model, !s.connected || s.locked, cx);
                if drawer::reconcile_drawer_window(model, cx) {
                    refresh = true;
                }
                if model.read(cx).snapshot == s {
                    continue;
                }
                let locked = s.locked;
                let lock_changes = lock::lock_screen_changes(&s, model.read(cx).lock.is_some());
                let effects = model.update(cx, |m, _| {
                    let packed = m.palette().icons.packed;
                    m.window_icons.update(&s.clients, &m.apps, &m.icons, packed);
                    m.update_snapshot(s.clone());
                    model::reconcile_dock(m);
                    let displays = m.displays.clone();
                    m.agent
                        .handle_intent(AgentIntent::DesktopSnapshot { snapshot: s, displays })
                });
                drawer::recheck_workspace_previews(model, cx);
                let _ = drawer::apply_effects_from_app(model, effects, cx);
                launcher::refresh_entries(model, cx);
                if lock_changes {
                    record::lock(model, locked, cx);
                    lock::set_lock_screen(model, locked, cx);
                }
                drawer::sync_mark_overlay(model, cx);
                record::sync(model, cx);
                refresh = true;
            }
            Event::Displays(displays) => {
                if model.read(cx).displays == displays {
                    continue;
                }
                let effects = model.update(cx, |m, _| {
                    m.displays.clone_from(&displays);
                    m.quick_status.display_scale.retain_outputs(&displays);
                    m.agent.handle_intent(AgentIntent::DisplaysChanged(displays))
                });
                if let Some(handle) = model.read(cx).popover::<quick_settings::QuickSettingsPopover>() {
                    let _ = handle.update(cx, |_, _, cx| cx.notify());
                    quick_settings::refresh_display_scales(model, cx);
                }
                if model.read(cx).popover::<launcher::Launcher>().is_some() {
                    launcher::refresh_entries(model, cx);
                    quick_settings::refresh_display_scales(model, cx);
                }
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
                drawer::preload_drawer(model, cx);
                record::displays_changed(model, cx);
            }
            Event::DisplayScale(change) => {
                let (percent, detail) = model.update(cx, |m, _| {
                    m.quick_status
                        .display_scale
                        .update_scale(&change.output, change.scale_120);
                    let multi = m.displays.len() > 1 || m.quick_status.display_scale.outputs.len() > 1;
                    (
                        quick_status::scale_120_to_percent(change.scale_120),
                        multi.then(|| change.output.clone()),
                    )
                });
                if let Some(handle) = model.read(cx).popover::<quick_settings::QuickSettingsPopover>() {
                    let _ = handle.update(cx, |_, _, cx| cx.notify());
                }
                launcher::refresh_entries(model, cx);
                quick_settings::show_osd_with_detail(
                    model,
                    quick_status::OsdKind::DisplayScale,
                    percent,
                    false,
                    detail,
                    cx,
                );
            }
            Event::Lock(locked) => {
                sync_appearance_lock(model, locked, cx);
                drawer::reconcile_drawer_window(model, cx);
                record::lock(model, locked, cx);
                lock::set_lock_screen(model, locked, cx);
                model.update(cx, |m, _| m.snapshot.locked = locked);
                drawer::sync_mark_overlay(model, cx);
                refresh = true;
            }
            Event::Agent(agent_event) => {
                let scripts_changed = matches!(
                    *agent_event,
                    agent::AgentEvent::Projects(..)
                        | agent::AgentEvent::Connected { .. }
                        | agent::AgentEvent::Disconnected
                );
                let mut launcher_changed = matches!(
                    *agent_event,
                    agent::AgentEvent::Projects(..)
                        | agent::AgentEvent::Activity { .. }
                        | agent::AgentEvent::Threads { .. }
                        | agent::AgentEvent::ThreadChanges { .. }
                        | agent::AgentEvent::ThreadUpdated { .. }
                        | agent::AgentEvent::Connected { .. }
                        | agent::AgentEvent::Instances(_)
                        | agent::AgentEvent::Catalog { .. }
                        | agent::AgentEvent::Offer(_)
                        | agent::AgentEvent::Status(_)
                        | agent::AgentEvent::Disconnected
                );
                let offline = matches!(*agent_event, agent::AgentEvent::Disconnected);
                let action_changed = matches!(*agent_event, agent::AgentEvent::ProjectScript(_));
                if drawer::handle_agent_event(model, *agent_event, cx) {
                    refresh = true;
                    launcher_changed |= action_changed;
                }
                if offline {
                    model.update(cx, |m, _| m.scripts.disconnected());
                }
                if scripts_changed {
                    launcher::refresh_scripts(model, true, cx);
                }
                if launcher_changed {
                    launcher::refresh_entries(model, cx);
                }
            }
            Event::AsksWaiting(threads) => {
                let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::AsksWaiting(threads)));
                launcher::refresh_entries(model, cx);
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::RootState(root) => {
                let effects = model.update(cx, |m, _| {
                    m.agent.handle_intent(AgentIntent::RootState {
                        yolo: root.yolo,
                        until: root.until,
                        allowances: root.allowances,
                    })
                });
                launcher::refresh_entries(model, cx);
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::RootAskFailed(message) => {
                let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::RootAskFailed(message)));
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::SharesChanged(shares) => {
                let effects = model.update(cx, |m, _| {
                    m.agent.handle_intent(AgentIntent::SharesState {
                        allowances: shares.allowances,
                        active_uses: shares.active_uses,
                        active_streams: shares.active_streams,
                        stopped: shares.stopped,
                    })
                });
                drawer::recheck_workspace_previews(model, cx);
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::PutAgentAway => drawer::put_drawer_away(model, cx),
            Event::StopAgent => {
                log::info!("SHELL agent-stop source=compositor");
                let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::StopAllFromCompositor));
                drawer::recheck_workspace_previews(model, cx);
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::ShareTake(take) => {
                log::info!("SHELL share-take thread={} kind={}", take.thread, take.kind);
                let (seq, tx, effects) = model.update(cx, |m, _| {
                    m.share_take_seq = m.share_take_seq.wrapping_add(1);
                    let effects = m.agent.handle_intent(AgentIntent::ShareTakeHighlight(true));
                    (m.share_take_seq, m.tx.clone(), effects)
                });
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(1500)).await;
                    let _ = tx.send(Event::ShareTakeHighlightEnded(seq));
                })
                .detach();
            }
            Event::ShareTakeHighlightEnded(seq) => {
                let effects = model.update(cx, |m, _| {
                    if m.share_take_seq == seq {
                        m.agent.handle_intent(AgentIntent::ShareTakeHighlight(false))
                    } else {
                        Vec::new()
                    }
                });
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::SendNotSent {
                thread,
                draft_key,
                message,
            } => {
                let effects = model.update(cx, |m, _| {
                    m.agent.handle_intent(AgentIntent::SendNotSent {
                        thread,
                        draft_key,
                        message,
                    })
                });
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::ShareGrantFailed {
                thread,
                request,
                kind,
                target,
                message,
            } => {
                let effects = model.update(cx, |m, _| {
                    m.agent.handle_intent(AgentIntent::ShareGrantFailed {
                        thread,
                        request,
                        kind,
                        target,
                        message,
                    })
                });
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::Notification(number, message) => notification_cards::receive(model, number, message, cx),
            Event::NotificationsEnded => notification_cards::connection_ended(model, cx),
            Event::Unlock(answer) => lock::answered(model, answer, cx),
            Event::AgentLaunch(result) => {
                if drawer::reconcile_drawer_window(model, cx) {
                    refresh = true;
                }
                match &result {
                    Ok(()) => log::info!("SHELL agent-sign-in launched=true"),
                    Err(error) => log::warn!("SHELL agent-sign-in launched=false error={error}"),
                }
                let effects = model.update(cx, |m, _| {
                    m.agent.handle_intent(AgentIntent::SignInLaunchResult(result))
                });
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::FolderLaunch(request, result) => {
                let effects = model.update(cx, |m, _| {
                    m.agent.handle_intent(AgentIntent::FolderLaunchResult(request, result))
                });
                refresh |= drawer::apply_effects_from_app(model, effects, cx);
            }
            Event::TerminalLaunch(result) => match result {
                Ok(()) => log::info!("SHELL terminal launched=true"),
                Err(error) => log::warn!("SHELL terminal launched=false error={error}"),
            },
            Event::BrowserLaunch(result) => match result {
                Ok(()) => log::info!("SHELL browser launched=true"),
                Err(error) => log::warn!("SHELL browser launched=false error={error}"),
            },
            Event::SettingsLaunch(result) => match result {
                Ok(()) => log::info!("SHELL settings launched=true"),
                Err(error) => log::warn!("SHELL settings launched=false error={error}"),
            },
            Event::Apps(catalog) => {
                let gone = model.update(cx, |m, _| {
                    m.apps = catalog.apps;
                    m.software = catalog.software;
                    model::reconcile_dock(m);
                    let gone = icons::next_icons(&mut m.icons, catalog.icons);
                    let packed = m.palette().icons.packed;
                    m.window_icons.update(&m.snapshot.clients, &m.apps, &m.icons, packed);
                    gone
                });
                for image in gone {
                    cx.drop_image(image, None);
                }
                launcher::refresh_entries(model, cx);
                refresh = true;
            }
            Event::ProjectActionFinished(key, result) => {
                if matches!(result, Err(agent::types::RunFailure::Changed(_))) {
                    launcher::refresh_scripts(model, true, cx);
                }
                model.update(cx, |m, _| m.scripts.finish(key, result));
                drawer::project_actions_changed(model, cx);
                launcher::refresh_entries(model, cx);
            }
            Event::ProjectActionStopFailed(key, message) => {
                model.update(cx, |m, _| m.scripts.stop_failed(key, message));
                drawer::project_actions_changed(model, cx);
            }
            Event::CheckProjectActions => launcher::refresh_scripts(model, false, cx),
            Event::LauncherUsage(usage) => {
                model.update(cx, |m, _| m.launcher_history.restore(usage));
                if let Some(w) = model.read(cx).popover::<launcher::Launcher>() {
                    let _ = w.update(cx, |v, _, cx| v.history_loaded(cx));
                }
            }
            Event::Launch(result) => {
                let result = result.map(|choice| {
                    if let Some(choice) = choice {
                        model.update(cx, |m, _| m.launcher_history.record(choice));
                    }
                });
                if result.is_err() {
                    model.update(cx, |m, _| m.dock_launching.clear());
                }
                if let Some(w) = model.read(cx).popover::<launcher::Launcher>() {
                    match result {
                        Ok(()) if w.read(cx).is_ok_and(|v| v.busy) => close_active_popover(model, cx),
                        Ok(()) => {}
                        Err(error) => {
                            let _ = w.update(cx, |v, _, cx| {
                                v.busy = false;
                                v.error = Some(error);
                                cx.notify();
                            });
                        }
                    }
                } else if let Err(error) = result {
                    launcher::toggle(model.clone(), cx);
                    if let Some(w) = model.read(cx).popover::<launcher::Launcher>() {
                        let _ = w.update(cx, |v, _, cx| {
                            v.error = Some(error);
                            cx.notify();
                        });
                    }
                }
            }
        }
    }
    notification_cards::follow_agent(model, cx);
    refresh
}

fn install_appearance(model: &Entity<Model>, recovery: theme_catalog::Recovery, cx: &mut App) {
    cx.set_global(recovery);
    cx.subscribe(model, |model, _: &model::motion::ReturnToSaved, cx| {
        let installed = model.read(cx);
        if installed.retired_preview(cx) && apply_appearance(&model, installed.committed_appearance(cx), cx) {
            cx.refresh_windows();
        }
    })
    .detach();
}

fn watch_fonts(model: &Entity<Model>, cx: &mut App) {
    model.update(cx, |m, cx| m.fonts = crowbar_ui::FontBook::current(cx));
    let model = model.clone();
    cx.observe_global::<crowbar_ui::FontBook>(move |cx| {
        let reflow = model.update(cx, |m, cx| {
            let before = m.palette().interface;
            m.fonts = crowbar_ui::FontBook::current(cx);
            cx.notify();
            m.notify_window.is_some() && before != m.palette().interface
        });
        if reflow {
            notification_cards::sync(&model, cx);
        }
    })
    .detach();
}

fn follow_appearance(model: Entity<Model>, watch: theme_catalog::Watch, cx: &mut App) {
    cx.set_global(watch.locks.clone());
    install_appearance(&model, watch.recovery.clone(), cx);
    if let Some(initial) = watch.initial() {
        apply_appearance(&model, initial, cx);
    }
    cx.spawn(async move |cx| {
        while let Some(update) = watch.next().await {
            cx.update(|cx| {
                if apply_appearance(&model, update, cx) {
                    cx.refresh_windows();
                }
            });
        }
    })
    .detach();
}

/// Applies a saved appearance read from the launcher service. True if it
/// changed what the shell shows.
fn apply_appearance(model: &Entity<Model>, update: theme_catalog::Update, cx: &mut App) -> bool {
    let saved = &update.saved;
    if (saved.trial_sequence.is_some() || saved.requires_receipt)
        && cx
            .try_global::<theme_catalog::Recovery>()
            .map_or(saved.requires_receipt, |gate| !gate.accepts_snapshot(saved))
    {
        return false;
    }
    if let Some(gate) = cx.try_global::<theme_catalog::Recovery>() {
        gate.remember(&update);
    }
    let theme_catalog::Update {
        saved,
        image,
        lock_image,
    } = update;
    crowbar_ui::FontBook::follow(saved.catalog.active.typography, cx);
    let current = model.read(cx);
    let info = |picture: &Option<wallpaper::RenderedWallpaper>| picture.as_ref().map(|p| p.info.clone());
    let picture_changed = info(&current.wallpaper) != info(&image);
    let preferences_changed = current.preferences != saved.preferences;
    let timeout_changed = current.preferences.lock_card_timeout != saved.preferences.lock_card_timeout;
    let catalog_changed = current.themes.as_ref() != Some(&saved.catalog);
    if !preferences_changed
        && !catalog_changed
        && !picture_changed
        && info(&current.lock_wallpaper) == info(&lock_image)
        && current.wallpaper_info == saved.wallpaper
        && current.lock_wallpaper_info == saved.lock_wallpaper
        && current.appearance_revision == saved.revision
        && current.trial_sequence == saved.trial_sequence
        && current.cancellable_preview == saved.requires_receipt
    {
        return false;
    }
    if catalog_changed {
        log::info!("SHELL theme={}", saved.catalog.active.theme_id);
    }
    let rapid = current
        .popover::<appearance::switcher::ThemeSwitcher>()
        .and_then(|w| w.read(cx).ok())
        .is_some_and(|view| view.rapid_preview(&saved))
        || current
            .popover::<launcher::Launcher>()
            .and_then(|w| w.read(cx).ok())
            .is_some_and(|view| view.rapid_preview(&saved));
    let app_icons = saved.preferences.icons.apps != current.preferences.icons.apps;
    let card_look = |p: theme::Palette| (p.interface, p.style);
    let cards = current.notify_window.map(|_| card_look(current.palette()));
    model.update(cx, |m, cx| {
        chrome::transition(m, &saved, image.as_ref(), rapid, cx);
        m.preferences = saved.preferences;
        m.themes = Some(saved.catalog);
        m.quick_status.appearance_shown(saved.revision);
        m.appearance_revision = saved.revision;
        m.trial_sequence = saved.trial_sequence;
        m.cancellable_preview = saved.requires_receipt;
        m.wallpaper_info = saved.wallpaper;
        m.lock_wallpaper_info = saved.lock_wallpaper;
        m.lock_wallpaper = lock_image;
        if picture_changed {
            log::info!("SHELL wallpaper={}", if image.is_some() { "custom" } else { "builtin" });
            if let Some(old) = std::mem::replace(&mut m.wallpaper, image) {
                cx.drop_image(old.image, None);
            }
        }
    });
    if timeout_changed && let Some(session) = model.read(cx).lock.clone() {
        session.update(cx, model::lock::Session::timeout_changed);
    }
    chrome::sync_native(model, cx);
    if cards.is_some_and(|look| look != card_look(model.read(cx).palette())) {
        notification_cards::sync(model, cx);
    }
    if app_icons {
        catalog::refresh(model.read(cx).launcher_client.clone(), model.read(cx).tx.carrying());
    }
    sync_drawer_palette(model, cx);
    true
}

fn read_clock(model: &Entity<Model>, cx: &mut App) -> bool {
    let format = crowbar_ui::time_format::current(cx);
    let now = ClockDisplay::now(format);
    let changed = model.update(cx, |m, _| {
        let changed = m.time_format != format
            || m.clock != now.bar
            || m.lock_time != now.lock_time
            || m.lock_date != now.lock_date;
        if changed {
            m.time_format = format;
            m.clock = now.bar;
            m.lock_time = now.lock_time;
            m.lock_date = now.lock_date;
        }
        changed
    });
    if changed {
        lock::prepare(model, cx);
    }
    changed
}

fn follow_time_format(model: &Entity<Model>, cx: &mut App) {
    read_clock(model, cx);
    let model = model.clone();
    crowbar_ui::time_format::observe(cx, move |cx| {
        read_clock(&model, cx);
        launcher::refresh_entries(&model, cx);
    })
    .detach();
}

fn tick(model: &Entity<Model>, bar: WindowHandle<chrome::Bar>, cx: &mut App) {
    let clock_changed = read_clock(model, cx);
    let (refresh, timer_changed, calendar_handle) = model.update(cx, |m, cx| {
        let mut refresh = clock_changed;
        if !m.dock_launching.is_empty() && model::reconcile_dock(m) {
            refresh = true;
        }
        let timer_changed = m.timer.tick(cx.background_executor().now());
        let calendar_handle = m.popover::<calendar::CalendarPopover>();
        (refresh, timer_changed, calendar_handle)
    });
    if refresh {
        cx.refresh_windows();
    } else if timer_changed {
        if let Some(w) = calendar_handle {
            let _ = w.update(cx, |_, _, cx| cx.notify());
        } else {
            let _ = bar.update(cx, |_, _, cx| cx.notify());
        }
    }
    drawer::spawn_sync_external_drawer_place(model, cx);
    notification_cards::follow_agent(model, cx);
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        eprintln!("crowbaros-shell: {error:#}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn run() -> anyhow::Result<()> {
    env_logger::init();
    match std::env::args().nth(1).as_deref() {
        Some("--version") => {
            println!("crowbaros-shell {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--launcher") => return control_server::send("launcher"),
        Some("--quit") => return control_server::send("quit"),
        #[cfg(feature = "gallery")]
        Some("--drawer-gallery") => return gallery::run(std::env::args().skip(2).collect()),
        #[cfg(feature = "gallery")]
        Some("--bar-gallery") => return gallery::run_bar(std::env::args().skip(2).collect()),
        #[cfg(feature = "gallery")]
        Some("--dock-gallery") => return gallery::run_dock(std::env::args().skip(2).collect()),
        #[cfg(feature = "gallery")]
        Some("--record-gallery") => return gallery::run_record(std::env::args().skip(2).collect()),
        Some(_) => {
            anyhow::bail!("Use --version, --launcher or --quit")
        }
        None => {}
    }

    let (tx, rx) = events::channel();
    let compositor = CompositorClient::connect(tx.carrying());
    let launcher_client = LauncherClient::from_env();
    let unlock_client = UnlockClient::from_env();

    let frames = compositor.clone();
    let (entries, found, news_tx) = (launcher_client.clone(), tx.carrying(), tx.clone());
    let appearance = theme_catalog::watch(
        launcher_client.clone(),
        move |theme| frames.set_frames(theme),
        move |news| match news {
            theme_catalog::News::IconPacks => catalog::refresh(entries.clone(), found.clone()),
            theme_catalog::News::Fonts => drop(news_tx.send(Event::FontsChanged)),
            theme_catalog::News::Saved => drop(news_tx.send(Event::AppearanceSaved)),
        },
    )
    .unwrap_or_else(|error| {
        log::warn!("Starting the appearance watcher: {error}");
        None
    });

    let (agent_controller, agent_tx) = agent::start_from_env(tx.carrying());
    let on_exit = agent_tx.clone();
    let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
        state: agent_controller.state().clone(),
        ..Default::default()
    }));

    let _lock = control_server::server(tx.clone(), compositor.clone(), agent_view.clone())?;
    control_server::start_display_bridge(compositor.clone(), launcher_client.clone());
    let notify_link = notifications::start_from_env(tx.carrying());
    quote_intake::start_from_env(tx.carrying());
    let recorder = recorder::start_from_env(tx.carrying());

    let watcher = tx.clone();
    let watcher_compositor = compositor.clone();
    std::thread::spawn(move || {
        if let Ok(shares) = watcher_compositor.list_shares()
            && (!shares.allowances.is_empty()
                || !shares.active_uses.is_empty()
                || !shares.active_streams.is_empty()
                || shares.stopped)
        {
            let _ = watcher.send(Event::SharesChanged(shares));
        }
        let mut last = None;
        let mut last_displays: Option<Vec<String>> = None;
        loop {
            let snapshot = match watcher_compositor.snapshot() {
                Ok(snapshot) => snapshot,
                Err(e) if watcher_compositor.closed() => {
                    log::error!("SHELL exits: the compositor's control channel is closed: {e}");
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "compositor watcher thread exits the shell when Fulcrum closes"
                    )]
                    std::process::exit(1);
                }
                Err(_) => compositor::Snapshot::default(),
            };
            let snapshot_changed = last.as_ref() != Some(&snapshot);
            if snapshot_changed {
                last = Some(snapshot.clone());
                if watcher.send(Event::Snapshot(snapshot)).is_err() {
                    break;
                }
            }
            if (snapshot_changed || last_displays.is_none())
                && let Some(displays) = watcher_compositor.display_names()
                && last_displays.as_ref() != Some(&displays)
            {
                last_displays = Some(displays.clone());
                if watcher.send(Event::Displays(displays)).is_err() {
                    break;
                }
            }
            watcher_compositor.read_events_for(Duration::from_millis(700));
        }
    });

    if let Err(e) = compositor.wait_for_a_display() {
        log::error!("SHELL exits: the compositor's control channel is closed: {e}");
        anyhow::bail!("The compositor's control channel is closed: {e}");
    }

    gpui_platform::application().with_assets(Assets).run(move |cx| {
        crowbar_ui::load_fonts(cx);
        launcher_client::fonts::install(&launcher_client, cx);
        launcher_client::spelling::install(&launcher_client, cx);
        launcher_client::time_format::install(&launcher_client, cx);
        crowbar_ui::bind_text_input_keys(cx);
        composer::bind(cx);
        ui::bind_keys(cx);

        let model = cx.new(|_| {
            Model::new(ModelInit {
                agent: agent_controller,
                agent_tx,
                agent_view,
                tx,
                compositor,
                launcher_client,
                unlock_client,
                notify_link,
                agent_surface_moved: notification_cards::follow_agent,
                person: lock::person_label(),
            })
        });

        watch_fonts(&model, cx);
        model.update(cx, |m, _| {
            m.recording.client = recorder;
            m.drawer_place_keeper = drawer_place::Keeper::for_shell(&m.launcher_client);
            (m.drawer_place, m.drawer_columns) = m.drawer_place_keeper.read();
            m.dock_keeper = dock::Keeper::for_shell(&m.launcher_client);
            m.dock = dock::Dock::with_pins(m.dock_keeper.read());
            model::reconcile_dock(m);
        });

        if let Some(appearance) = appearance {
            follow_appearance(model.clone(), appearance, cx);
        }
        chrome::open_backgrounds(&model, cx);
        cx.set_quit_mode(QuitMode::Explicit);

        #[expect(
            clippy::expect_used,
            reason = "startup layer window creation cannot recover on failure"
        )]
        let bar = cx
            .open_window(
                layer(
                    "bar",
                    Layer::Top,
                    Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
                    0.,
                    BAR_HEIGHT,
                    Some(BAR_HEIGHT),
                    KeyboardInteractivity::None,
                ),
                |_, cx| cx.new(|_| chrome::Bar { model: model.clone() }),
            )
            .expect("Bar layer");
        model.update(cx, |m, _| m.bar = Some(bar.into()));
        let locked = model.clone();
        cx.on_window_closed(move |cx, id| {
            if id == bar.window_id() {
                lock::once_nothing_is_lost(&locked, |cx| cx.quit(), cx);
            }
        })
        .detach();

        let dock_width = chrome::dock_layer_width(model.read(cx).dock.slots.len(), 0, None);
        #[expect(
            clippy::expect_used,
            reason = "startup layer window creation cannot recover on failure"
        )]
        cx.open_window(
            layer(
                "dock",
                Layer::Top,
                Anchor::BOTTOM,
                dock_width,
                DOCK_LAYER_HEIGHT,
                Some(DOCK_HEIGHT),
                KeyboardInteractivity::None,
            ),
            |_, cx| cx.new(|_| chrome::Dock::new(model.clone(), dock_width)),
        )
        .expect("Dock layer");

        launcher::preload(model.clone(), cx);

        let (client, tx) = (model.read(cx).launcher_client.clone(), model.read(cx).tx.carrying());
        catalog::follow(client.clone(), tx, cx);
        launcher_client::updates::follow(client, model.read(cx).tx.carrying(), cx);

        let events_model = model.clone();
        cx.spawn(async move |cx| {
            while let Ok(first) = rx.recv().await {
                let mut waiting = vec![first];
                while let Ok(e) = rx.try_recv() {
                    waiting.push(e);
                }
                cx.update(|cx| {
                    if handle_events(&events_model, waiting, cx) {
                        cx.refresh_windows();
                    }
                });
            }
        })
        .detach();

        follow_time_format(&model, cx);

        let tick_model = model.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                cx.update(|cx| tick(&tick_model, bar, cx));
            }
        })
        .detach();
    });

    if let Some(sender) = on_exit {
        sender.flush_drafts();
    }
    log::info!("SHELL exits: it quit, or has no layer left to draw");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::agent::AgentController;
    use super::{
        AgentViewSnapshot, CompositorClient, Entity, LauncherClient, Model, ModelInit, UnlockClient, apply_appearance,
        events, follow_time_format, theme, theme_catalog, tick,
    };
    use crowbar_actions::time_format::TimeFormat;
    use gpui::AppContext;
    use std::io::ErrorKind;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    };

    pub(super) struct TempSocketDir(PathBuf);

    impl TempSocketDir {
        pub(super) fn new(prefix: &str) -> (Self, PathBuf) {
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

    pub(super) fn test_model(launcher_client: LauncherClient, cx: &mut impl AppContext) -> Entity<Model> {
        let (tx, _rx) = events::channel();
        let controller = AgentController::new(false);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        cx.new(|_| {
            Model::new(ModelInit {
                agent: controller,
                agent_tx: None,
                agent_view,
                tx,
                compositor: CompositorClient::disconnected(),
                launcher_client,
                unlock_client: UnlockClient::default(),
                notify_link: None,
                agent_surface_moved: |_, _| {},
                person: "crowbar".into(),
            })
        })
    }

    pub(super) fn change_primary_display(win: &mut gpui::VisualTestContext) -> gpui::DisplayId {
        let source = win.update(|w, cx| w.display(cx).unwrap().id());
        let other = gpui::DisplayId::new(7);
        win.simulate_display_added(other, None);
        win.simulate_display_removed(source);
        win.simulate_display_added(source, None);
        win.run_until_parked();
        win.update(|w, cx| {
            assert_eq!(cx.primary_display().unwrap().id(), other);
            assert_eq!(w.display(cx).unwrap().id(), source);
        });
        source
    }

    pub(super) fn start_clone(model: &Entity<Model>, cx: &mut gpui::TestAppContext) -> crate::agent::types::CloneJob {
        use crate::agent::{
            AgentEvent, AgentIntent, ThreadAction,
            controller::{AgentEffect, CloneStep, ProjectPanel},
            types::ClonePlan,
        };

        cx.update(|cx| crate::drawer::open_to_target(model, None, "Virtual-1".into(), 1280., None, cx));
        model.update(cx, |m, _| {
            for intent in [
                AgentIntent::Action(ThreadAction::AddProject),
                AgentIntent::Action(ThreadAction::CloneProject),
                AgentIntent::ProjectRemoteChanged("/source/Book.git".into()),
                AgentIntent::ProjectPlaceChanged("/work".into()),
            ] {
                m.agent.handle_intent(intent);
            }
            let review = m.agent.handle_intent(AgentIntent::Action(ThreadAction::ReviewClone));
            let checked = review.into_iter().find_map(|effect| match effect {
                AgentEffect::CheckClone { request, args, .. } => Some((request, args)),
                _ => None,
            });
            let (request, args) = checked.expect("Expected a checked destination");
            let plan = ClonePlan {
                args,
                makes_parent: false,
            };
            m.agent.handle_event(AgentEvent::CloneChecked(request, Ok(plan)));
            m.agent.handle_intent(AgentIntent::Action(ThreadAction::ConfirmClone));
            let ProjectPanel::Clone(CloneStep::Running(job)) = &m.agent.project().panel else {
                panic!("Expected a running clone");
            };
            job.clone()
        })
    }

    #[gpui::test]
    fn a_single_display_prepares_the_drawer_without_showing_it_or_taking_focus(cx: &mut gpui::TestAppContext) {
        let model = test_model(LauncherClient::default(), cx);
        let display = |names: &[&str], cx: &mut gpui::TestAppContext| {
            let names = names.iter().map(ToString::to_string).collect();
            cx.update(|cx| super::handle_events(&model, vec![events::Event::Displays(names)], cx));
        };
        display(&["Left", "Right"], cx);
        assert!(model.read_with(cx, |m, _| m.hidden_drawer.is_none()));
        model.update(cx, |m, _| m.drawer_place.popped = true);
        display(&["Left"], cx);
        assert!(model.read_with(cx, |m, _| m.hidden_drawer.is_none()));
        model.update(cx, |m, _| m.drawer_place.popped = false);
        display(&["Right"], cx);
        let kept = model.read_with(cx, |m, _| {
            assert!(m.agent_window.is_none() && !m.agent.drawer_up());
            m.hidden_drawer.clone().unwrap()
        });
        assert_eq!(kept.0, "Right");
        kept.1
            .update(cx, |_, w, cx| {
                assert!(!w.is_layer_mapped());
                assert!(w.focused(cx).is_none());
            })
            .unwrap();
        cx.update(|cx| crate::drawer::open_to_target(&model, None, "Right".into(), 1280., None, cx));
        assert_eq!(model.read_with(cx, |m, _| m.agent_window), Some(kept.1));
        display(&["Left"], cx);
        assert!(model.read_with(cx, |m, _| m.hidden_drawer.is_none() && m.agent.drawer_up()));
    }

    #[gpui::test]
    fn a_new_time_format_changes_the_bar_and_the_lock_screen_with_no_tick(cx: &mut gpui::TestAppContext) {
        let model = test_model(LauncherClient::default(), cx);
        let (updates, heard) = async_channel::bounded(1);
        updates.force_send(TimeFormat::TwentyFourHour).unwrap();
        cx.update(|cx| {
            crowbar_ui::time_format::install((), heard, cx);
            follow_time_format(&model, cx);
        });
        for (format, sent) in [
            (TimeFormat::TwentyFourHour, false),
            (TimeFormat::TwelveHour, true),
            (TimeFormat::TwentyFourHour, true),
        ] {
            if sent {
                updates.force_send(format).unwrap();
                cx.run_until_parked();
            }
            model.read_with(cx, |m, _| {
                let half = m.lock_time.ends_with(" AM") || m.lock_time.ends_with(" PM");
                assert_eq!(half, format == TimeFormat::TwelveHour, "{}", m.lock_time);
                assert!(m.clock.ends_with(&format!(" · {}", m.lock_time)), "{}", m.clock);
                assert_eq!(m.time_format, format);
            });
        }
    }

    #[gpui::test]
    fn tick_advances_timer_without_launcher_io(cx: &mut gpui::TestAppContext) {
        let (_dir, socket) = TempSocketDir::new("tick-no-io");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let model = test_model(LauncherClient::with_socket(socket), cx);
        let bar = cx.add_window(|_, _| crate::chrome::Bar { model: model.clone() });
        model.update(cx, |m, cx| {
            m.timer = crate::quick_timer::QuickTimer::with_preset(10);
            m.timer.toggle(cx.background_executor().now());
        });

        cx.executor().advance_clock(std::time::Duration::from_millis(80));
        cx.update(|cx| tick(&model, bar, cx));
        assert_eq!(model.read_with(cx, |m, _| m.timer.formatted()), "00:10");

        cx.executor().advance_clock(std::time::Duration::from_millis(3030));
        cx.update(|cx| tick(&model, bar, cx));
        assert_eq!(model.read_with(cx, |m, _| m.timer.formatted()), "00:07");
        assert!(matches!(listener.accept(), Err(err) if err.kind() == ErrorKind::WouldBlock));
    }

    #[gpui::test]
    fn the_switcher_observes_distinct_trials_with_unchanged_pixels(cx: &mut gpui::TestAppContext) {
        let model = test_model(LauncherClient::default(), cx);
        let mut update = theme_catalog::fallback(false, None);
        update.saved.revision = 4;
        assert!(cx.update(|cx| apply_appearance(&model, update.clone(), cx)));
        for sequence in [Some(42), Some(43), None] {
            update.saved.trial_sequence = sequence;
            assert!(
                cx.update(|cx| apply_appearance(&model, update.clone(), cx)),
                "{sequence:?}"
            );
            assert_eq!(model.read_with(cx, |m, _| m.trial_sequence), sequence);
            assert!(!cx.update(|cx| apply_appearance(&model, update.clone(), cx)));
        }
    }

    #[gpui::test]
    fn apply_appearance_updates_model_without_launcher_io(cx: &mut gpui::TestAppContext) {
        let (_dir, socket) = TempSocketDir::new("apply-appearance");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let model = test_model(LauncherClient::with_socket(socket), cx);

        let updated = theme::Preferences {
            reduced_motion: false,
            ..Default::default()
        };
        let light = crowbar_theme::builtin::nullkeel_light();
        let update = theme_catalog::Update {
            saved: theme::Appearance {
                trial_sequence: None,
                requires_receipt: false,
                revision: 1,
                preferences: updated,
                catalog: theme::ThemeCatalog {
                    active_in_catalog: false,
                    active: crowbar_theme::ActiveTheme::from_theme(&light, Some("nightwatch.png")),
                    themes: Vec::new(),
                    shipped_backgrounds: Vec::new(),
                    original_family: None,
                    lock_original_family: None,
                },
                wallpaper: None,
                lock_wallpaper: None,
            },
            image: None,
            lock_image: None,
        };
        assert!(cx.update(|cx| apply_appearance(&model, update.clone(), cx)));
        model.read_with(cx, |m, _| {
            assert_eq!(m.preferences, updated);
            assert_eq!(m.builtin_wallpaper(), theme::Wallpaper::Nightwatch);
            assert_eq!(m.palette().canvas, light.colors.canvas);
        });
        assert!(!cx.update(|cx| apply_appearance(&model, update, cx)));
        assert!(matches!(listener.accept(), Err(err) if err.kind() == ErrorKind::WouldBlock));
    }
}
