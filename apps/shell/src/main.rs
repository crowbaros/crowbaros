// SPDX-License-Identifier: MIT
//! CrowbarOS desktop shell bootstrap: CLI flags, IPC wiring, keybindings,
//! persistent layer windows, and the shell event loop.

mod agent;
mod agent_workspaces;
mod appearance;
mod calendar;
mod capture;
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
mod picker_history;
mod quick_settings;
mod quick_status;
mod quick_timer;
mod quote_intake;
mod screenshot;
mod symbols;
mod theme;
mod theme_catalog;
mod ui;
mod unlock;
mod wallpaper;
mod yolo;

use gpui::{layer_shell::Anchor, layer_shell::*, *};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use agent::{AgentController, AgentIntent, AgentViewSnapshot};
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

/// Handles the shell's events. True if the windows must be drawn again: a
/// snapshot that is the same as the last draws nothing.
fn handle_events(model: &Entity<Model>, incoming: Vec<Event>, cx: &mut App) -> bool {
    let mut refresh = false;
    for e in incoming {
        match e {
            Event::Themes(catalog) => {
                log::info!("SHELL theme={}", catalog.active.theme_id);
                model.update(cx, |m, _| m.themes = Some(catalog));
                sync_drawer_palette(model, cx);
                refresh = true;
            }
            Event::Wallpaper(wallpaper) => {
                let image = wallpaper.and_then(wallpaper::CustomWallpaper::into_render_image);
                log::info!("SHELL wallpaper={}", if image.is_some() { "custom" } else { "builtin" });
                let old = model.update(cx, |m, _| std::mem::replace(&mut m.wallpaper, image));
                if let Some(old) = old {
                    cx.drop_image(old.image, None);
                }
                refresh = true;
            }
            Event::ClipboardChanged => {
                if let Some(w) = model.read(cx).popover::<clipboard_picker::Picker>() {
                    let _ = w.update(cx, |view, w, cx| view.load(false, w, cx));
                }
            }
            Event::Picker(kind) => clipboard_picker::toggle(model.clone(), kind, cx),
            Event::Screenshot => screenshot::start(model, cx),
            Event::Toggle => launcher::toggle(model.clone(), cx),
            Event::Terminal => {
                close_active_popover(model, cx);
                let (launcher, compositor, tx) = {
                    let m = model.read(cx);
                    (m.launcher_client.clone(), m.compositor.clone(), m.tx.carrying())
                };
                launcher.open_terminal(compositor, tx);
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
            Event::MediaKey(key) => quick_settings::handle_media_key(model, key, cx),
            Event::QuickStatus(status) => {
                model.update(cx, |m, _| m.quick_status = status);
                if let Some(w) = model.read(cx).popover::<quick_settings::QuickSettingsPopover>() {
                    let _ = w.update(cx, |_, _, cx| cx.notify());
                }
            }
            Event::Osd { kind, percent, muted } => quick_settings::show_osd(model, kind, percent, muted, cx),
            Event::Quit => cx.quit(),
            Event::Snapshot(s) => {
                if drawer::reconcile_drawer_window(model, cx) {
                    refresh = true;
                }
                if model.read(cx).snapshot == s {
                    continue;
                }
                let locked = s.locked;
                let lock_changes = lock::lock_screen_changes(&s, model.read(cx).lock.is_some());
                let effects = model.update(cx, |m, _| {
                    m.window_icons.update(&s.clients, &m.apps, &m.icons);
                    m.snapshot = s.clone();
                    model::reconcile_dock(m);
                    let displays = m.displays.clone();
                    m.agent
                        .handle_intent(AgentIntent::DesktopSnapshot { snapshot: s, displays })
                });
                let _ = drawer::apply_effects_from_app(model, effects, cx);
                if lock_changes {
                    lock::set_lock_screen(model, locked, cx);
                }
                drawer::sync_mark_overlay(model, cx);
                refresh = true;
            }
            Event::Displays(displays) => {
                if model.read(cx).displays == displays {
                    continue;
                }
                let effects = model.update(cx, |m, _| {
                    m.displays.clone_from(&displays);
                    m.agent.handle_intent(AgentIntent::DisplaysChanged(displays))
                });
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::Lock(locked) => {
                if drawer::reconcile_drawer_window(model, cx) {
                    refresh = true;
                }
                lock::set_lock_screen(model, locked, cx);
                model.update(cx, |m, _| m.snapshot.locked = locked);
                drawer::sync_mark_overlay(model, cx);
            }
            Event::Agent(agent_event) => {
                if drawer::handle_agent_event(model, *agent_event, cx) {
                    refresh = true;
                }
            }
            Event::AsksWaiting(threads) => {
                let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::AsksWaiting(threads)));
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
                if drawer::apply_effects_from_app(model, effects, cx) {
                    refresh = true;
                }
            }
            Event::PutAgentAway => drawer::put_drawer_away(model, cx),
            Event::StopAgent => {
                log::info!("SHELL agent-stop source=compositor");
                let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::StopAllFromCompositor));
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
            Event::SendNotSent(message) => {
                let effects = model.update(cx, |m, _| m.agent.handle_intent(AgentIntent::SendNotSent { message }));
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
            Event::Unlock(result) => {
                if let Some(w) = model.read(cx).lock.and_then(|w| w.downcast::<lock::LockScreen>()) {
                    let _ = w.update(cx, |v, _, cx| v.answered(result, cx));
                }
            }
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
            Event::TerminalLaunch(result) => match result {
                Ok(()) => log::info!("SHELL terminal launched=true"),
                Err(error) => log::warn!("SHELL terminal launched=false error={error}"),
            },
            Event::SettingsLaunch(result) => match result {
                Ok(()) => log::info!("SHELL lever-settings launched=true"),
                Err(error) => log::warn!("SHELL lever-settings launched=false error={error}"),
            },
            Event::Apps(catalog) => {
                let gone = model.update(cx, |m, _| {
                    m.apps = catalog.apps;
                    model::reconcile_dock(m);
                    let gone = icons::next_icons(&mut m.icons, catalog.icons);
                    m.window_icons.update(&m.snapshot.clients, &m.apps, &m.icons);
                    gone
                });
                for image in gone {
                    cx.drop_image(image, None);
                }
                if let Some(w) = model.read(cx).popover::<launcher::Launcher>() {
                    let apps = model.read(cx).apps.clone();
                    let _ = w.update(cx, |v, _, cx| v.set_apps(apps, cx));
                }
                refresh = true;
            }
            Event::Launch(result) => {
                if result.is_err() {
                    model.update(cx, |m, _| m.dock_launching.clear());
                }
                if let Some(w) = model.read(cx).popover::<launcher::Launcher>() {
                    match result {
                        Ok(()) => close_active_popover(model, cx),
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

/// Applies a saved appearance read from the launcher service. True if it
/// changed what the shell shows.
fn apply_appearance(model: &Entity<Model>, prefs: Option<theme::Preferences>, cx: &mut App) -> bool {
    let Some(prefs) = prefs else {
        return false;
    };
    let changed = model.update(cx, |m, _| {
        if prefs == m.preferences {
            return false;
        }
        log::info!(
            "SHELL appearance theme={:?} wallpaper={:?}",
            prefs.theme,
            prefs.wallpaper
        );
        m.preferences = prefs;
        true
    });
    if changed {
        sync_drawer_palette(model, cx);
    }
    changed
}

/// Advances the clock, quick timer, dock state, and periodic background syncs.
/// True if anything changed what the shell shows.
fn tick(model: &Entity<Model>, cx: &mut App) -> bool {
    let now = ClockDisplay::now();
    let (refresh, timer_changed, calendar_handle) = model.update(cx, |m, _| {
        let mut refresh = false;
        if !m.dock_launching.is_empty() && model::reconcile_dock(m) {
            refresh = true;
        }
        if m.clock != now.bar || m.lock_time != now.lock_time || m.lock_date != now.lock_date {
            m.clock = now.bar;
            m.lock_time = now.lock_time;
            m.lock_date = now.lock_date;
            refresh = true;
        }
        let timer_changed = m.timer.tick_one_second();
        let calendar_handle = m.popover::<calendar::CalendarPopover>();
        (refresh, timer_changed, calendar_handle)
    });
    if timer_changed && let Some(w) = calendar_handle {
        let _ = w.update(cx, |_, _, cx| cx.notify());
    }
    drawer::spawn_sync_external_drawer_place(model, cx);
    notification_cards::follow_agent(model, cx);
    refresh
}

async fn poll_appearance_once(model: &Entity<Model>, cx: &mut AsyncApp) {
    let launcher = cx.update(|cx| model.read(cx).launcher_client.clone());
    let prefs = cx
        .background_executor()
        .spawn(async move { launcher.appearance() })
        .await;
    cx.update(|cx| {
        if apply_appearance(model, prefs, cx) {
            cx.refresh_windows();
        }
    });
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
        Some(_) => {
            anyhow::bail!("Use --version, --launcher or --quit")
        }
        None => {}
    }

    let (tx, rx) = events::channel();
    let compositor = CompositorClient::connect(tx.carrying());
    let launcher_client = LauncherClient::from_env();
    let unlock_client = UnlockClient::from_env();

    wallpaper::watch(tx.carrying(), launcher_client.clone());
    theme_catalog::watch(tx.carrying(), compositor.clone(), launcher_client.clone());

    let agent_tx = agent::start_from_env(tx.carrying());
    let agent_configured = agent_tx.is_some();
    let agent_controller = AgentController::new(agent_configured);
    let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
        state: agent_controller.state().clone(),
        ..Default::default()
    }));

    let _lock = control_server::server(tx.clone(), compositor.clone(), agent_view.clone())?;
    control_server::start_display_bridge(compositor.clone(), launcher_client.clone());
    let notify_link = notifications::start_from_env(tx.carrying());
    quote_intake::start_from_env(tx.carrying());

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
        crowbar_ui::bind_text_input_keys(cx);
        composer::bind(cx);
        ui::bind_keys(cx);

        let preferences = launcher_client.appearance().unwrap_or_else(theme::before_any_is_read);
        log::info!(
            "SHELL appearance theme={:?} wallpaper={:?}",
            preferences.theme,
            preferences.wallpaper
        );

        let model = cx.new(|_| {
            Model::new(ModelInit {
                preferences,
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

        model.update(cx, |m, _| {
            m.drawer_place_keeper = drawer_place::Keeper::for_shell(&m.launcher_client);
            m.drawer_place = m.drawer_place_keeper.read();
            m.dock_keeper = dock::Keeper::for_shell(&m.launcher_client);
            m.dock = dock::Dock::with_pins(m.dock_keeper.read());
            model::reconcile_dock(m);
        });

        #[expect(
            clippy::expect_used,
            reason = "startup layer window creation cannot recover on failure"
        )]
        cx.open_window(
            layer(
                "wallpaper",
                Layer::Background,
                Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                0.,
                0.,
                Some(-1.),
                KeyboardInteractivity::None,
            ),
            |_, cx| cx.new(|_| chrome::Background { model: model.clone() }),
        )
        .expect("Wallpaper layer");

        #[expect(
            clippy::expect_used,
            reason = "startup layer window creation cannot recover on failure"
        )]
        cx.open_window(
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

        let dock_width = chrome::dock_layer_width(model.read(cx).dock.slots.len(), None);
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
            |_, cx| {
                cx.new(|_| chrome::Dock {
                    model: model.clone(),
                    hovered: None,
                    width: dock_width,
                    drawn: false,
                    pulse_redraw: None,
                })
            },
        )
        .expect("Dock layer");

        launcher::preload(model.clone(), cx);

        // The person's entries, which only Base's launcher service can read.
        catalog::refresh(model.read(cx).launcher_client.clone(), model.read(cx).tx.carrying());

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

        let tick_model = model.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                cx.update(|cx| {
                    if tick(&tick_model, cx) {
                        cx.refresh_windows();
                    }
                });
            }
        })
        .detach();

        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                poll_appearance_once(&model, cx).await;
            }
        })
        .detach();
    });

    log::info!("SHELL exits: it quit, or has no layer left to draw");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        AgentController, AgentViewSnapshot, CompositorClient, Entity, LauncherClient, Model, ModelInit, UnlockClient,
        apply_appearance, events, poll_appearance_once, theme, tick,
    };
    use gpui::AppContext;
    use std::io::{BufRead, BufReader, ErrorKind, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    };
    use std::time::{Duration, Instant};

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

    pub(super) fn test_model(launcher_client: LauncherClient, cx: &mut gpui::TestAppContext) -> Entity<Model> {
        let (tx, _rx) = events::channel();
        let controller = AgentController::new(false);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        cx.new(|_| {
            Model::new(ModelInit {
                preferences: theme::before_any_is_read(),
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

    #[gpui::test]
    fn tick_advances_timer_without_launcher_io(cx: &mut gpui::TestAppContext) {
        let (_dir, socket) = TempSocketDir::new("tick-no-io");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let model = test_model(LauncherClient::with_socket(socket), cx);
        model.update(cx, |m, _| {
            m.timer.select_preset(10);
            m.timer.toggle();
        });

        cx.update(|cx| tick(&model, cx));
        cx.update(|cx| tick(&model, cx));

        assert_eq!(model.read_with(cx, |m, _| m.timer.remaining_secs), 8);
        assert!(matches!(listener.accept(), Err(err) if err.kind() == ErrorKind::WouldBlock));
    }

    #[gpui::test]
    fn apply_appearance_updates_model_without_launcher_io(cx: &mut gpui::TestAppContext) {
        let (_dir, socket) = TempSocketDir::new("apply-appearance");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();

        let model = test_model(LauncherClient::with_socket(socket), cx);

        assert!(!cx.update(|cx| apply_appearance(&model, None, cx)));
        assert!(matches!(listener.accept(), Err(err) if err.kind() == ErrorKind::WouldBlock));

        let updated = theme::Preferences {
            theme: theme::Theme::Light,
            wallpaper: theme::Wallpaper::Nightwatch,
            ..theme::before_any_is_read()
        };
        assert!(cx.update(|cx| apply_appearance(&model, Some(updated.clone()), cx)));
        assert_eq!(model.read_with(cx, |m, _| m.preferences.clone()), updated);
        assert!(!cx.update(|cx| apply_appearance(&model, Some(updated), cx)));
        assert!(matches!(listener.accept(), Err(err) if err.kind() == ErrorKind::WouldBlock));
    }

    #[gpui::test]
    fn poll_appearance_once_reads_appearance_from_launcher_and_updates_model(cx: &mut gpui::TestAppContext) {
        let (_dir, socket) = TempSocketDir::new("poll-appearance");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let expected = theme::Preferences {
            theme: theme::Theme::Light,
            wallpaper: theme::Wallpaper::Nightwatch,
            ..theme::before_any_is_read()
        };
        let reply_prefs = serde_json::to_value(&expected).unwrap();
        let peer = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err) if err.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(err) => panic!("expected launcher appearance connection: {err}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            stream.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut line = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut line)
                .unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&line).unwrap(),
                serde_json::json!({"op": "appearance"})
            );
            let reply = serde_json::json!({
                "ok": true,
                "preferences": reply_prefs,
            });
            let mut out = serde_json::to_vec(&reply).unwrap();
            out.push(b'\n');
            (&stream).write_all(&out).unwrap();
        });

        let model = test_model(LauncherClient::with_socket(socket), cx);
        let task_model = model.clone();
        let task = cx.spawn(async move |mut cx| {
            poll_appearance_once(&task_model, &mut cx).await;
        });
        cx.run_until_parked();
        drop(task);
        peer.join().unwrap();

        assert_eq!(model.read_with(cx, |m, _| m.preferences.clone()), expected);
    }
}
