// SPDX-License-Identifier: MIT

use super::{app_entry, opened};
use crate::{
    agent::wire::parse_agent_event,
    compositor::{AGENT_WORKSPACE, Client, CompositorClient, Snapshot, Workspace, test_support::scripted},
    events::Event,
    launcher::{ItemKind, Launcher, toggle},
};
use gpui::{TestAppContext, VisualTestContext};
use std::sync::Arc;

fn editor(address: &str, title: &str, workspace: i32) -> Client {
    Client {
        address: address.into(),
        title: title.into(),
        class: "org.example.Writer".into(),
        workspace: Workspace { id: workspace },
        ..Default::default()
    }
}

fn desktop() -> Snapshot {
    let mut agent = editor("0x3", "Parser", 0);
    agent.thread = Some("t-1".into());
    agent.agent = true;
    let mut other = editor("0x2", "Work notes", 2);
    other.minimized = true;
    let active = editor("0x1", "Draft", 1);
    Snapshot {
        workspace: 1,
        clients: vec![active.clone(), other, agent],
        active,
        connected: true,
        ..Default::default()
    }
}

pub(super) fn install(model: &gpui::Entity<crate::model::Model>, cx: &mut TestAppContext) {
    model.update(cx, |m, _| {
        let mut app = app_entry("writer.desktop", "Editor");
        app.wm_class = "org.example.Writer".into();
        m.apps = vec![app];
        m.agent = crate::agent::connected_controller();
        m.agent.handle_event(
            parse_agent_event(&serde_json::json!({"event":"threads","threads":[
                {"thread":"t-1","title":"Fix parser"}
            ]}))
            .unwrap(),
        );
    });
    cx.update(|cx| crate::handle_events(model, vec![Event::Snapshot(desktop())], cx));
}

fn search(win: &mut VisualTestContext, query: &str) {
    win.simulate_keystrokes("ctrl-a");
    win.simulate_input(query);
    win.run_until_parked();
}

#[gpui::test]
fn window_rows_follow_live_titles_classes_minimization_and_agent_ownership(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    install(&model, cx);
    for (query, title, subtitle) in [
        ("Work notes", "Work notes", "Editor · Workspace 2 · Minimized"),
        ("#editor minimized", "Work notes", "Editor · Workspace 2 · Minimized"),
        ("#writer draft", "Draft", "Editor · Workspace 1"),
        ("#workspace 1", "Workspace 1", "1 window · Draft"),
        ("#Workspace 9", "Workspace 9", "0 windows"),
        ("#agent workspace fix", "Agent Workspace · Fix parser", "1 window"),
        ("#parser editor", "Parser", "Editor · Agent Workspace · Fix parser"),
    ] {
        search(&mut win, query);
        handle
            .read_with(cx, |v, _| {
                let item = v.selected_item().unwrap_or_else(|| panic!("No result for {query}"));
                assert_eq!(item.title, title, "{query}");
                assert_eq!(item.subtitle, subtitle);
                if let ItemKind::Window { app, .. } = &item.kind {
                    assert_eq!(app.as_deref(), Some("writer.desktop"));
                }
            })
            .unwrap();
    }
    search(&mut win, "#");
    assert_eq!(handle.read_with(cx, |v, _| v.matches.len()).unwrap(), 13);
    search(&mut win, "#notes");
    let mut snapshot = desktop();
    snapshot.clients[1].title = "Outline".into();
    cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
    assert!(handle.read_with(cx, |v, _| v.matches.is_empty()).unwrap());
}

#[gpui::test]
fn the_agents_google_chrome_has_a_name_and_does_not_answer_for_the_persons(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    install(&model, cx);
    model.update(cx, |m, _| {
        m.apps = vec![app_entry("google-chrome.desktop", "Google Chrome")];
    });
    let mut snapshot = desktop();
    snapshot.clients[0].class = crate::catalog::AGENT_CHROME.into();
    snapshot.clients[0].title = "Example".into();
    snapshot.active = snapshot.clients[0].clone();
    cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
    search(&mut win, "#example");
    handle
        .read_with(cx, |v, _| {
            let item = v.selected_item().unwrap();
            assert_eq!(item.subtitle, "Google Chrome for the Agent · Workspace 1");
            assert!(matches!(&item.kind, ItemKind::Window { app: None, .. }));
        })
        .unwrap();
    model.read_with(cx, |m, _| assert!(m.recent_window(&m.apps[0]).is_none()));
}

