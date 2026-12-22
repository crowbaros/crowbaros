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

/// Whether `address` belongs to the shell's popped-out Agent window, which
/// must be put away by the shell rather than closed over Fulcrum's control
/// channel.
pub(crate) fn is_agent_window(clients: &[crate::compositor::Client], address: &str) -> bool {
    clients
        .iter()
        .any(|client| client.address == address && client.class == crate::agent::WINDOW_APP_ID)
}

/// Asks a single window to close by address, invoking `put_agent_away` instead
/// of asking Fulcrum when `address` matches the shell's popped-out Agent window.
pub(crate) fn close_window(
    model: &Entity<Model>,
    address: &str,
    put_agent_away: impl FnOnce(&Entity<Model>, &mut App),
    cx: &mut App,
) {
    if is_agent_window(&model.read(cx).snapshot.clients, address) {
        log::info!("SHELL dock close agent-window={address}");
        put_agent_away(model, cx);
        return;
    }
    log::info!("SHELL dock close window={address}");
    model.read(cx).compositor.close_windows(vec![address.to_string()]);
}

#[cfg(test)]
mod tests {
    use super::{close_window, is_agent_window, quit_app, reconcile_dock};
    use crate::{
        agent::{AgentController, AgentViewSnapshot, WINDOW_APP_ID},
        catalog::AppEntry,
        compositor::{AGENT_WORKSPACE, Client, CompositorClient, Workspace, test_support::scripted},
        events,
        launcher_client::LauncherClient,
        model::{Model, ModelInit},
        theme::before_any_is_read,
        unlock::UnlockClient,
    };
    use gpui::AppContext;
    use std::{
        cell::Cell,
        rc::Rc,
        sync::{Arc, Mutex},
    };

    #[test]
    fn is_agent_window_matches_only_popped_out_agent_class() {
        let clients = vec![
            Client {
                address: "0xagent".into(),
                class: WINDOW_APP_ID.into(),
                minimized: true,
                workspace: Workspace { id: 1 },
                ..Default::default()
            },
            Client {
                address: "0xfoot".into(),
                class: "foot".into(),
                minimized: true,
                workspace: Workspace { id: 1 },
                ..Default::default()
            },
        ];
        assert!(is_agent_window(&clients, "0xagent"));
        assert!(!is_agent_window(&clients, "0xfoot"));
        assert!(!is_agent_window(&clients, "0xmissing"));
    }

    fn model(cx: &mut gpui::TestAppContext, compositor: CompositorClient) -> gpui::Entity<Model> {
        let (tx, _rx) = events::channel();
        let controller = AgentController::new(true);
        let agent_view = Arc::new(Mutex::new(AgentViewSnapshot {
            state: controller.state().clone(),
            ..Default::default()
        }));
        cx.new(|_| {
            Model::new(ModelInit {
                preferences: before_any_is_read(),
                agent: controller,
                agent_tx: None,
                agent_view,
                tx,
                compositor,
                launcher_client: LauncherClient::default(),
                unlock_client: UnlockClient::from_env(),
                notify_link: None,
                agent_surface_moved: |_, _| {},
                person: "crowbar".into(),
            })
        })
    }

    #[gpui::test]
    fn a_threads_window_on_the_persons_workspace_ends_the_pulse_and_quits_with_its_app(cx: &mut gpui::TestAppContext) {
        const OK: &[&str] = &[r#"{"reply":"ok"}"#];
        let (compositor, fulcrum) = scripted(vec![
            (r#"{"op":"close_window","id":"0x1"}"#, OK),
            (r#"{"op":"close_window","id":"0x2"}"#, OK),
        ]);
        let model = model(cx, CompositorClient::from_adapter(Arc::new(compositor)));
        let owned = |address: &str, workspace: i32, thread: Option<&str>| Client {
            address: address.into(),
            class: "editor".into(),
            workspace: Workspace { id: workspace },
            thread: thread.map(Into::into),
            ..Default::default()
        };
        model.update(cx, |m, _| {
            m.apps = vec![AppEntry {
                id: "editor.desktop".into(),
                name: "Editor".into(),
                description: String::new(),
                path: "/usr/share/applications/editor.desktop".into(),
                wm_class: "editor".into(),
                keywords: String::new(),
                icon_name: String::new(),
                actions: Vec::new(),
            }];
            m.snapshot.workspace = 1;
            m.snapshot.clients = vec![owned("0x3", AGENT_WORKSPACE, Some("t-1")), owned("0x1", 1, None)];
            m.dock_launching
                .insert("editor.desktop".into(), (std::time::Instant::now(), 1));
            reconcile_dock(m);
            assert!(m.dock_launching.contains_key("editor.desktop"));
            m.snapshot.clients.push(owned("0x2", 1, Some("t-1")));
            reconcile_dock(m);
            assert!(m.dock_launching.is_empty());
        });
        cx.update(|cx| quit_app(&model, "editor.desktop", cx));
        fulcrum.join().unwrap();
    }

    #[gpui::test]
    fn close_window_routes_popped_out_agent_window_to_put_agent_away(cx: &mut gpui::TestAppContext) {
        let model = model(cx, CompositorClient::disconnected());
        model.update(cx, |m, _| {
            m.snapshot.clients = vec![
                Client {
                    address: "0xagent".into(),
                    class: WINDOW_APP_ID.into(),
                    title: "Agent".into(),
                    workspace: Workspace { id: 1 },
                    minimized: true,
                    ..Default::default()
                },
                Client {
                    address: "0xfoot".into(),
                    class: "foot".into(),
                    title: "Terminal".into(),
                    workspace: Workspace { id: 1 },
                    minimized: true,
                    ..Default::default()
                },
            ];
        });

        let put_away_calls = Rc::new(Cell::new(0usize));
        let calls_for_foot = put_away_calls.clone();
        cx.update(|cx| {
            close_window(
                &model,
                "0xfoot",
                |_, _| calls_for_foot.set(calls_for_foot.get() + 1),
                cx,
            );
        });
        assert_eq!(put_away_calls.get(), 0);

        let calls_for_agent = put_away_calls.clone();
        cx.update(|cx| {
            close_window(
                &model,
                "0xagent",
                |_, _| calls_for_agent.set(calls_for_agent.get() + 1),
                cx,
            );
        });
        assert_eq!(put_away_calls.get(), 1);
    }
}