#[gpui::test]
fn a_threads_window_beside_the_persons_still_says_it_is_the_agents(cx: &mut TestAppContext) {
}

#[gpui::test]
fn a_row_tells_only_assistive_technology_that_a_window_beside_the_persons_is_the_agents(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    install(&model, cx);
    let named = |win: &mut VisualTestContext| {
        let report = crowbar_ui::assert_window_tree(win);
        let mut rows = report
            .controls
            .iter()
            .filter(|item| !item.hidden && item.role == gpui::Role::ListBoxOption && item.name.starts_with("Parser"));
        let name = rows.next().unwrap().name.clone();
        assert!(rows.next().is_none());
        name
    };
    for (thread, agent, name) in [
        (Some("t-1"), true, "Parser · Agent"),
        (None, true, "Parser · Agent"),
        (None, false, "Parser"),
    ] {
        let mut snapshot = desktop();
        snapshot.clients[2].workspace.id = 1;
        snapshot.clients[2].thread = thread.map(Into::into);
        snapshot.clients[2].agent = agent;
        cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
        search(&mut win, "#parser editor");
        assert_eq!(named(&mut win), name);
        handle
            .read_with(cx, |v, _| {
                let item = v.selected_item().unwrap();
                assert_eq!((&*item.title, &*item.subtitle), ("Parser", "Editor · Workspace 1"));
            })
            .unwrap();
    }
}

#[gpui::test]
fn enter_targets_the_selected_window_or_workspace_and_apps_follow_recent_personal_focus(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    install(&model, cx);
    model.update(cx, |m, _| {
        let mut snapshot = desktop();
        snapshot.active = snapshot.clients[2].clone();
        m.update_snapshot(snapshot);
        assert_eq!(m.recent_window(&m.apps[0]).unwrap().address, "0x1");
        for (workspace, found) in [(AGENT_WORKSPACE, false), (1, true), (9, true)] {
            let mut snapshot = desktop();
            let mut owned = snapshot.clients[0].clone();
            owned.thread = Some("t-1".into());
            owned.workspace.id = workspace;
            snapshot.clients = vec![owned];
            m.update_snapshot(snapshot);
            assert_eq!(m.recent_window(&m.apps[0]).is_some(), found, "{workspace}");
        }
        let mut snapshot = desktop();
        snapshot.active = snapshot.clients[2].clone();
        m.update_snapshot(snapshot);
    });
    for (query, request) in [
        ("#notes", r#"{"op":"focus_window","id":"0x2"}"#),
        ("#workspace 4", r#"{"op":"focus_workspace","id":4}"#),
        ("#fix parser", r#"{"op":"show_agent_workspace","thread":"t-1"}"#),
        ("Editor", r#"{"op":"focus_window","id":"0x1"}"#),
    ] {
        let (adapter, peer) = scripted(vec![(request, &[r#"{"reply":"ok"}"#])]);
        model.update(cx, |m, _| {
            m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
        });
        search(&mut win, query);
        win.simulate_keystrokes("enter");
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
        model.update(cx, |m, _| m.compositor = CompositorClient::disconnected());
        peer.join().unwrap();
        cx.update(|cx| toggle(model.clone(), cx));
    }
}

#[gpui::test]
fn window_actions_dispatch_only_to_the_chosen_client(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    install(&model, cx);
    for (keys, request) in [
        ("tab down enter", r#"{"op":"close_window","id":"0x2"}"#),
        ("menu up up enter", r#"{"op":"move_window","id":"0x2","workspace":1}"#),
    ] {
        let (adapter, peer) = scripted(vec![(request, &[r#"{"reply":"ok"}"#])]);
        model.update(cx, |m, _| {
            m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
        });
        search(&mut win, "#notes");
        win.simulate_keystrokes(keys);
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
        model.update(cx, |m, _| m.compositor = CompositorClient::disconnected());
        peer.join().unwrap();
        cx.update(|cx| toggle(model.clone(), cx));
    }
}

#[gpui::test]
fn every_window_of_a_thread_can_be_closed_from_the_launcher_by_keyboard(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    install(&model, cx);
    let mut snapshot = desktop();
    for (client, workspace) in snapshot.clients.iter_mut().zip([AGENT_WORKSPACE, 2]) {
        client.thread = Some("t-1".into());
        client.workspace.id = workspace;
    }
    snapshot.clients.truncate(2);
    cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
    search(&mut win, "#fix parser");
    win.simulate_keystrokes("tab down enter");
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
    let menu = model.read_with(cx, |m, _| m.popover::<crate::agent_workspaces::WindowMenu>().unwrap());
    let ok: &[&str] = &[r#"{"reply":"ok"}"#];
    let (adapter, peer) = scripted(vec![
        (r#"{"op":"close_window","id":"0x1"}"#, ok),
        (r#"{"op":"close_window","id":"0x2"}"#, ok),
    ]);
    model.update(cx, |m, _| {
        m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
    });
    let mut menu = VisualTestContext::from_window(*menu, cx);
    menu.run_until_parked();
    menu.simulate_keystrokes("shift-tab enter tab enter");
    peer.join().unwrap();
    assert!(model.read_with(cx, |m, _| m.active_popover.is_none()));
}

#[gpui::test]
fn actions_do_not_retarget_a_window_that_closed_or_a_workspace_that_changed(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    install(&model, cx);
    search(&mut win, "#editor");
    win.simulate_keystrokes("tab up up");
    let mut snapshot = desktop();
    snapshot.workspace = 3;
    cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot.clone())], cx));
    win.simulate_keystrokes("enter");
    assert!(handle.read_with(cx, |v, _| v.menu.is_some()).unwrap());
    win.simulate_keystrokes("up");
    snapshot.clients.remove(0);
    cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
    win.simulate_keystrokes("enter");
    assert!(handle.read_with(cx, |v, _| v.menu.is_some()).unwrap());
    assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_some()));
}

#[gpui::test]
fn running_apps_desktop_actions_and_project_folders_use_the_base_socket(cx: &mut TestAppContext) {
    use crate::{agent::AgentEvent, launcher_client::LauncherClient};
    use crowbar_actions::apps::DesktopAction;
    use crowbar_protocol::lever::{DirectoryIdentity, ProjectSummary};
    use serde_json::json;
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::net::UnixListener,
    };

    let path = "/usr/share/applications/writer.desktop";
    let launch = json!({"op":"launch","desktop":path});
    let private = json!({"op":"launch_action","desktop":path,"action":"private"});
    let new = json!({"op":"launch_action","desktop":path,"action":"new-window"});
    let folder = json!({"op":"open_folder","folder":{"app":"files","path":"/work/Books","identity":"1:42"}});
    for (query, keys, agent_only, expected) in [
        ("Editor", "enter", true, launch.clone()),
        ("Editor", "shift-enter", false, launch.clone()),
        ("Editor", "tab shift-enter", false, launch.clone()),
        ("Editor", "tab down enter", false, launch),
        ("Editor", "shift-enter", false, new.clone()),
        ("#notes", "shift-enter", false, new),
        ("incognito", "enter", false, private.clone()),
        ("Editor", "tab n e w space i n c enter", false, private),
        ("@books", "tab down down enter", false, folder.clone()),
        (
            "@field maps",
            "tab down down enter",
            false,
            json!({"op":"open_folder","folder":{"app":"files","path":"/art/Field Maps","identity":"1:43"}}),
        ),
        ("@maps", "tab p r i m a r y enter", false, folder),
        (
            "@books",
            "tab s e t t i n g s enter",
            false,
            json!({
                "op": "launch",
                "desktop": crowbar_protocol::launcher::LEVER_SETTINGS_DESKTOP,
                "args": ["crowbar-lever-settings://projects/books"]
            }),
        ),
    ] {
        let (model, handle, mut win) = opened(cx);
        install(&model, cx);
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("launcher.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (tx, rx) = crate::events::channel();
        model.update(cx, |m, _| {
            m.tx = tx;
            m.launcher_client = LauncherClient::with_socket(socket);
            if agent_only {
                let mut snapshot = desktop();
                snapshot.clients.retain(|client| client.thread.is_some());
                snapshot.active = snapshot.clients[0].clone();
                snapshot.visiting = snapshot.active.thread.clone();
                m.update_snapshot(snapshot);
                assert!(m.recent_window(&m.apps[0]).is_none());
            }
            let app = &mut m.apps[0];
            app.path = path.into();
            app.actions.push(DesktopAction {
                id: "private".into(),
                name: "New Incognito Window".into(),
                icon_name: "private".into(),
                exec: "writer --private".into(),
            });
            if expected["action"] == "new-window" {
                app.actions.push(DesktopAction {
                    id: "new-window".into(),
                    name: "New Window".into(),
                    icon_name: String::new(),
                    exec: "writer --new".into(),
                });
            }
            m.agent.handle_event(AgentEvent::Projects(
                vec![],
                vec![ProjectSummary {
                    id: "books".into(),
                    name: "Books".into(),
                    pinned: false,
                    icon: "pencil".into(),
                    primary: "/work/Books".into(),
                    folders: vec!["/work/Books".into(), "/art/Field Maps".into()],
                    folder_identities: [
                        ("/work/Books".into(), DirectoryIdentity("1:42".into())),
                        ("/art/Field Maps".into(), DirectoryIdentity("1:43".into())),
                    ]
                    .into(),
                    start: Default::default(),
                }],
                None,
            ));
        });
        cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
        search(&mut win, query);
        if expected["action"] == "new-window" && query == "Editor" {
            win.simulate_keystrokes("tab");
            win.run_until_parked();
            let tree = crowbar_ui::assert_window_tree(&mut win);
            assert!(tree.find(gpui::Role::MenuItem, "Open new window").is_some());
            assert!(tree.find(gpui::Role::MenuItem, "New Window").is_none());
            assert!(tree.find(gpui::Role::MenuItem, "New Incognito Window").is_some());
            win.simulate_keystrokes("escape");
        }
        if query == "incognito" {
            assert_eq!(
                handle
                    .read_with(cx, |v, _| v.selected_item().unwrap().title.clone())
                    .unwrap(),
                "Editor › New Incognito Window"
            );
        }
        win.simulate_keystrokes(keys);
        assert!(
            handle.read_with(cx, |v, _| v.busy && v.menu.is_none()).unwrap(),
            "{query} {keys}"
        );
        let chosen = handle
            .read_with(cx, |v, _| v.selected_item().unwrap().id.clone())
            .unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&line).unwrap(), expected);
        stream.write_all(b"{\"ok\":true}\n").unwrap();
        let event = rx.recv_blocking().unwrap();
        assert!(matches!(event, Event::Launch(Ok(Some(_)))));
        cx.update(|cx| crate::handle_events(&model, vec![event], cx));
        assert!(model.read_with(cx, |m, _| {
            m.launcher_history.usage.entries().iter().any(|e| {
                if query == "#notes" {
                    e.id == "writer.desktop" && e.query.is_none()
                } else {
                    e.id == chosen
                }
            })
        }));
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
    }
}

#[gpui::test]
fn the_settings_sheet_copies_the_selected_page_uri_without_launching(cx: &mut TestAppContext) {
    for (query, uri) in [
        (":resolution", "crowbar-studio-settings://displays"),
        (":windows", "crowbar-studio-settings://windows"),
        (":harnesses", "crowbar-lever-settings://harnesses"),
    ] {
        let (model, _, mut win) = opened(cx);
        search(&mut win, query);
        win.simulate_keystrokes("tab");
        win.run_until_parked();
        let tree = crowbar_ui::assert_window_tree(&mut win);
        assert!(tree.find(gpui::Role::MenuItem, "Open page").is_some());
        assert!(tree.find(gpui::Role::MenuItem, "Copy URI").is_some());
        win.simulate_keystrokes("c o p y enter");
        win.run_until_parked();
        assert_eq!(cx.read_from_clipboard().unwrap().text().as_deref(), Some(uri));
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()
            && m.launcher_history.usage.entries().is_empty()));
    }
}

#[gpui::test]
fn window_actions_follow_the_same_window_when_its_title_no_longer_matches(cx: &mut TestAppContext) {
    for (keys, request) in [
        ("enter", r#"{"op":"focus_window","id":"0x2"}"#),
        ("down enter", r#"{"op":"close_window","id":"0x2"}"#),
        ("down down enter", r#"{"op":"move_window","id":"0x2","workspace":1}"#),
    ] {
        let (model, handle, mut win) = opened(cx);
        install(&model, cx);
        search(&mut win, "#notes");
        win.simulate_keystrokes("tab");
        let mut snapshot = desktop();
        snapshot.clients[1].title = "Outline".into();
        snapshot.clients[0].title = "Other notes".into();
        cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
        assert_eq!(
            handle
                .read_with(cx, |v, _| v.menu.as_ref().unwrap().name.clone())
                .unwrap(),
            "Outline"
        );
        let (adapter, peer) = scripted(vec![(request, &[r#"{"reply":"ok"}"#])]);
        model.update(cx, |m, _| {
            m.compositor = CompositorClient::from_adapter(Arc::new(adapter));
        });
        win.simulate_keystrokes(keys);
        assert!(model.read_with(cx, |m, _| m.popover::<Launcher>().is_none()));
        model.update(cx, |m, _| m.compositor = CompositorClient::disconnected());
        peer.join().unwrap();
    }
}

#[gpui::test]
fn asking_about_a_renamed_window_uses_its_live_title_and_never_shares_it(cx: &mut TestAppContext) {
    let (model, _, mut win) = opened(cx);
    install(&model, cx);
    search(&mut win, "#notes");
    win.simulate_keystrokes("tab a b o u t");
    let mut snapshot = desktop();
    snapshot.clients[1].title = "Outline".into();
    snapshot.clients[0].title = "Other notes".into();
    cx.update(|cx| crate::handle_events(&model, vec![Event::Snapshot(snapshot)], cx));
    win.run_until_parked();
    let tree = crowbar_ui::assert_window_tree(&mut win);
    assert!(tree.find(gpui::Role::MenuItem, "Ask Agent about Outline…").is_some());
    win.simulate_keystrokes("enter");
    win.run_until_parked();
    model.read_with(cx, |m, _| {
        assert_eq!(m.agent.current_draft(), "Tell me about Outline");
        assert!(!m.agent.state().sending());
        assert!(!m.agent.has_staged_quotes());
        assert_eq!(m.agent.current_visual_share(), crate::agent::VisualShareMode::Off);
    });
}

#[gpui::test]
fn space_at_the_action_filter_limit_cannot_activate_the_selection(cx: &mut TestAppContext) {
    let (model, handle, mut win) = opened(cx);
    install(&model, cx);
    model.update(cx, |m, _| {
        m.apps[0].actions.push(crowbar_actions::apps::DesktopAction {
            id: "custom".into(),
            name: "a".repeat(256),
            exec: "writer --custom".into(),
            icon_name: String::new(),
        });
    });
    cx.update(|cx| crate::launcher::refresh_entries(&model, cx));
    search(&mut win, "Editor");
    win.simulate_keystrokes("tab");
    win.simulate_keystrokes("a ".repeat(256).trim_end());
    assert_eq!(
        handle
            .read_with(cx, |v, _| v.menu.as_ref().unwrap().matches.len())
            .unwrap(),
        1
    );
    win.simulate_keystrokes("space");
    assert!(
        handle
            .read_with(cx, |v, _| v
                .menu
                .as_ref()
                .is_some_and(|sheet| sheet.filter.len() == 256)
                && !v.busy)
            .unwrap()
    );
}

#[gpui::test]
fn the_last_personal_window_wins_after_focus_leaves_the_app(cx: &mut TestAppContext) {
    let (model, _, _) = opened(cx);
    install(&model, cx);
    model.update(cx, |m, _| {
        let mut snapshot = desktop();
        for index in [1, 0, 1] {
            let chosen = snapshot.clients[index].clone();
            snapshot.active = chosen.clone();
            m.update_snapshot(snapshot.clone());
            snapshot.active = snapshot.clients[2].clone();
            m.update_snapshot(snapshot.clone());
            assert_eq!(m.recent_window(&m.apps[0]).unwrap().address, chosen.address);
        }
    });
}
